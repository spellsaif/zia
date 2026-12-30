use std::cell::RefCell;
use std::io::Read;
use std::net::TcpListener;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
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
fn abort_controller_and_signal_lifecycle() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        const ac = new AbortController();
        const sig = ac.signal;
        console.log("init:" + sig.aborted + ":" + String(sig.reason));

        const calls = [];
        sig.onabort = (e) => calls.push("onabort:" + e.type + ":" + sig.aborted);
        const removable = () => calls.push("removed");
        const onceFn = () => calls.push("once");
        const dupFn = () => calls.push("dup");
        sig.addEventListener("abort", removable);
        sig.removeEventListener("abort", removable);
        sig.addEventListener("abort", onceFn, { once: true });
        sig.addEventListener("abort", dupFn);
        sig.addEventListener("abort", dupFn);

        sig.throwIfAborted();
        ac.abort();
        ac.abort("ignored-second");

        console.log("name:" + sig.reason.name);
        console.log("isDom:" + (sig.reason instanceof DOMException));
        console.log("calls:" + calls.join(","));

        try {
            sig.throwIfAborted();
            console.log("throw:MISS");
        } catch (e) {
            console.log("throw:" + e.name);
        }

        const custom = AbortSignal.abort("custom-reason");
        console.log("static:" + custom.aborted + ":" + custom.reason);
        "#,
    )
    .expect("abort controller lifecycle should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "init:false:undefined",
            "name:AbortError",
            "isDom:true",
            "calls:onabort:abort:true,once,dup",
            "throw:AbortError",
            "static:true:custom-reason",
        ]
    );
}

#[test]
fn abort_signal_timeout_rejects_invalid_and_fires() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        for (const bad of [-1, NaN, Infinity]) {
            try {
                AbortSignal.timeout(bad);
                console.log("bad:MISS");
            } catch (e) {
                console.log("bad:" + e.name);
            }
        }
        const sig = AbortSignal.timeout(25);
        console.log("before:" + sig.aborted);
        sig.addEventListener("abort", () => {
            console.log("after:" + sig.aborted + ":" + sig.reason.name);
        });
        "#,
    )
    .expect("AbortSignal.timeout should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "bad:TypeError",
            "bad:TypeError",
            "bad:TypeError",
            "before:false",
            "after:true:TimeoutError",
        ]
    );
}

#[test]
fn fetch_with_preaborted_signal_never_hits_server() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);

    let handle = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            if let Ok((_sock, _)) = listener.accept() {
                hits_bg.fetch_add(1, Ordering::Relaxed);
            } else {
                thread::sleep(Duration::from_millis(5));
            }
        }
    });

    let (mut rt, out) = new_runtime();
    rt.eval_script(&format!(
        r#"
        (async () => {{
            const ac = new AbortController();
            ac.abort("already-stopped");
            try {{
                await fetch("http://{addr}/never", {{ signal: ac.signal }});
                console.log("MISS");
            }} catch (e) {{
                console.log("err:" + e);
            }}
        }})();
        "#
    ))
    .expect("pre-aborted fetch should complete cleanly");

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();

    assert_eq!(out.stdout(), vec!["err:already-stopped"]);
    assert_eq!(hits.load(Ordering::Relaxed), 0);
}

#[test]
fn fetch_abort_cancels_inflight_slow_request_promptly() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            // Hold connection open far longer than the abort timer.
            thread::sleep(Duration::from_secs(3));
        }
    });

    let (mut rt, out) = new_runtime();
    let start = Instant::now();
    rt.eval_script(&format!(
        r#"
        (async () => {{
            const ac = new AbortController();
            setTimeout(() => ac.abort(), 30);
            try {{
                await fetch("http://{addr}/slow", {{ signal: ac.signal }});
                console.log("MISS");
            }} catch (e) {{
                console.log("aborted:" + e.name);
            }}
        }})();
        "#
    ))
    .expect("aborted in-flight fetch should complete cleanly");
    let elapsed = start.elapsed();

    drop(server_handle);
    assert_eq!(out.stdout(), vec!["aborted:AbortError"]);
    assert!(
        elapsed < Duration::from_secs(1),
        "in-flight fetch must actually cancel, took {elapsed:?}"
    );
}

#[test]
fn fetch_with_request_signal_and_timeout_aborts() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            thread::sleep(Duration::from_secs(3));
        }
    });

    let (mut rt, out) = new_runtime();
    let start = Instant::now();
    rt.eval_script(&format!(
        r#"
        (async () => {{
            const req = new Request("http://{addr}/slow", {{
                signal: AbortSignal.timeout(30),
            }});
            try {{
                await fetch(req);
                console.log("MISS");
            }} catch (e) {{
                console.log("timeout:" + e.name);
            }}
        }})();
        "#
    ))
    .expect("fetch with Request timeout signal should complete cleanly");
    let elapsed = start.elapsed();

    drop(server_handle);
    assert_eq!(out.stdout(), vec!["timeout:TimeoutError"]);
    assert!(
        elapsed < Duration::from_secs(1),
        "timed-out fetch must actually cancel, took {elapsed:?}"
    );
}
