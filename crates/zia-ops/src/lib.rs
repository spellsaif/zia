//! Host APIs exposed to JavaScript (`console`, timers, `Zia.*`, networking).
//!
//! Enforces `#![forbid(unsafe_code)]` per the Zia PRD memory-safety requirement.

#![forbid(unsafe_code)]

use std::net::ToSocketAddrs;
use std::path::PathBuf;
use std::time::Duration;

use zia_core::{
    aes_gcm_decrypt, aes_gcm_encrypt, asym_sign, asym_verify, bind_reuseport_listener,
    cancel_fetch, cancel_timer, close_fetch_body, close_http_server, connect_ws_client,
    create_deferred, digest_bytes, fetch_read_chunk, fill_random_bytes, generate_asym_key,
    hkdf_derive_bits, hmac_sign, hmac_verify, import_asym_key, load_tls_acceptor_from_paths,
    normalize_tls_domain, pbkdf2_derive_bits, reply_http_request, reply_http_stream_abort,
    reply_http_stream_chunk, reply_http_stream_close, reply_http_stream_start, schedule_timer,
    spawn_fetch_stream, spawn_read_file, spawn_read_text_file, spawn_stat, spawn_write_file,
    start_http_server, take_http_request_headers, upgrade_http_to_ws, ws_buffered_amount, ws_close,
    ws_send_binary, ws_send_text, ConsoleState, Ctx, HttpRequestId, HttpResponse, MonotonicClock,
    Permissions, PromiseId, Runtime, ServerId, SharedKv, TimerId, Value, WorkerInfo, WsId,
};

/// Upper bound for timer delays so floating-point extremes never panic `Duration`.
const MAX_TIMER_DELAY_MS: f64 = u32::MAX as f64;

macro_rules! eval_snap {
    ($rt:expr, $name:literal) => {{
        static SNAP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".snap"));
        const INDEX: zia_core::EmbeddedIndex =
            include!(concat!(env!("OUT_DIR"), "/", $name, "_index.rs"));
        $rt.eval_embedded_bootstrap(SNAP, INDEX).expect(concat!(
            $name,
            ".js bootstrap snapshot must execute cleanly"
        ));
    }};
}

macro_rules! eval_snap_value {
    ($rt:expr, $name:literal) => {{
        static SNAP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".snap"));
        const INDEX: zia_core::EmbeddedIndex =
            include!(concat!(env!("OUT_DIR"), "/", $name, "_index.rs"));
        $rt.eval_embedded_bootstrap_value(SNAP, INDEX)
            .expect(concat!(
                $name,
                ".js bootstrap snapshot must execute cleanly"
            ))
    }};
}

