//! Minimal pure-Rust RFC 6455 WebSocket codec and async driver on `compio`.
//!
//! Reuses the already-linked `ring` crate for `SHA-1` (`Sec-WebSocket-Accept`)
//! and CSPRNG client frame masking — zero new external dependencies.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::poll_fn;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Poll, Waker};

use compio::io::util::split::Splittable;
use compio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use compio::BufResult;
use ring::digest;
use ring::rand::{SecureRandom, SystemRandom};

use crate::event_loop::{CompletionEvent, CompletionQueue};

/// RFC 6455 Section 1.3 handshake GUID.
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Default upper bound for an assembled WebSocket message payload (1 MiB).
pub const MAX_WS_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Default upper bound for the HTTP 101 upgrade response header (16 KiB).
pub const MAX_WS_HANDSHAKE_BYTES: usize = 16 * 1024;

/// Monotonic, never-reused identifier for an active WebSocket connection (starts at 1).
pub type WsId = u64;

const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_CHARS[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_CHARS[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Computes `Sec-WebSocket-Accept` per RFC 6455 Section 4.2.2.
pub fn compute_accept_key(sec_websocket_key: &str) -> String {
    let mut ctx = digest::Context::new(&digest::SHA1_FOR_LEGACY_USE_ONLY);
    ctx.update(sec_websocket_key.trim().as_bytes());
    ctx.update(WS_GUID.as_bytes());
    base64_encode(ctx.finish().as_ref())
}

/// Generates a random base64-encoded 16-byte `Sec-WebSocket-Key` for client handshakes.
pub fn generate_client_key() -> Result<String, String> {
    let mut key = [0u8; 16];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| "CSPRNG failed generating WebSocket key".to_string())?;
    Ok(base64_encode(&key))
}

/// Formats an RFC 6455 HTTP/1.1 `101 Switching Protocols` server upgrade response.
pub fn serialize_upgrade_response(accept_key: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept_key}\r\n\r\n"
    )
    .into_bytes()
}

/// Events emitted from a WebSocket connection back to the JS thread.
#[derive(Debug, Clone)]
pub enum WsEvent {
    Open,
    Text(String),
    Binary(Vec<u8>),
    Error(String),
    Close {
        code: u16,
        reason: String,
        was_clean: bool,
    },
}

/// Outbound messages queued by JS (or automatic Pong replies) for the writer task.
#[derive(Debug, Clone)]
pub enum WsOutMsg {
    Text(String),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Close { code: u16, reason: String },
}

/// Default upper bound on unsent application payload bytes queued per WebSocket (1 MiB).
pub const MAX_WS_SEND_QUEUE_BYTES: usize = 1024 * 1024;
/// Upper bound on queued outbound control frames (`Pong` / `Close`) to prevent Pong floods.
const MAX_WS_CONTROL_QUEUE_LEN: usize = 32;

/// Single-threaded byte-bounded outbound queue shared between JS ops and the `compio` writer task.
#[derive(Default)]
pub struct WsSender {
    control_queue: RefCell<VecDeque<WsOutMsg>>,
    data_queue: RefCell<VecDeque<(WsOutMsg, usize)>>,
    queued_bytes: Cell<usize>,
    waker: RefCell<Option<Waker>>,
    closed: Cell<bool>,
}

impl WsSender {
    pub fn buffered_amount(&self) -> usize {
        self.queued_bytes.get()
    }

