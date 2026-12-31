use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::time::Duration;

use zia_core::{ConsoleSink, Permissions, Runtime, RuntimeConfig, ShutdownSignal};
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
fn websocket_client_and_server_upgrade_echo_text_binary_and_close() {
    let (tx, rx) = std::sync::mpsc::channel::<u16>();
    let shutdown = ShutdownSignal::new();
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
            const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
                if (req.headers.get("upgrade") === "websocket") {
                    const { socket, response } = Zia.upgradeWebSocket(req);
                    socket.onmessage = (ev) => {
                        if (typeof ev.data === "string") {
                            socket.send("echo:" + ev.data);
                        } else {
                            socket.send(ev.data);
                        }
                    };
                    return response;
                }
                return new Response("not-ws", { status: 400 });
            });
            console.log("PORT:" + srv.port);
            "#,
        )
        .expect("WS server should start");
    });

    let port = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("server port");

    let (mut client_rt, out) = new_runtime(Permissions::unrestricted());
    client_rt
        .eval_script(&format!(
            r#"
            const ws = new WebSocket("ws://127.0.0.1:{port}/chat");
            const log = [];
            ws.binaryType = "arraybuffer";
            ws.onopen = () => {{
                console.log("open:" + ws.readyState);
                ws.send("hello zia");
            }};
            ws.onmessage = (ev) => {{
                if (typeof ev.data === "string") {{
                    console.log("text:" + ev.data);
                    ws.send(new Uint8Array([1, 2, 3, 4]));
                }} else {{
                    const arr = new Uint8Array(ev.data);
                    console.log("bin:" + Array.from(arr).join(","));
                    ws.close(1000, "bye");
                }}
            }};
            ws.onclose = (ev) => {{
                console.log("close:" + ev.code + ":" + ev.wasClean + ":" + ws.readyState);
            }};
            "#
        ))
        .expect("WS client script should run");

    shutdown.request();
    server_thread.join().expect("server thread");

    assert_eq!(
        out.stdout(),
        vec![
            "open:1",
            "text:echo:hello zia",
            "bin:1,2,3,4",
            "close:1000:true:3",
        ]
    );
}

#[test]
fn websocket_client_respects_allow_net_sandbox() {
    let (mut rt, _out) = new_runtime(Permissions::sandboxed());
    let err = rt
        .eval_script(r#"new WebSocket("ws://127.0.0.1:9999/blocked");"#)
        .expect_err("denied network should fail WebSocket creation");
    let msg = format!("{err:?}");
    assert!(
        msg.to_ascii_lowercase().contains("permission")
            || msg.to_ascii_lowercase().contains("denied")
            || msg.to_ascii_lowercase().contains("net"),
        "expected sandbox denial error, got: {msg}"
    );
}

#[test]
fn websocket_handles_ping_pong_and_rejects_oversized_frame() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
        let mut req = [0u8; 1024];
        let n = stream.read(&mut req).expect("read upgrade");
        let req_str = String::from_utf8_lossy(&req[..n]);
        let key = req_str
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("sec-websocket-key") {
                    Some(v.trim().to_string())
                } else {
                    None
                }
            })
            .expect("sec-websocket-key");
        let accept = zia_core::ws::compute_accept_key(&key);
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).unwrap();

        // Send a PING frame with payload "hi"
        stream.write_all(&[0x89, 0x02, b'h', b'i']).unwrap();

        // Expect masked PONG frame echoing "hi"
        let mut pong_hdr = [0u8; 2];
        stream.read_exact(&mut pong_hdr).unwrap();
        assert_eq!(pong_hdr[0], 0x8A, "expected FIN+PONG opcode");
        assert_eq!(pong_hdr[1] & 0x80, 0x80, "client pong must be masked");
        let len = (pong_hdr[1] & 0x7f) as usize;
        assert_eq!(len, 2);
        let mut mask = [0u8; 4];
        stream.read_exact(&mut mask).unwrap();
        let mut payload = [0u8; 2];
        stream.read_exact(&mut payload).unwrap();
        payload[0] ^= mask[0];
        payload[1] ^= mask[1];
        assert_eq!(&payload, b"hi");

        // Send an oversized frame header claiming 16 MiB (> 1 MiB default cap)
        let mut big = [0u8; 10];
        big[0] = 0x82; // FIN + binary
        big[1] = 127;
        big[2..10].copy_from_slice(&(16u64 * 1024 * 1024).to_be_bytes());
        let _ = stream.write_all(&big);
    });

    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(&format!(
        r#"
        const ws = new WebSocket("ws://127.0.0.1:{port}/ping");
        ws.onopen = () => console.log("open");
        ws.onerror = () => console.log("error");
        ws.onclose = (ev) => console.log("close:" + ev.code);
        "#
    ))
    .expect("WS ping/oversize client script should run");

    peer.join().expect("peer thread");
    let lines = out.stdout();
    assert_eq!(lines[0], "open");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("close:1009") || l.starts_with("error")),
        "expected oversized frame rejection, got: {lines:?}"
    );
}

