//! Minimal HTTP/1.1 codec and cross-platform `SO_REUSEPORT` TCP listener helpers.

use std::io;
use std::net::{SocketAddr, TcpListener};

use socket2::{Domain, Protocol, Socket, Type};

/// Maximum accepted HTTP request header section (64 KiB).
pub const MAX_HEADER_BYTES: usize = 64 * 1024;
/// Maximum accepted HTTP request body (10 MiB).
pub const MAX_BODY_BYTES: usize = 10 * 1024 * 1024;

/// Parsed incoming HTTP/1.1 request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub keep_alive: bool,
}

/// Outgoing HTTP/1.1 response ready to serialize to a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            status_text: "Bad Request".to_string(),
            headers: vec![(
                "content-type".to_string(),
                "text/plain; charset=utf-8".to_string(),
            )],
            body: message.into().into_bytes(),
        }
    }

    pub fn internal_error(message: impl Into<String>) -> Self {
        Self {
            status: 500,
            status_text: "Internal Server Error".to_string(),
            headers: vec![(
                "content-type".to_string(),
                "text/plain; charset=utf-8".to_string(),
            )],
            body: message.into().into_bytes(),
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn field_value(s: &str) -> bool {
    s.bytes().all(|b| b == b'\t' || !b.is_ascii_control())
}

pub(crate) fn valid_target(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| !b.is_ascii_control() && b != b' ')
}

fn field(line: &str) -> Result<(String, String), String> {
    let (name, value) = line.split_once(':').ok_or("malformed HTTP field")?;
    if !token(name) || !field_value(value) {
        return Err("invalid HTTP field".into());
    }
    Ok((
        name.to_ascii_lowercase(),
        value.trim_matches([' ', '\t']).to_owned(),
    ))
}

fn record_length(length: &mut Option<usize>, value: &str) -> Result<(), String> {
    for part in value.split(',') {
        let digits = part.trim_matches([' ', '\t']);
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid Content-Length".into());
        }
        let size = digits
            .parse::<usize>()
            .map_err(|_| "invalid Content-Length")?;
        if length.is_some_and(|n| n != size) {
            return Err("inconsistent Content-Length".into());
        }
        *length = Some(size);
    }
    Ok(())
}

pub(crate) fn valid_head(reason: &str, fields: &[(String, String)]) -> bool {
    field_value(reason) && fields.iter().all(|(k, v)| token(k) && field_value(v))
}

pub(crate) fn no_content(status: u16) -> bool {
    matches!(status, 100..=199 | 204 | 205 | 304)
}

/// Attempts to parse one HTTP/1.1 request from the prefix of `buf`.
/// Returns `Ok(Some((req, bytes_consumed)))`, `Ok(None)` if more data is needed,
/// or `Err(reason)` for malformed/oversized requests.
pub fn parse_http_request(buf: &[u8]) -> Result<Option<(HttpRequest, usize)>, String> {
    let Some(header_end) = find_header_end(buf) else {
        if buf.len() > MAX_HEADER_BYTES {
            return Err("request headers exceed maximum allowed size".to_string());
        }
        return Ok(None);
    };

    if header_end > MAX_HEADER_BYTES {
        return Err("request headers exceed maximum allowed size".to_string());
    }

    let head = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| "request headers contain invalid UTF-8".to_string())?;
    let mut lines = head.split("\r\n");

    let request_line = lines
        .next()
        .ok_or_else(|| "missing HTTP request line".to_string())?;
    let mut parts = request_line.split(' ');
    let method = parts
        .next()
        .ok_or_else(|| "missing HTTP method".to_string())?;
    let target = parts
        .next()
        .ok_or_else(|| "missing HTTP request target".to_string())?;
    let version = parts
        .next()
        .ok_or_else(|| "missing HTTP version".to_string())?;
    if !token(method)
        || !valid_target(target)
        || parts.next().is_some()
        || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
    {
        return Err(format!("invalid HTTP request line: {request_line}"));
    }

    let mut headers = Vec::new();
    let mut length = None;
    let mut is_chunked = false;
    let mut close = false;
    let mut persistent = version == "HTTP/1.1";
    for line in lines {
        let (key, value) = field(line)?;
        match key.as_str() {
            "content-length" => record_length(&mut length, &value)?,
            "transfer-encoding" => {
                if is_chunked || !value.eq_ignore_ascii_case("chunked") {
                    return Err("unsupported request transfer coding".into());
                }
                if version != "HTTP/1.1" {
                    return Err("transfer-encoding requires HTTP/1.1".into());
                }
                is_chunked = true;
            }
            "connection" => {
                for option in value.split(',').map(str::trim) {
                    close |= option.eq_ignore_ascii_case("close");
                    persistent |= option.eq_ignore_ascii_case("keep-alive");
                }
            }
            _ => {}
        }
        headers.push((key, value));
    }
    if is_chunked && length.is_some() {
        return Err("conflicting Content-Length and Transfer-Encoding".into());
    }
    let keep_alive = persistent && !close;
    let body_start = header_end + 4;
    let (body, total) = if is_chunked {
        let mut decoder = ChunkDecoder::default();
        let Some((decoded, consumed)) = decoder.poll_with_consumed(&buf[body_start..], false)?
        else {
            return Ok(None);
        };
        let total = body_start
            .checked_add(consumed)
            .ok_or_else(|| "chunked request length overflow".to_string())?;
        (decoded, total)
    } else {
        let content_length = length.unwrap_or_default();
        if content_length > MAX_BODY_BYTES {
            return Err("request body exceeds maximum allowed size".into());
        }
        let total = body_start
            .checked_add(content_length)
            .ok_or_else(|| "content-length overflow".to_string())?;
        if buf.len() < total {
            return Ok(None);
        }
        (buf[body_start..total].to_vec(), total)
    };

    Ok(Some((
        HttpRequest {
            method: method.to_string(),
            target: target.to_string(),
            headers,
            body,
            keep_alive,
        },
        total,
    )))
}

