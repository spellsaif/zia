use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
#[cfg(unix)]
use std::time::Instant;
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
    let dir =
        std::env::temp_dir().join(format!("zia-stress-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[cfg(target_os = "linux")]
fn read_rss_kb(pid: u32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

#[cfg(unix)]
fn send_sigterm(pid: u32) {
    let status = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .expect("invoke kill -TERM");
    assert!(status.success(), "kill -TERM {pid} failed");
}

fn read_http_response(stream: &mut TcpStream) -> String {
    let mut buf = Vec::with_capacity(512);
    let _ = stream.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// Sustained 4-worker stress/soak test combining HTTP traffic, shared `Zia.kv` writes with TTL,
/// `crypto.randomUUID()`, aborted outbound `fetch()`, abrupt client disconnects, RSS plateau check
/// (on Linux), and graceful `SIGTERM` draining of an in-flight request.
///
/// Run manually with:
/// `cargo test -p zia-cli --test stress -- --ignored --nocapture`
#[test]
#[ignore = "stress/soak test; run manually with --ignored"]
fn stress_multicore_serve_kv_abort_and_graceful_shutdown() {
    let port = free_port();
    let hang_listener = TcpListener::bind("127.0.0.1:0").expect("bind hang server");
    let hang_port = hang_listener.local_addr().unwrap().port();
    hang_listener.set_nonblocking(true).unwrap();
    let stop_hang = Arc::new(AtomicBool::new(false));
    let stop_hang_bg = Arc::clone(&stop_hang);
    let hang_thread = thread::spawn(move || {
        let mut sockets = Vec::new();
        while !stop_hang_bg.load(Ordering::Relaxed) {
            match hang_listener.accept() {
                Ok((sock, _)) => sockets.push(sock),
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        drop(sockets);
    });

    let dir = unique_temp_dir("soak");
    let script = dir.join("server.js");
    fs::write(
        &script,
        format!(
            r#"
            const srv = Zia.serve({{ hostname: "127.0.0.1", port: {port} }}, async (req) => {{
                const path = new URL(req.url).pathname;
                if (path === "/ok") {{
                    const hits = Zia.kv.incr("hits");
                    Zia.kv.set("k:" + (hits % 64), crypto.randomUUID(), {{ ttlMs: 500 }});
                    return Response.json({{ hits, id: crypto.randomUUID(), w: Zia.workerId }});
                }}
                if (path === "/abort") {{
                    try {{
                        await fetch("http://127.0.0.1:{hang_port}/hang", {{
                            signal: AbortSignal.timeout(25),
                        }});
                        return new Response("unexpected", {{ status: 500 }});
                    }} catch (e) {{
                        return Response.json({{ aborted: e.name }});
                    }}
                }}
                if (path === "/slow") {{
                    console.log("SLOW-INFLIGHT");
                    await new Promise((r) => setTimeout(r, 150));
                    return new Response("slow-ok");
                }}
                return new Response("not-found", {{ status: 404 }});
            }});
            console.log("READY:" + srv.port);
            "#
        ),
    )
    .unwrap();

    let mut child = Command::new(zia_bin())
        .args(["serve", "--workers=4", script.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zia serve");

    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read READY line");
    assert_eq!(line.trim(), format!("READY:{port}"));

    // Allow remaining workers to finish binding SO_REUSEPORT.
    thread::sleep(Duration::from_millis(100));

    // Warmup burst.
    let run_burst = |threads: usize, reqs_per_thread: usize| -> usize {
        let ok_count = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::with_capacity(threads);
        for t in 0..threads {
            let ok = Arc::clone(&ok_count);
            handles.push(thread::spawn(move || {
                for i in 0..reqs_per_thread {
                    if i % 37 == 0 {
                        // Simulate abrupt client disconnect.
                        if let Ok(mut sock) = TcpStream::connect(("127.0.0.1", port)) {
                            let _ = sock.write_all(b"GET /ok HTTP/1.1\r\nHost: 127.0.0.1\r\n");
                        }
                        continue;
                    }
                    let path = if t == 0 && i % 10 == 0 {
                        "/abort"
                    } else {
                        "/ok"
                    };
                    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
                    let req = format!(
                        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
                    );
                    stream.write_all(req.as_bytes()).expect("write request");
                    let resp = read_http_response(&mut stream);
                    assert!(
                        resp.starts_with("HTTP/1.1 200"),
                        "worker {t} req {i} ({path}) failed: {resp:?}"
                    );
                    if path == "/abort" {
                        assert!(resp.contains("TimeoutError"), "abort resp: {resp:?}");
                    }
                    ok.fetch_add(1, Ordering::Relaxed);
                }
            }));
        }
        for h in handles {
            h.join().expect("client thread panicked");
        }
        ok_count.load(Ordering::Relaxed)
    };

    let warmup_ok = run_burst(4, 50);
    #[cfg(target_os = "linux")]
    let rss_after_warmup = read_rss_kb(child.id()).unwrap_or(0);

    let sustained_ok = run_burst(8, 250);
    #[cfg(target_os = "linux")]
    let rss_after_load = read_rss_kb(child.id()).unwrap_or(0);

    #[cfg(target_os = "linux")]
    {
        let growth_kb = rss_after_load.saturating_sub(rss_after_warmup);
        eprintln!(
            "stress: warmup_ok={warmup_ok} sustained_ok={sustained_ok} rss_warmup_kb={rss_after_warmup} rss_load_kb={rss_after_load} growth_kb={growth_kb}"
        );
        assert!(
            growth_kb < 64 * 1024,
            "unexpected RSS growth: warmup={rss_after_warmup} KiB load={rss_after_load} KiB"
        );
    }
    #[cfg(not(target_os = "linux"))]
    eprintln!("stress: warmup_ok={warmup_ok} sustained_ok={sustained_ok}");

    // Verify graceful SIGTERM drains an in-flight slow request cleanly.
    #[cfg(unix)]
    {
        let slow_thread = thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect slow");
            stream
                .write_all(b"GET /slow HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
                .unwrap();
            read_http_response(&mut stream)
        });

        loop {
            let mut marker = String::new();
            let n = reader.read_line(&mut marker).expect("read stdout line");
            assert!(n > 0, "stdout closed before SLOW-INFLIGHT");
            if marker.trim() == "SLOW-INFLIGHT" {
                break;
            }
        }

        let start = Instant::now();
        send_sigterm(child.id());

        let slow_resp = slow_thread.join().expect("slow thread");
        let status = loop {
            if let Some(st) = child.try_wait().expect("try_wait") {
                break st;
            }
            if start.elapsed() > Duration::from_secs(3) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("zia serve did not drain and exit within 3s");
            }
            thread::sleep(Duration::from_millis(15));
        };
        assert!(
            slow_resp.starts_with("HTTP/1.1 200") && slow_resp.contains("slow-ok"),
            "slow resp: {slow_resp:?}"
        );
        assert_eq!(status.code(), Some(0), "expected exit 0, got {status:?}");
    }

    #[cfg(not(unix))]
    {
        let _ = child.kill();
        let _ = child.wait();
    }

    stop_hang.store(true, Ordering::Relaxed);
    let _ = hang_thread.join();
    let _ = fs::remove_dir_all(&dir);
}
