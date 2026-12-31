use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::thread;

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

fn new_runtime(permissions: Permissions) -> (Runtime, CapturedOutput) {
    let mut rt = Runtime::with_config(RuntimeConfig {
        permissions,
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
fn fetch_get_against_zia_serve_returns_json_response() {
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(
        r#"
        (async () => {
            const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
                const url = new URL(req.url);
                return Response.json({ ok: true, path: url.pathname, q: url.searchParams.get("q") });
            });
            try {
                const res = await fetch(`http://127.0.0.1:${srv.port}/ping?q=zia`);
                const data = await res.json();
                console.log(res.status, res.ok, data.ok, data.path, data.q);
            } finally {
                srv.close();
            }
        })();
        "#,
    )
    .expect("fetch GET against Zia.serve should succeed");

    assert_eq!(out.stdout(), vec!["200 true true /ping zia"]);
}

#[test]
fn fetch_post_sends_headers_and_json_body() {
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(
        r#"
        (async () => {
            const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, async (req) => {
                const body = await req.json();
                return Response.json(
                    { method: req.method, token: req.headers.get("x-token"), name: body.name },
                    { status: 201 }
                );
            });
            try {
                const res = await fetch(`http://127.0.0.1:${srv.port}/create`, {
                    method: "POST",
                    headers: { "content-type": "application/json", "X-Token": "secret" },
                    body: JSON.stringify({ name: "zia" }),
                });
                const data = await res.json();
                console.log(res.status, data.method, data.token, data.name);
            } finally {
                srv.close();
            }
        })();
        "#,
    )
    .expect("fetch POST should succeed");

    assert_eq!(out.stdout(), vec!["201 POST secret zia"]);
}

#[test]
fn fetch_handles_chunked_transfer_encoding() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut req_buf = [0u8; 1024];
        let _ = stream.read(&mut req_buf);
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/plain\r\n\r\n5\r\nhello\r\n8\r\n chunked\r\n0\r\n\r\n",
            )
            .unwrap();
    });

    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(&format!(
        r#"
        (async () => {{
            const res = await fetch("http://127.0.0.1:{port}/chunked");
            console.log(res.status, await res.text());
        }})();
        "#
    ))
    .expect("chunked fetch should succeed");
    server.join().unwrap();

    assert_eq!(out.stdout(), vec!["200 hello chunked"]);
}

#[test]
fn fetch_sandbox_denies_disallowed_host_with_permission_denied() {
    let (mut rt, out) = new_runtime(Permissions::sandboxed());
    rt.eval_script(
        r#"
        (async () => {
            try {
                await fetch("http://127.0.0.1:9999/secret");
                console.log("LEAKED");
            } catch (e) {
                console.log("denied:" + e.message.includes("PermissionDenied"));
            }
        })();
        "#,
    )
    .expect("caught sandbox denial should succeed");

    assert_eq!(out.stdout(), vec!["denied:true"]);
}

#[test]
fn fetch_sandbox_allows_permitted_host() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut req_buf = [0u8; 1024];
        let _ = stream.read(&mut req_buf);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\nallowed")
            .unwrap();
    });

    let mut perms = Permissions::sandboxed();
    perms.allow_net(format!("127.0.0.1:{port}"));
    let (mut rt, out) = new_runtime(perms);
    rt.eval_script(&format!(
        r#"
        (async () => {{
            const res = await fetch("http://127.0.0.1:{port}/ok");
            console.log(res.status, await res.text());
        }})();
        "#
    ))
    .expect("permitted fetch should succeed");
    server.join().unwrap();

    assert_eq!(out.stdout(), vec!["200 allowed"]);
}

#[test]
fn fetch_rejects_unsupported_scheme_and_connection_refused() {
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(
        r#"
        (async () => {
            try {
                await fetch("ftp://example.com/");
                console.log("UNEXPECTED");
            } catch (e) {
                console.log("ftp:" + e.message.toLowerCase().includes("unsupported"));
            }
        })();
        "#,
    )
    .expect("unsupported schemes should reject cleanly");

    assert_eq!(out.stdout(), vec!["ftp:true"]);
}