fn default_reason_phrase(status: u16) -> &'static str {
    ::http::StatusCode::from_u16(status)
        .ok()
        .and_then(|code| code.canonical_reason())
        .unwrap_or("")
}

fn push_usize(out: &mut Vec<u8>, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[i..]);
}

/// Serializes an [`HttpResponse`] into an existing HTTP/1.1 wire buffer,
/// clearing any previous contents while retaining its allocation.
pub fn serialize_http_response_into(out: &mut Vec<u8>, resp: &HttpResponse, keep_alive: bool) {
    serialize_response(out, resp, keep_alive, false);
}

pub(crate) fn serialize_response(
    out: &mut Vec<u8>,
    resp: &HttpResponse,
    keep_alive: bool,
    head: bool,
) {
    if !valid_head(&resp.status_text, &resp.headers) {
        out.clear();
        out.extend_from_slice(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    let reason = if resp.status_text.is_empty() {
        default_reason_phrase(resp.status)
    } else {
        &resp.status_text
    };

    out.clear();
    out.reserve(128 + resp.body.len());
    out.extend_from_slice(b"HTTP/1.1 ");
    push_usize(out, resp.status as usize);
    out.push(b' ');
    out.extend_from_slice(reason.as_bytes());
    out.extend_from_slice(b"\r\n");
    for (name, value) in &resp.headers {
        if name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("connection")
        {
            continue;
        }
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
            out.extend(name.bytes().map(|b| b.to_ascii_lowercase()));
        } else {
            out.extend_from_slice(name.as_bytes());
        }
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if (!no_content(resp.status) && (!head || !resp.body.is_empty())) || resp.status == 205 {
        out.extend_from_slice(b"content-length: ");
        push_usize(
            out,
            if resp.status == 205 {
                0
            } else {
                resp.body.len()
            },
        );
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(if keep_alive {
        b"connection: keep-alive\r\n\r\n".as_slice()
    } else {
        b"connection: close\r\n\r\n".as_slice()
    });
    if !head && !no_content(resp.status) {
        out.extend_from_slice(&resp.body);
    }
}

/// Serializes HTTP/1.1 response headers for a `Transfer-Encoding: chunked` stream.
pub fn serialize_http_stream_head_into(
    out: &mut Vec<u8>,
    status: u16,
    status_text: &str,
    headers: &[(String, String)],
    keep_alive: bool,
) {
    if !valid_head(status_text, headers) || no_content(status) {
        serialize_http_response_into(
            out,
            &HttpResponse {
                status,
                status_text: status_text.into(),
                headers: headers.to_vec(),
                body: Vec::new(),
            },
            keep_alive,
        );
        return;
    }
    let reason = if status_text.is_empty() {
        default_reason_phrase(status)
    } else {
        status_text
    };

    out.clear();
    out.reserve(160);
    out.extend_from_slice(b"HTTP/1.1 ");
    push_usize(out, status as usize);
    out.push(b' ');
    out.extend_from_slice(reason.as_bytes());
    out.extend_from_slice(b"\r\n");
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("connection")
        {
            continue;
        }
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
            out.extend(name.bytes().map(|b| b.to_ascii_lowercase()));
        } else {
            out.extend_from_slice(name.as_bytes());
        }
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"transfer-encoding: chunked\r\n");
    out.extend_from_slice(if keep_alive {
        b"connection: keep-alive\r\n\r\n".as_slice()
    } else {
        b"connection: close\r\n\r\n".as_slice()
    });
}

/// Serializes an [`HttpResponse`] into HTTP/1.1 wire bytes.
pub fn serialize_http_response(resp: &HttpResponse, keep_alive: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(128 + resp.body.len());
    serialize_http_response_into(&mut out, resp, keep_alive);
    out
}

/// Binds a non-blocking TCP listener with `SO_REUSEPORT` enabled on supported Unix targets
/// so thread-per-core worker isolates share the same port via the kernel accept queue.
pub fn bind_reuseport_listener(addr: SocketAddr) -> io::Result<TcpListener> {
    let domain = Domain::for_address(addr);
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    #[cfg(all(unix, not(any(target_os = "solaris", target_os = "illumos"))))]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1024)?;
    Ok(socket.into())
}

/// Serializes an outbound HTTP/1.1 request into wire bytes.
pub fn serialize_http_request(
    method: &str,
    target: &str,
    host_header: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Vec<u8> {
    if !token(method)
        || !valid_target(target)
        || !valid_target(host_header)
        || !valid_head("", headers)
    {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(128 + body.len());
    out.extend_from_slice(format!("{method} {target} HTTP/1.1\r\n").as_bytes());
    out.extend_from_slice(format!("host: {host_header}\r\n").as_bytes());
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if lower == "transfer-encoding"
            || lower == "host"
            || lower == "content-length"
            || lower == "connection"
        {
            continue;
        }
        out.extend_from_slice(format!("{lower}: {value}\r\n").as_bytes());
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT" | "PATCH") {
        out.extend_from_slice(format!("content-length: {}\r\n", body.len()).as_bytes());
    }
    out.extend_from_slice(b"connection: close\r\n\r\n");
    out.extend_from_slice(body);
    out
}

/// Parses a complete HTTP/1.1 response from `buf` (supporting `Content-Length`,
/// `Transfer-Encoding: chunked`, and EOF-delimited bodies).
pub fn parse_http_response(buf: &[u8]) -> Result<HttpResponse, String> {
    parse_response(buf, false)
}

pub(crate) fn has_complete_headers(buf: &[u8]) -> bool {
    find_header_end(buf).is_some()
}

pub(crate) fn request_url(base_url: &str, target: &str) -> String {
    if target == "*" {
        format!("{base_url}/")
    } else if target.starts_with("http://") || target.starts_with("https://") {
        target.to_string()
    } else {
        format!("{base_url}{target}")
    }
}

pub(crate) struct ParsedResponseHead {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub content_length: Option<usize>,
    pub is_chunked: bool,
    pub header_bytes: usize,
}

fn parse_response_head(buf: &[u8], header_end: usize) -> Result<ParsedResponseHead, String> {
    if header_end > MAX_HEADER_BYTES {
        return Err("response headers exceed maximum allowed size".to_string());
    }

    let head = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| "response headers contain invalid UTF-8".to_string())?;
    let mut lines = head.split("\r\n");

    let status_line = lines
        .next()
        .ok_or_else(|| "missing HTTP status line".to_string())?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts
        .next()
        .ok_or_else(|| "missing HTTP version in response".to_string())?;
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(format!("invalid HTTP response version: {version}"));
    }
    let status = parts
        .next()
        .ok_or_else(|| "missing HTTP status code".to_string())?
        .parse::<u16>()
        .map_err(|_| format!("invalid HTTP status code in: {status_line}"))?;
    let status_text = parts.next().unwrap_or("").to_string();

    let mut headers = Vec::new();
    if !field_value(&status_text) || !(100..=599).contains(&status) {
        return Err("invalid response status".into());
    }
    let mut content_length = None;
    let mut is_chunked = false;
    for line in lines {
        let (key, value) = field(line)?;
        if key == "content-length" {
            record_length(&mut content_length, &value)?;
        } else if key == "transfer-encoding" {
            if is_chunked || !value.eq_ignore_ascii_case("chunked") {
                return Err("unsupported response transfer coding".into());
            }
            is_chunked = true;
        }
        headers.push((key, value));
    }
    if is_chunked && content_length.is_some() {
        return Err("ambiguous response framing".into());
    }

    Ok(ParsedResponseHead {
        status,
        status_text,
        headers,
        content_length,
        is_chunked,
        header_bytes: header_end + 4,
    })
}