    pub fn send(&self, msg: WsOutMsg) -> bool {
        if self.closed.get() {
            return false;
        }
        match &msg {
            WsOutMsg::Text(s) => {
                let cost = s.len();
                let current = self.queued_bytes.get();
                if current.saturating_add(cost) > MAX_WS_SEND_QUEUE_BYTES {
                    return false;
                }
                self.queued_bytes.set(current + cost);
                self.data_queue.borrow_mut().push_back((msg, cost));
            }
            WsOutMsg::Binary(b) => {
                let cost = b.len();
                let current = self.queued_bytes.get();
                if current.saturating_add(cost) > MAX_WS_SEND_QUEUE_BYTES {
                    return false;
                }
                self.queued_bytes.set(current + cost);
                self.data_queue.borrow_mut().push_back((msg, cost));
            }
            WsOutMsg::Pong(_) => {
                let mut ctrl = self.control_queue.borrow_mut();
                if ctrl.len() >= MAX_WS_CONTROL_QUEUE_LEN {
                    // Drop the oldest queued Pong so control traffic stays bounded.
                    if let Some(pos) = ctrl.iter().position(|m| matches!(m, WsOutMsg::Pong(_))) {
                        ctrl.remove(pos);
                    } else {
                        return false;
                    }
                }
                ctrl.push_back(msg);
            }
            WsOutMsg::Close { .. } => {
                self.closed.set(true);
                self.control_queue.borrow_mut().push_back(msg);
            }
        }
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
        true
    }