/// Installs Phase 1–3 core globals (`console.*`, timers, `Zia.*`, Web HTTP, `Zia.serve`).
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
    eval_snap!(rt, "abort");
    eval_snap!(rt, "streams");
    eval_snap!(rt, "form_data");
    rt.define_global("__ziaUrlParse", 2, zia_url_parse);
    rt.define_global("__ziaUtf8Encode", 1, zia_utf8_encode);
    rt.define_global("__ziaUtf8Decode", 3, zia_utf8_decode);
    rt.define_global("__ziaHttpRequestHeaders", 1, zia_http_request_headers);
    eval_snap!(rt, "web_http");

    rt.define_global("__ziaWsUpgrade", 2, zia_ws_upgrade);
    rt.define_global("__ziaWsConnect", 1, zia_ws_connect);
    rt.define_global("__ziaWsSendText", 2, zia_ws_send_text);
    rt.define_global("__ziaWsSendBinary", 2, zia_ws_send_binary);
    rt.define_global("__ziaWsClose", 3, zia_ws_close);
    rt.define_global("__ziaWsBufferedAmount", 1, zia_ws_buffered_amount);
    let ws_dispatcher = eval_snap_value!(rt, "ws");
    rt.set_ws_dispatcher(ws_dispatcher);

    rt.define_global("__ziaHttpStart", 5, zia_http_start);
    rt.define_global("__ziaHttpClose", 1, zia_http_close);
    rt.define_global("__ziaHttpReply", 5, zia_http_reply);
    rt.define_global("__ziaHttpFail", 2, zia_http_fail);
    rt.define_global("__ziaHttpStreamStart", 4, zia_http_stream_start);
    rt.define_global("__ziaHttpStreamChunk", 2, zia_http_stream_chunk);
    rt.define_global("__ziaHttpStreamClose", 1, zia_http_stream_close);
    rt.define_global("__ziaHttpStreamAbort", 1, zia_http_stream_abort);
    let dispatcher = eval_snap_value!(rt, "serve");
    rt.set_http_dispatcher(dispatcher);

    rt.define_global("__ziaFetchStream", 4, zia_fetch_stream);
    rt.define_global("__ziaFetchReadChunk", 1, zia_fetch_read_chunk);
    rt.define_global("__ziaFetchClose", 1, zia_fetch_close);
    rt.define_global("__ziaFetchCancel", 1, zia_fetch_cancel);
    eval_snap!(rt, "fetch");

    rt.define_global("__ziaWorkerInfo", 0, zia_worker_info);
    rt.define_global("__ziaKvGet", 1, zia_kv_get);
    rt.define_global("__ziaKvSet", 3, zia_kv_set);
    rt.define_global("__ziaKvDelete", 1, zia_kv_delete);
    rt.define_global("__ziaKvHas", 1, zia_kv_has);
    rt.define_global("__ziaKvClear", 0, zia_kv_clear);
    rt.define_global("__ziaKvIncr", 2, zia_kv_incr);
    rt.eval_bootstrap(
        r#"(() => {
            const info = globalThis.__ziaWorkerInfo();
            const kvGet = globalThis.__ziaKvGet;
            const kvSet = globalThis.__ziaKvSet;
            const kvDelete = globalThis.__ziaKvDelete;
            const kvHas = globalThis.__ziaKvHas;
            const kvClear = globalThis.__ziaKvClear;
            const kvIncr = globalThis.__ziaKvIncr;
            delete globalThis.__ziaWorkerInfo;
            delete globalThis.__ziaKvGet;
            delete globalThis.__ziaKvSet;
            delete globalThis.__ziaKvDelete;
            delete globalThis.__ziaKvHas;
            delete globalThis.__ziaKvClear;
            delete globalThis.__ziaKvIncr;
            globalThis.Zia.workerId = info.id;
            globalThis.Zia.workerCount = info.count;
            globalThis.Zia.kv = {
                get: (key) => kvGet(key),
                set: (key, value, opts) => kvSet(key, value, opts),
                delete: (key) => kvDelete(key),
                has: (key) => kvHas(key),
                clear: () => kvClear(),
                incr: (key, delta = 1) => kvIncr(key, delta),
            };
        })();"#,
    )
    .expect("worker/kv bootstrap must execute cleanly");

    rt.define_global("__ziaEnvGet", 1, zia_env_get);
    rt.define_global("__ziaEnvHas", 1, zia_env_has);
    rt.define_global("__ziaEnvToObject", 0, zia_env_to_object);
    rt.eval_bootstrap(
        r#"(() => {
            const envGet = globalThis.__ziaEnvGet;
            const envHas = globalThis.__ziaEnvHas;
            const envToObject = globalThis.__ziaEnvToObject;
            delete globalThis.__ziaEnvGet;
            delete globalThis.__ziaEnvHas;
            delete globalThis.__ziaEnvToObject;
            globalThis.Zia.env = {
                get: (key) => envGet(key),
                has: (key) => envHas(key),
                toObject: () => envToObject(),
            };
        })();"#,
    )
    .expect("env bootstrap must execute cleanly");

    rt.define_global("__ziaRandomBytes", 1, zia_crypto_random_bytes);
    eval_snap!(rt, "crypto");

    rt.define_global("__ziaPerfNow", 0, zia_performance_now);
    rt.define_global("__ziaSubtleDigest", 2, zia_subtle_digest);
    rt.define_global("__ziaHmacSign", 3, zia_hmac_sign);
    rt.define_global("__ziaHmacVerify", 4, zia_hmac_verify);
    rt.define_global("__ziaAsymGenerateKey", 2, zia_asym_generate_key);
    rt.define_global("__ziaAsymImportKey", 5, zia_asym_import_key);
    rt.define_global("__ziaAsymSign", 7, zia_asym_sign);
    rt.define_global("__ziaAsymVerify", 6, zia_asym_verify);
    rt.define_global("__ziaAesGcmEncrypt", 4, zia_aes_gcm_encrypt);
    rt.define_global("__ziaAesGcmDecrypt", 4, zia_aes_gcm_decrypt);
    rt.define_global("__ziaHkdfDeriveBits", 5, zia_hkdf_derive_bits);
    rt.define_global("__ziaPbkdf2DeriveBits", 5, zia_pbkdf2_derive_bits);
    eval_snap!(rt, "web_apis");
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

    Ok(ctx.make_array(vec![
        Value::Str(parsed.as_str().into()),
        Value::Str(origin.into()),
        Value::Str(format!("{}:", parsed.scheme()).into()),
        Value::Str(parsed.username().into()),
        Value::Str(parsed.password().unwrap_or("").into()),
        Value::Str(host.into()),
        Value::Str(parsed.host_str().unwrap_or("").into()),
        Value::Str(port.into()),
        Value::Str(parsed.path().into()),
        Value::Str(search.into()),
        Value::Str(hash.into()),
    ]))
}

fn zia_utf8_encode(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let text = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    ctx.make_uint8array_fast(zia_core::engine_to_scalar_string(&text).as_bytes())
}

fn decode_utf8(bytes: &[u8], fatal: bool, strip_bom: bool) -> Result<Value, std::str::Utf8Error> {
    let bytes = if strip_bom {
        bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)
    } else {
        bytes
    };
    let text = if fatal {
        std::borrow::Cow::Borrowed(std::str::from_utf8(bytes)?)
    } else {
        String::from_utf8_lossy(bytes)
    };
    // Match the engine's scalar-string boundary for reserved plane-16 values.
    if text.as_bytes().contains(&0xf4) {
        Ok(Value::Str(
            zia_core::scalar_to_engine_string(text.into_owned()).into(),
        ))
    } else {
        Ok(Value::Str(text.as_ref().into()))
    }
}