pub(crate) enum HeadPoll {
    NeedMore,
    Interim(usize),
    Final(ParsedResponseHead),
}

pub(crate) fn poll_response_head(buf: &[u8], eof: bool) -> Result<HeadPoll, String> {
    let Some(header_end) = find_header_end(buf) else {
        if buf.len() > MAX_HEADER_BYTES {
            return Err("response headers exceed maximum allowed size".to_string());
        }
        if eof {
            return Err("incomplete HTTP response headers".to_string());
        }
        return Ok(HeadPoll::NeedMore);
    };
    let head = parse_response_head(buf, header_end)?;
    if (100..=199).contains(&head.status) && head.status != 101 {
        return Ok(HeadPoll::Interim(head.header_bytes));
    }
    Ok(HeadPoll::Final(head))
}

#[derive(Default)]
pub(crate) struct ChunkDecoder {
    pos: usize,
    out: Vec<u8>,
}

/// Maximum raw wire bytes accepted while decoding a single chunked message.
const MAX_CHUNKED_RAW_BYTES: usize = MAX_BODY_BYTES * 2 + MAX_HEADER_BYTES;

impl ChunkDecoder {
    /// Incrementally decodes chunked transfer coding from `raw`, returning `Ok(Some(body))`
    /// once the terminating `0` chunk and trailer section complete.
    pub(crate) fn poll(&mut self, raw: &[u8], eof: bool) -> Result<Option<Vec<u8>>, String> {
        Ok(self.poll_with_consumed(raw, eof)?.map(|(body, _)| body))
    }