    pub fn shutdown(&self) {
        self.closed.set(true);
        self.control_queue
            .borrow_mut()
            .retain(|msg| matches!(msg, WsOutMsg::Close { .. }));
        self.data_queue.borrow_mut().clear();
        self.queued_bytes.set(0);
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    fn mark_sent(&self, bytes: usize) {
        self.queued_bytes
            .set(self.queued_bytes.get().saturating_sub(bytes));
    }

    async fn next_msg(&self) -> Option<(WsOutMsg, usize)> {
        poll_fn(|cx| {
            if let Some(msg) = self.control_queue.borrow_mut().pop_front() {
                Poll::Ready(Some((msg, 0)))
            } else if let Some(entry) = self.data_queue.borrow_mut().pop_front() {
                Poll::Ready(Some(entry))
            } else if self.closed.get() {
                Poll::Ready(None)
            } else {
                *self.waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await
    }
}

/// Encodes a single FIN=1 RFC 6455 frame. Client frames must set `masked = true`.
pub fn encode_frame(opcode: u8, payload: &[u8], masked: bool) -> Result<Vec<u8>, String> {
    let len = payload.len();
    let header_cap =
        2 + if len <= 125 {
            0
        } else if len <= u16::MAX as usize {
            2
        } else {
            8
        } + if masked { 4 } else { 0 };
    let mut out = Vec::with_capacity(header_cap + len);
    out.push(0x80 | (opcode & 0x0f));
    let mask_bit = if masked { 0x80 } else { 0x00 };
    if len <= 125 {
        out.push(mask_bit | (len as u8));
    } else if len <= u16::MAX as usize {
        out.push(mask_bit | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(mask_bit | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    if masked {
        let mut mask = [0u8; 4];
        SystemRandom::new()
            .fill(&mut mask)
            .map_err(|_| "CSPRNG failed generating frame mask".to_string())?;
        out.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            out.push(b ^ mask[i & 3]);
        }
    } else {
        out.extend_from_slice(payload);
    }
    Ok(out)
}

fn encode_close_payload(code: u16, reason: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + reason.len());
    out.extend_from_slice(&code.to_be_bytes());
    out.extend_from_slice(reason.as_bytes());
    out
}

fn decode_close_payload(payload: &[u8]) -> (u16, String) {
    if payload.len() < 2 {
        return (1005, String::new());
    }
    let code = u16::from_be_bytes([payload[0], payload[1]]);
    let reason = String::from_utf8_lossy(&payload[2..]).into_owned();
    (code, reason)
}

async fn read_exact_buffered<R: WsRead>(
    reader: &mut R,
    pending: &mut Vec<u8>,
    count: usize,
) -> Result<Vec<u8>, String> {
    while pending.len() < count {
        let need = (count - pending.len()).clamp(256, 8192);
        let BufResult(res, chunk) = reader.read_bytes(need).await;
        match res {
            Ok(0) => return Err("unexpected EOF".to_string()),
            Ok(n) => pending.extend_from_slice(&chunk[..n]),
            Err(err) => return Err(err.to_string()),
        }
    }
    let out = pending.drain(..count).collect();
    Ok(out)
}

struct RawFrame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

async fn read_frame<R: WsRead>(
    reader: &mut R,
    pending: &mut Vec<u8>,
    expect_masked: bool,
    max_payload: usize,
) -> Result<RawFrame, (u16, String)> {
    let hdr = read_exact_buffered(reader, pending, 2)
        .await
        .map_err(|e| (1006, e))?;
    let fin = (hdr[0] & 0x80) != 0;
    let opcode = hdr[0] & 0x0f;
    let masked = (hdr[1] & 0x80) != 0;
    let len_code = hdr[1] & 0x7f;

    if expect_masked && !masked {
        return Err((1002, "Client WebSocket frame must be masked".to_string()));
    }
    if !expect_masked && masked {
        return Err((
            1002,
            "Server WebSocket frame must not be masked".to_string(),
        ));
    }

    let payload_len = match len_code {
        0..=125 => len_code as usize,
        126 => {
            let ext = read_exact_buffered(reader, pending, 2)
                .await
                .map_err(|e| (1006, e))?;
            u16::from_be_bytes([ext[0], ext[1]]) as usize
        }
        127 => {
            let ext = read_exact_buffered(reader, pending, 8)
                .await
                .map_err(|e| (1006, e))?;
            let raw = u64::from_be_bytes([
                ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
            ]);
            if raw > max_payload as u64 {
                return Err((1009, "WebSocket frame exceeds maximum size".to_string()));
            }
            raw as usize
        }
        _ => return Err((1002, "Invalid WebSocket payload length".to_string())),
    };

    if payload_len > max_payload {
        return Err((1009, "WebSocket frame exceeds maximum size".to_string()));
    }

    let mask = if masked {
        let m = read_exact_buffered(reader, pending, 4)
            .await
            .map_err(|e| (1006, e))?;
        Some([m[0], m[1], m[2], m[3]])
    } else {
        None
    };

    let mut payload = if payload_len > 0 {
        read_exact_buffered(reader, pending, payload_len)
            .await
            .map_err(|e| (1006, e))?
    } else {
        Vec::new()
    };

    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i & 3];
        }
    }

    Ok(RawFrame {
        fin,
        opcode,
        payload,
    })
}

fn push_event(
    queue: &CompletionQueue,
    ws_id: WsId,
    event: WsEvent,
    is_final: bool,
    track_in_flight: bool,
) {
    let ev = CompletionEvent::WsEvent { ws_id, event };
    if is_final && track_in_flight {
        queue.push(ev);
    } else {
        queue.push_stream_event(ev);
    }
}

/// Single-threaded async reader abstraction supporting both `TcpStream` and `TlsStream`.
pub trait WsRead: 'static {
    fn read_bytes(
        &mut self,
        max_len: usize,
    ) -> impl std::future::Future<Output = BufResult<usize, Vec<u8>>>;
}

/// Single-threaded async writer abstraction supporting both `TcpStream` and `TlsStream`.
pub trait WsWrite: 'static {
    fn write_all_bytes(
        &mut self,
        buf: Vec<u8>,
    ) -> impl std::future::Future<Output = BufResult<(), Vec<u8>>>;
    fn flush_ws(&mut self) -> impl std::future::Future<Output = io::Result<()>>;
    fn shutdown_ws(&mut self) -> impl std::future::Future<Output = io::Result<()>>;
}

impl WsRead for compio::net::TcpStream {
    async fn read_bytes(&mut self, max_len: usize) -> BufResult<usize, Vec<u8>> {
        let buf = Vec::with_capacity(max_len);
        self.read(buf).await
    }
}

impl WsWrite for compio::net::TcpStream {
    async fn write_all_bytes(&mut self, buf: Vec<u8>) -> BufResult<(), Vec<u8>> {
        self.write_all(buf).await
    }

    async fn flush_ws(&mut self) -> io::Result<()> {
        self.flush().await
    }

