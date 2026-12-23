use std::cell::RefCell;
use std::rc::Rc;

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
fn memory_governor_reclaims_plain_object_and_closure_cycles() {
    let (mut rt, _out) = new_runtime();
    let baseline = rt.evaluate_memory_pressure().live_objects;

    // Allocate 20,000 unreachable object + closure reference cycles (zero ArrayBuffer bytes).
    rt.eval_script(
        r#"
        (() => {
            for (let i = 0; i < 10000; i++) {
                const a = { i };
                const b = { a };
                a.b = b;
            }
            for (let i = 0; i < 10000; i++) {
                const box = { value: i };
                box.fn = () => box.value;
            }
        })();
        "#,
    )
    .expect("cycle allocation script must succeed");

    let before_eval = rt.memory_snapshot();
    assert!(
        before_eval.live_objects > baseline + 10_000,
        "expected uncollected cycles before GC: baseline={baseline}, before={}",
        before_eval.live_objects
    );

    let after_eval = rt.evaluate_memory_pressure();
    assert!(
        after_eval.reclaim_runs >= 1,
        "MemoryGovernor must trigger cycle GC when plain object count grows without ArrayBuffer pressure (reclaim_runs={})",
        after_eval.reclaim_runs
    );
    assert!(
        after_eval.live_objects < baseline + 2_000,
        "expected cycle GC to reclaim unreachable cycles: baseline={baseline}, after={}",
        after_eval.live_objects
    );
}

#[test]
fn zia_serve_reclaims_per_request_cycles_and_preserves_live_handler() {
    let (mut rt, out) = new_runtime();

    // Serve 300 requests, each creating 100 unreachable object + closure cycles (30,000+ cycles),
    // and assert live object count stays bounded while the handler & closure state remain intact.
    rt.eval_script(
        r#"
        (async () => {
            let count = 0;
            const srv = Zia.serve({ hostname: "127.0.0.1", port: 0 }, () => {
                count += 1;
                for (let i = 0; i < 100; i++) {
                    const a = { count, i };
                    const b = { a };
                    a.b = b;
                    a.self = () => b.a;
                }
                return new Response(String(count));
            });
            try {
                let last = "";
                for (let r = 0; r < 300; r++) {
                    const res = await fetch(`http://127.0.0.1:${srv.port}/cycle`);
                    last = await res.text();
                }
                console.log("last:" + last);
            } finally {
                srv.close();
            }
        })();
        "#,
    )
    .expect("long-running Zia.serve cycle workload must succeed");

    assert_eq!(out.stdout(), vec!["last:300"]);
    let snap = rt.memory_snapshot();
    assert!(
        snap.reclaim_runs >= 1,
        "Zia.serve loop should automatically trigger periodic cycle GC under sustained object churn (reclaim_runs={})",
        snap.reclaim_runs
    );
    assert!(
        snap.live_objects < 25_000,
        "expected bounded live objects after 300 cycle-heavy requests, got {}",
        snap.live_objects
    );
}
