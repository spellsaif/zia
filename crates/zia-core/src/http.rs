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

/// Serializes an [`HttpResponse`] into HTTP/1.1 wire bytes.
pub fn serialize_http_response(resp: &HttpResponse, keep_alive: bool) -> Vec<u8> {
    let reason = if resp.status_text.is_empty() {
        default_reason_phrase(resp.status)
    } else {
        &resp.status_text
    };

    let mut out = Vec::with_capacity(128 + resp.body.len());
    out.extend_from_slice(format!("HTTP/1.1 {} {reason}\r\n", resp.status).as_bytes());
    for (name, value) in &resp.headers {
        let lower = name.to_ascii_lowercase();
        if lower == "content-length" || lower == "connection" {
            continue;
        }
        out.extend_from_slice(format!("{lower}: {value}\r\n").as_bytes());
    }
    out.extend_from_slice(format!("content-length: {}\r\n", resp.body.len()).as_bytes());
    out.extend_from_slice(if keep_alive {
        b"connection: keep-alive\r\n\r\n".as_slice()
    } else {
        b"connection: close\r\n\r\n".as_slice()
    });
    out.extend_from_slice(&resp.body);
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