    async fn shutdown_ws(&mut self) -> io::Result<()> {
        self.shutdown().await
    }
}

/// Safe single-threaded reader half for `compio::tls::TlsStream<TcpStream>`.
pub struct SharedTlsReader(Rc<RefCell<compio::tls::TlsStream<compio::net::TcpStream>>>);

/// Safe single-threaded writer half for `compio::tls::TlsStream<TcpStream>`.
pub struct SharedTlsWriter(Rc<RefCell<compio::tls::TlsStream<compio::net::TcpStream>>>);

impl WsRead for SharedTlsReader {
    async fn read_bytes(&mut self, max_len: usize) -> BufResult<usize, Vec<u8>> {
        let mut buf = vec![0u8; max_len];
        let res = poll_fn(|cx| {
            let mut inner = self.0.borrow_mut();
            futures_io::AsyncRead::poll_read(Pin::new(&mut *inner), cx, &mut buf)
        })
        .await;
        // Match rustls/compio EOF handling when peers close without close_notify.
        let res = match res {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
            other => other,
        };
        BufResult(res, buf)
    }
}

impl WsWrite for SharedTlsWriter {
    async fn write_all_bytes(&mut self, buf: Vec<u8>) -> BufResult<(), Vec<u8>> {
        let mut offset = 0;
        while offset < buf.len() {
            let res = poll_fn(|cx| {
                let mut inner = self.0.borrow_mut();
                futures_io::AsyncWrite::poll_write(Pin::new(&mut *inner), cx, &buf[offset..])
            })
            .await;
            match res {
                Ok(0) => return BufResult(Err(io::ErrorKind::WriteZero.into()), buf),
                Ok(n) => offset += n,
                Err(err) => return BufResult(Err(err), buf),
            }
        }
        BufResult(Ok(()), buf)
    }

    async fn flush_ws(&mut self) -> io::Result<()> {
        poll_fn(|cx| {
            let mut inner = self.0.borrow_mut();
            futures_io::AsyncWrite::poll_flush(Pin::new(&mut *inner), cx)
        })
        .await
    }

    async fn shutdown_ws(&mut self) -> io::Result<()> {
        poll_fn(|cx| {
            let mut inner = self.0.borrow_mut();
            futures_io::AsyncWrite::poll_close(Pin::new(&mut *inner), cx)
        })
        .await
    }
}

/// Splits a full-duplex stream into independent read/write halves for RFC 6455 driving.
pub trait IntoWsHalves: Sized {
    type Reader: WsRead;
    type Writer: WsWrite;
    fn into_ws_halves(self) -> Option<(Self::Reader, Self::Writer)>;
}

impl IntoWsHalves for compio::net::TcpStream {
    type Reader = compio::net::TcpStream;
    type Writer = compio::net::TcpStream;

    fn into_ws_halves(self) -> Option<(Self::Reader, Self::Writer)> {
        let (r, w) = Splittable::split(self);
        Some((r, w))
    }
}

impl IntoWsHalves for compio::tls::TlsStream<compio::net::TcpStream> {
    type Reader = SharedTlsReader;
    type Writer = SharedTlsWriter;

    fn into_ws_halves(self) -> Option<(Self::Reader, Self::Writer)> {
        let shared = Rc::new(RefCell::new(self));
        Some((SharedTlsReader(Rc::clone(&shared)), SharedTlsWriter(shared)))
    }
}