    /// Incrementally decodes chunked transfer coding from `raw`, returning
    /// `Ok(Some((body, bytes_consumed)))` once the terminating `0` chunk and trailer
    /// section complete.
    pub(crate) fn poll_with_consumed(
        &mut self,
        raw: &[u8],
        eof: bool,
    ) -> Result<Option<(Vec<u8>, usize)>, String> {
        loop {
            if self.pos > MAX_CHUNKED_RAW_BYTES {
                return Err("chunked body exceeds maximum allowed size".to_string());
            }
            let rest = &raw[self.pos..];
            let Some(crlf) = rest.windows(2).position(|w| w == b"\r\n") else {
                if rest.len() > MAX_HEADER_BYTES {
                    return Err("malformed chunked response: chunk size line too large".to_string());
                }
                return if eof {
                    Err("malformed chunked response: missing chunk size terminator".to_string())
                } else {
                    Ok(None)
                };
            };
            let size_line = std::str::from_utf8(&rest[..crlf])
                .map_err(|_| "malformed chunked response: invalid UTF-8 chunk size".to_string())?;
            let hex = size_line.split(';').next().unwrap_or("").trim();
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("invalid chunk size".into());
            }
            let chunk_len = usize::from_str_radix(hex, 16)
                .map_err(|_| format!("malformed chunked response: invalid chunk size '{hex}'"))?;

            let data_start = self.pos + crlf + 2;
            if data_start > MAX_CHUNKED_RAW_BYTES {
                return Err("chunked body exceeds maximum allowed size".to_string());
            }
            if chunk_len == 0 {
                let trailers = &raw[data_start..];
                let consumed = if trailers.starts_with(b"\r\n") {
                    data_start + 2
                } else {
                    let Some(end) = find_header_end(trailers) else {
                        if trailers.len() > MAX_HEADER_BYTES {
                            return Err("trailer section too large".into());
                        }
                        return if eof {
                            Err("incomplete chunk trailers".into())
                        } else {
                            Ok(None)
                        };
                    };
                    if end > MAX_HEADER_BYTES {
                        return Err("trailer section too large".into());
                    }
                    let lines =
                        std::str::from_utf8(&trailers[..end]).map_err(|_| "invalid trailers")?;
                    for line in lines.split("\r\n") {
                        field(line)?;
                    }
                    data_start + end + 4
                };
                return Ok(Some((std::mem::take(&mut self.out), consumed)));
            }
            if self.out.len().saturating_add(chunk_len) > MAX_BODY_BYTES {
                return Err("chunked body exceeds maximum allowed size".to_string());
            }
            let end = data_start
                .checked_add(chunk_len)
                .ok_or_else(|| "chunked response length overflow".to_string())?;
            let after_chunk = end
                .checked_add(2)
                .ok_or_else(|| "chunked response length overflow".to_string())?;
            if after_chunk > MAX_CHUNKED_RAW_BYTES {
                return Err("chunked body exceeds maximum allowed size".to_string());
            }
            if raw.len() < after_chunk {
                return if eof {
                    Err("malformed chunked response: truncated chunk data".to_string())
                } else {
                    Ok(None)
                };
            }
            if &raw[end..after_chunk] != b"\r\n" {
                return Err("malformed chunked response: truncated chunk data".to_string());
            }
            self.out.extend_from_slice(&raw[data_start..end]);
            self.pos = after_chunk;
        }
    }
}