fn zia_utf8_decode(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let Some(raw) = args.first() else {
        return Ok(Value::Str("".into()));
    };
    let fatal = matches!(args.get(1), Some(Value::Bool(true)));
    let strip_bom = matches!(args.get(2), Some(Value::Bool(true)));
    // No host state mutation or JS execution while borrowing the view.
    let decoded = if let Some(bytes) = ctx.uint8array_bytes(raw) {
        decode_utf8(&bytes, fatal, strip_bom)
    } else if let Some(bytes) = ctx.typed_array_bytes(raw) {
        decode_utf8(&bytes, fatal, strip_bom)
    } else {
        return Err(ctx.make_error("TypeError", "TextDecoder.decode requires a TypedArray"));
    };
    decoded.map_err(|_| ctx.make_error("TypeError", "Invalid UTF-8 sequence"))
}

fn check_net_perm(ctx: &mut Ctx, host: &str, port: u16) -> Result<(), Value> {
    let host_port = format!("{host}:{port}");
    let result = ctx
        .op_state()
        .get::<Permissions>()
        .map(|perms| {
            perms
                .check_net(&host_port)
                .or_else(|_| perms.check_net(host))
        })
        .unwrap_or(Ok(()));
    result.map_err(|denied| ctx.make_error("Error", denied.to_string()))
}

fn zia_http_start(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let hostname = ctx
        .coerce_string(args.first().unwrap_or(&Value::Str("127.0.0.1".into())))?
        .to_string();
    let port_num = ctx.coerce_number(args.get(1).unwrap_or(&Value::Num(8000.0)))?;
    let port = port_num as u16;
    let handler = args.get(2).cloned().unwrap_or(Value::Undefined);
    if !handler.is_callable() {
        return Err(ctx.make_error("TypeError", "Zia.serve requires a handler function"));
    }

    let cert_arg = args
        .get(3)
        .filter(|v| !matches!(v, Value::Undefined | Value::Null));
    let key_arg = args
        .get(4)
        .filter(|v| !matches!(v, Value::Undefined | Value::Null));
    let tls_acceptor = match (cert_arg, key_arg) {
        (Some(cert_val), Some(key_val)) => {
            let cert_path = PathBuf::from(ctx.coerce_string(cert_val)?.as_ref());
            let key_path = PathBuf::from(ctx.coerce_string(key_val)?.as_ref());
            check_read_perm(ctx, &cert_path)?;
            check_read_perm(ctx, &key_path)?;
            let acceptor = load_tls_acceptor_from_paths(&cert_path, &key_path)
                .map_err(|err| ctx.make_error("Error", err))?;
            Some(acceptor)
        }
        (None, None) => None,
        _ => {
            return Err(ctx.make_error("TypeError", "Zia.serve TLS requires both cert and key"));
        }
    };

    check_net_perm(ctx, &hostname, port)?;

    let addr = format!("{hostname}:{port}")
        .to_socket_addrs()
        .map_err(|err| ctx.make_error("Error", format!("invalid bind address: {err}")))?
        .next()
        .ok_or_else(|| ctx.make_error("Error", format!("could not resolve {hostname}:{port}")))?;

    let listener = bind_reuseport_listener(addr)
        .map_err(|err| ctx.make_error("Error", format!("failed to bind {addr}: {err}")))?;
    let bound = listener
        .local_addr()
        .map_err(|err| ctx.make_error("Error", format!("failed to read local address: {err}")))?;
    let scheme = if tls_acceptor.is_some() {
        "https"
    } else {
        "http"
    };
    let base_url = format!("{scheme}://{hostname}:{}", bound.port());
    let server_id = start_http_server(ctx, base_url, handler, listener, tls_acceptor);

    let info = Value::Obj(ctx.new_object());
    ctx.member_set(&info, "id", Value::Num(server_id as f64))?;
    ctx.member_set(&info, "hostname", Value::Str(hostname.into()))?;
    ctx.member_set(&info, "port", Value::Num(bound.port() as f64))?;
    Ok(info)
}

fn zia_http_close(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    if let Some(raw) = args.first() {
        let num = ctx.coerce_number(raw)?;
        if num.is_finite() && num >= 1.0 && num <= (u64::MAX as f64) {
            close_http_server(ctx, num as ServerId);
        }
    }
    Ok(Value::Undefined)
}

fn extract_flat_headers(ctx: &mut Ctx, arg: Option<&Value>) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    if let Some(header_arr) = arg {
        if !matches!(header_arr, Value::Null | Value::Undefined) {
            let len = ctx
                .member_get(header_arr, "length")
                .ok()
                .and_then(|v| match v {
                    Value::Num(n) => Some(n),
                    other => ctx.coerce_number(&other).ok(),
                })
                .unwrap_or(0.0) as usize;
            if len >= 2 {
                headers.reserve(len / 2);
                let mut i = 0;
                while i + 1 < len {
                    if let (Ok(k), Ok(v)) = (
                        ctx.member_get_index(header_arr, i),
                        ctx.member_get_index(header_arr, i + 1),
                    ) {
                        let ks = match k {
                            Value::Str(s) => Ok(s.to_string()),
                            other => ctx.coerce_string(&other).map(|s| s.to_string()),
                        };
                        let vs = match v {
                            Value::Str(s) => Ok(s.to_string()),
                            other => ctx.coerce_string(&other).map(|s| s.to_string()),
                        };
                        if let (Ok(k), Ok(v)) = (ks, vs) {
                            headers.push((k, v));
                        }
                    }
                    i += 2;
                }
            }
        }
    }
    headers
}