/// Drives an established RFC 6455 WebSocket connection until close or error.
pub async fn drive_ws_connection<S: IntoWsHalves>(
    ws_id: WsId,
    stream: S,
    mut pending: Vec<u8>,
    is_client: bool,
    sender: Rc<WsSender>,
    queue: Rc<CompletionQueue>,
    track_in_flight: bool,
) {
    let Some((mut reader, mut writer)) = stream.into_ws_halves() else {
        sender.shutdown();
        push_event(
            &queue,
            ws_id,
            WsEvent::Close {
                code: 1002,
                reason: "WebSocket stream cannot be split".to_string(),
                was_clean: false,
            },
            true,
            track_in_flight,
        );
        return;
    };
    let writer_sender = Rc::clone(&sender);
    let mask_outbound = is_client;

    let writer_task = compio::runtime::spawn(async move {
        while let Some((msg, cost)) = writer_sender.next_msg().await {
            let (opcode, payload, is_close) = match msg {
                WsOutMsg::Text(text) => (0x1, text.into_bytes(), false),
                WsOutMsg::Binary(bytes) => (0x2, bytes, false),
                WsOutMsg::Pong(bytes) => (0xA, bytes, false),
                WsOutMsg::Close { code, reason } => {
                    (0x8, encode_close_payload(code, &reason), true)
                }
            };
            let Ok(frame) = encode_frame(opcode, &payload, mask_outbound) else {
                writer_sender.mark_sent(cost);
                break;
            };
            let BufResult(res, _) = writer.write_all_bytes(frame).await;
            let flushed = res.is_ok() && writer.flush_ws().await.is_ok();
            writer_sender.mark_sent(cost);
            if !flushed {
                break;
            }
            if is_close {
                let _ = writer.shutdown_ws().await;
                break;
            }
        }
    });

    let expect_masked = !is_client;
    let mut frag_opcode: Option<u8> = None;
    let mut frag_buf: Vec<u8> = Vec::new();
    let close_event: WsEvent;

    loop {
        match read_frame(
            &mut reader,
            &mut pending,
            expect_masked,
            MAX_WS_PAYLOAD_BYTES,
        )
        .await
        {
            Ok(frame) => match frame.opcode {
                0x0 => {
                    let Some(op) = frag_opcode else {
                        close_event = WsEvent::Close {
                            code: 1002,
                            reason: "Unexpected continuation frame".to_string(),
                            was_clean: false,
                        };
                        break;
                    };
                    if frag_buf.len().saturating_add(frame.payload.len()) > MAX_WS_PAYLOAD_BYTES {
                        close_event = WsEvent::Close {
                            code: 1009,
                            reason: "Fragmented message exceeds maximum size".to_string(),
                            was_clean: false,
                        };
                        break;
                    }
                    frag_buf.extend_from_slice(&frame.payload);
                    if frame.fin {
                        frag_opcode = None;
                        let data = std::mem::take(&mut frag_buf);
                        let event = if op == 0x1 {
                            match String::from_utf8(data) {
                                Ok(s) => WsEvent::Text(s),
                                Err(_) => {
                                    close_event = WsEvent::Close {
                                        code: 1007,
                                        reason: "Invalid UTF-8 in text frame".to_string(),
                                        was_clean: false,
                                    };
                                    break;
                                }
                            }
                        } else {
                            WsEvent::Binary(data)
                        };
                        push_event(&queue, ws_id, event, false, track_in_flight);
                    }
                }
                0x1 | 0x2 => {
                    if frame.fin {
                        let event = if frame.opcode == 0x1 {
                            match String::from_utf8(frame.payload) {
                                Ok(s) => WsEvent::Text(s),
                                Err(_) => {
                                    close_event = WsEvent::Close {
                                        code: 1007,
                                        reason: "Invalid UTF-8 in text frame".to_string(),
                                        was_clean: false,
                                    };
                                    break;
                                }
                            }
                        } else {
                            WsEvent::Binary(frame.payload)
                        };
                        push_event(&queue, ws_id, event, false, track_in_flight);
                    } else {
                        frag_opcode = Some(frame.opcode);
                        frag_buf = frame.payload;
                    }
                }
                0x8 => {
                    let (code, reason) = decode_close_payload(&frame.payload);
                    let _ = sender.send(WsOutMsg::Close {
                        code: if code == 1005 { 1000 } else { code },
                        reason: reason.clone(),
                    });
                    close_event = WsEvent::Close {
                        code: if code == 1005 { 1000 } else { code },
                        reason,
                        was_clean: true,
                    };
                    break;
                }
                0x9 => {
                    let _ = sender.send(WsOutMsg::Pong(frame.payload));
                }
                0xA => {}
                _ => {
                    close_event = WsEvent::Close {
                        code: 1002,
                        reason: "Unsupported WebSocket opcode".to_string(),
                        was_clean: false,
                    };
                    break;
                }
            },
            Err((code, msg)) => {
                if code == 1009 || code == 1002 {
                    push_event(
                        &queue,
                        ws_id,
                        WsEvent::Error(msg.clone()),
                        false,
                        track_in_flight,
                    );
                }
                close_event = WsEvent::Close {
                    code,
                    reason: msg,
                    was_clean: false,
                };
                break;
            }
        }
    }

    sender.shutdown();
    let _ = writer_task.await;
    push_event(&queue, ws_id, close_event, true, track_in_flight);
}

