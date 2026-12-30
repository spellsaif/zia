use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn zia_bin() -> &'static str {
    env!("CARGO_BIN_EXE_zia")
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().unwrap().port()
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "zia-cli-srv-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_help_includes_zia_serve() {
    let output = Command::new(zia_bin()).arg("--help").output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("zia serve"),
        "missing serve usage: {stdout:?}"
    );
}

#[test]
fn cli_serve_spawns_workers_and_serves_concurrent_http_requests() {
    let port = free_port();
    let dir = unique_temp_dir("multicore");
    let script = dir.join("server.ts");
    fs::write(
        &script,
        format!(
            r#"
            const srv = Zia.serve({{ hostname: "127.0.0.1", port: {port} }}, (req: Request) => {{
                const url = new URL(req.url);
                return Response.json({{ path: url.pathname, ok: true }});
            }});
            console.log("READY:" + srv.port);
            "#
        ),
    )
    .unwrap();

    let mut child = Command::new(zia_bin())
        .args(["serve", "--workers=2", script.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zia serve");

    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read READY line");
    assert!(
        line.trim() == format!("READY:{port}"),
        "unexpected startup line: {line:?}"
    );

    // Give second worker a brief moment to finish binding SO_REUSEPORT.
    std::thread::sleep(Duration::from_millis(50));

    let mut handles = Vec::new();
    for i in 0..8 {
        handles.push(std::thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
            let req =
                format!("GET /item/{i} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
            stream.write_all(req.as_bytes()).unwrap();
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).unwrap();
            (i, String::from_utf8_lossy(&buf).into_owned())
        }));
    }

    for handle in handles {
        let (i, resp) = handle.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 200"), "req {i} got: {resp:?}");
        assert!(
            resp.contains(&format!(r#""path":"/item/{i}""#)),
            "req {i} got: {resp:?}"
        );
    }

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_serve_exposes_worker_info_and_shared_kv() {
    let port = free_port();
    let dir = unique_temp_dir("shared-kv");
    let script = dir.join("server.ts");
    fs::write(
        &script,
        format!(
            r#"
            if (Zia.workerId === 0) {{
                Zia.kv.set("greeting", "hello");
            }}
            const srv = Zia.serve({{ hostname: "127.0.0.1", port: {port} }}, () => {{
                const hits = Zia.kv.incr("hits");
                return Response.json({{
                    workerId: Zia.workerId,
                    workerCount: Zia.workerCount,
                    hits,
                    greeting: Zia.kv.get("greeting"),
                }});
            }});
            if (Zia.workerId === 0) {{
                console.log("READY:" + srv.port);
            }}
            "#
        ),
    )
    .unwrap();

    let mut child = Command::new(zia_bin())
        .args(["serve", "--workers=2", script.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zia serve");

    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read READY line");
    assert_eq!(line.trim(), format!("READY:{port}"));

    std::thread::sleep(Duration::from_millis(50));

    let mut seen_hits = Vec::new();
    for _ in 0..10 {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).unwrap();
        let resp = String::from_utf8_lossy(&buf).into_owned();
        assert!(
            resp.starts_with("HTTP/1.1 200"),
            "unexpected resp: {resp:?}"
        );
        assert!(
            resp.contains(r#""workerCount":2"#),
            "missing workerCount: {resp:?}"
        );
        assert!(
            resp.contains(r#""greeting":"hello""#),
            "missing shared kv: {resp:?}"
        );
        let body = resp.split("\r\n\r\n").nth(1).unwrap();
        let hits_part = body.split(r#""hits":"#).nth(1).unwrap();
        let hits_num: u64 = hits_part.split(',').next().unwrap().parse().unwrap();
        seen_hits.push(hits_num);
    }

    seen_hits.sort_unstable();
    assert_eq!(seen_hits, (1..=10).collect::<Vec<_>>());

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
fn send_sigterm(pid: u32) {
    let status = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .expect("invoke kill -TERM");
    assert!(status.success(), "kill -TERM {pid} failed");
}

#[cfg(unix)]
#[test]
fn cli_serve_exits_cleanly_on_sigterm_when_idle() {
    let dir = unique_temp_dir("sigterm-idle");
    let script = dir.join("server.js");
    fs::write(
        &script,
        r#"
        const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, () => new Response("ok"));
        console.log("READY:" + srv.port);
        "#,
    )
    .unwrap();

    let mut child = Command::new(zia_bin())
        .args(["serve", "--workers=2", script.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zia serve");

    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read READY line");
    if !line.trim().starts_with("READY:") {
        let _ = child.kill();
        let _ = child.wait();
        let mut stderr = String::new();
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_string(&mut stderr);
        }
        let _ = fs::remove_dir_all(&dir);
        panic!("expected READY line, got {line:?}, stderr={stderr:?}");
    }

    std::thread::sleep(Duration::from_millis(80));
    let start = std::time::Instant::now();
    send_sigterm(child.id());

    let status = loop {
        if let Some(st) = child.try_wait().expect("try_wait") {
            break st;
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&dir);
            panic!("zia serve did not exit cleanly within 3s of SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(15));
    };

    let _ = fs::remove_dir_all(&dir);
    assert_eq!(
        status.code(),
        Some(0),
        "expected graceful exit code 0, got {status:?}"
    );
}

#[cfg(unix)]
#[test]
fn cli_serve_drains_inflight_request_on_sigterm() {
    let dir = unique_temp_dir("sigterm-drain");
    let script = dir.join("server.js");
    fs::write(
        &script,
        r#"
        const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, async () => {
            console.log("INFLIGHT");
            await new Promise((r) => setTimeout(r, 180));
            return new Response("drained-ok");
        });
        console.log("READY:" + srv.port);
        "#,
    )
    .unwrap();

    let mut child = Command::new(zia_bin())
        .args(["serve", "--workers=1", script.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zia serve");

    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read READY line");
    let port: u16 = line
        .trim()
        .strip_prefix("READY:")
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            let mut stderr = String::new();
            if let Some(mut err) = child.stderr.take() {
                let _ = err.read_to_string(&mut stderr);
            }
            let _ = fs::remove_dir_all(&dir);
            panic!("expected READY:<port>, got {line:?}, stderr={stderr:?}");
        });

    let req_thread = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .write_all(b"GET /slow HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).unwrap();
        String::from_utf8_lossy(&buf).into_owned()
    });

    // Wait until handler actually starts processing the request.
    let mut inflight = String::new();
    reader.read_line(&mut inflight).expect("read INFLIGHT line");
    assert_eq!(inflight.trim(), "INFLIGHT");

    let start = std::time::Instant::now();
    send_sigterm(child.id());

    let resp = req_thread.join().expect("request thread");
    let status = loop {
        if let Some(st) = child.try_wait().expect("try_wait") {
            break st;
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&dir);
            panic!("zia serve did not exit within 3s after draining");
        }
        std::thread::sleep(Duration::from_millis(15));
    };

    let _ = fs::remove_dir_all(&dir);
    assert!(
        resp.starts_with("HTTP/1.1 200") && resp.contains("drained-ok"),
        "in-flight request should finish cleanly, got: {resp:?}"
    );
    assert_eq!(
        status.code(),
        Some(0),
        "expected graceful exit code 0, got {status:?}"
    );
}

#[test]
fn cli_serve_exits_nonzero_when_one_worker_fails() {
    let dir = unique_temp_dir("fail-fast");
    let script = dir.join("server.js");
    fs::write(
        &script,
        r#"
        const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, () => new Response("ok"));
        if (Zia.workerId === 1) {
            setTimeout(() => {
                Promise.reject(new Error("worker1-boom"));
            }, 80);
        }
        console.log("READY:" + Zia.workerId + ":" + srv.port);
        "#,
    )
    .unwrap();

    let mut child = Command::new(zia_bin())
        .args(["serve", "--workers=2", script.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zia serve");

    let start = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait().expect("try_wait") {
            break st;
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&dir);
            panic!("zia serve hung with surviving worker instead of failing fast");
        }
        std::thread::sleep(Duration::from_millis(15));
    };

    let mut stderr = String::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut stderr);
    }
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(
        status.code(),
        Some(1),
        "expected exit code 1 when worker 1 fails, got {status:?}, stderr={stderr:?}"
    );
    assert!(
        stderr.contains("worker1-boom"),
        "expected worker failure message on stderr, got {stderr:?}"
    );
}
