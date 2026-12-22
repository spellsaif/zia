use std::cell::RefCell;
use std::rc::Rc;

use zia_core::{ConsoleSink, Runtime, RuntimeError, Tier};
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

    fn stderr(&self) -> Vec<String> {
        self.stderr.borrow().clone()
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
fn default_tier_is_bytecode() {
    let (rt, _) = new_test_runtime();
    assert_eq!(rt.tier(), Tier::Bytecode);
}

#[test]
fn console_log_formats_multiple_values_and_empty_call() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        console.log();
        console.log("hello", 42, true, null, undefined);
        "#,
    )
    .expect("script should succeed");

    assert_eq!(out.stdout(), vec!["", "hello 42 true null undefined"]);
    assert!(out.stderr().is_empty());
}

#[test]
fn console_warn_and_error_write_to_stderr() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        console.warn("heads", "up");
        console.error("boom", 500);
        "#,
    )
    .expect("script should succeed");

    assert!(out.stdout().is_empty());
    assert_eq!(out.stderr(), vec!["heads up", "boom 500"]);
}

#[test]
fn console_log_coerces_objects_and_propagates_throw() {
    let (mut rt, out) = new_test_runtime();
    let err = rt
        .eval_script(
            r#"
            console.log({ toString() { return "ok"; } });
            console.log({ toString() { throw new Error("bad toString"); } });
            "#,
        )
        .expect_err("throwing toString should abort script");

    assert_eq!(out.stdout(), vec!["ok"]);
    match err {
        RuntimeError::Thrown { message } => {
            assert!(
                message.contains("bad toString"),
                "unexpected message: {message}"
            );
        }
        other => panic!("expected Thrown error, got {other:?}"),
    }
}

#[test]
fn queue_microtask_runs_in_fifo_order_after_sync_code() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        console.log("sync-1");
        queueMicrotask(() => {
            console.log("micro-1");
            queueMicrotask(() => console.log("micro-nested"));
        });
        queueMicrotask(() => console.log("micro-2"));
        console.log("sync-2");
        "#,
    )
    .expect("script should succeed");

    assert_eq!(
        out.stdout(),
        vec!["sync-1", "sync-2", "micro-1", "micro-2", "micro-nested"]
    );
}

#[test]
fn queue_microtask_interleaves_with_promise_then() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        queueMicrotask(() => console.log("m1"));
        Promise.resolve().then(() => console.log("p1"));
        queueMicrotask(() => console.log("m2"));
        console.log("sync");
        "#,
    )
    .expect("script should succeed");

    assert_eq!(out.stdout(), vec!["sync", "m1", "p1", "m2"]);
}

#[test]
fn queue_microtask_rejects_non_callable_with_type_error() {
    let (mut rt, _) = new_test_runtime();
    let err = rt
        .eval_script("queueMicrotask(123);")
        .expect_err("non-callable should throw TypeError");

    match err {
        RuntimeError::Thrown { message } => {
            assert!(
                message.contains("TypeError") || message.contains("function"),
                "unexpected error message: {message}"
            );
        }
        other => panic!("expected Thrown TypeError, got {other:?}"),
    }
}

#[test]
fn unhandled_promise_rejection_reports_error() {
    let (mut rt, _) = new_test_runtime();
    let err = rt
        .eval_script(r#"Promise.reject(new Error("unhandled boom"));"#)
        .expect_err("unhandled rejection should return error");

    match err {
        RuntimeError::UnhandledRejection { messages } => {
            assert_eq!(messages.len(), 1);
            assert!(
                messages[0].contains("unhandled boom"),
                "unexpected rejection message: {}",
                messages[0]
            );
        }
        other => panic!("expected UnhandledRejection, got {other:?}"),
    }
}

#[test]
fn parse_error_and_runtime_throw_are_reported_separately() {
    let (mut rt, _) = new_test_runtime();

    let parse_err = rt
        .eval_script("const = ;")
        .expect_err("invalid syntax must fail to parse");
    assert!(matches!(parse_err, RuntimeError::Parse { .. }));

    let throw_err = rt
        .eval_script(r#"throw new RangeError("out of bounds");"#)
        .expect_err("thrown error must surface");
    match throw_err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("out of bounds"), "got: {message}");
        }
        other => panic!("expected Thrown, got {other:?}"),
    }
}