fn zia_http_reply(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let request_id = match args.first() {
        Some(Value::Num(n)) => *n as HttpRequestId,
        Some(v) => ctx.coerce_number(v)? as HttpRequestId,
        None => 0,
    };
    let status = match args.get(1) {
        Some(Value::Num(n)) => *n as u16,
        Some(v) => ctx.coerce_number(v)? as u16,
        None => 200,
    };
    let status_text = match args.get(2) {
        Some(Value::Str(s)) => {
            if s.is_empty() {
                String::new()
            } else {
                s.to_string()
            }
        }
        Some(v) => ctx.coerce_string(v)?.to_string(),
        None => String::new(),
    };

    let headers = extract_flat_headers(ctx, args.get(3));

    let body = match args.get(4) {
        Some(Value::Str(s)) => s.as_bytes().to_vec(),
        Some(Value::Null | Value::Undefined) | None => Vec::new(),
        Some(v) => {
            if let Some(bytes) = ctx.uint8array_bytes(v) {
                bytes.into_owned()
            } else {
                ctx.typed_array_bytes(v).unwrap_or_default()
            }
        }
    };

    reply_http_request(
        ctx,
        request_id,
        HttpResponse {
            status,
            status_text,
            headers,
            body,
        },
    );
    Ok(Value::Undefined)
}

fn zia_http_stream_start(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let request_id = match args.first() {
        Some(Value::Num(n)) => *n as HttpRequestId,
        Some(v) => ctx.coerce_number(v)? as HttpRequestId,
        None => 0,
    };
    let status = match args.get(1) {
        Some(Value::Num(n)) => *n as u16,
        Some(v) => ctx.coerce_number(v)? as u16,
        None => 200,
    };
    let status_text = match args.get(2) {
        Some(Value::Str(s)) => s.to_string(),
        Some(v) => ctx.coerce_string(v)?.to_string(),
        None => String::new(),
    };
    let headers = extract_flat_headers(ctx, args.get(3));
    Ok(Value::Bool(reply_http_stream_start(
        ctx,
        request_id,
        status,
        status_text,
        headers,
    )))
}

fn zia_http_stream_chunk(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let request_id = match args.first() {
        Some(Value::Num(n)) => *n as HttpRequestId,
        Some(v) => ctx.coerce_number(v)? as HttpRequestId,
        None => 0,
    };
    let chunk = match args.get(1) {
        Some(Value::Str(s)) => s.as_bytes().to_vec(),
        Some(Value::Null | Value::Undefined) | None => Vec::new(),
        Some(v) => {
            if let Some(bytes) = ctx.uint8array_bytes(v) {
                bytes.into_owned()
            } else {
                ctx.typed_array_bytes(v).unwrap_or_default()
            }
        }
    };
    reply_http_stream_chunk(ctx, request_id, chunk)
}

fn zia_http_stream_close(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let request_id = match args.first() {
        Some(Value::Num(n)) => *n as HttpRequestId,
        Some(v) => ctx.coerce_number(v)? as HttpRequestId,
        None => 0,
    };
    reply_http_stream_close(ctx, request_id);
    Ok(Value::Undefined)
}

fn zia_http_stream_abort(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let request_id = match args.first() {
        Some(Value::Num(n)) => *n as HttpRequestId,
        Some(v) => ctx.coerce_number(v)? as HttpRequestId,
        None => 0,
    };
    reply_http_stream_abort(ctx, request_id);
    Ok(Value::Undefined)
}

fn zia_http_request_headers(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let request_id = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))? as HttpRequestId;
    let Some(headers) = take_http_request_headers(ctx, request_id) else {
        return Ok(Value::Null);
    };
    let mut items = Vec::with_capacity(headers.len() * 2);
    for (k, v) in headers {
        items.push(Value::Str(k.into()));
        items.push(Value::Str(v.into()));
    }
    Ok(ctx.make_array(items))
}

fn zia_http_fail(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let request_id = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))? as HttpRequestId;
    let message = ctx
        .coerce_string(
            args.get(1)
                .unwrap_or(&Value::Str("Internal Server Error".into())),
        )?
        .to_string();
    reply_http_request(ctx, request_id, HttpResponse::internal_error(message));
    Ok(Value::Undefined)
}