/// Incremental outcome returned by [`StreamChunkDecoder::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamChunkResult {
    /// Decoded body bytes available immediately (drained from `raw`).
    Data(Vec<u8>),
    /// More raw bytes must be read from the socket before making progress.
    NeedMore,
    /// Terminating `0` chunk and trailer section completed cleanly.
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamChunkState {
    SizeLine,
    Data(usize),
    DataCrlf,
    Trailers,
    Done,
}

/// Streaming RFC 9112 chunked transfer decoder that drains consumed bytes from `raw`
/// so memory stays bounded by a single chunk rather than the full response size.
#[derive(Debug, Clone)]
pub struct StreamChunkDecoder {
    state: StreamChunkState,
}

impl Default for StreamChunkDecoder {
    fn default() -> Self {
        Self {
            state: StreamChunkState::SizeLine,
        }
    }
}

impl StreamChunkDecoder {
    pub fn poll(&mut self, raw: &mut Vec<u8>, eof: bool) -> Result<StreamChunkResult, String> {
        loop {
            match self.state {
                StreamChunkState::SizeLine => {
                    let Some(crlf) = raw.windows(2).position(|w| w == b"\r\n") else {
                        if raw.len() > MAX_HEADER_BYTES {
                            return Err(
                                "malformed chunked response: chunk size line too large".to_string()
                            );
                        }
                        return if eof {
                            Err("malformed chunked response: missing chunk size terminator"
                                .to_string())
                        } else {
                            Ok(StreamChunkResult::NeedMore)
                        };
                    };
                    let size_line = std::str::from_utf8(&raw[..crlf]).map_err(|_| {
                        "malformed chunked response: invalid UTF-8 chunk size".to_string()
                    })?;
                    let hex = size_line.split(';').next().unwrap_or("").trim();
                    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err("invalid chunk size".into());
                    }
                    let chunk_len = usize::from_str_radix(hex, 16).map_err(|_| {
                        format!("malformed chunked response: invalid chunk size '{hex}'")
                    })?;
                    raw.drain(..crlf + 2);
                    self.state = if chunk_len == 0 {
                        StreamChunkState::Trailers
                    } else {
                        StreamChunkState::Data(chunk_len)
                    };
                }
                StreamChunkState::Data(remaining) => {
                    if raw.is_empty() {
                        return if eof {
                            Err("malformed chunked response: truncated chunk data".to_string())
                        } else {
                            Ok(StreamChunkResult::NeedMore)
                        };
                    }
                    let take = remaining.min(raw.len());
                    let chunk: Vec<u8> = raw.drain(..take).collect();
                    let left = remaining - take;
                    if left == 0 {
                        self.state = StreamChunkState::DataCrlf;
                    } else {
                        self.state = StreamChunkState::Data(left);
                    }
                    return Ok(StreamChunkResult::Data(chunk));
                }
                StreamChunkState::DataCrlf => {
                    if raw.len() < 2 {
                        return if eof {
                            Err("malformed chunked response: truncated chunk data".to_string())
                        } else {
                            Ok(StreamChunkResult::NeedMore)
                        };
                    }
                    if &raw[..2] != b"\r\n" {
                        return Err("malformed chunked response: truncated chunk data".to_string());
                    }
                    raw.drain(..2);
                    self.state = StreamChunkState::SizeLine;
                }
                StreamChunkState::Trailers => {
                    if raw.starts_with(b"\r\n") {
                        raw.drain(..2);
                        self.state = StreamChunkState::Done;
                        return Ok(StreamChunkResult::Done);
                    }
                    let Some(end) = find_header_end(raw) else {
                        if raw.len() > MAX_HEADER_BYTES {
                            return Err("trailer section too large".into());
                        }
                        return if eof {
                            Err("incomplete chunk trailers".into())
                        } else {
                            Ok(StreamChunkResult::NeedMore)
                        };
                    };
                    if end > MAX_HEADER_BYTES {
                        return Err("trailer section too large".into());
                    }
                    let lines = std::str::from_utf8(&raw[..end]).map_err(|_| "invalid trailers")?;
                    for line in lines.split("\r\n") {
                        field(line)?;
                    }
                    raw.drain(..end + 4);
                    self.state = StreamChunkState::Done;
                    return Ok(StreamChunkResult::Done);
                }
                StreamChunkState::Done => return Ok(StreamChunkResult::Done),
            }
        }
    }
}

