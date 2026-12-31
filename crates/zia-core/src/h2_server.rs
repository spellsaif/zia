//! Pure-Rust HTTP/2 server adapter running `h2` directly on `compio` completion I/O.
//!
//! No Tokio runtime or background threads are used; `tokio::io::{AsyncRead, AsyncWrite}`
//! is bridged strictly as trait definitions over `futures_io::{AsyncRead, AsyncWrite}`.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use bytes::Bytes;
use http::header::{HeaderName, HeaderValue};
use http::{Response, StatusCode};

use crate::event_loop::{
    CompletionEvent, CompletionQueue, HttpReply, HttpReplySlot, HttpStreamBody, ServerId,
    StreamChunk,
};
use crate::http::{HttpRequest, HttpResponse, MAX_BODY_BYTES};

/// RFC 9113 HTTP/2 client connection preface.
pub const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// Hop-by-hop headers forbidden in HTTP/2 responses per RFC 9113 §8.2.2.
fn is_forbidden_h2_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "proxy-connection" | "transfer-encoding" | "upgrade"
    )
}

/// Bridges a `futures_io` async stream to `tokio::io` traits, optionally replaying
/// already-read bytes (used after cleartext `h2c` preface detection).
pub struct TokioIo<T> {
    inner: T,
    prefix: Vec<u8>,
    prefix_pos: usize,
}

impl<T> TokioIo<T> {
    pub fn new(inner: T) -> Self {
        Self {
            inner,
            prefix: Vec::new(),
            prefix_pos: 0,
        }
    }

    pub fn with_prefix(inner: T, prefix: Vec<u8>) -> Self {
        Self {
            inner,
            prefix,
            prefix_pos: 0,
        }
    }
}

impl<T: Unpin + futures_io::AsyncRead> tokio::io::AsyncRead for TokioIo<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.prefix_pos < self.prefix.len() {
            let remaining = &self.prefix[self.prefix_pos..];
            let to_copy = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..to_copy]);
            self.prefix_pos += to_copy;
            if self.prefix_pos >= self.prefix.len() {
                self.prefix.clear();
                self.prefix.shrink_to_fit();
                self.prefix_pos = 0;
            }
            return Poll::Ready(Ok(()));
        }

        let unfilled = buf.initialize_unfilled();
        match Pin::new(&mut self.inner).poll_read(cx, unfilled) {
            Poll::Ready(Ok(n)) => {
                buf.advance(n);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<T: Unpin + futures_io::AsyncWrite> tokio::io::AsyncWrite for TokioIo<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_close(cx)
    }
}

/// Serves multiplexed HTTP/2 streams on a single connection over the thread-local `compio` loop.
pub async fn serve_h2_connection<T>(io: T, server_id: ServerId, queue: Rc<CompletionQueue>)
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + 'static,
{
    let Ok(mut conn) = h2::server::Builder::new().handshake::<T, Bytes>(io).await else {
        return;
    };

    let mut graceful_sent = false;
    loop {
        if graceful_sent || queue.is_draining() {
            if !graceful_sent {
                conn.graceful_shutdown();
                graceful_sent = true;
            }
            let Some(next) = conn.accept().await else {
                return;
            };
            let Ok((request, respond)) = next else {
                return;
            };
            let q = Rc::clone(&queue);
            compio::runtime::spawn(handle_h2_stream(request, respond, server_id, q)).detach();
            continue;
        }

        let next = {
            let mut accept_fut = std::pin::pin!(conn.accept());
            let mut drain_fut = std::pin::pin!(queue.wait_for_draining());
            std::future::poll_fn(|cx| {
                if let Poll::Ready(res) = accept_fut.as_mut().poll(cx) {
                    return Poll::Ready(Some(res));
                }
                if drain_fut.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                Poll::Pending
            })
            .await
        };

        match next {
            None => {
                conn.graceful_shutdown();
                graceful_sent = true;
            }
            Some(Some(Ok((request, respond)))) => {
                let q = Rc::clone(&queue);
                compio::runtime::spawn(handle_h2_stream(request, respond, server_id, q)).detach();
            }
            Some(Some(Err(_))) | Some(None) => return,
        }
    }
}

