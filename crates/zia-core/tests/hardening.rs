//! Deterministic fuzz/property hardening tests for parsers and security boundaries.
//!
//! Zero external fuzz dependencies so CI runs these on Linux, macOS, and Windows every PR.

use std::path::Path;

use zia_core::http::{MAX_BODY_BYTES, MAX_HEADER_BYTES};
use zia_core::{parse_http_request, parse_http_response, strip_jsonc, Permissions, ZiaConfig};

struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }
}

#[test]
fn jsonc_strip_and_parse_never_panic_on_edge_and_fuzz_inputs() {
    let edges = [
        "",
        "//",
        "/*",
        "/* unterminated\nline2",
        "\"",
        "\"\\",
        "\"abc\\\"",
        "{\"a\": \"// not a comment\", /* block */ ,}",
        "{,,,}",
        "[,]",
        "{\"a\": \"नमस्ते 🚀 /* keep */\",}",
        "/*/**/*/{\"jit\":\"auto\"}",
        "{\"permissions\":{\"read\":[\"a\",\"b\",],},}",
        "{// comment with emoji 🚀\n\"jit\":\"bytecode\"}",
    ];
    for case in edges {
        let _ = strip_jsonc(case);
        let _ = ZiaConfig::parse_jsonc(case);
    }

    const ALPHABET: &[char] = &[
        '{', '}', '[', ']', ',', ':', '"', '\\', '/', '*', '\n', ' ', '\t', 'a', '1', 'é', '🚀',
    ];
    let mut rng = XorShift64(0x5A1A_C0DE_1234_5678);
    for _ in 0..600 {
        let len = rng.next_range(96);
        let mut s = String::with_capacity(len * 2);
        for _ in 0..len {
            s.push(ALPHABET[rng.next_range(ALPHABET.len())]);
        }
        let _ = strip_jsonc(&s);
        let _ = ZiaConfig::parse_jsonc(&s);
    }
}

#[test]
fn http_parsers_never_panic_on_edge_and_fuzz_inputs() {
    let req_edges: &[&[u8]] = &[
        b"",
        b"\r\n\r\n",
        b"GET\r\n\r\n",
        b"GET / HTTP/9.9\r\n\r\n",
        b"POST / HTTP/1.1\r\nContent-Length: 18446744073709551615\r\n\r\n",
        b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
        b"GET / HTTP/1.1\r\n: empty-name\r\n\r\n",
        b"GET / HTTP/1.1\r\nno-colon-header\r\n\r\n",
        b"GET / HTTP/1.1\r\nHost: \xff\xfe\r\n\r\n",
    ];
    for raw in req_edges {
        let _ = parse_http_request(raw);
    }

    let oversized_req = vec![b'A'; MAX_HEADER_BYTES + 16];
    assert!(parse_http_request(&oversized_req).is_err());

    let resp_edges: &[&[u8]] = &[
        b"",
        b"\r\n\r\n",
        b"HTTP/1.1\r\n\r\n",
        b"HTTP/1.1 abc OK\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nZZZZ\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFFFFFF\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhi",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nshort",
        b"HTTP/1.1 200 OK\r\nContent-Length: 18446744073709551615\r\n\r\n",
    ];
    for raw in resp_edges {
        let _ = parse_http_response(raw);
    }

    let oversized_body_header = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY_BYTES + 1
    );
    assert!(parse_http_response(oversized_body_header.as_bytes()).is_err());

    let tokens: &[&[u8]] = &[
        b"GET ",
        b"POST ",
        b"HTTP/1.1",
        b"/",
        b"\r\n",
        b": ",
        b"chunked",
        b"Content-Length: 9",
        b"Transfer-Encoding: ",
        b"0",
        b"5",
        b"a",
        b";",
        b"\xff",
        b"hello",
    ];
    let mut rng = XorShift64(0xDEAD_BEEF_CAFE_BABE);
    for _ in 0..600 {
        let count = rng.next_range(24);
        let mut buf = Vec::new();
        for _ in 0..count {
            buf.extend_from_slice(tokens[rng.next_range(tokens.len())]);
        }
        let _ = parse_http_request(&buf);
        let _ = parse_http_response(&buf);
    }
}

#[test]
fn sandbox_permissions_reject_traversal_and_edge_paths() {
    let mut perms = Permissions::sandboxed();
    let allowed = Path::new("/tmp/zia-sandbox-root");
    perms.allow_read(allowed, Path::new("/"));
    perms.allow_write(allowed, Path::new("/"));

    let denied_cases = [
        "",
        "..",
        "/",
        "/etc/passwd",
        "/tmp/zia-sandbox-root-evil/file.txt",
        "/tmp/zia-sandbox-root/../etc/passwd",
        "/tmp/zia-sandbox-root/a/b/../../../other",
        "/tmp/zia-sandbox-root/file\0.txt",
    ];
    for path in denied_cases {
        assert!(
            perms.check_read(Path::new(path)).is_err(),
            "expected read denial for {path:?}"
        );
        assert!(
            perms.check_write(Path::new(path)).is_err(),
            "expected write denial for {path:?}"
        );
    }
}

#[test]
fn jsonc_preserves_unicode_and_rejects_incomplete_comments() {
    let raw = r#"{"permissions":{"read":["日本語","café","हिन्दी 🚀","a\"/*字*/",],},/*é*/}"#;
    let cfg = ZiaConfig::parse_jsonc(raw).unwrap();
    assert_eq!(
        cfg.permissions.read,
        ["日本語", "café", "हिन्दी 🚀", "a\"/*字*/"]
    );
    assert!(ZiaConfig::parse_jsonc("{} /* unfinished").is_err());
    assert!(ZiaConfig::parse_jsonc("{} /*").is_err());
    assert!(ZiaConfig::parse_jsonc(r#"{"jit":tr/**/ue}"#).is_err());
}