fn zia_fetch_stream(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    // Phase 1 (JS world): coerce URL, method, headers, and owned body bytes.
    let raw_url = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    let parsed = url::Url::parse(&raw_url)
        .map_err(|_| ctx.make_error("TypeError", format!("Invalid URL: {raw_url}")))?;

    let use_tls = match parsed.scheme() {
        "http" => false,
        "https" => true,
        other => {
            return Err(ctx.make_error("TypeError", format!("Unsupported URL scheme: {other}:")));
        }
    };

    let host = parsed
        .host_str()
        .ok_or_else(|| ctx.make_error("TypeError", format!("URL missing host: {raw_url}")))?
        .to_string();
    let tls_domain = if use_tls {
        Some(normalize_tls_domain(&host).map_err(|err| ctx.make_error("TypeError", err))?)
    } else {
        None
    };
    let default_port = if use_tls { 443 } else { 80 };
    let port = parsed.port_or_known_default().unwrap_or(default_port);
    let host_header = match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let target = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_string(),
    };

    let method = ctx
        .coerce_string(args.get(1).unwrap_or(&Value::Str("GET".into())))?
        .to_string()
        .to_ascii_uppercase();

    let mut headers = Vec::new();
    if let Some(header_arr) = args.get(2) {
        let len = ctx
            .member_get(header_arr, "length")
            .ok()
            .and_then(|v| ctx.coerce_number(&v).ok())
            .unwrap_or(0.0) as usize;
        for i in 0..len {
            if let Ok(pair) = ctx.member_get_index(header_arr, i) {
                if let (Ok(k), Ok(v)) = (
                    ctx.member_get_index(&pair, 0),
                    ctx.member_get_index(&pair, 1),
                ) {
                    if let (Ok(ks), Ok(vs)) = (ctx.coerce_string(&k), ctx.coerce_string(&v)) {
                        headers.push((ks.to_string(), vs.to_string()));
                    }
                }
            }
        }
    }

    let body = match args.get(3) {
        Some(v) => {
            if let Some(bytes) = ctx.uint8array_bytes(v) {
                bytes.into_owned()
            } else {
                ctx.typed_array_bytes(v).unwrap_or_default()
            }
        }
        None => Vec::new(),
    };

    // Enforce sandbox permission BEFORE DNS resolution so denied hosts leak zero queries.
    check_net_perm(ctx, &host, port)?;

    // Preserve the authority as owned Rust data; Compio resolves it in the I/O task.
    let addr = format!("{host}:{port}");

    let (id, promise) = create_deferred(ctx)?;
    spawn_fetch_stream(
        ctx,
        id,
        addr,
        method,
        target,
        host_header,
        headers,
        body,
        tls_domain,
    );
    Ok(ctx.make_array(vec![Value::Num(id as f64), promise]))
}

fn zia_fetch_read_chunk(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let raw_id = args
        .first()
        .map(|v| ctx.coerce_number(v))
        .transpose()?
        .unwrap_or(f64::NAN);
    if !raw_id.is_finite() || raw_id < 0.0 {
        return Err(ctx.make_error("TypeError", "Invalid fetch body handle"));
    }
    let (promise_id, promise) = create_deferred(ctx)?;
    fetch_read_chunk(ctx, raw_id as PromiseId, promise_id);
    Ok(promise)
}

fn zia_fetch_close(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let raw_id = args
        .first()
        .map(|v| ctx.coerce_number(v))
        .transpose()?
        .unwrap_or(f64::NAN);
    if !raw_id.is_finite() || raw_id < 0.0 {
        return Ok(Value::Bool(false));
    }
    Ok(Value::Bool(close_fetch_body(ctx, raw_id as PromiseId)))
}

fn zia_fetch_cancel(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let raw_id = args
        .first()
        .map(|v| ctx.coerce_number(v))
        .transpose()?
        .unwrap_or(f64::NAN);
    if !raw_id.is_finite() || raw_id < 0.0 {
        return Ok(Value::Bool(false));
    }
    Ok(Value::Bool(cancel_fetch(ctx, raw_id as PromiseId)))
}

fn zia_worker_info(ctx: &mut Ctx, _this: Value, _args: &[Value]) -> Result<Value, Value> {
    let info = ctx
        .op_state()
        .get::<WorkerInfo>()
        .copied()
        .unwrap_or_default();
    let obj = Value::Obj(ctx.new_object());
    ctx.member_set(&obj, "id", Value::Num(info.id as f64))?;
    ctx.member_set(&obj, "count", Value::Num(info.count as f64))?;
    Ok(obj)
}

fn zia_kv_get(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    let val = ctx
        .op_state()
        .get::<SharedKv>()
        .and_then(|kv| kv.get(key.as_ref()));
    Ok(match val {
        Some(s) => Value::from_string(s),
        None => Value::Null,
    })
}

fn zia_kv_set(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    let val = ctx.coerce_string(args.get(1).unwrap_or(&Value::Undefined))?;
    let ttl = match args.get(2) {
        Some(opts) if !matches!(opts, Value::Undefined | Value::Null) => {
            let raw = ctx.member_get(opts, "ttlMs")?;
            if matches!(raw, Value::Undefined | Value::Null) {
                None
            } else {
                let ms = ctx.coerce_number(&raw)?;
                if ms.is_finite() && ms > 0.0 {
                    Some(Duration::from_millis(ms.min(MAX_TIMER_DELAY_MS) as u64))
                } else {
                    Some(Duration::ZERO)
                }
            }
        }
        _ => None,
    };
    let stored = ctx
        .op_state()
        .get::<SharedKv>()
        .is_some_and(|kv| kv.set(key.to_string(), val.to_string(), ttl));
    Ok(Value::Bool(stored))
}

fn zia_kv_delete(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    let removed = ctx
        .op_state()
        .get::<SharedKv>()
        .is_some_and(|kv| kv.delete(key.as_ref()));
    Ok(Value::Bool(removed))
}

fn zia_kv_has(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    let present = ctx
        .op_state()
        .get::<SharedKv>()
        .is_some_and(|kv| kv.has(key.as_ref()));
    Ok(Value::Bool(present))
}

fn zia_kv_clear(ctx: &mut Ctx, _this: Value, _args: &[Value]) -> Result<Value, Value> {
    if let Some(kv) = ctx.op_state().get::<SharedKv>() {
        kv.clear();
    }
    Ok(Value::Undefined)
}

