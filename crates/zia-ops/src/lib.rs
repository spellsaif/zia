//! Host APIs exposed to JavaScript (`console`, timers, `Zia.*`, networking).
//!
//! Enforces `#![forbid(unsafe_code)]` per the Zia PRD memory-safety requirement.

#![forbid(unsafe_code)]

use zia_core::{ConsoleState, Ctx, Runtime, Value};

/// Installs Phase 1 core globals (`console.log/warn/error` and `queueMicrotask`).
pub fn install_core(rt: &mut Runtime) {
    rt.define_namespace(
        "console",
        &[
            ("log", 0, console_log),
            ("warn", 0, console_warn),
            ("error", 0, console_error),
        ],
    );
    rt.define_global("queueMicrotask", 1, queue_microtask);
}

/// Phase 1 coercion: convert all JS arguments to plain Rust text before borrowing host state.
fn format_args(ctx: &mut Ctx, args: &[Value]) -> Result<String, Value> {
    let mut out = String::new();
    for (idx, arg) in args.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let text = ctx.coerce_string(arg)?;
        out.push_str(&text);
    }
    Ok(out)
}

fn console_log(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let line = format_args(ctx, args)?;
    if let Some(state) = ctx.op_state().get_mut::<ConsoleState>() {
        state.write_stdout(&line);
    }
    Ok(Value::Undefined)
}

fn console_warn(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let line = format_args(ctx, args)?;
    if let Some(state) = ctx.op_state().get_mut::<ConsoleState>() {
        state.write_stderr(&line);
    }
    Ok(Value::Undefined)
}

fn console_error(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let line = format_args(ctx, args)?;
    if let Some(state) = ctx.op_state().get_mut::<ConsoleState>() {
        state.write_stderr(&line);
    }
    Ok(Value::Undefined)
}

fn queue_microtask(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let callback = args.first().cloned().unwrap_or(Value::Undefined);
    if !callback.is_callable() {
        return Err(ctx.make_error("TypeError", "queueMicrotask callback must be a function"));
    }
    ctx.enqueue_microtask_for_host(callback, Value::Undefined);
    Ok(Value::Undefined)
}