#[test]
fn websocket_tracks_buffered_amount_and_enforces_send_queue_cap() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut req = [0u8; 1024];
        let n = stream.read(&mut req).expect("read upgrade");
        let req_str = String::from_utf8_lossy(&req[..n]);
        let key = req_str
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("sec-websocket-key") {
                    Some(v.trim().to_string())
                } else {
                    None
                }
            })
            .expect("sec-websocket-key");
        let accept = zia_core::ws::compute_accept_key(&key);
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).unwrap();
        // Wait briefly while the client checks synchronous bufferedAmount & overflow.
        std::thread::sleep(Duration::from_millis(100));
    });

    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(&format!(
        r#"
        const ws = new WebSocket("ws://127.0.0.1:{port}/cap");
        ws.onopen = () => {{
            const before = ws.bufferedAmount;
            const big = new Uint8Array(1024 * 1024);
            ws.send(big);
            const queued = ws.bufferedAmount;
            let threw = false;
            try {{
                ws.send("one-byte-too-many");
            }} catch (e) {{
                threw = e instanceof RangeError;
            }}
            console.log(before, queued, threw);
            ws.close(1000, "done");
        }};
        "#
    ))
    .expect("WS cap test should run");

    peer.join().expect("peer thread");
    assert_eq!(out.stdout(), vec!["0 1048576 true"]);
}

#[test]
fn websocket_server_sends_1001_on_graceful_shutdown() {
    let (port_tx, port_rx) = std::sync::mpsc::channel::<u16>();
    let (open_tx, open_rx) = std::sync::mpsc::channel::<()>();
    let shutdown = ShutdownSignal::new();
    let shutdown_srv = shutdown.clone();
    let server_thread = std::thread::spawn(move || {
        let mut rt = Runtime::with_config(RuntimeConfig {
            permissions: Permissions::unrestricted(),
            shutdown: Some(shutdown_srv),
            ..RuntimeConfig::default()
        });
        struct SignalSink {
            port_tx: std::sync::mpsc::Sender<u16>,
            open_tx: std::sync::mpsc::Sender<()>,
        }
        impl ConsoleSink for SignalSink {
            fn write_stdout(&mut self, line: &str) {
                if let Some(p) = line.strip_prefix("PORT:") {
                    if let Ok(port) = p.trim().parse::<u16>() {
                        let _ = self.port_tx.send(port);
                    }
                } else if line.trim() == "WS_OPEN" {
                    let _ = self.open_tx.send(());
                }
            }
            fn write_stderr(&mut self, _line: &str) {}
        }
        rt.set_console_sink(Box::new(SignalSink { port_tx, open_tx }));
        install_core(&mut rt);
        rt.eval_script(
            r#"
            const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, (req) => {
                if (req.headers.get("upgrade") === "websocket") {
                    const { socket, response } = Zia.upgradeWebSocket(req);
                    socket.onopen = () => console.log("WS_OPEN");
                    return response;
                }
                return new Response("ok");
            });
            console.log("PORT:" + srv.port);
            "#,
        )
        .expect("WS server should run");
    });

    let port = port_rx.recv_timeout(Duration::from_secs(3)).expect("port");
    let shutdown_trigger = std::thread::spawn(move || {
        open_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("WS_OPEN");
        std::thread::sleep(Duration::from_millis(30));
        shutdown.request();
    });

    let (mut client_rt, out) = new_runtime(Permissions::unrestricted());
    client_rt
        .eval_script(&format!(
            r#"
            const ws = new WebSocket("ws://127.0.0.1:{port}/drain");
            ws.onopen = () => console.log("open");
            ws.onclose = (ev) => console.log("close:" + ev.code + ":" + ev.wasClean);
            "#
        ))
        .expect("WS drain client should finish");

    shutdown_trigger.join().expect("trigger thread");
    server_thread.join().expect("server thread");
    assert_eq!(out.stdout(), vec!["open", "close:1001:true"]);
}

