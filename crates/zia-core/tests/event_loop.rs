use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zia_core::{
    create_deferred, settle_promise_after, ConsoleSink, Ctx, HostValue, Runtime, RuntimeError,
    Value,
};

#[derive(Default)]
struct CaptureSink {
    stdout: Rc<RefCell<Vec<String>>>,
}

impl ConsoleSink for CaptureSink {
    fn write_stdout(&mut self, line: &str) {
        self.stdout.borrow_mut().push(line.to_string());
    }

    fn write_stderr(&mut self, _line: &str) {}
}

fn new_runtime() -> (Runtime, Rc<RefCell<Vec<String>>>) {
    let mut rt = Runtime::new();
    let stdout = Rc::new(RefCell::new(Vec::new()));
    rt.set_console_sink(Box::new(CaptureSink {
        stdout: Rc::clone(&stdout),
    }));
    rt.define_global("__record", 1, |ctx: &mut Ctx, _this, args| {
        let s = ctx
            .coerce_string(args.first().unwrap_or(&Value::Undefined))?
            .to_string();
        if let Some(state) = ctx.op_state().get_mut::<zia_core::ConsoleState>() {
            state.write_stdout(&s);
        }
        Ok(Value::Undefined)
    });
    rt.define_global("__resolveAfter", 2, |ctx: &mut Ctx, _this, args| {
        let ms = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))?;
        let val = ctx
            .coerce_string(args.get(1).unwrap_or(&Value::Undefined))?
            .to_string();
        let (id, promise) = create_deferred(ctx)?;
        settle_promise_after(
            ctx,
            id,
            Duration::from_millis(ms.max(0.0) as u64),
            Ok(HostValue::Str(val)),
        );
        Ok(promise)
    });
    rt.define_global("__rejectAfter", 2, |ctx: &mut Ctx, _this, args| {
        let ms = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))?;
        let err = ctx
            .coerce_string(args.get(1).unwrap_or(&Value::Undefined))?
            .to_string();
        let (id, promise) = create_deferred(ctx)?;
        settle_promise_after(ctx, id, Duration::from_millis(ms.max(0.0) as u64), Err(err));
        Ok(promise)
    });
    (rt, stdout)
}

#[test]
fn sync_script_does_not_initialize_io_runtime() {
    let (mut rt, _) = new_runtime();
    let result = rt.eval_script("21 * 2").expect("sync script should pass");
    assert_eq!(result, "42");
    assert!(
        !rt.has_initialized_io_loop(),
        "pure sync scripts must not eagerly initialize compio"
    );
}

#[test]
fn promise_table_resolves_value_via_compio_loop() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        __record("start");
        __resolveAfter(10, "resolved-ok").then((v) => __record(v));
        __record("end");
        "#,
    )
    .expect("script should succeed");

    assert!(rt.has_initialized_io_loop());
    assert_eq!(*out.borrow(), vec!["start", "end", "resolved-ok"]);
}

#[test]
fn promise_table_rejects_with_error_and_can_be_caught() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        __rejectAfter(10, "disk offline").catch((e) => __record("caught:" + e.message));
        "#,
    )
    .expect("caught rejection should succeed");

    assert_eq!(*out.borrow(), vec!["caught:disk offline"]);
}

#[test]
fn promise_table_unhandled_rejection_fails_eval_script() {
    let (mut rt, _) = new_runtime();
    let err = rt
        .eval_script(r#"__rejectAfter(5, "async boom");"#)
        .expect_err("unhandled async rejection must fail");

    match err {
        RuntimeError::UnhandledRejection { messages } => {
            assert_eq!(messages.len(), 1);
            assert!(
                messages[0].contains("async boom"),
                "unexpected message: {}",
                messages[0]
            );
        }
        other => panic!("expected UnhandledRejection, got {other:?}"),
    }
}

#[test]
fn multiple_promises_settle_in_completion_order() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        __resolveAfter(40, "slow").then((v) => __record(v));
        __resolveAfter(5, "fast").then((v) => __record(v));
        "#,
    )
    .expect("script should succeed");

    assert_eq!(*out.borrow(), vec!["fast", "slow"]);
}

#[test]
fn promise_ids_are_monotonic_and_never_reused() {
    let mut rt = Runtime::new();
    let mut ids = Vec::new();
    rt.define_global("__id", 0, |ctx: &mut Ctx, _this, _args| {
        let (id, _promise) = create_deferred(ctx)?;
        Ok(Value::Num(id as f64))
    });
    for _ in 0..3 {
        let id_str = rt.eval_script("__id()").expect("should return id");
        ids.push(id_str.parse::<u64>().expect("numeric id"));
    }
    assert!(ids[0] < ids[1] && ids[1] < ids[2], "ids: {ids:?}");
}

#[test]
fn http_reply_slot_reset_clears_stale_response() {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};
    use zia_core::event_loop::HttpReplySlot;
    use zia_core::HttpResponse;

    let slot = HttpReplySlot::default();
    slot.send(HttpResponse {
        status: 200,
        status_text: String::new(),
        headers: vec![],
        body: b"stale".to_vec(),
    });
    slot.reset();

    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut fut = pin!(slot.wait());
    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));

    slot.send(HttpResponse {
        status: 201,
        status_text: String::new(),
        headers: vec![],
        body: b"fresh".to_vec(),
    });
    match fut.as_mut().poll(&mut cx) {
        Poll::Ready(resp) => {
            assert_eq!(resp.status, 201);
            assert_eq!(resp.body, b"fresh");
        }
        Poll::Pending => panic!("expected fresh response after send"),
    }
}
