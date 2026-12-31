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
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "missing HTTP method".to_string())?;
    let target = parts
        .next()
        .ok_or_else(|| "missing HTTP request target".to_string())?;
    let version = parts
        .next()
        .ok_or_else(|| "missing HTTP version".to_string())?;
    if parts.next().is_some() || !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(format!("invalid HTTP request line: {request_line}"));
    }

    let mut headers = Vec::new();
    let mut content_length: usize = 0;
    let mut keep_alive = version == "HTTP/1.1";

    for line in lines {
        let Some((name, val)) = line.split_once(':') else {
            return Err(format!("malformed HTTP header: {line}"));
        };
        let key = name.trim().to_ascii_lowercase();
        let value = val.trim().to_string();
        if key.is_empty() {
            return Err("empty HTTP header name".to_string());
        }
        if key == "content-length" {
            let parsed = value
                .parse::<usize>()
                .map_err(|_| format!("invalid Content-Length: {value}"))?;
            if parsed > MAX_BODY_BYTES {
                return Err("request body exceeds maximum allowed size".to_string());
            }
            content_length = parsed;
        } else if key == "connection" {
            let lower = value.to_ascii_lowercase();
            if lower == "close" {
                keep_alive = false;
            } else if lower == "keep-alive" {
                keep_alive = true;
            }
        }
        headers.push((key, value));
    }

    let body_start = header_end + 4;
    let total = body_start
        .checked_add(content_length)
        .ok_or_else(|| "content-length overflow".to_string())?;
    if buf.len() < total {
        return Ok(None);
    }

    Ok(Some((
        HttpRequest {
            method: method.to_string(),
            target: target.to_string(),
            headers,
            body: buf[body_start..total].to_vec(),
            keep_alive,
        },
        total,
    )))
}

fn default_reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        500 => "Internal Server Error",
        _ => "OK",
    }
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
        if name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("connection") {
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
    out.extend_from_slice(b"content-length: ");
    push_usize(out, resp.body.len());
    out.extend_from_slice(if keep_alive {
        b"\r\nconnection: keep-alive\r\n\r\n".as_slice()
    } else {
        b"\r\nconnection: close\r\n\r\n".as_slice()
    });
    out.extend_from_slice(&resp.body);
}

/// Serializes HTTP/1.1 response headers for a `Transfer-Encoding: chunked` stream.
pub fn serialize_http_stream_head_into(
    out: &mut Vec<u8>,
    status: u16,
    status_text: &str,
    headers: &[(String, String)],
    keep_alive: bool,
) {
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
    out.extend_from_slice(b"transfer-encoding: chunked");
    out.extend_from_slice(if keep_alive {
        b"\r\nconnection: keep-alive\r\n\r\n".as_slice()
    } else {
        b"\r\nconnection: close\r\n\r\n".as_slice()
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
    let mut out = Vec::with_capacity(128 + body.len());
    out.extend_from_slice(format!("{method} {target} HTTP/1.1\r\n").as_bytes());
    out.extend_from_slice(format!("host: {host_header}\r\n").as_bytes());
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if lower == "host" || lower == "content-length" || lower == "connection" {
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
    let header_end =
        find_header_end(buf).ok_or_else(|| "incomplete HTTP response headers".to_string())?;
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
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;

    for line in lines {
        let Some((name, val)) = line.split_once(':') else {
            return Err(format!("malformed HTTP response header: {line}"));
        };
        let key = name.trim().to_ascii_lowercase();
        let value = val.trim().to_string();
        if key == "content-length" {
            let parsed = value
                .parse::<usize>()
                .map_err(|_| format!("invalid response Content-Length: {value}"))?;
            if parsed > MAX_BODY_BYTES {
                return Err("response body exceeds maximum allowed size".to_string());
            }
            content_length = Some(parsed);
        } else if key == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
            is_chunked = true;
        }
        headers.push((key, value));
    }

    let raw_body = &buf[header_end + 4..];
    let body = if is_chunked {
        decode_chunked_body(raw_body)?
    } else if let Some(len) = content_length {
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
        status,
        status_text,
        headers,
        body,
    })
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0;

    loop {
        let rest = &raw[pos..];
        let Some(crlf) = rest.windows(2).position(|w| w == b"\r\n") else {
            return Err("malformed chunked response: missing chunk size terminator".to_string());
        };
        let size_line = std::str::from_utf8(&rest[..crlf])
            .map_err(|_| "malformed chunked response: invalid UTF-8 chunk size".to_string())?;
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex, 16)
            .map_err(|_| format!("malformed chunked response: invalid chunk size '{hex}'"))?;

        pos += crlf + 2;
        if chunk_len == 0 {
            break;
        }
        if out.len().saturating_add(chunk_len) > MAX_BODY_BYTES {
            return Err("chunked response body exceeds maximum allowed size".to_string());
        }
        let end = pos
            .checked_add(chunk_len)
            .ok_or_else(|| "chunked response length overflow".to_string())?;
        if raw.len() < end + 2 || &raw[end..end + 2] != b"\r\n" {
            return Err("malformed chunked response: truncated chunk data".to_string());
        }
        out.extend_from_slice(&raw[pos..end]);
        pos = end + 2;
    }

    Ok(out)
}