fn zia_kv_incr(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    let delta_num = match args.get(1) {
        Some(v) if !matches!(v, Value::Undefined) => ctx.coerce_number(v)?,
        _ => 1.0,
    };
    let delta = if delta_num.is_finite() {
        delta_num.trunc() as i64
    } else {
        0
    };
    let next = ctx
        .op_state()
        .get::<SharedKv>()
        .map(|kv| kv.incr(key.to_string(), delta))
        .unwrap_or(delta);
    Ok(Value::Num(next as f64))
}

fn coerce_env_key(ctx: &mut Ctx, raw: Option<&Value>, op_name: &str) -> Result<String, Value> {
    let Some(raw) = raw else {
        return Err(ctx.make_error("TypeError", format!("{op_name} requires a variable name")));
    };
    let key = ctx.coerce_string(raw)?.to_string();
    if key.is_empty() {
        return Err(ctx.make_error(
            "TypeError",
            format!("{op_name}: environment variable name cannot be empty"),
        ));
    }
    if key.contains('\0') {
        return Err(ctx.make_error(
            "TypeError",
            format!("{op_name}: environment variable name cannot contain NUL"),
        ));
    }
    if key.contains('=') {
        return Err(ctx.make_error(
            "TypeError",
            format!("{op_name}: environment variable name cannot contain '='"),
        ));
    }
    Ok(key)
}

fn check_env_perm(ctx: &mut Ctx, var: &str) -> Result<(), Value> {
    let result = ctx
        .op_state()
        .get::<Permissions>()
        .map(|perms| perms.check_env(var))
        .unwrap_or(Ok(()));
    result.map_err(|denied| ctx.make_error("Error", denied.to_string()))
}

fn zia_env_get(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = coerce_env_key(ctx, args.first(), "Zia.env.get")?;
    check_env_perm(ctx, &key)?;
    Ok(match std::env::var(&key) {
        Ok(val) => Value::from_string(val),
        Err(_) => Value::Undefined,
    })
}

fn zia_env_has(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = coerce_env_key(ctx, args.first(), "Zia.env.has")?;
    check_env_perm(ctx, &key)?;
    Ok(Value::Bool(std::env::var_os(&key).is_some()))
}

fn zia_env_to_object(ctx: &mut Ctx, _this: Value, _args: &[Value]) -> Result<Value, Value> {
    let entries: Vec<(String, String)> = {
        let Some(perms) = ctx.op_state().get::<Permissions>() else {
            return Ok(Value::Obj(ctx.new_object()));
        };
        match perms.env_rule() {
            zia_core::permissions::AllowRule::All => std::env::vars().collect(),
            zia_core::permissions::AllowRule::None => {
                let denied = zia_core::permissions::PermissionDenied {
                    capability: "env",
                    target: "*".to_string(),
                };
                return Err(ctx.make_error("Error", denied.to_string()));
            }
            zia_core::permissions::AllowRule::List(allowed) => allowed
                .iter()
                .filter_map(|key| std::env::var(key).ok().map(|val| (key.clone(), val)))
                .collect(),
        }
    };
    let obj = Value::Obj(ctx.new_object());
    for (k, v) in entries {
        ctx.member_set(&obj, &k, Value::from_string(v))?;
    }
    Ok(obj)
}

const MAX_RANDOM_BYTES: usize = 65_536;

fn zia_crypto_random_bytes(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let raw_len = args
        .first()
        .map(|v| ctx.coerce_number(v))
        .transpose()?
        .unwrap_or(f64::NAN);
    if !raw_len.is_finite() || raw_len < 0.0 || (raw_len as usize) > MAX_RANDOM_BYTES {
        return Err(ctx.make_error(
            "RangeError",
            format!("random bytes length must be between 0 and {MAX_RANDOM_BYTES}"),
        ));
    }
    let len = raw_len.trunc() as usize;
    let mut buf = vec![0u8; len];
    if len > 0 {
        fill_random_bytes(&mut buf).map_err(|msg| ctx.make_error("Error", msg))?;
    }
    ctx.make_uint8array_fast(&buf)
}

fn zia_performance_now(ctx: &mut Ctx, _this: Value, _args: &[Value]) -> Result<Value, Value> {
    let ms = ctx
        .op_state()
        .get::<MonotonicClock>()
        .map(MonotonicClock::elapsed_ms)
        .unwrap_or(0.0);
    Ok(Value::Num(ms))
}

fn extract_view_bytes(ctx: &mut Ctx, raw: Option<&Value>, op_name: &str) -> Result<Vec<u8>, Value> {
    let Some(val) = raw else {
        return Err(ctx.make_error("TypeError", format!("{op_name} requires a BufferSource")));
    };
    if let Some(bytes) = ctx.uint8array_bytes(val) {
        return Ok(bytes.into_owned());
    }
    if let Some(bytes) = ctx.typed_array_bytes(val) {
        return Ok(bytes);
    }
    Err(ctx.make_error("TypeError", format!("{op_name} requires a BufferSource")))
}

fn zia_subtle_digest(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let alg = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let data = extract_view_bytes(ctx, args.get(1), "crypto.subtle.digest")?;
    let out = digest_bytes(&alg, &data).map_err(|msg| ctx.make_error("Error", msg))?;
    ctx.make_uint8array_fast(&out)
}

