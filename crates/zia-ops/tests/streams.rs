use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::time::{Duration, Instant};

use zia_core::{ConsoleSink, Permissions, Runtime, RuntimeConfig};
use zia_ops::install_core;

#[derive(Default, Clone)]
struct CapturedOutput {
    stdout: Rc<RefCell<Vec<String>>>,
}

impl CapturedOutput {
    fn stdout(&self) -> Vec<String> {
        self.stdout.borrow().clone()
    }
}

struct CaptureSink {
    stdout: Rc<RefCell<Vec<String>>>,
}

impl ConsoleSink for CaptureSink {
    fn write_stdout(&mut self, line: &str) {
        self.stdout.borrow_mut().push(line.to_string());
    }

    fn write_stderr(&mut self, _line: &str) {}
}

fn new_runtime() -> (Runtime, CapturedOutput) {
    let mut rt = Runtime::with_config(RuntimeConfig {
        permissions: Permissions::unrestricted(),
        ..RuntimeConfig::default()
    });
    let captured = CapturedOutput::default();
    rt.set_console_sink(Box::new(CaptureSink {
        stdout: Rc::clone(&captured.stdout),
    }));
    install_core(&mut rt);
    (rt, captured)
}

#[test]
fn readable_writable_and_transform_streams_work() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const rs = new ReadableStream({
                start(controller) {
                    controller.enqueue("a");
                    controller.enqueue("b");
                    controller.close();
                },
            });
            console.log("isRS:" + (rs instanceof ReadableStream));
            console.log("respBodyIsRS:" + (new Response("hi").body instanceof ReadableStream));
            console.log("reqBodyIsRS:" + (new Request("http://example.com", { method: "POST", body: "hi" }).body instanceof ReadableStream));

            // for-await iteration
            const items = [];
            for await (const chunk of rs) {
                items.push(chunk);
            }
            console.log("iter:" + items.join(","));

            // tee()
            const src = new ReadableStream({
                start(c) { c.enqueue(1); c.enqueue(2); c.close(); },
            });
            const [t1, t2] = src.tee();
            const r1 = t1.getReader();
            const r2 = t2.getReader();
            const a = [];
            const b = [];
            while (true) {
                const x = await r1.read();
                if (x.done) break;
                a.push(x.value);
            }
            while (true) {
                const y = await r2.read();
                if (y.done) break;
                b.push(y.value);
            }
            console.log("tee:" + a.join(",") + "|" + b.join(","));

            // TransformStream + pipeThrough + pipeTo WritableStream
            const upper = new TransformStream({
                transform(chunk, controller) {
                    controller.enqueue(chunk.toUpperCase());
                },
            });
            const collected = [];
            const sink = new WritableStream({
                write(chunk) {
                    collected.push(chunk);
                },
            });
            const input = new ReadableStream({
                start(c) { c.enqueue("he"); c.enqueue("llo"); c.close(); },
            });
            await input.pipeThrough(upper).pipeTo(sink);
            console.log("pipe:" + collected.join(""));

            // TextEncoderStream -> TextDecoderStream
            const textIn = new ReadableStream({
                start(c) { c.enqueue("hello "); c.enqueue("zia"); c.close(); },
            });
            const decoded = [];
            for await (const part of textIn.pipeThrough(new TextEncoderStream()).pipeThrough(new TextDecoderStream())) {
                decoded.push(part);
            }
            console.log("text:" + decoded.join(""));
        })();
        "#,
    )
    .expect("Web Streams tests should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "isRS:true",
            "respBodyIsRS:true",
            "reqBodyIsRS:true",
            "iter:a,b",
            "tee:1,2|1,2",
            "pipe:HELLO",
            "text:hello zia",
        ]
    );
}

#[test]
fn response_consumes_readable_stream_and_pull_works() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const enc = new TextEncoder();
            let i = 0;
            const stream = new ReadableStream({
                pull(controller) {
                    if (i < 3) {
                        controller.enqueue(enc.encode("chunk-" + i + ";"));
                        i++;
                    } else {
                        controller.close();
                    }
                },
            });
            const res = new Response(stream);
            console.log("text:" + await res.text());
        })();
        "#,
    )
    .expect("Response ReadableStream test should succeed");

    assert_eq!(out.stdout(), vec!["text:chunk-0;chunk-1;chunk-2;"]);
}

