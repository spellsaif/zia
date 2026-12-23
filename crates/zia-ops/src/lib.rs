//! Host APIs exposed to JavaScript (`console`, timers, `Zia.*`, networking).
//!
//! Enforces `#![forbid(unsafe_code)]` per the Zia PRD memory-safety requirement.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::time::Duration;

use zia_core::{
    cancel_timer, create_deferred, schedule_timer, spawn_read_file, spawn_read_text_file,
    spawn_stat, spawn_write_file, ConsoleState, Ctx, Permissions, Runtime, TimerId, Value,
};

/// Upper bound for timer delays so floating-point extremes never panic `Duration`.
const MAX_TIMER_DELAY_MS: f64 = u32::MAX as f64;

/// Installs Phase 1–2 core globals (`console.*`, `queueMicrotask`, timers, and `Zia.*` fs ops).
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
    rt.define_global("setTimeout", 2, set_timeout);
    rt.define_global("setInterval", 2, set_interval);
    rt.define_global("clearTimeout", 1, clear_timer);
    rt.define_global("clearInterval", 1, clear_timer);
    rt.define_namespace(
        "Zia",
        &[
            ("readFile", 1, zia_read_file),
            ("readTextFile", 1, zia_read_text_file),
            ("writeFile", 2, zia_write_file),
            ("stat", 1, zia_stat),
        ],
    );
    rt.define_global("__ziaUrlParse", 2, zia_url_parse);
    rt.define_global("__ziaUtf8Encode", 1, zia_utf8_encode);
    rt.define_global("__ziaUtf8Decode", 1, zia_utf8_decode);
    rt.eval_bootstrap(include_str!("web_http.js"))
        .expect("web_http.js bootstrap must execute cleanly");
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

fn coerce_delay(ctx: &mut Ctx, arg: Option<&Value>) -> Result<Duration, Value> {
    let raw = match arg {
        Some(v) => ctx.coerce_number(v)?,
        None => 0.0,
    };
    let ms = if !raw.is_finite() || raw <= 0.0 {
        0.0
    } else {
        raw.min(MAX_TIMER_DELAY_MS)
    };
    Ok(Duration::from_millis(ms as u64))
}

fn install_timer(ctx: &mut Ctx, args: &[Value], repeat: bool, name: &str) -> Result<Value, Value> {
    // Phase 1 (JS world): validate callback and coerce delay before touching EventLoopState.
    let callback = args.first().cloned().unwrap_or(Value::Undefined);
    if !callback.is_callable() {
        return Err(ctx.make_error("TypeError", format!("{name} callback must be a function")));
    }
    let delay = coerce_delay(ctx, args.get(1))?;
    let extra_args = if args.len() > 2 {
        args[2..].to_vec()
    } else {
        Vec::new()
    };

    // Phase 2 (pure Rust): register timer and queue sleep command.
    let id = schedule_timer(
        ctx,
        callback,
        extra_args,
        delay,
        if repeat { Some(delay) } else { None },
    );
    Ok(Value::Num(id as f64))
}

fn set_timeout(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    install_timer(ctx, args, false, "setTimeout")
}

fn set_interval(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    install_timer(ctx, args, true, "setInterval")
}

fn clear_timer(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let Some(raw) = args.first() else {
        return Ok(Value::Undefined);
    };
    let num = ctx.coerce_number(raw)?;
    if num.is_finite() && num >= 1.0 && num <= (u64::MAX as f64) {
        let id = num as TimerId;
        cancel_timer(ctx, id);
    }
    Ok(Value::Undefined)
}

/// Phase 1 (JS world): coerce a path argument into an owned `PathBuf` before any OS work.
fn coerce_path(ctx: &mut Ctx, arg: Option<&Value>, op_name: &str) -> Result<PathBuf, Value> {
    let Some(raw) = arg else {
        return Err(ctx.make_error("TypeError", format!("{op_name} requires a path argument")));
    };
    let path = ctx.coerce_string(raw)?;
    Ok(PathBuf::from(path.as_ref()))
}

/// Phase 1 (JS world): copy `TypedArray` bytes or coerce text into an owned `Vec<u8>`
/// so subsequent JS mutations cannot affect the in-flight kernel write buffer.
fn coerce_bytes(ctx: &mut Ctx, arg: Option<&Value>, op_name: &str) -> Result<Vec<u8>, Value> {
    let Some(raw) = arg else {
        return Err(ctx.make_error("TypeError", format!("{op_name} requires a data argument")));
    };
    if let Some(bytes) = ctx.uint8array_bytes(raw) {
        return Ok(bytes.into_owned());
    }
    if let Some(bytes) = ctx.typed_array_bytes(raw) {
        return Ok(bytes);
    }
    let text = ctx.coerce_string(raw)?;
    Ok(text.as_bytes().to_vec())
}

