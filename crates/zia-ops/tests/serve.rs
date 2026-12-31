use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc;
use std::thread;

use zia_core::{ConsoleSink, Permissions, Runtime, RuntimeConfig, RuntimeError};
use zia_ops::install_core;

struct ReadySink(Option<mpsc::Sender<u16>>);

impl ConsoleSink for ReadySink {
    fn write_stdout(&mut self, line: &str) {
        if let Some(port_str) = line.strip_prefix("PORT:") {
            if let Ok(port) = port_str.parse::<u16>() {
                if let Some(tx) = self.0.take() {
                    let _ = tx.send(port);
                }
            }
        }
    }

    fn write_stderr(&mut self, _line: &str) {}
}

fn send_http(port: u16, raw: &[u8]) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to server");
    stream.write_all(raw).expect("write request");
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).expect("read response");
    String::from_utf8_lossy(&resp).into_owned()
}

fn runtime_with_ready_channel() -> (Runtime, mpsc::Receiver<u16>) {
    let mut rt = Runtime::new();
    install_core(&mut rt);
    let (tx, rx) = mpsc::channel();
    rt.set_console_sink(Box::new(ReadySink(Some(tx))));
    (rt, rx)
}

#[test]
fn zia_serve_handles_sync_response_and_request_metadata() {
    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().expect("server port");
        send_http(
            port,
            b"GET /hello?name=zia HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
    });

    rt.eval_script(
        r#"
        const server = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
            const url = new URL(req.url);
            setTimeout(() => server.close(), 5);
            return Response.json({ method: req.method, path: url.pathname, name: url.searchParams.get("name") });
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .expect("Zia.serve must succeed");

    let resp = client.join().unwrap();
    assert!(resp.starts_with("HTTP/1.1 200"), "got: {resp:?}");
    assert!(
        resp.contains(r#"{"method":"GET","path":"/hello","name":"zia"}"#),
        "got: {resp:?}"
    );
}

#[test]
fn zia_serve_handles_async_handler_and_post_body() {
    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().expect("server port");
        let resp = send_http(
            port,
            b"POST /echo HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 14\r\nConnection: close\r\n\r\n{\"msg\":\"pong\"}",
        );
        let _ = send_http(
            port,
            b"POST /stop HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        resp
    });

    rt.eval_script(
        r#"
        const server = Zia.serve({ hostname: "127.0.0.1", port: 0 }, async (req) => {
            const url = new URL(req.url);
            if (url.pathname === "/stop") {
                setTimeout(() => server.close(), 5);
                return new Response("bye");
            }
            const body = await req.json();
            return Response.json({ echoed: body.msg }, { status: 201 });
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .expect("server script should succeed");

    let resp = client.join().unwrap();
    assert!(resp.starts_with("HTTP/1.1 201"), "got: {resp:?}");
    assert!(resp.contains(r#"{"echoed":"pong"}"#), "got: {resp:?}");
}

#[test]
fn zia_serve_turns_handler_throw_into_500_without_crashing() {
    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().expect("server port");
        let r1 = send_http(
            port,
            b"GET /boom HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        let r2 = send_http(
            port,
            b"GET /ok HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        (r1, r2)
    });

    rt.eval_script(
        r#"
        const server = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
            const url = new URL(req.url);
            if (url.pathname === "/boom") {
                throw new Error("handler exploded");
            }
            setTimeout(() => server.close(), 5);
            return new Response("recovered");
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .expect("server should survive handler throw");

    let (r1, r2) = client.join().unwrap();
    assert!(r1.starts_with("HTTP/1.1 500"), "got: {r1:?}");
    assert!(r2.starts_with("HTTP/1.1 200"), "got: {r2:?}");
    assert!(r2.ends_with("recovered"), "got: {r2:?}");
}

#[test]
fn zia_serve_respects_sandbox_allow_net() {
    let mut rt = Runtime::with_config(RuntimeConfig {
        permissions: Permissions::sandboxed(),
        ..RuntimeConfig::default()
    });
    install_core(&mut rt);

    let err = rt
        .eval_script(r#"Zia.serve({ hostname: "127.0.0.1", port: 0 }, () => new Response("no"));"#)
        .expect_err("sandbox must block Zia.serve without --allow-net");
    match err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("PermissionDenied"), "got: {message}");
        }
        other => panic!("expected PermissionDenied, got {other:?}"),
    }
}

#[test]
fn zia_serve_rejects_non_callable_handler_with_type_error() {
    let mut rt = Runtime::new();
    install_core(&mut rt);

    let err = rt
        .eval_script(r#"Zia.serve({ port: 0 }, 123);"#)
        .expect_err("non-callable handler must throw TypeError");
    match err {
        RuntimeError::Thrown { message } => {
            assert!(
                message.contains("TypeError") || message.contains("function"),
                "got: {message}"
            );
        }
        other => panic!("expected TypeError, got {other:?}"),
    }
}

#[test]
fn zia_serve_preserves_request_headers_when_read_after_response() {
    let (mut rt, rx) = runtime_with_ready_channel();
    let (hdr_tx, hdr_rx) = mpsc::channel::<String>();

    struct DeferredHeaderSink {
        port_tx: Option<mpsc::Sender<u16>>,
        hdr_tx: mpsc::Sender<String>,
    }

    impl ConsoleSink for DeferredHeaderSink {
        fn write_stdout(&mut self, line: &str) {
            if let Some(port_str) = line.strip_prefix("PORT:") {
                if let Ok(port) = port_str.parse::<u16>() {
                    if let Some(tx) = self.port_tx.take() {
                        let _ = tx.send(port);
                    }
                }
            } else if let Some(val) = line.strip_prefix("DEFERRED:") {
                let _ = self.hdr_tx.send(val.to_string());
            }
        }
        fn write_stderr(&mut self, _line: &str) {}
    }

    let (port_tx, port_rx) = mpsc::channel();
    drop(rx);
    rt.set_console_sink(Box::new(DeferredHeaderSink {
        port_tx: Some(port_tx),
        hdr_tx,
    }));

    let client = thread::spawn(move || {
        let port = port_rx.recv().expect("server port");
        send_http(
            port,
            b"GET /later HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deferred: preserved\r\nConnection: close\r\n\r\n",
        )
    });

    rt.eval_script(
        r#"
        const server = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
            setTimeout(() => {
                console.log("DEFERRED:" + req.headers.get("x-deferred"));
                server.close();
            }, 15);
            return new Response("ok");
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .expect("server script should succeed");

    let resp = client.join().unwrap();
    assert!(resp.starts_with("HTTP/1.1 200"), "got: {resp:?}");
    assert_eq!(hdr_rx.recv().expect("deferred header"), "preserved");
}

#[test]
fn zia_serve_sends_separate_set_cookie_headers_even_after_reading_res_headers() {
    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().expect("server port");
        let r1 = send_http(
            port,
            b"GET /unread HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        let r2 = send_http(
            port,
            b"GET /read HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        (r1, r2)
    });

    rt.eval_script(
        r#"
        const server = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
            const url = new URL(req.url);
            const res = new Response("ok", {
                headers: [["Set-Cookie", "a=1"], ["Set-Cookie", "b=2"]],
            });
            if (url.pathname === "/read") {
                void res.headers.get("set-cookie");
                setTimeout(() => server.close(), 5);
            }
            return res;
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .expect("server script should succeed");

    let (r1, r2) = client.join().unwrap();
    for (label, resp) in [("unread", &r1), ("read", &r2)] {
        let lower = resp.to_ascii_lowercase();
        let count = lower.matches("set-cookie:").count();
        assert_eq!(
            count, 2,
            "{label} should send 2 separate set-cookie headers, got: {resp:?}"
        );
        assert!(
            lower.contains("set-cookie: a=1\r\n"),
            "{label} missing a=1: {resp:?}"
        );
        assert!(
            lower.contains("set-cookie: b=2\r\n"),
            "{label} missing b=2: {resp:?}"
        );
    }
}

#[test]
fn zia_serve_handles_pipelined_keepalive_and_large_then_small_responses() {
    use std::io::BufRead;
    use std::time::Duration;

    fn read_http_response(reader: &mut std::io::BufReader<TcpStream>) -> (String, Vec<u8>) {
        let mut head = String::new();
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).expect("read header line");
            assert!(n > 0, "unexpected EOF while reading response headers");
            if line == "\r\n" {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                content_length = v.trim().parse().expect("valid content-length");
            }
            head.push_str(&line);
        }
        let mut body = vec![0u8; content_length];
        reader.read_exact(&mut body).expect("read exact body");
        (head, body)
    }

    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().expect("server port");
        let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = std::io::BufReader::new(stream);

        // Two pipelined requests in a single write exercise cursor > 0 && cursor < pending.len().
        let pipelined = concat!(
            "GET /one HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n",
            "GET /big HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n",
        );
        writer.write_all(pipelined.as_bytes()).unwrap();
        writer.flush().unwrap();
        let r1 = read_http_response(&mut reader);
        let r2 = read_http_response(&mut reader);

        // Tiny request after a >64 KiB response exercises wire buffer shrinking and slot reuse.
        writer
            .write_all(b"GET /after-big HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        writer.flush().unwrap();
        let r3 = read_http_response(&mut reader);
        (r1, r2, r3)
    });

    rt.eval_script(
        r#"
        const bigBody = "A".repeat(70000);
        const server = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
            const path = new URL(req.url).pathname;
            if (path === "/one") {
                return new Response("first", { headers: { "X-Req": "1" } });
            }
            if (path === "/big") {
                return new Response(bigBody, { headers: { "X-Req": "2" } });
            }
            setTimeout(() => server.close(), 5);
            return new Response("tiny", { headers: { "X-Req": "3" } });
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .expect("server script should succeed");

    let ((h1, b1), (h2, b2), (h3, b3)) = client.join().unwrap();
    assert!(h1.to_ascii_lowercase().contains("x-req: 1\r\n"), "{h1:?}");
    assert_eq!(b1, b"first");
    assert!(h2.to_ascii_lowercase().contains("x-req: 2\r\n"), "{h2:?}");
    assert_eq!(b2.len(), 70000);
    assert!(b2.iter().all(|&b| b == b'A'));
    assert!(h3.to_ascii_lowercase().contains("x-req: 3\r\n"), "{h3:?}");
    assert_eq!(b3, b"tiny");
}

#[test]
fn head_sends_headers_without_response_bytes() {
    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().unwrap();
        send_http(
            port,
            b"HEAD / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
    });
    rt.eval_script(
        r#"
        const server = Zia.serve({hostname:"127.0.0.1", port:0}, () => {
            setTimeout(() => server.close(), 5);
            return new Response("hello");
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .unwrap();
    let response = client.join().unwrap();
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(response.to_ascii_lowercase().contains("content-length: 5"));
    assert!(response.ends_with("\r\n\r\n"));
}

#[test]
fn zia_serve_decodes_chunked_requests_and_enforces_framing_limits() {
    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().unwrap();

        // 1. Multi-write chunked POST followed by keep-alive GET on the same socket.
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(b"POST /echo HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello")
            .unwrap();
        s.flush().unwrap();
        thread::sleep(std::time::Duration::from_millis(15));
        s.write_all(b"\r\n6\r\n world\r\n0\r\n\r\nGET /next HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        s.flush().unwrap();
        let mut ok_resp = String::new();
        s.read_to_string(&mut ok_resp).unwrap();

        // 2. Conflicting Content-Length + Transfer-Encoding -> 400.
        let bad_resp = send_http(
            port,
            b"POST /echo HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        );

        // 3. Oversized chunked request -> 413.
        let huge = format!(
            "POST /echo HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
            zia_core::http::MAX_BODY_BYTES + 1
        );
        let too_large = send_http(port, huge.as_bytes());

        // 4. Close server cleanly.
        let _ = send_http(
            port,
            b"GET /quit HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );

        (ok_resp, bad_resp, too_large)
    });

    rt.eval_script(
        r#"
        const server = Zia.serve({ hostname: "127.0.0.1", port: 0 }, async (req) => {
            const url = new URL(req.url);
            if (url.pathname === "/echo") {
                return new Response("ECHO:" + await req.text());
            }
            if (url.pathname === "/quit") {
                setTimeout(() => server.close(), 5);
                return new Response("bye");
            }
            return new Response("NEXT:" + url.pathname);
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .expect("server script should succeed");

    let (ok_resp, bad_resp, too_large) = client.join().unwrap();
    assert!(ok_resp.contains("ECHO:hello world"), "got: {ok_resp:?}");
    assert!(ok_resp.contains("NEXT:/next"), "got: {ok_resp:?}");
    assert!(bad_resp.starts_with("HTTP/1.1 400"), "got: {bad_resp:?}");
    assert!(too_large.starts_with("HTTP/1.1 413"), "got: {too_large:?}");
}