#[test]
fn zia_serve_streams_chunked_sse_incrementally() {
    let (tx, rx) = std::sync::mpsc::channel::<u16>();
    let shutdown = zia_core::ShutdownSignal::new();
    let shutdown_srv = shutdown.clone();
    let server_thread = std::thread::spawn(move || {
        let mut rt = Runtime::with_config(RuntimeConfig {
            permissions: Permissions::unrestricted(),
            shutdown: Some(shutdown_srv),
            ..RuntimeConfig::default()
        });
        struct PortSender(std::sync::mpsc::Sender<u16>);
        impl ConsoleSink for PortSender {
            fn write_stdout(&mut self, line: &str) {
                if let Some(p) = line.strip_prefix("PORT:") {
                    if let Ok(port) = p.trim().parse::<u16>() {
                        let _ = self.0.send(port);
                    }
                }
            }
            fn write_stderr(&mut self, _line: &str) {}
        }
        rt.set_console_sink(Box::new(PortSender(tx)));
        install_core(&mut rt);
        rt.eval_script(
            r#"
            const enc = new TextEncoder();
            const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, () => {
                const stream = new ReadableStream({
                    start(controller) {
                        controller.enqueue(enc.encode("data: first\n\n"));
                        setTimeout(() => {
                            controller.enqueue(enc.encode("data: second\n\n"));
                            controller.close();
                        }, 140);
                    },
                });
                return new Response(stream, {
                    headers: { "content-type": "text/event-stream" },
                });
            });
            console.log("PORT:" + srv.port);
            "#,
        )
        .expect("SSE server should run cleanly");
    });

    let port = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("server port");
    let mut tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    tcp.write_all(b"GET /sse HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .unwrap();

    let mut received = Vec::new();
    let mut buf = [0u8; 256];
    let mut first_at: Option<Instant> = None;
    let mut second_at: Option<Instant> = None;

    loop {
        let n = tcp.read(&mut buf).expect("read chunk");
        if n == 0 {
            break;
        }
        received.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&received);
        if first_at.is_none() && text.contains("data: first\n\n") {
            first_at = Some(Instant::now());
        }
        if second_at.is_none() && text.contains("data: second\n\n") {
            second_at = Some(Instant::now());
        }
    }

    shutdown.request();
    server_thread.join().expect("server thread");

    let text = String::from_utf8_lossy(&received);
    assert!(
        text.starts_with("HTTP/1.1 200"),
        "expected 200 response: {text:?}"
    );
    assert!(
        text.to_ascii_lowercase()
            .contains("transfer-encoding: chunked"),
        "expected chunked transfer-encoding: {text:?}"
    );
    let t1 = first_at.expect("first SSE chunk must arrive");
    let t2 = second_at.expect("second SSE chunk must arrive");
    assert!(
        t2.duration_since(t1) >= Duration::from_millis(60),
        "chunks must stream incrementally, gap was {:?}",
        t2.duration_since(t1)
    );
}

#[test]
fn zia_serve_h2c_streams_response_chunks() {
    let (tx, rx) = std::sync::mpsc::channel::<u16>();
    let shutdown = zia_core::ShutdownSignal::new();
    let shutdown_srv = shutdown.clone();
    let server_thread = std::thread::spawn(move || {
        let mut rt = Runtime::with_config(RuntimeConfig {
            permissions: Permissions::unrestricted(),
            shutdown: Some(shutdown_srv),
            ..RuntimeConfig::default()
        });
        struct PortSender(std::sync::mpsc::Sender<u16>);
        impl ConsoleSink for PortSender {
            fn write_stdout(&mut self, line: &str) {
                if let Some(p) = line.strip_prefix("PORT:") {
                    if let Ok(port) = p.trim().parse::<u16>() {
                        let _ = self.0.send(port);
                    }
                }
            }
            fn write_stderr(&mut self, _line: &str) {}
        }
        rt.set_console_sink(Box::new(PortSender(tx)));
        install_core(&mut rt);
        rt.eval_script(
            r#"
            const enc = new TextEncoder();
            const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, () => {
                const stream = new ReadableStream({
                    start(controller) {
                        controller.enqueue(enc.encode("h2-one:"));
                        setTimeout(() => {
                            controller.enqueue(enc.encode("h2-two"));
                            controller.close();
                        }, 40);
                    },
                });
                return new Response(stream, {
                    headers: { "content-type": "text/plain" },
                });
            });
            console.log("PORT:" + srv.port);
            "#,
        )
        .expect("h2c streaming server should run cleanly");
    });

    let port = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("server port");
    let io_rt = compio::runtime::Runtime::new().unwrap();
    let body = io_rt.block_on(async move {
        let tcp = compio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let io =
            zia_core::h2_server::TokioIo::new(Box::pin(compio::io::compat::AsyncStream::new(tcp)));
        let (mut client, conn) = h2::client::handshake(io).await.unwrap();
        compio::runtime::spawn(async move {
            let _ = conn.await;
        })
        .detach();
        let req = http::Request::builder()
            .uri(format!("http://127.0.0.1:{port}/stream"))
            .body(())
            .unwrap();
        let (resp_fut, _send) = client.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let mut body_stream = resp.into_body();
        let mut out = Vec::new();
        while let Some(chunk) = body_stream.data().await {
            let c = chunk.unwrap();
            out.extend_from_slice(&c);
            let _ = body_stream.flow_control().release_capacity(c.len());
        }
        String::from_utf8(out).unwrap()
    });

    shutdown.request();
    server_thread.join().expect("server thread");
    assert_eq!(body, "h2-one:h2-two");
}