pub(crate) fn parse_response(buf: &[u8], head_request: bool) -> Result<HttpResponse, String> {
    let header_end =
        find_header_end(buf).ok_or_else(|| "incomplete HTTP response headers".to_string())?;
    let head = parse_response_head(buf, header_end)?;
    let raw_body = &buf[head.header_bytes..];
    let body = if head_request || no_content(head.status) {
        Vec::new()
    } else if head.content_length.is_some_and(|len| len > MAX_BODY_BYTES) {
        return Err("response body exceeds maximum allowed size".into());
    } else if head.is_chunked {
        decode_chunked_body(raw_body)?
    } else if let Some(len) = head.content_length {
        if raw_body.len() < len {
            return Err("truncated HTTP response body".to_string());
        }
        raw_body[..len].to_vec()
    } else {
        if raw_body.len() > MAX_BODY_BYTES {
            return Err("response body exceeds maximum allowed size".to_string());
        }
        raw_body.to_vec()
    };

    Ok(HttpResponse {
        status: head.status,
        status_text: head.status_text,
        headers: head.headers,
        body,
    })
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = ChunkDecoder::default();
    decoder
        .poll(raw, true)?
        .ok_or_else(|| "incomplete chunked response".to_string())
}

#[cfg(test)]
mod message_contracts {
    use super::*;

    #[test]
    fn connection_options_and_lengths_are_consistent() {
        let request =
            b"POST / HTTP/1.1\r\nConnection: keep-alive, close\r\nContent-Length: 2, 2\r\n\r\nok";
        let (req, used) = parse_http_request(request).unwrap().unwrap();
        assert_eq!(used, request.len());
        assert_eq!(req.body, b"ok");
        assert!(!req.keep_alive);
        let mut size = Some(2);
        assert!(record_length(&mut size, "3").is_err());
        assert!(field("invalid name: value").is_err());
        assert!(!field_value("invalid\nvalue"));
        assert!(!valid_target("invalid target"));
    }

    #[test]
    fn framing_and_no_content_contracts() {
        assert_eq!(decode_chunked_body(b"2\r\nok\r\n0\r\n\r\n").unwrap(), b"ok");
        assert!(decode_chunked_body(b"0\r\n").is_err());
        assert_eq!(
            decode_chunked_body(b"0\r\nx-end: yes\r\n\r\n").unwrap(),
            b""
        );
        let head = b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n";
        assert!(parse_response(head, true).unwrap().body.is_empty());
        assert!(parse_http_response(head).is_err());
        for status in [204, 205, 304] {
            let mut response = HttpResponse::bad_request("ignored");
            response.status = status;
            response.status_text.clear();
            let bytes = serialize_http_response(&response, true);
            assert!(bytes.ends_with(b"\r\n\r\n"));
        }
        assert_eq!(default_reason_phrase(503), "Service Unavailable");
    }

    #[test]
    fn request_url_handles_origin_asterisk_and_absolute_targets() {
        assert_eq!(
            request_url("http://127.0.0.1:8000", "/hello?a=1"),
            "http://127.0.0.1:8000/hello?a=1"
        );
        assert_eq!(
            request_url("http://127.0.0.1:8000", "*"),
            "http://127.0.0.1:8000/"
        );
        assert_eq!(
            request_url("http://127.0.0.1:8000", "http://example.com/proxy"),
            "http://example.com/proxy"
        );
    }