async fn handle_h2_stream(
    request: http::Request<h2::RecvStream>,
    mut respond: h2::server::SendResponse<Bytes>,
    server_id: ServerId,
    queue: Rc<CompletionQueue>,
) {
    let (parts, mut body_stream) = request.into_parts();
    let method = parts.method.as_str().to_string();
    let head = method == "HEAD";
    let target = parts
        .uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());

    let mut headers = Vec::with_capacity(parts.headers.len() + 1);
    let mut has_host = false;
    for (name, val) in &parts.headers {
        let key = name.as_str().to_string();
        if key == "host" {
            has_host = true;
        }
        if let Ok(v) = val.to_str() {
            headers.push((key, v.to_string()));
        }
    }
    if !has_host {
        if let Some(authority) = parts.uri.authority() {
            headers.push(("host".to_string(), authority.as_str().to_string()));
        }
    }

    let mut body = Vec::new();
    while let Some(chunk_res) = body_stream.data().await {
        let Ok(chunk) = chunk_res else {
            return;
        };
        if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
            let too_large = HttpResponse {
                status: 413,
                status_text: "Payload Too Large".to_string(),
                headers: vec![("content-type".to_string(), "text/plain".to_string())],
                body: b"request body exceeds maximum allowed size".to_vec(),
            };
            send_h2_response(&mut respond, too_large, head).await;
            return;
        }
        let len = chunk.len();
        body.extend_from_slice(&chunk);
        let _ = body_stream.flow_control().release_capacity(len);
    }

    let parsed = HttpRequest {
        method,
        target,
        headers,
        body,
        keep_alive: true,
    };

    let reply = Rc::new(HttpReplySlot::default());
    queue.push_stream_event(CompletionEvent::HandleHttpRequest {
        server_id,
        request: parsed,
        reply: Rc::clone(&reply),
    });

    match reply.wait_reply().await {
        HttpReply::Buffered(response) => send_h2_response(&mut respond, response, head).await,
        HttpReply::Stream {
            request_id,
            status,
            headers,
            body,
            ..
        } => {
            let _stream_guard = crate::event_loop::ActiveStreamGuard::new(
                Rc::clone(&queue),
                request_id,
                Rc::clone(&body),
            );
            send_h2_stream_response(&mut respond, status, headers, body, head).await;
        }
        HttpReply::WsUpgrade { .. } => {
            send_h2_response(
                &mut respond,
                HttpResponse::bad_request("WebSocket upgrade requires HTTP/1.1".to_string()),
                head,
            )
            .await
        }
    }
}

async fn send_h2_bytes(
    send_stream: &mut h2::SendStream<Bytes>,
    mut bytes: Bytes,
    end_stream: bool,
) -> bool {
    if bytes.is_empty() {
        return !end_stream || send_stream.send_data(Bytes::new(), true).is_ok();
    }
    while !bytes.is_empty() {
        send_stream.reserve_capacity(bytes.len());
        let capacity = std::future::poll_fn(|cx| send_stream.poll_capacity(cx)).await;
        let Some(Ok(available)) = capacity else {
            return false;
        };
        if available == 0 {
            continue;
        }
        let part = bytes.split_to(available.min(bytes.len()));
        let is_last = end_stream && bytes.is_empty();
        if send_stream.send_data(part, is_last).is_err() {
            return false;
        }
    }
    true
}

async fn send_h2_stream_response(
    respond: &mut h2::server::SendResponse<Bytes>,
    status_code: u16,
    headers: Vec<(String, String)>,
    body: Rc<HttpStreamBody>,
    head: bool,
) {
    let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    for (k, v) in &headers {
        if is_forbidden_h2_header(k) || k.eq_ignore_ascii_case("content-length") {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.to_ascii_lowercase().as_bytes()),
            HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, val);
        }
    }
    let Ok(h2_resp) = builder.body(()) else {
        body.abort();
        return;
    };
    if head || crate::http::no_content(status_code) {
        body.abort();
        let _ = respond.send_response(h2_resp, true);
        return;
    }
    let Ok(mut send_stream) = respond.send_response(h2_resp, false) else {
        body.abort();
        return;
    };
    loop {
        match body.next_chunk().await {
            StreamChunk::Data(chunk) => {
                if chunk.is_empty() {
                    continue;
                }
                if !send_h2_bytes(&mut send_stream, Bytes::from(chunk), false).await {
                    body.abort();
                    return;
                }
            }
            StreamChunk::Close => {
                let _ = send_stream.send_data(Bytes::new(), true);
                return;
            }
            StreamChunk::Abort => {
                send_stream.send_reset(h2::Reason::CANCEL);
                return;
            }
        }
    }
}

async fn send_h2_response(
    respond: &mut h2::server::SendResponse<Bytes>,
    response: HttpResponse,
    head: bool,
) {
    let status = StatusCode::from_u16(response.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    let no_content = crate::http::no_content(response.status);

    for (k, v) in &response.headers {
        if is_forbidden_h2_header(k) {
            continue;
        }
        if k.eq_ignore_ascii_case("content-length") {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.to_ascii_lowercase().as_bytes()),
            HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, val);
        }
    }

    if !no_content && !response.body.is_empty() {
        builder = builder.header("content-length", response.body.len().to_string());
    }

    let Ok(h2_resp) = builder.body(()) else {
        return;
    };

    let end_stream = head || no_content || response.body.is_empty();
    let Ok(mut send_stream) = respond.send_response(h2_resp, end_stream) else {
        return;
    };

    if !end_stream {
        let _ = send_h2_bytes(&mut send_stream, Bytes::from(response.body), true).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_h2_headers_match_rfc9113() {
        assert!(is_forbidden_h2_header("Connection"));
        assert!(is_forbidden_h2_header("keep-alive"));
        assert!(is_forbidden_h2_header("Transfer-Encoding"));
        assert!(is_forbidden_h2_header("Upgrade"));
        assert!(is_forbidden_h2_header("Proxy-Connection"));
        assert!(!is_forbidden_h2_header("content-type"));
        assert!(!is_forbidden_h2_header("x-custom"));
    }

    #[test]
    fn h2_preface_is_24_bytes() {
        assert_eq!(H2_PREFACE.len(), 24);
    }
}