#[test]
fn zia_serve_h2c_sustained_stream_and_client_cancellation() {
    let (tx, rx) = std::sync::mpsc::channel::<u16>();
    let shutdown = zia_core::ShutdownSignal::new();
    let shutdown_srv = shutdown.clone();
    let server_thread = std::thread::spawn(move || {
        let mut rt = Runtime::with_config(RuntimeConfig {
            permissions: Permissions::unrestricted(),
            shutdown: Some(shutdown_srv),
            ..RuntimeConfig::default()
        });
        struct PortSender(std::sync::mpsc::Sender<u16>);
        impl ConsoleSink for PortSender {
            fn write_stdout(&mut self, line: &str) {
                if let Some(p) = line.strip_prefix("PORT:") {
                    if let Ok(port) = p.trim().parse::<u16>() {
                        let _ = self.0.send(port);
                    }
                }
            }
            fn write_stderr(&mut self, _line: &str) {}
        }
        rt.set_console_sink(Box::new(PortSender(tx)));
        install_core(&mut rt);
        rt.eval_script(
            r#"
            let cancelled = 0;
            const chunk = new TextEncoder().encode("x".repeat(65536));
            const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
                if (req.url.endsWith("/cancelled")) return new Response(String(cancelled));
                let remaining = 8;
                return new Response(new ReadableStream({
                    pull(controller) {
                        if (remaining-- > 0) controller.enqueue(chunk);
                        else controller.close();
                    },
                    cancel() { cancelled++; },
                }));
            });
            console.log("PORT:" + srv.port);
            "#,
        )
        .expect("controlled h2c server should run cleanly");
    });

    let port = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("server port");
    let io_rt = compio::runtime::Runtime::new().unwrap();
    let result = io_rt.block_on(compio::time::timeout(Duration::from_secs(10), async move {
        let tcp = compio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let io =
            zia_core::h2_server::TokioIo::new(Box::pin(compio::io::compat::AsyncStream::new(tcp)));
        let (mut client, conn) = h2::client::Builder::new()
            .initial_window_size(16384)
            .handshake::<_, bytes::Bytes>(io)
            .await
            .unwrap();
        compio::runtime::spawn(async move {
            let _ = conn.await;
        })
        .detach();
        let req = http::Request::builder()
            .uri(format!("http://127.0.0.1:{port}/stream"))
            .body(())
            .unwrap();
        let (resp_fut, _) = client.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let mut body = resp.into_body();
        let mut received = 0;
        while let Some(chunk) = body.data().await {
            let chunk = chunk.unwrap();
            assert!(chunk.iter().all(|byte| *byte == b'x'));
            received += chunk.len();
            compio::time::sleep(Duration::from_millis(2)).await;
            body.flow_control().release_capacity(chunk.len()).unwrap();
        }
        assert_eq!(received, 8 * 65536);

        let req = http::Request::builder()
            .uri(format!("http://127.0.0.1:{port}/stream"))
            .body(())
            .unwrap();
        let (response, mut send) = client.send_request(req, true).unwrap();
        let mut body = response.await.unwrap().into_body();
        assert!(body.data().await.unwrap().is_ok());
        send.send_reset(h2::Reason::CANCEL);
        drop(body);

        for _ in 0..20 {
            compio::time::sleep(Duration::from_millis(10)).await;
            let req = http::Request::builder()
                .uri(format!("http://127.0.0.1:{port}/cancelled"))
                .body(())
                .unwrap();
            let (response, _) = client.send_request(req, true).unwrap();
            let mut body = response.await.unwrap().into_body();
            let mut data = Vec::new();
            while let Some(chunk) = body.data().await {
                let chunk = chunk.unwrap();
                data.extend_from_slice(&chunk);
                body.flow_control().release_capacity(chunk.len()).unwrap();
            }
            if data == b"1" {
                return true;
            }
        }
        false
    }));
    shutdown.request();
    server_thread.join().expect("server thread");
    assert!(result.expect("controlled stream timed out"));
}