#[test]
fn wss_client_and_server_tls_upgrade_echo_text_binary_and_close() {
    let dir = std::env::temp_dir().join(format!("zia-wss-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp cert dir");
    let cert =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string(), "127.0.0.1".to_string()])
            .expect("generate self-signed cert");
    let cert_pem = cert.cert.pem();
    let key_pem = cert.signing_key.serialize_pem();
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, &cert_pem).expect("write cert");
    std::fs::write(&key_path, &key_pem).expect("write key");

    let cert_js = cert_path.to_string_lossy().replace('\\', "\\\\");
    let key_js = key_path.to_string_lossy().replace('\\', "\\\\");

    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.set_tls_ca_pem(cert_pem.as_bytes())
        .expect("custom CA PEM should load");

    rt.eval_script(&format!(
        r#"
        const srv = Zia.serve({{
            hostname: "127.0.0.1",
            port: 0,
            cert: "{cert_js}",
            key: "{key_js}",
        }}, (req) => {{
            if (req.headers.get("upgrade") === "websocket") {{
                const {{ socket, response }} = Zia.upgradeWebSocket(req);
                socket.onmessage = (ev) => {{
                    if (typeof ev.data === "string") {{
                        socket.send("echo:" + ev.data);
                    }} else {{
                        socket.send(ev.data);
                    }}
                }};
                socket.onclose = () => srv.close();
                return response;
            }}
            return new Response("not-ws", {{ status: 400 }});
        }});

        const ws = new WebSocket(`wss://127.0.0.1:${{srv.port}}/ws`);
        ws.onopen = () => {{
            console.log("open");
            ws.send("hello tls");
            ws.send(new Uint8Array([9, 8, 7, 6]));
        }};
        ws.onmessage = (ev) => {{
            if (typeof ev.data === "string") {{
                console.log("text:" + ev.data);
            }} else {{
                console.log("bin:" + Array.from(new Uint8Array(ev.data)).join(","));
                ws.close(1000, "done");
            }}
        }};
        ws.onclose = (ev) => {{
            console.log("close:" + ev.code + ":" + ev.wasClean);
        }};
        "#
    ))
    .expect("wss echo script should succeed");

    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        out.stdout(),
        vec![
            "open",
            "text:echo:hello tls",
            "bin:9,8,7,6",
            "close:1000:true"
        ]
    );
}

#[test]
fn wss_client_rejects_untrusted_cert_and_enforces_sandbox() {
    // 1. Sandbox blocks wss:// before DNS or TLS.
    let (mut sandbox_rt, _) = new_runtime(Permissions::sandboxed());
    let err = sandbox_rt
        .eval_script(r#"new WebSocket("wss://blocked.invalid/ws");"#)
        .expect_err("sandbox must reject wss://");
    let msg = format!("{err:?}");
    assert!(
        msg.contains("PermissionDenied") || msg.contains("net"),
        "unexpected error: {msg}"
    );

    // 2. Default roots reject self-signed cert.
    let dir = std::env::temp_dir().join(format!("zia-wss-untrusted-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp cert dir");
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()])
        .expect("generate self-signed cert");
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, cert.cert.pem()).expect("write cert");
    std::fs::write(&key_path, cert.signing_key.serialize_pem()).expect("write key");
    let cert_js = cert_path.to_string_lossy().replace('\\', "\\\\");
    let key_js = key_path.to_string_lossy().replace('\\', "\\\\");

    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.eval_script(&format!(
        r#"
        const srv = Zia.serve({{
            hostname: "127.0.0.1",
            port: 0,
            cert: "{cert_js}",
            key: "{key_js}",
        }}, () => new Response("nope", {{ status: 400 }}));
        const ws = new WebSocket(`wss://127.0.0.1:${{srv.port}}/ws`);
        ws.onopen = () => console.log("unexpected-open");
        ws.onerror = () => console.log("error");
        ws.onclose = (ev) => {{
            console.log("close:" + ev.code + ":" + ev.wasClean);
            srv.close();
        }};
        "#
    ))
    .expect("untrusted wss script should complete");

    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.stdout(), vec!["error", "close:1006:false"]);
}