fn zia_hmac_sign(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let hash = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let key = extract_view_bytes(ctx, args.get(1), "crypto.subtle.sign")?;
    let data = extract_view_bytes(ctx, args.get(2), "crypto.subtle.sign")?;
    let out = hmac_sign(&hash, &key, &data).map_err(|msg| ctx.make_error("Error", msg))?;
    ctx.make_uint8array_fast(&out)
}

fn zia_hmac_verify(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let hash = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let key = extract_view_bytes(ctx, args.get(1), "crypto.subtle.verify")?;
    let sig = extract_view_bytes(ctx, args.get(2), "crypto.subtle.verify")?;
    let data = extract_view_bytes(ctx, args.get(3), "crypto.subtle.verify")?;
    let ok = hmac_verify(&hash, &key, &sig, &data).map_err(|msg| ctx.make_error("Error", msg))?;
    Ok(Value::Bool(ok))
}

fn pack_asym_key(ctx: &mut Ctx, mat: zia_core::AsymKeyMaterial) -> Result<Value, Value> {
    let pub_raw = ctx.make_uint8array_fast(&mat.public_raw)?;
    let pkcs8 = ctx.make_uint8array_fast(&mat.pkcs8)?;
    let priv_d = ctx.make_uint8array_fast(&mat.private_d)?;
    Ok(ctx.make_array(vec![pub_raw, pkcs8, priv_d]))
}

fn zia_asym_generate_key(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let alg = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let curve = ctx
        .coerce_string(args.get(1).unwrap_or(&Value::Str("".into())))?
        .to_string();
    let mat = generate_asym_key(&alg, &curve).map_err(|msg| ctx.make_error("Error", msg))?;
    pack_asym_key(ctx, mat)
}

fn zia_asym_import_key(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let alg = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let curve = ctx
        .coerce_string(args.get(1).unwrap_or(&Value::Str("".into())))?
        .to_string();
    let format = ctx
        .coerce_string(args.get(2).unwrap_or(&Value::Undefined))?
        .to_string();
    let data = extract_view_bytes(ctx, args.get(3), "crypto.subtle.importKey")?;
    let extra_pub = extract_view_bytes(ctx, args.get(4), "crypto.subtle.importKey")?;
    let mat = import_asym_key(&alg, &curve, &format, &data, &extra_pub)
        .map_err(|msg| ctx.make_error("Error", msg))?;
    pack_asym_key(ctx, mat)
}

fn zia_asym_sign(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let alg = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let curve = ctx
        .coerce_string(args.get(1).unwrap_or(&Value::Str("".into())))?
        .to_string();
    let hash = ctx
        .coerce_string(args.get(2).unwrap_or(&Value::Str("".into())))?
        .to_string();
    let pkcs8 = extract_view_bytes(ctx, args.get(3), "crypto.subtle.sign")?;
    let priv_d = extract_view_bytes(ctx, args.get(4), "crypto.subtle.sign")?;
    let pub_raw = extract_view_bytes(ctx, args.get(5), "crypto.subtle.sign")?;
    let data = extract_view_bytes(ctx, args.get(6), "crypto.subtle.sign")?;
    let sig = asym_sign(&alg, &curve, &hash, &pkcs8, &priv_d, &pub_raw, &data)
        .map_err(|msg| ctx.make_error("Error", msg))?;
    ctx.make_uint8array_fast(&sig)
}

fn zia_asym_verify(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let alg = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let curve = ctx
        .coerce_string(args.get(1).unwrap_or(&Value::Str("".into())))?
        .to_string();
    let hash = ctx
        .coerce_string(args.get(2).unwrap_or(&Value::Str("".into())))?
        .to_string();
    let pub_raw = extract_view_bytes(ctx, args.get(3), "crypto.subtle.verify")?;
    let sig = extract_view_bytes(ctx, args.get(4), "crypto.subtle.verify")?;
    let data = extract_view_bytes(ctx, args.get(5), "crypto.subtle.verify")?;
    let ok = asym_verify(&alg, &curve, &hash, &pub_raw, &sig, &data)
        .map_err(|msg| ctx.make_error("Error", msg))?;
    Ok(Value::Bool(ok))
}

fn zia_aes_gcm_encrypt(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = extract_view_bytes(ctx, args.first(), "crypto.subtle.encrypt")?;
    let iv = extract_view_bytes(ctx, args.get(1), "crypto.subtle.encrypt")?;
    let aad = extract_view_bytes(ctx, args.get(2), "crypto.subtle.encrypt")?;
    let data = extract_view_bytes(ctx, args.get(3), "crypto.subtle.encrypt")?;
    let out = aes_gcm_encrypt(&key, &iv, &aad, &data)
        .map_err(|msg| ctx.make_error("OperationError", msg))?;
    ctx.make_uint8array_fast(&out)
}

fn zia_aes_gcm_decrypt(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let key = extract_view_bytes(ctx, args.first(), "crypto.subtle.decrypt")?;
    let iv = extract_view_bytes(ctx, args.get(1), "crypto.subtle.decrypt")?;
    let aad = extract_view_bytes(ctx, args.get(2), "crypto.subtle.decrypt")?;
    let data = extract_view_bytes(ctx, args.get(3), "crypto.subtle.decrypt")?;
    let out = aes_gcm_decrypt(&key, &iv, &aad, &data)
        .map_err(|msg| ctx.make_error("OperationError", msg))?;
    ctx.make_uint8array_fast(&out)
}

