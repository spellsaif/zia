use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use zia_core::{ConsoleSink, Runtime, RuntimeError};
use zia_ops::install_core;

#[derive(Default, Clone)]
struct CapturedOutput {
    stdout: Rc<RefCell<Vec<String>>>,
    stderr: Rc<RefCell<Vec<String>>>,
}

impl CapturedOutput {
    fn stdout(&self) -> Vec<String> {
        self.stdout.borrow().clone()
    }
}

struct CaptureSink {
    stdout: Rc<RefCell<Vec<String>>>,
    stderr: Rc<RefCell<Vec<String>>>,
}

impl ConsoleSink for CaptureSink {
    fn write_stdout(&mut self, line: &str) {
        self.stdout.borrow_mut().push(line.to_string());
    }

    fn write_stderr(&mut self, line: &str) {
        self.stderr.borrow_mut().push(line.to_string());
    }
}

fn new_test_runtime() -> (Runtime, CapturedOutput) {
    let mut rt = Runtime::new();
    let captured = CapturedOutput::default();
    rt.set_console_sink(Box::new(CaptureSink {
        stdout: Rc::clone(&captured.stdout),
        stderr: Rc::clone(&captured.stderr),
    }));
    install_core(&mut rt);
    (rt, captured)
}

#[test]
fn set_timeout_runs_after_sync_and_microtasks() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        setTimeout(() => console.log("timeout"), 0);
        queueMicrotask(() => console.log("micro"));
        console.log("sync");
        "#,
    )
    .expect("script should succeed");

    assert_eq!(out.stdout(), vec!["sync", "micro", "timeout"]);
}

#[test]
fn set_timeout_passes_extra_arguments() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        setTimeout((a, b, c) => console.log(a, b, c), 5, "zia", 1, true);
        "#,
    )
    .expect("script should succeed");

    assert_eq!(out.stdout(), vec!["zia 1 true"]);
}

#[test]
fn set_timeout_fires_in_delay_order() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        setTimeout(() => console.log("third"), 50);
        setTimeout(() => console.log("first"), 5);
        setTimeout(() => console.log("second"), 25);
        "#,
    )
    .expect("script should succeed");

    assert_eq!(out.stdout(), vec!["first", "second", "third"]);
}

#[test]
fn clear_timeout_cancels_pending_timer_and_exits_immediately() {
    let (mut rt, out) = new_test_runtime();
    let start = Instant::now();
    rt.eval_script(
        r#"
        const id = setTimeout(() => console.log("never"), 60000);
        clearTimeout(id);
        console.log("done");
        "#,
    )
    .expect("script should succeed");

    assert_eq!(out.stdout(), vec!["done"]);
    assert!(
        start.elapsed().as_secs() < 5,
        "cleared 60s timer must not keep the event loop alive"
    );
}

#[test]
fn clear_timeout_ignores_unknown_and_invalid_ids() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        clearTimeout();
        clearTimeout(undefined);
        clearTimeout(null);
        clearTimeout(999999);
        clearTimeout("not-a-timer");
        console.log("ok");
        "#,
    )
    .expect("invalid clearTimeout args must be no-ops");

    assert_eq!(out.stdout(), vec!["ok"]);
}

#[test]
fn set_timeout_coerces_delay_before_scheduling_and_clamps_invalid_values() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        const delay = {
            valueOf() {
                console.log("coerced");
                return -50;
            }
        };
        setTimeout(() => console.log("fired-neg"), delay);
        setTimeout(() => console.log("fired-nan"), NaN);
        console.log("after");
        "#,
    )
    .expect("coerced/clamped delays should succeed");

    assert_eq!(
        out.stdout(),
        vec!["coerced", "after", "fired-neg", "fired-nan"]
    );
}

#[test]
fn set_timeout_rejects_non_callable_with_type_error() {
    let (mut rt, _) = new_test_runtime();
    let err = rt
        .eval_script("setTimeout(42, 0);")
        .expect_err("non-callable should throw TypeError");

    match err {
        RuntimeError::Thrown { message } => {
            assert!(
                message.contains("TypeError") || message.contains("function"),
                "unexpected error: {message}"
            );
        }
        other => panic!("expected Thrown TypeError, got {other:?}"),
    }
}

#[test]
fn set_timeout_drains_microtasks_between_macrotasks() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        setTimeout(() => {
            console.log("t1");
            Promise.resolve().then(() => console.log("t1-micro"));
        }, 5);
        setTimeout(() => {
            console.log("t2");
        }, 20);
        "#,
    )
    .expect("script should succeed");

    assert_eq!(out.stdout(), vec!["t1", "t1-micro", "t2"]);
}

#[test]
fn set_interval_repeats_until_cleared() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        let count = 0;
        const id = setInterval(() => {
            count += 1;
            console.log("tick-" + count);
            if (count === 3) {
                clearInterval(id);
            }
        }, 5);
        "#,
    )
    .expect("interval should succeed");

    assert_eq!(out.stdout(), vec!["tick-1", "tick-2", "tick-3"]);
}

#[test]
fn set_timeout_callback_throw_reports_error_and_exits() {
    let (mut rt, _) = new_test_runtime();
    let err = rt
        .eval_script(r#"setTimeout(() => { throw new Error("timer boom"); }, 5);"#)
        .expect_err("throwing timer callback must fail");

    match err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("timer boom"), "got: {message}");
        }
        other => panic!("expected Thrown, got {other:?}"),
    }
}