fn check_read_perm(ctx: &mut Ctx, path: &std::path::Path) -> Result<(), Value> {
    let result = ctx
        .op_state()
        .get::<Permissions>()
        .map(|perms| perms.check_read(path))
        .unwrap_or(Ok(()));
    result.map_err(|denied| ctx.make_error("Error", denied.to_string()))
}

fn check_write_perm(ctx: &mut Ctx, path: &std::path::Path) -> Result<(), Value> {
    let result = ctx
        .op_state()
        .get::<Permissions>()
        .map(|perms| perms.check_write(path))
        .unwrap_or(Ok(()));
    result.map_err(|denied| ctx.make_error("Error", denied.to_string()))
}

fn zia_read_file(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let path = coerce_path(ctx, args.first(), "Zia.readFile")?;
    check_read_perm(ctx, &path)?;
    let (id, promise) = create_deferred(ctx)?;
    spawn_read_file(ctx, id, path);
    Ok(promise)
}

fn zia_read_text_file(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let path = coerce_path(ctx, args.first(), "Zia.readTextFile")?;
    check_read_perm(ctx, &path)?;
    let (id, promise) = create_deferred(ctx)?;
    spawn_read_text_file(ctx, id, path);
    Ok(promise)
}

fn zia_write_file(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let path = coerce_path(ctx, args.first(), "Zia.writeFile")?;
    let data = coerce_bytes(ctx, args.get(1), "Zia.writeFile")?;
    check_write_perm(ctx, &path)?;
    let (id, promise) = create_deferred(ctx)?;
    spawn_write_file(ctx, id, path, data);
    Ok(promise)
}

fn zia_stat(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let path = coerce_path(ctx, args.first(), "Zia.stat")?;
    check_read_perm(ctx, &path)?;
    let (id, promise) = create_deferred(ctx)?;
    spawn_stat(ctx, id, path);
    Ok(promise)
}

fn zia_url_parse(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let input = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    let parsed = match args.get(1) {
        Some(base_val) => {
            let base_str = ctx.coerce_string(base_val)?;
            let base = url::Url::parse(&base_str).map_err(|_| {
                ctx.make_error("TypeError", format!("Invalid base URL: {base_str}"))
            })?;
            base.join(&input)
                .map_err(|_| ctx.make_error("TypeError", format!("Invalid URL: {input}")))?
        }
        None => url::Url::parse(&input)
            .map_err(|_| ctx.make_error("TypeError", format!("Invalid URL: {input}")))?,
    };

    let host = match parsed.port() {
        Some(port) => format!("{}:{port}", parsed.host_str().unwrap_or("")),
        None => parsed.host_str().unwrap_or("").to_string(),
    };
    let port = parsed.port().map(|p| p.to_string()).unwrap_or_default();
    let search = parsed
        .query()
        .filter(|q| !q.is_empty())
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let hash = parsed
        .fragment()
        .filter(|f| !f.is_empty())
        .map(|f| format!("#{f}"))
        .unwrap_or_default();
    let origin = parsed.origin().ascii_serialization();

    let obj = Value::Obj(ctx.new_object());
    for (k, v) in [
        ("href", parsed.as_str().to_string()),
        ("origin", origin),
        ("protocol", format!("{}:", parsed.scheme())),
        ("username", parsed.username().to_string()),
        ("password", parsed.password().unwrap_or("").to_string()),
        ("host", host),
        ("hostname", parsed.host_str().unwrap_or("").to_string()),
        ("port", port),
        ("pathname", parsed.path().to_string()),
        ("search", search),
        ("hash", hash),
    ] {
        ctx.member_set(&obj, k, Value::Str(v.into()))?;
    }
    Ok(obj)
}

fn zia_utf8_encode(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let text = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    ctx.make_uint8array(text.as_bytes())
}

fn zia_utf8_decode(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let Some(raw) = args.first() else {
        return Ok(Value::Str("".into()));
    };
    let bytes = if let Some(b) = ctx.uint8array_bytes(raw) {
        b.into_owned()
    } else if let Some(b) = ctx.typed_array_bytes(raw) {
        b
    } else {
        return Err(ctx.make_error("TypeError", "TextDecoder.decode requires a TypedArray"));
    };
    let decoded = String::from_utf8_lossy(&bytes).into_owned();
    Ok(Value::Str(decoded.into()))
}
