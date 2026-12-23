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