/// Parses an HTTP/1.1 `101 Switching Protocols` response header from `buf`, returning
/// `(accept_key, remaining_body_bytes)` when `\r\n\r\n` has been received.
pub fn parse_upgrade_response(buf: &[u8]) -> Result<Option<(String, usize)>, String> {
    let Some(header_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        if buf.len() > MAX_WS_HANDSHAKE_BYTES {
            return Err("WebSocket handshake response too large".to_string());
        }
        return Ok(None);
    };
    let text = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| "Invalid UTF-8 in WebSocket handshake response".to_string())?;
    let mut lines = text.split("\r\n");
    let status = lines
        .next()
        .ok_or_else(|| "Empty WebSocket handshake response".to_string())?;
    if !status.contains(" 101 ") {
        return Err(format!("WebSocket upgrade rejected: {status}"));
    }
    let mut accept = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("sec-websocket-accept") {
                accept = Some(v.trim().to_string());
            }
        }
    }
    let accept = accept.ok_or_else(|| "Missing Sec-WebSocket-Accept header".to_string())?;
    Ok(Some((accept, header_end + 4)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::Context;

    #[test]
    fn ws_sender_bounds_data_prioritizes_control_and_clears_on_shutdown() {
        let sender = WsSender::default();
        assert!(sender.send(WsOutMsg::Binary(vec![1; MAX_WS_SEND_QUEUE_BYTES])));
        assert_eq!(sender.buffered_amount(), MAX_WS_SEND_QUEUE_BYTES);
        assert!(!sender.send(WsOutMsg::Text("overflow".to_string())));
        assert_eq!(sender.buffered_amount(), MAX_WS_SEND_QUEUE_BYTES);

        // Control frames stay accepted and jump ahead of queued data frames.
        assert!(sender.send(WsOutMsg::Pong(b"ok".to_vec())));
        let mut cx = Context::from_waker(Waker::noop());
        let mut fut = std::pin::pin!(sender.next_msg());
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(Some((WsOutMsg::Pong(p), 0))) => assert_eq!(p, b"ok"),
            _ => panic!("expected Pong before queued data"),
        }

        sender.shutdown();
        assert_eq!(sender.buffered_amount(), 0);
        let mut fut2 = std::pin::pin!(sender.next_msg());
        assert!(matches!(fut2.as_mut().poll(&mut cx), Poll::Ready(None)));

        // A queued Close frame must survive shutdown so the peer receives a clean handshake.
        let closing = WsSender::default();
        assert!(closing.send(WsOutMsg::Binary(vec![7; 64])));
        assert!(closing.send(WsOutMsg::Pong(b"p".to_vec())));
        assert!(closing.send(WsOutMsg::Close {
            code: 1000,
            reason: "bye".to_string(),
        }));
        closing.shutdown();
        assert_eq!(closing.buffered_amount(), 0);
        let mut close_fut = std::pin::pin!(closing.next_msg());
        match close_fut.as_mut().poll(&mut cx) {
            Poll::Ready(Some((WsOutMsg::Close { code: 1000, .. }, 0))) => {}
            _ => panic!("expected queued Close frame to survive shutdown"),
        }
    }
}
