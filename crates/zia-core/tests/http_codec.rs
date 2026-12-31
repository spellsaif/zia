use zia_core::{parse_http_request, serialize_http_response, HttpResponse};

#[test]
fn parse_simple_get_request() {
    let raw = b"GET /hello?name=zia HTTP/1.1\r\nHost: localhost:8080\r\nUser-Agent: test\r\n\r\n";
    let (req, consumed) = parse_http_request(raw)
        .expect("valid GET should parse")
        .expect("request is complete");

    assert_eq!(consumed, raw.len());
    assert_eq!(req.method, "GET");
    assert_eq!(req.target, "/hello?name=zia");
    assert!(req.keep_alive);
    assert!(req.body.is_empty());
    assert_eq!(
        req.headers,
        vec![
            ("host".to_string(), "localhost:8080".to_string()),
            ("user-agent".to_string(), "test".to_string()),
        ]
    );
}

#[test]
fn parse_post_request_with_content_length_body() {
    let raw = b"POST /items HTTP/1.1\r\nHost: localhost\r\nContent-Length: 13\r\nConnection: close\r\n\r\n{\"ok\": true}\n";
    let (req, consumed) = parse_http_request(raw)
        .expect("valid POST should parse")
        .expect("request is complete");

    assert_eq!(consumed, raw.len());
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/items");
    assert!(!req.keep_alive);
    assert_eq!(
        req.body,
        br#"{"ok": true}"#.iter().chain(b"\n").copied().collect::<Vec<_>>()
    );
}

#[test]
fn parse_returns_none_for_incomplete_headers_or_body() {
    assert_eq!(
        parse_http_request(b"GET / HTTP/1.1\r\nHost: x\r\n").unwrap(),
        None
    );
    assert_eq!(
        parse_http_request(b"POST / HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc").unwrap(),
        None
    );
}

#[test]
fn parse_rejects_malformed_request_line_and_oversized_body() {
    assert!(parse_http_request(b"BADLINE\r\n\r\n").is_err());
    assert!(parse_http_request(b"POST / HTTP/1.1\r\nContent-Length: 999999999\r\n\r\n").is_err());
    assert!(parse_http_request(b"POST / HTTP/1.1\r\nContent-Length: nope\r\n\r\n").is_err());
}

#[test]
fn serialize_response_includes_content_length_and_connection() {
    let resp = HttpResponse {
        status: 201,
        status_text: "Created".to_string(),
        headers: vec![("content-type".to_string(), "application/json".to_string())],
        body: br#"{"id":1}"#.to_vec(),
    };
    let wire = String::from_utf8(serialize_http_response(&resp, true)).unwrap();
    assert!(
        wire.starts_with("HTTP/1.1 201 Created\r\n"),
        "got: {wire:?}"
    );
    assert!(
        wire.contains("content-type: application/json\r\n"),
        "got: {wire:?}"
    );
    assert!(wire.contains("content-length: 8\r\n"), "got: {wire:?}");
    assert!(wire.contains("connection: keep-alive\r\n"), "got: {wire:?}");
    assert!(wire.ends_with("\r\n\r\n{\"id\":1}"), "got: {wire:?}");
}

#[cfg(unix)]
#[test]
fn reuseport_listener_allows_multiple_sockets_on_same_port() {
    use std::net::SocketAddr;
    use zia_core::bind_reuseport_listener;

    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let first = bind_reuseport_listener(addr).expect("first bind should succeed");
    let bound = first.local_addr().unwrap();
    let second = bind_reuseport_listener(bound).expect("SO_REUSEPORT second bind should succeed");
    assert_eq!(second.local_addr().unwrap(), bound);
}

#[test]
fn serialize_request_includes_host_content_length_and_close() {
    let wire = String::from_utf8(zia_core::serialize_http_request(
        "POST",
        "/submit?a=1",
        "127.0.0.1:8080",
        &[("x-custom".to_string(), "yes".to_string())],
        b"hello",
    ))
    .unwrap();
    assert!(
        wire.starts_with("POST /submit?a=1 HTTP/1.1\r\n"),
        "got: {wire:?}"
    );
    assert!(wire.contains("host: 127.0.0.1:8080\r\n"), "got: {wire:?}");
    assert!(wire.contains("x-custom: yes\r\n"), "got: {wire:?}");
    assert!(wire.contains("content-length: 5\r\n"), "got: {wire:?}");
    assert!(wire.contains("connection: close\r\n"), "got: {wire:?}");
    assert!(wire.ends_with("\r\n\r\nhello"), "got: {wire:?}");
}

#[test]
fn parse_http_response_content_length_and_chunked() {
    let cl_raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\n\r\nhello";
    let resp = zia_core::parse_http_response(cl_raw).expect("valid Content-Length response");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.status_text, "OK");
    assert_eq!(resp.body, b"hello");

    let chunked_raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
    let chunked = zia_core::parse_http_response(chunked_raw).expect("valid chunked response");
    assert_eq!(chunked.status, 200);
    assert_eq!(chunked.body, b"hello world");

    assert!(zia_core::parse_http_response(b"NOTHTTP\r\n\r\n").is_err());
}

#[test]
fn serialize_response_into_reuses_buffer_without_stale_bytes() {
    use zia_core::http::serialize_http_response_into;

    let mut buf = Vec::new();
    let long_resp = HttpResponse {
        status: 200,
        status_text: String::new(),
        headers: vec![
            ("X-Mixed-Case".to_string(), "value".to_string()),
            ("Content-Length".to_string(), "99999".to_string()),
            ("CONNECTION".to_string(), "close".to_string()),
            ("x-lower".to_string(), "ok".to_string()),
        ],
        body: b"a much longer first response body payload".to_vec(),
    };
    serialize_http_response_into(&mut buf, &long_resp, true);
    let first = String::from_utf8(buf.clone()).unwrap();
    assert!(first.starts_with("HTTP/1.1 200 OK\r\n"), "got: {first:?}");
    assert!(first.contains("x-mixed-case: value\r\n"), "got: {first:?}");
    assert!(first.contains("x-lower: ok\r\n"), "got: {first:?}");
    assert!(
        !first.contains("99999"),
        "user content-length leaked: {first:?}"
    );
    assert!(first.contains("content-length: 41\r\n"), "got: {first:?}");
    assert!(
        first.contains("connection: keep-alive\r\n\r\n"),
        "got: {first:?}"
    );

    let short_resp = HttpResponse {
        status: 204,
        status_text: String::new(),
        headers: vec![],
        body: Vec::new(),
    };
    serialize_http_response_into(&mut buf, &short_resp, false);
    let second = String::from_utf8(buf).unwrap();
    assert_eq!(
        second,
        "HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    );
}