fn zia_hkdf_derive_bits(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let hash = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let ikm = extract_view_bytes(ctx, args.get(1), "crypto.subtle.deriveBits")?;
    let salt = extract_view_bytes(ctx, args.get(2), "crypto.subtle.deriveBits")?;
    let info = extract_view_bytes(ctx, args.get(3), "crypto.subtle.deriveBits")?;
    let out_len_f = ctx.coerce_number(args.get(4).unwrap_or(&Value::Num(0.0)))?;
    if !out_len_f.is_finite() || out_len_f < 0.0 || out_len_f.fract() != 0.0 {
        return Err(ctx.make_error("OperationError", "Invalid HKDF derived length"));
    }
    let out_len = out_len_f as usize;
    let out = hkdf_derive_bits(&hash, &ikm, &salt, &info, out_len)
        .map_err(|msg| ctx.make_error("OperationError", msg))?;
    ctx.make_uint8array_fast(&out)
}

fn zia_pbkdf2_derive_bits(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let hash = ctx
        .coerce_string(args.first().unwrap_or(&Value::Undefined))?
        .to_string();
    let password = extract_view_bytes(ctx, args.get(1), "crypto.subtle.deriveBits")?;
    let salt = extract_view_bytes(ctx, args.get(2), "crypto.subtle.deriveBits")?;
    let iters_f = ctx.coerce_number(args.get(3).unwrap_or(&Value::Num(0.0)))?;
    if !iters_f.is_finite() || iters_f < 1.0 || iters_f > u32::MAX as f64 || iters_f.fract() != 0.0
    {
        return Err(ctx.make_error("OperationError", "Invalid PBKDF2 iterations"));
    }
    let out_len_f = ctx.coerce_number(args.get(4).unwrap_or(&Value::Num(0.0)))?;
    if !out_len_f.is_finite() || out_len_f < 0.0 || out_len_f.fract() != 0.0 {
        return Err(ctx.make_error("OperationError", "Invalid PBKDF2 derived length"));
    }
    let out = pbkdf2_derive_bits(&hash, &password, &salt, iters_f as u32, out_len_f as usize)
        .map_err(|msg| ctx.make_error("OperationError", msg))?;
    ctx.make_uint8array_fast(&out)
}

fn zia_ws_upgrade(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let request_id = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))? as HttpRequestId;
    let key = ctx
        .coerce_string(args.get(1).unwrap_or(&Value::Undefined))?
        .to_string();
    Ok(match upgrade_http_to_ws(ctx, request_id, &key) {
        Some(ws_id) => Value::Num(ws_id as f64),
        None => Value::Null,
    })
}

fn zia_ws_connect(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let raw_url = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
    let parsed = url::Url::parse(&raw_url)
        .map_err(|_| ctx.make_error("SyntaxError", format!("Invalid WebSocket URL: {raw_url}")))?;
    let is_tls = match parsed.scheme() {
        "ws" => false,
        "wss" => true,
        other => {
            return Err(ctx.make_error(
                "SyntaxError",
                format!("Unsupported WebSocket URL scheme: {other}:"),
            ));
        }
    };
    let host = parsed
        .host_str()
        .ok_or_else(|| ctx.make_error("SyntaxError", "WebSocket URL missing host"))?
        .to_string();
    let default_port = if is_tls { 443 } else { 80 };
    let port = parsed.port_or_known_default().unwrap_or(default_port);
    let host_header = match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let path = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_string(),
    };
    // Enforce --allow-net BEFORE DNS resolution or TLS handshake so denied hosts leak zero queries.
    check_net_perm(ctx, &host, port)?;
    let tls_domain = if is_tls {
        Some(normalize_tls_domain(&host).map_err(|msg| ctx.make_error("SyntaxError", msg))?)
    } else {
        None
    };
    // DNS, TLS, and connection happen on the Compio task, after the permission check.
    let addr = format!("{host}:{port}");
    let ws_id = connect_ws_client(ctx, addr, host_header, path, tls_domain);
    Ok(Value::Num(ws_id as f64))
}

fn zia_ws_send_text(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let ws_id = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))? as WsId;
    let text = ctx
        .coerce_string(args.get(1).unwrap_or(&Value::Str("".into())))?
        .to_string();
    Ok(Value::Bool(ws_send_text(ctx, ws_id, text)))
}

fn zia_ws_send_binary(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let ws_id = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))? as WsId;
    let bytes = extract_view_bytes(ctx, args.get(1), "WebSocket.send")?;
    Ok(Value::Bool(ws_send_binary(ctx, ws_id, bytes)))
}

fn zia_ws_close(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let ws_id = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))? as WsId;
    let code = ctx.coerce_number(args.get(1).unwrap_or(&Value::Num(1000.0)))? as u16;
    let reason = ctx
        .coerce_string(args.get(2).unwrap_or(&Value::Str("".into())))?
        .to_string();
    Ok(Value::Bool(ws_close(ctx, ws_id, code, reason)))
}

fn zia_ws_buffered_amount(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let ws_id = ctx.coerce_number(args.first().unwrap_or(&Value::Num(0.0)))? as WsId;
    Ok(Value::Num(ws_buffered_amount(ctx, ws_id) as f64))
}

#[cfg(test)]
mod decoder_boundary_profile;
