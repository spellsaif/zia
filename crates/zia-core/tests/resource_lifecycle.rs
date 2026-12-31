use zia_core::{
    cancel_fetch, create_deferred, spawn_fetch_http, Ctx, PromiseTable, Runtime, Value,
};

fn queue_cancelled_fetch(ctx: &mut Ctx, _this: Value, _args: &[Value]) -> Result<Value, Value> {
    let (id, promise) = create_deferred(ctx)?;
    spawn_fetch_http(
        ctx,
        id,
        "127.0.0.1:1"
            .parse::<std::net::SocketAddr>()
            .expect("loopback address"),
        "POST".to_string(),
        "/".to_string(),
        "127.0.0.1:1".to_string(),
        Vec::new(),
        vec![0; 4096],
        None,
    );
    assert!(cancel_fetch(ctx, id));
    assert!(!cancel_fetch(ctx, id));
    Ok(promise)
}

#[test]
fn cancelled_fetch_accounts_payload_until_completion() {
    let mut runtime = Runtime::new();
    runtime.define_global("queueCancelledFetch", 0, queue_cancelled_fetch);
    runtime
        .eval_bootstrap("globalThis.settled = 0; queueCancelledFetch().catch(() => settled++);")
        .expect("queue operation");
    assert_eq!(runtime.memory_snapshot().io_buffer_bytes, 4096);
    assert_eq!(runtime.eval_script("0").expect("drain"), "0");
    assert_eq!(runtime.memory_snapshot().io_buffer_bytes, 0);
    assert_eq!(runtime.eval_script("settled").expect("settlement"), "1");
}

#[test]
fn promise_entries_are_taken_once() {
    let mut table = PromiseTable::new(Value::Undefined);
    let id = table.insert(Value::Undefined, Value::Undefined);
    assert!(table.take(id).is_some());
    assert!(table.take(id).is_none());
    assert!(table.is_empty());
}