    #[test]
    fn incremental_response_head_and_chunks() {
        let stream =
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
        let interim = match poll_response_head(stream, false).unwrap() {
            HeadPoll::Interim(consumed) => consumed,
            _ => panic!("expected interim 100 Continue"),
        };
        let head = match poll_response_head(&stream[interim..], false).unwrap() {
            HeadPoll::Final(h) => h,
            _ => panic!("expected final 200 OK"),
        };
        assert_eq!(head.status, 200);
        assert!(head.is_chunked);

        let mut decoder = ChunkDecoder::default();
        assert_eq!(decoder.poll(b"3\r\nfoo\r\n", false).unwrap(), None);
        assert_eq!(
            decoder
                .poll(b"3\r\nfoo\r\n2\r\nbar\r\n", false)
                .unwrap_err(),
            "malformed chunked response: truncated chunk data"
        );
        let mut decoder = ChunkDecoder::default();
        assert_eq!(decoder.poll(b"3\r\nfoo\r\n", false).unwrap(), None);
        assert_eq!(
            decoder
                .poll(b"3\r\nfoo\r\n3\r\nbar\r\n0\r\n\r\n", false)
                .unwrap(),
            Some(b"foobar".to_vec())
        );
    }

    #[test]
    fn chunked_requests_support_trailers_pipelining_and_reject_smuggling() {
        let req_and_next = b"POST /up HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nx-end: ok\r\n\r\nGET /next HTTP/1.1\r\nHost: x\r\n\r\n";
        let (req, used) = parse_http_request(req_and_next).unwrap().unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.body, b"hello world");
        let (next, next_used) = parse_http_request(&req_and_next[used..]).unwrap().unwrap();
        assert_eq!(next.method, "GET");
        assert_eq!(next.target, "/next");
        assert_eq!(used + next_used, req_and_next.len());

        // Incomplete chunked request waits for more bytes.
        assert_eq!(
            parse_http_request(b"POST /up HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhi")
                .unwrap(),
            None
        );
        // Reject conflicting Content-Length + Transfer-Encoding.
        assert!(parse_http_request(
            b"POST /up HTTP/1.1\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
        )
        .is_err());
        // Reject duplicate Transfer-Encoding, non-chunked coding, and HTTP/1.0 chunked.
        assert!(parse_http_request(
            b"POST /up HTTP/1.1\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
        )
        .is_err());
        assert!(parse_http_request(
            b"POST /up HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n0\r\n\r\n"
        )
        .is_err());
        assert!(parse_http_request(
            b"POST /up HTTP/1.0\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
        )
        .is_err());
        // Reject chunk exceeding MAX_BODY_BYTES.
        let oversized = format!(
            "POST /up HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
            MAX_BODY_BYTES + 1
        );
        let err = parse_http_request(oversized.as_bytes()).unwrap_err();
        assert!(err.contains("body exceeds maximum allowed size"), "{err}");
    }

    #[test]
    fn stream_chunk_decoder_handles_byte_by_byte_and_trailers() {
        let input = b"5;ext=1\r\nhello\r\n6\r\n world\r\n0\r\nx-end: yes\r\n\r\n";
        let mut decoder = StreamChunkDecoder::default();
        let mut raw = Vec::new();
        let mut out = Vec::new();
        let mut done = false;
        for &b in input {
            raw.push(b);
            loop {
                match decoder.poll(&mut raw, false).unwrap() {
                    StreamChunkResult::Data(chunk) => out.extend_from_slice(&chunk),
                    StreamChunkResult::NeedMore => break,
                    StreamChunkResult::Done => {
                        done = true;
                        break;
                    }
                }
            }
            if done {
                break;
            }
        }
        assert!(done);
        assert!(raw.is_empty());
        assert_eq!(out, b"hello world");

        // Truncated chunked body at EOF must error.
        let mut dec2 = StreamChunkDecoder::default();
        let mut trunc = b"5\r\nhi".to_vec();
        assert_eq!(
            dec2.poll(&mut trunc, true).unwrap(),
            StreamChunkResult::Data(b"hi".to_vec())
        );
        assert!(dec2.poll(&mut trunc, true).is_err());
    }
}