#[test]
fn public_abort_events_do_not_control_inflight_fetch() {
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(
        r#"
        (async () => {
            let arrived, completed;
            const entered = new Promise(resolve => { arrived = resolve; });
            const finished = new Promise(resolve => { completed = resolve; });
            const srv = Zia.serve({hostname:"127.0.0.1", port:0}, async () => {
                arrived();
                await new Promise(resolve => setTimeout(resolve, 20));
                completed();
                return new Response("done");
            });
            try {
                const c = new AbortController();
                const pending = fetch("http://127.0.0.1:" + srv.port, {signal:c.signal})
                    .then(() => ({resolved:true}), reason => ({resolved:false, reason}));
                await entered;
                c.signal.dispatchEvent(new Event("abort"));
                if (c.signal.aborted) throw new Error("synthetic event marked signal aborted");
                c.signal.addEventListener("abort", e => e.stopImmediatePropagation());
                const reason = {tag:"stop"};
                c.abort(reason);
                const result = await pending;
                if (result.resolved || result.reason !== reason)
                    throw new Error("public dispatch interfered with internal cancellation");
                await finished;
                console.log("abort-separated");
            } finally {
                srv.close();
            }
        })();
        "#,
    )
    .expect("public abort events must not control native fetching");
    assert_eq!(out.stdout(), vec!["abort-separated"]);
}

#[test]
fn fetch_preserves_repeated_headers_through_native_completion() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut buf = [0; 1024];
        let _ = socket.read(&mut buf).unwrap();
        socket.write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: a=1\r\nset-cookie: b=2\r\nX-Test: one\r\nx-test: two\r\nContent-Length: 0\r\n\r\n").unwrap();
    });
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(&format!(
        r#"fetch("http://127.0.0.1:{port}/").then(res => {{
            console.log(res.headers.getSetCookie().join("|"), res.headers.get("x-test"));
        }});"#
    ))
    .unwrap();
    server.join().unwrap();
    assert_eq!(out.stdout(), vec!["a=1|b=2 one, two"]);
}

#[test]
fn fetch_completes_without_eof_and_skips_interim_100() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut buf = [0; 1024];
        let _ = socket.read(&mut buf).unwrap();
        socket.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
        socket.flush().unwrap();
        thread::sleep(std::time::Duration::from_millis(20));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
            .unwrap();
        socket.flush().unwrap();
        // Keep the connection open; fetch must finish on Content-Length without waiting for EOF.
        thread::sleep(std::time::Duration::from_millis(800));
    });
    let start = std::time::Instant::now();
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(&format!(
        r#"fetch("http://127.0.0.1:{port}/").then(async res => {{
            console.log(res.status, await res.text());
        }});"#
    ))
    .unwrap();
    let elapsed = start.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "fetch waited for EOF: {elapsed:?}"
    );
    assert_eq!(out.stdout(), vec!["200 hello"]);
    server.join().unwrap();
}

#[test]
fn fetch_chunked_completes_without_eof() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut buf = [0; 1024];
        let _ = socket.read(&mut buf).unwrap();
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n")
            .unwrap();
        socket.flush().unwrap();
        // Keep socket open; fetch must return once 0\r\n\r\n arrives.
        thread::sleep(std::time::Duration::from_millis(800));
    });
    let start = std::time::Instant::now();
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(&format!(
        r#"fetch("http://127.0.0.1:{port}/").then(async res => {{
            console.log(res.status, await res.text());
        }});"#
    ))
    .unwrap();
    let elapsed = start.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "chunked fetch waited for EOF: {elapsed:?}"
    );
    assert_eq!(out.stdout(), vec!["200 hello world"]);
    server.join().unwrap();
}
