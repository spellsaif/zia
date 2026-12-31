//! Core thread-local runtime embedding `lumen` and `compio`.
//!
//! This crate isolates `lumen::embed` behind Zia's own types so upstream engine
//! churn stays contained to a single boundary.

use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

pub use lumen::bytecode::Tier;
pub use lumen::embed::{Ctx, NativeFn, OpState, Value};

/// Convert an engine string to scalar text at the UTF-8 API boundary.
/// Lumen reserves plane-16 code points for isolated UTF-16 surrogate units.
pub fn engine_to_scalar_string(text: &str) -> std::borrow::Cow<'_, str> {
    if text.as_bytes().contains(&0xf4) {
        std::borrow::Cow::Owned(String::from_utf16_lossy(&lumen::embed::string_utf16_units(
            text,
        )))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// Encode native scalar text in Lumen's internal string representation.
pub fn scalar_to_engine_string(text: String) -> String {
    if text.as_bytes().contains(&0xf4) {
        let units: Vec<_> = text.encode_utf16().collect();
        lumen::embed::string_from_utf16(&units)
    } else {
        text
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub use lumen::fastalloc::ClassAlloc;
pub use lumen::{Completion, EmbeddedIndex, Engine, ParseError};

pub mod config;
pub mod crypto;
pub mod event_loop;
pub mod h2_server;
pub mod http;
pub mod memory;
pub mod permissions;
pub mod promise;
pub mod shutdown;
pub mod tls;
pub mod ws;

pub use config::{strip_jsonc, ConfigError, JitMode, PermissionsConfig, ZiaConfig};
pub use crypto::{
    aes_gcm_decrypt, aes_gcm_encrypt, asym_sign, asym_verify, generate_asym_key, hkdf_derive_bits,
    import_asym_key, pbkdf2_derive_bits, AsymKeyMaterial,
};
pub use event_loop::{
    cancel_fetch, cancel_timer, close_fetch_body, close_http_server, connect_ws_client,
    create_deferred, fetch_read_chunk, reply_http_request, reply_http_stream_abort,
    reply_http_stream_chunk, reply_http_stream_close, reply_http_stream_start, schedule_timer,
    settle_promise_after, spawn_fetch_http, spawn_fetch_stream, spawn_read_file,
    spawn_read_text_file, spawn_stat, spawn_write_file, start_http_server,
    take_http_request_headers, upgrade_http_to_ws, ws_buffered_amount, ws_close, ws_send_binary,
    ws_send_text, HttpDispatcher, HttpRequestId, ServerId, TimerId, WsDispatcher,
};
use event_loop::{
    host_value_to_js, spawn_command, AsyncCommand, CompletionEvent, CompletionQueue, EventLoopState,
};
pub use http::{
    bind_reuseport_listener, parse_http_request, parse_http_response, serialize_http_request,
    serialize_http_response, HttpRequest, HttpResponse,
};
pub use memory::{MemoryBudget, MemoryGovernor, MemorySnapshot, PressureLevel};
pub use permissions::{AllowRule, PermissionDenied, Permissions};
pub use promise::{HostValue, PromiseId, PromiseTable};
pub use shutdown::{install_signal_handlers, ShutdownSignal};
pub use tls::{load_tls_acceptor_from_paths, normalize_tls_domain};
pub use ws::{WsEvent, WsId};

/// Internal JS helper that creates a `(promise, resolve, reject)` triple without
/// polluting `globalThis`.
const DEFERRED_FACTORY_JS: &str = r#"
(() => {
    let resolve, reject;
    const promise = new Promise((res, rej) => {
        resolve = res;
        reject = rej;
    });
    return [promise, resolve, reject];
})
"#;

/// Identity of a worker thread within a multi-worker `zia serve` process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerInfo {
    /// Zero-based index of this worker (`0..count`).
    pub id: usize,
    /// Total number of workers in the process (`>= 1`).
    pub count: usize,
}

impl Default for WorkerInfo {
    fn default() -> Self {
        Self { id: 0, count: 1 }
    }
}

/// Default upper bound on distinct keys in [`SharedKv`] to prevent unbounded memory growth.
pub const DEFAULT_MAX_KV_ENTRIES: usize = 100_000;
/// Default maximum key size in bytes for [`SharedKv`].
pub const DEFAULT_MAX_KV_KEY_BYTES: usize = 1024;
/// Default maximum value size in bytes for [`SharedKv`].
pub const DEFAULT_MAX_KV_VALUE_BYTES: usize = 64 * 1024;
/// Default maximum combined key+value byte budget for [`SharedKv`].
pub const DEFAULT_MAX_KV_TOTAL_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
struct KvEntry {
    value: String,
    expires_at: Option<Instant>,
}

impl KvEntry {
    fn is_expired(&self, now: Instant) -> bool {
        self.expires_at.is_some_and(|exp| now >= exp)
    }
}

#[derive(Debug, Default)]
struct KvInner {
    map: HashMap<String, KvEntry>,
    total_bytes: usize,
}

impl KvInner {
    fn retain_live(&mut self, now: Instant) {
        let mut removed_bytes = 0usize;
        self.map.retain(|k, e| {
            if e.is_expired(now) {
                removed_bytes = removed_bytes.saturating_add(k.len().saturating_add(e.value.len()));
                false
            } else {
                true
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
    }
}

/// Thread-safe in-process key-value store shared across `zia serve` workers.
///
/// Entries are volatile (in-memory per process), support optional TTL expiration,
/// and are bounded by entry count as well as key, value, and total byte budgets.
#[derive(Debug, Clone)]
pub struct SharedKv {
    inner: Arc<RwLock<KvInner>>,
    max_entries: usize,
    max_key_bytes: usize,
    max_value_bytes: usize,
    max_total_bytes: usize,
}

impl Default for SharedKv {
    fn default() -> Self {
        Self::with_max_entries(DEFAULT_MAX_KV_ENTRIES)
    }
}

impl SharedKv {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_entries(max_entries: usize) -> Self {
        Self::with_limits(
            max_entries,
            DEFAULT_MAX_KV_KEY_BYTES,
            DEFAULT_MAX_KV_VALUE_BYTES,
            DEFAULT_MAX_KV_TOTAL_BYTES,
        )
    }

    pub fn with_limits(
        max_entries: usize,
        max_key_bytes: usize,
        max_value_bytes: usize,
        max_total_bytes: usize,
    ) -> Self {
        Self {
            inner: Arc::new(RwLock::new(KvInner::default())),
            max_entries: max_entries.max(1),
            max_key_bytes: max_key_bytes.max(1),
            max_value_bytes: max_value_bytes.max(1),
            max_total_bytes: max_total_bytes.max(1),
        }
    }

    pub fn len(&self) -> usize {
        self.inner.read().map(|g| g.map.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn total_bytes(&self) -> usize {
        self.inner.read().map(|g| g.total_bytes).unwrap_or(0)
    }

    pub fn get(&self, key: &str) -> Option<String> {
        let now = Instant::now();
        let expired = {
            let guard = self.inner.read().ok()?;
            match guard.map.get(key) {
                Some(entry) if !entry.is_expired(now) => return Some(entry.value.clone()),
                Some(_) => true,
                None => return None,
            }
        };
        if expired {
            if let Ok(mut guard) = self.inner.write() {
                if guard.map.get(key).is_some_and(|e| e.is_expired(now)) {
                    if let Some(removed) = guard.map.remove(key) {
                        let cost = key.len().saturating_add(removed.value.len());
                        guard.total_bytes = guard.total_bytes.saturating_sub(cost);
                    }
                }
            }
        }
        None
    }

    /// Sets `key` to `value` with an optional TTL. Returns `false` if the key/value exceeds
    /// size limits or the store cannot fit it within `max_entries` / `max_total_bytes`.
    pub fn set(&self, key: String, value: String, ttl: Option<Duration>) -> bool {
        if key.len() > self.max_key_bytes || value.len() > self.max_value_bytes {
            return false;
        }
        let now = Instant::now();
        let expires_at = ttl.map(|d| now + d);
        let new_cost = key.len().saturating_add(value.len());
        if let Ok(mut inner) = self.inner.write() {
            let (is_existing, old_cost) = match inner.map.get(&key) {
                Some(e) => (true, key.len().saturating_add(e.value.len())),
                None => (false, 0),
            };
            let mut projected = inner
                .total_bytes
                .saturating_sub(old_cost)
                .saturating_add(new_cost);
            if (!is_existing && inner.map.len() >= self.max_entries)
                || projected > self.max_total_bytes
            {
                inner.retain_live(now);
                let (still_existing, refreshed_old_cost) = match inner.map.get(&key) {
                    Some(e) => (true, key.len().saturating_add(e.value.len())),
                    None => (false, 0),
                };
                projected = inner
                    .total_bytes
                    .saturating_sub(refreshed_old_cost)
                    .saturating_add(new_cost);
                if (!still_existing && inner.map.len() >= self.max_entries)
                    || projected > self.max_total_bytes
                {
                    return false;
                }
            }
            inner.map.insert(key, KvEntry { value, expires_at });
            inner.total_bytes = projected;
            true
        } else {
            false
        }
    }

    pub fn delete(&self, key: &str) -> bool {
        if let Ok(mut inner) = self.inner.write() {
            if let Some(removed) = inner.map.remove(key) {
                let cost = key.len().saturating_add(removed.value.len());
                inner.total_bytes = inner.total_bytes.saturating_sub(cost);
                return true;
            }
        }
        false
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn clear(&self) {
        if let Ok(mut inner) = self.inner.write() {
            inner.map.clear();
            inner.total_bytes = 0;
        }
    }

    /// Atomically increments an integer counter stored under `key` by `delta` and returns the new value.
    pub fn incr(&self, key: String, delta: i64) -> i64 {
        if key.len() > self.max_key_bytes {
            return 0;
        }
        let now = Instant::now();
        if let Ok(mut inner) = self.inner.write() {
            let (current, expires_at, old_cost, is_existing) = match inner.map.get(&key) {
                Some(e) if !e.is_expired(now) => (
                    e.value.parse::<i64>().unwrap_or(0),
                    e.expires_at,
                    key.len().saturating_add(e.value.len()),
                    true,
                ),
                Some(e) => (0, None, key.len().saturating_add(e.value.len()), true),
                None => (0, None, 0, false),
            };
            let next = current.saturating_add(delta);
            let next_str = next.to_string();
            if next_str.len() > self.max_value_bytes {
                return current;
            }
            let new_cost = key.len().saturating_add(next_str.len());
            let mut projected = inner
                .total_bytes
                .saturating_sub(old_cost)
                .saturating_add(new_cost);
            if (!is_existing && inner.map.len() >= self.max_entries)
                || projected > self.max_total_bytes
            {
                inner.retain_live(now);
                let (still_existing, refreshed_old_cost) = match inner.map.get(&key) {
                    Some(e) => (true, key.len().saturating_add(e.value.len())),
                    None => (false, 0),
                };
                projected = inner
                    .total_bytes
                    .saturating_sub(refreshed_old_cost)
                    .saturating_add(new_cost);
                if (!still_existing && inner.map.len() >= self.max_entries)
                    || projected > self.max_total_bytes
                {
                    return current;
                }
            }
            inner.map.insert(
                key,
                KvEntry {
                    value: next_str,
                    expires_at,
                },
            );
            inner.total_bytes = projected;
            next
        } else {
            delta
        }
    }
}

/// Configuration for a single-thread [`Runtime`] instance.
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// Execution tier used by `lumen`. Defaults to [`Tier::Bytecode`] for low RAM
    /// and a smaller attack surface.
    pub tier: Tier,
    /// Effective capability policy. Defaults to [`Permissions::unrestricted`].
    pub permissions: Permissions,
    /// Worker identity when running inside `zia serve`.
    pub worker: WorkerInfo,
    /// Process-wide shared key-value store accessible across workers via `Zia.kv`.
    pub kv: SharedKv,
    /// Optional shutdown signal used by `zia serve` to stop accepting and drain requests.
    pub shutdown: Option<ShutdownSignal>,
    /// Maximum time to wait for in-flight HTTP requests to drain on shutdown.
    pub shutdown_timeout: Duration,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            tier: Tier::Bytecode,
            permissions: Permissions::unrestricted(),
            worker: WorkerInfo::default(),
            kv: SharedKv::new(),
            shutdown: None,
            shutdown_timeout: Duration::from_secs(5),
        }
    }
}

/// Sink for `console.*` output so production writes to stdio and tests capture lines.
pub trait ConsoleSink: 'static {
    fn write_stdout(&mut self, line: &str);
    fn write_stderr(&mut self, line: &str);
}

/// Default [`ConsoleSink`] writing directly to process stdout and stderr.
#[derive(Debug, Default)]
pub struct StdioSink;

impl ConsoleSink for StdioSink {
    fn write_stdout(&mut self, line: &str) {
        println!("{line}");
    }

    fn write_stderr(&mut self, line: &str) {
        eprintln!("{line}");
    }
}

/// Stored inside `OpState` so native `console.*` functions can emit output without globals.
pub struct ConsoleState {
    sink: Box<dyn ConsoleSink>,
}

impl ConsoleState {
    pub fn new(sink: Box<dyn ConsoleSink>) -> Self {
        Self { sink }
    }

    pub fn write_stdout(&mut self, line: &str) {
        self.sink.write_stdout(line);
    }

    pub fn write_stderr(&mut self, line: &str) {
        self.sink.write_stderr(line);
    }
}

/// Structured error returned by [`Runtime::eval_script`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeError {
    /// JavaScript failed to parse.
    Parse { line: u32, message: String },
    /// Script threw an uncaught exception.
    Thrown { message: String },
    /// One or more promises were rejected without a handler.
    UnhandledRejection { messages: Vec<String> },
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse { line, message } => write!(f, "SyntaxError (line {line}): {message}"),
            Self::Thrown { message } => write!(f, "{message}"),
            Self::UnhandledRejection { messages } => {
                for (i, msg) in messages.iter().enumerate() {
                    if i > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "UnhandledPromiseRejection: {msg}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for RuntimeError {}

/// Number of event-loop completions between lightweight `MemoryGovernor` checks.
const GC_CHECK_INTERVAL: u64 = 64;

/// Single-threaded JavaScript runtime owning one `lumen::Engine` isolate and a lazily
/// initialized thread-local `compio` I/O loop.
pub struct Runtime {
    engine: Engine,
    tier: Tier,
    io_runtime: Option<compio::runtime::Runtime>,
    completions: Rc<CompletionQueue>,
    completions_since_gc: u64,
    shutdown: Option<ShutdownSignal>,
    shutdown_timeout: Duration,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    /// Creates a runtime with safe default configuration ([`Tier::Bytecode`], [`StdioSink`]).
    pub fn new() -> Self {
        Self::with_config(RuntimeConfig::default())
    }

    /// Creates a runtime with the supplied [`RuntimeConfig`].
    pub fn with_config(config: RuntimeConfig) -> Self {
        let mut engine = Engine::new();
        engine.set_tier(config.tier);

        let deferred_factory = match engine
            .eval_value(DEFERRED_FACTORY_JS)
            .expect("deferred factory JS must parse")
        {
            Ok(factory) => factory,
            Err(_) => panic!("deferred factory JS must evaluate"),
        };

        {
            let state = engine.ctx().op_state();
            state.put(ConsoleState::new(Box::new(StdioSink)));
            state.put(EventLoopState::default());
            state.put(PromiseTable::new(deferred_factory));
            state.put(config.permissions);
            state.put(config.worker);
            state.put(config.kv);
            state.put(MemoryGovernor::default());
            state.put(MonotonicClock(Instant::now()));
        }

        Self {
            engine,
            tier: config.tier,
            io_runtime: None,
            completions: Rc::new(CompletionQueue::default()),
            completions_since_gc: 0,
            shutdown: config.shutdown,
            shutdown_timeout: config.shutdown_timeout,
        }
    }

    /// Returns the execution tier configured for this runtime.
    pub fn tier(&self) -> Tier {
        self.tier
    }

    /// Replaces the effective capability permissions policy on this runtime.
    pub fn set_permissions(&mut self, permissions: Permissions) {
        self.engine.ctx().op_state().put(permissions);
    }

    /// Replaces the memory governor budget for this runtime.
    pub fn set_memory_budget(&mut self, budget: MemoryBudget) {
        self.engine
            .ctx()
            .op_state()
            .put(MemoryGovernor::new(budget));
    }

    /// Trusts the supplied PEM root CA certificate(s) in addition to WebPKI roots for `fetch()`.
    pub fn set_tls_ca_pem(&mut self, ca_pem: &[u8]) -> Result<(), String> {
        let config = tls::client_config_with_extra_ca_pem(ca_pem)?;
        if let Some(state) = self.engine.ctx().op_state().get_mut::<EventLoopState>() {
            state.set_tls_client_config(config);
        }
        Ok(())
    }

    /// Returns a point-in-time memory telemetry snapshot for this isolate.
    pub fn memory_snapshot(&mut self) -> MemorySnapshot {
        let ctx = self.engine.ctx();
        let gov = ctx
            .op_state()
            .get::<MemoryGovernor>()
            .cloned()
            .unwrap_or_default();
        gov.snapshot(ctx)
    }

    /// Evaluates memory pressure and runs reclamation if above the soft limit.
    pub fn evaluate_memory_pressure(&mut self) -> MemorySnapshot {
        let ctx = self.engine.ctx();
        let mut gov = ctx.op_state().take::<MemoryGovernor>().unwrap_or_default();
        let snap = gov.evaluate_and_reclaim(ctx);
        ctx.op_state().put(gov);
        snap
    }

    /// Whether the underlying `compio` I/O runtime has been lazily initialized.
    pub fn has_initialized_io_loop(&self) -> bool {
        self.io_runtime.is_some()
    }

    /// Replaces the sink used by `console.*` output.
    pub fn set_console_sink(&mut self, sink: Box<dyn ConsoleSink>) {
        self.engine.ctx().op_state().put(ConsoleState::new(sink));
    }

    /// Defines `globalThis.<name>` as a native function.
    pub fn define_global(&mut self, name: &str, len: usize, f: NativeFn) {
        self.engine.define_global(name, len, f);
    }

    /// Defines `globalThis.<name>` as a namespace object containing native methods.
    pub fn define_namespace(&mut self, name: &str, ops: &[(&str, usize, NativeFn)]) {
        self.engine.define_namespace(name, ops);
    }

    /// Evaluates internal runtime bootstrap JavaScript without draining the event loop.
    pub fn eval_bootstrap(&mut self, source: &str) -> Result<(), RuntimeError> {
        match self.engine.eval_value(source) {
            Err(parse_err) => Err(RuntimeError::Parse {
                line: parse_err.line,
                message: parse_err.message,
            }),
            Ok(Err(thrown)) => Err(RuntimeError::Thrown {
                message: format_value_lossy(self.engine.ctx(), &thrown),
            }),
            Ok(Ok(_)) => Ok(()),
        }
    }

    /// Evaluates a JavaScript source string, drains microtasks, and drives the `compio`
    /// event loop until all live timers and pending host promises settle.
    pub fn eval_script(&mut self, source: &str) -> Result<String, RuntimeError> {
        let value = match self.engine.eval_value(source) {
            Err(parse_err) => {
                return Err(RuntimeError::Parse {
                    line: parse_err.line,
                    message: parse_err.message,
                });
            }
            Ok(Err(thrown)) => {
                let message = format_value_lossy(self.engine.ctx(), &thrown);
                return Err(RuntimeError::Thrown { message });
            }
            Ok(Ok(value)) => value,
        };

        self.drain_microtasks_and_check_rejections()?;
        self.drive_event_loop()?;

        Ok(format_value_lossy(self.engine.ctx(), &value))
    }

    /// Evaluates an ES module with a host module loader (supporting `import` / `export`,
    /// dynamic `import()`, and import attributes), then drains microtasks and drives `compio`.
    pub fn eval_module_with_loader(
        &mut self,
        source: &str,
        key: &str,
        loader: impl Fn(&str, &str, Option<&str>) -> Option<(String, String)> + 'static,
    ) -> Result<String, RuntimeError> {
        let completion = match self.engine.eval_module_attrs(source, key, loader) {
            Ok(completion) => completion,
            Err(parse_err) => {
                return Err(RuntimeError::Parse {
                    line: parse_err.line,
                    message: parse_err.message,
                });
            }
        };

        if let Completion::Throw { name, message } = completion {
            if name == "SyntaxError" {
                return Err(RuntimeError::Parse { line: 0, message });
            }
            let formatted = if name.is_empty() {
                message
            } else {
                format!("{name}: {message}")
            };
            return Err(RuntimeError::Thrown { message: formatted });
        }

        self.drain_microtasks_and_check_rejections()?;
        self.drive_event_loop()?;

        Ok(String::new())
    }

    fn drain_microtasks_and_check_rejections(&mut self) -> Result<(), RuntimeError> {
        self.engine.run_microtasks();
        let rejections = self.engine.take_unhandled_rejections();
        if !rejections.is_empty() {
            let ctx = self.engine.ctx();
            let messages = rejections
                .iter()
                .map(|reason| format_value_lossy(ctx, reason))
                .collect();
            return Err(RuntimeError::UnhandledRejection { messages });
        }
        Ok(())
    }

    /// Evaluates internal runtime bootstrap JavaScript and returns its completion value.
    pub fn eval_bootstrap_value(&mut self, source: &str) -> Result<Value, RuntimeError> {
        match self.engine.eval_value(source) {
            Err(parse_err) => Err(RuntimeError::Parse {
                line: parse_err.line,
                message: parse_err.message,
            }),
            Ok(Err(thrown)) => Err(RuntimeError::Thrown {
                message: format_value_lossy(self.engine.ctx(), &thrown),
            }),
            Ok(Ok(value)) => Ok(value),
        }
    }

    /// Evaluates a trusted build-time `lumen` AST snapshot without re-parsing source.
    /// Unused function bodies stay deferred as views into the static blob under `Tier::Interp`.
    pub fn eval_embedded_bootstrap(
        &mut self,
        bytes: &'static [u8],
        index: EmbeddedIndex,
    ) -> Result<(), RuntimeError> {
        self.eval_embedded_bootstrap_value(bytes, index).map(|_| ())
    }

    /// Like [`Self::eval_embedded_bootstrap`], returning the script's completion JS [`Value`].
    pub fn eval_embedded_bootstrap_value(
        &mut self,
        bytes: &'static [u8],
        index: EmbeddedIndex,
    ) -> Result<Value, RuntimeError> {
        match self.engine.eval_embedded_snapshot_value(bytes, index) {
            Err(parse_err) => Err(RuntimeError::Parse {
                line: parse_err.line,
                message: parse_err.message,
            }),
            Ok(Err(thrown)) => Err(RuntimeError::Thrown {
                message: format_value_lossy(self.engine.ctx(), &thrown),
            }),
            Ok(Ok(value)) => Ok(value),
        }
    }

    /// Installs the internal JS HTTP dispatcher function used by `Zia.serve`.
    pub fn set_http_dispatcher(&mut self, dispatcher: Value) {
        self.engine.ctx().op_state().put(HttpDispatcher(dispatcher));
    }

    /// Installs the internal JS WebSocket event dispatcher function used by `WebSocket` and `Zia.upgradeWebSocket`.
    pub fn set_ws_dispatcher(&mut self, dispatcher: Value) {
        self.engine.ctx().op_state().put(WsDispatcher(dispatcher));
    }

    fn has_live_work(&mut self) -> bool {
        let state = self.engine.ctx().op_state();
        let loop_active = state
            .get::<EventLoopState>()
            .is_some_and(|s| s.has_timers() || s.has_servers() || s.has_commands() || s.has_ws());
        let promises_active = state.get::<PromiseTable>().is_some_and(|p| !p.is_empty());
        loop_active || promises_active
    }

    fn has_ws(&mut self) -> bool {
        self.engine
            .ctx()
            .op_state()
            .get::<EventLoopState>()
            .is_some_and(EventLoopState::has_ws)
    }

    fn ensure_io_runtime(&mut self) -> Result<&compio::runtime::Runtime, RuntimeError> {
        if self.io_runtime.is_none() {
            let rt = compio::runtime::Runtime::new().map_err(|err| RuntimeError::Thrown {
                message: format!("failed to initialize compio event loop: {err}"),
            })?;
            self.io_runtime = Some(rt);
        }
        Ok(self.io_runtime.as_ref().expect("just initialized"))
    }

    fn flush_commands(&mut self) -> Result<(), RuntimeError> {
        let cmds = self
            .engine
            .ctx()
            .op_state()
            .get_mut::<EventLoopState>()
            .map(EventLoopState::drain_commands)
            .unwrap_or_default();

        if cmds.is_empty() {
            return Ok(());
        }

        let queue = Rc::clone(&self.completions);
        let io_rt = self.ensure_io_runtime()?;
        for cmd in cmds {
            spawn_command(io_rt, cmd, &queue);
        }
        Ok(())
    }

    fn drive_event_loop(&mut self) -> Result<(), RuntimeError> {
        let mut shutdown_watcher_spawned = false;
        let mut drain_deadline: Option<Instant> = None;

        while self.has_live_work()
            || (drain_deadline.is_some()
                && (self.completions.active_requests() > 0 || self.has_ws()))
        {
            // Allow timers/fetch scheduled by in-flight handlers during drain to run.
            self.flush_commands()?;

            if !shutdown_watcher_spawned {
                if let Some(sig) = self.shutdown.clone() {
                    shutdown_watcher_spawned = true;
                    let queue = Rc::clone(&self.completions);
                    let io_rt = self.ensure_io_runtime()?;
                    io_rt
                        .spawn(async move {
                            sig.wait().await;
                            queue.push_stream_event(CompletionEvent::ShutdownRequested);
                        })
                        .detach();
                }
            }

            // A command may have been cancelled or no task was scheduled to settle a Promise.
            let draining_work = drain_deadline.is_some()
                && (self.completions.active_requests() > 0 || self.has_ws());
            if (!self.has_live_work() && !draining_work)
                || (!self.completions.has_in_flight_or_ready() && !draining_work)
            {
                break;
            }

            let event = loop {
                if let Some(ev) = self.completions.pop() {
                    break ev;
                }
                let queue = Rc::clone(&self.completions);
                let io_rt = self.ensure_io_runtime()?;
                io_rt.block_on(queue.wait_for_event());
            };

            match event {
                CompletionEvent::ShutdownRequested => {
                    if drain_deadline.is_none() {
                        self.completions.set_draining(true);
                        let ws_closing = if let Some(state) =
                            self.engine.ctx().op_state().get_mut::<EventLoopState>()
                        {
                            state.close_all_servers();
                            state.close_all_ws()
                        } else {
                            false
                        };
                        let deadline = Instant::now() + self.shutdown_timeout;
                        drain_deadline = Some(deadline);
                        let active_reqs = self.completions.active_requests();
                        if active_reqs == 0 && !ws_closing {
                            break;
                        }
                        let queue = Rc::clone(&self.completions);
                        let drain_timeout = self.shutdown_timeout;
                        let io_rt = self.ensure_io_runtime()?;
                        io_rt
                            .spawn(async move {
                                if active_reqs > 0 {
                                    let _ = compio::time::timeout(
                                        drain_timeout,
                                        queue.wait_until_drained(),
                                    )
                                    .await;
                                }
                                if ws_closing {
                                    let remaining =
                                        deadline.saturating_duration_since(Instant::now());
                                    if !remaining.is_zero() {
                                        compio::time::sleep(remaining).await;
                                    }
                                }
                                queue.push_stream_event(CompletionEvent::DrainComplete);
                            })
                            .detach();
                    }
                    continue;
                }
                CompletionEvent::DrainComplete => {
                    break;
                }
                other => {
                    self.dispatch_completion(other)?;
                }
            }

            self.drain_microtasks_and_check_rejections()?;
            if let Some(deadline) = drain_deadline {
                if (self.completions.active_requests() == 0 && !self.has_ws())
                    || Instant::now() >= deadline
                {
                    break;
                }
            }
            self.completions_since_gc += 1;
            if self.completions_since_gc >= GC_CHECK_INTERVAL {
                self.completions_since_gc = 0;
                self.evaluate_memory_pressure();
            }
        }

        Ok(())
    }

    fn dispatch_completion(&mut self, event: CompletionEvent) -> Result<(), RuntimeError> {
        match event {
            CompletionEvent::FireTimer { id } => {
                let entry = self
                    .engine
                    .ctx()
                    .op_state()
                    .get_mut::<EventLoopState>()
                    .and_then(|s| s.take_timer(id));

                let Some(entry) = entry else {
                    // Timer was cancelled after its sleep command was spawned.
                    return Ok(());
                };

                let callback = entry.callback.clone();
                let args = entry.args.clone();

                // Reschedule repeating intervals before running the callback so the
                // callback can reliably call `clearInterval(id)`.
                if let Some(period) = entry.repeat {
                    if let Some(state) = self.engine.ctx().op_state().get_mut::<EventLoopState>() {
                        state.reinsert_timer(id, entry);
                        state.queue_command(AsyncCommand::Sleep {
                            id,
                            duration: period,
                        });
                    }
                }

                if let Err(thrown) = self
                    .engine
                    .call_function(&callback, Value::Undefined, &args)
                {
                    let message = format_value_lossy(self.engine.ctx(), &thrown);
                    return Err(RuntimeError::Thrown { message });
                }
            }
            CompletionEvent::SettlePromise { id, outcome } => {
                let released_bytes = self
                    .engine
                    .ctx()
                    .op_state()
                    .get_mut::<EventLoopState>()
                    .map(|s| {
                        s.take_fetch_cancel(id);
                        s.take_promise_io_bytes(id)
                    })
                    .unwrap_or(0);
                if released_bytes > 0 {
                    if let Some(gov) = self.engine.ctx().op_state().get_mut::<MemoryGovernor>() {
                        gov.release_io_alloc(released_bytes);
                    }
                }

                let pair = self
                    .engine
                    .ctx()
                    .op_state()
                    .get_mut::<PromiseTable>()
                    .and_then(|t| t.take(id));

                let Some((resolve, reject)) = pair else {
                    return Ok(());
                };

                let (callee, arg) = match outcome {
                    Ok(host_val) => {
                        let js_val =
                            host_value_to_js(self.engine.ctx(), host_val).map_err(|thrown| {
                                RuntimeError::Thrown {
                                    message: format_value_lossy(self.engine.ctx(), &thrown),
                                }
                            })?;
                        (resolve, js_val)
                    }
                    Err(err_msg) => {
                        let err_obj = self.engine.ctx().make_error("Error", err_msg);
                        (reject, err_obj)
                    }
                };

                if let Err(thrown) = self.engine.call_function(&callee, Value::Undefined, &[arg]) {
                    let message = format_value_lossy(self.engine.ctx(), &thrown);
                    return Err(RuntimeError::Thrown { message });
                }
            }
            CompletionEvent::HandleHttpRequest {
                server_id,
                request,
                reply,
            } => {
                let Some((base_url, handler, dispatcher, request_id)) = ({
                    let state = self.engine.ctx().op_state();
                    let Some(dispatcher) = state.get::<HttpDispatcher>().map(|d| d.0.clone())
                    else {
                        reply.send(HttpResponse::internal_error(
                            "HTTP dispatcher is not installed",
                        ));
                        return Ok(());
                    };
                    let Some(loop_state) = state.get_mut::<EventLoopState>() else {
                        reply.send(HttpResponse::internal_error("event loop missing"));
                        return Ok(());
                    };
                    let Some((base_url, handler)) = loop_state.get_server(server_id) else {
                        reply.send(HttpResponse::internal_error("server closed"));
                        return Ok(());
                    };
                    let request_id =
                        loop_state.insert_http_reply(Rc::clone(&reply), request.headers);
                    Some((base_url, handler, dispatcher, request_id))
                }) else {
                    return Ok(());
                };

                let full_url = crate::http::request_url(&base_url, &request.target);
                let body_val = if request.body.is_empty() {
                    Value::Null
                } else {
                    match self.engine.ctx().make_owned_uint8array(request.body) {
                        Ok(arr) => arr,
                        Err(_) => Value::Null,
                    }
                };

                let args = [
                    Value::Num(request_id as f64),
                    handler,
                    Value::Str(full_url.into()),
                    Value::Str(request.method.into()),
                    body_val,
                ];
                if let Err(thrown) = self
                    .engine
                    .call_function(&dispatcher, Value::Undefined, &args)
                {
                    let msg = format_value_lossy(self.engine.ctx(), &thrown);
                    reply_http_request(
                        self.engine.ctx(),
                        request_id,
                        HttpResponse::internal_error(msg),
                    );
                }
            }
            CompletionEvent::WsEvent { ws_id, event } => {
                let is_close = matches!(event, WsEvent::Close { .. });
                let dispatcher = {
                    let state = self.engine.ctx().op_state();
                    if is_close {
                        if let Some(loop_state) = state.get_mut::<EventLoopState>() {
                            loop_state.remove_ws_sender(ws_id);
                        }
                    }
                    state.get::<WsDispatcher>().map(|d| d.0.clone())
                };
                let Some(dispatcher) = dispatcher else {
                    return Ok(());
                };
                let args: Vec<Value> = match event {
                    WsEvent::Open => vec![Value::Num(ws_id as f64), Value::Str("open".into())],
                    WsEvent::Text(text) => vec![
                        Value::Num(ws_id as f64),
                        Value::Str("text".into()),
                        Value::Str(text.into()),
                    ],
                    WsEvent::Binary(bytes) => {
                        let arr = self
                            .engine
                            .ctx()
                            .make_owned_uint8array(bytes)
                            .unwrap_or(Value::Null);
                        vec![Value::Num(ws_id as f64), Value::Str("binary".into()), arr]
                    }
                    WsEvent::Error(msg) => vec![
                        Value::Num(ws_id as f64),
                        Value::Str("error".into()),
                        Value::Str(msg.into()),
                    ],
                    WsEvent::Close {
                        code,
                        reason,
                        was_clean,
                    } => vec![
                        Value::Num(ws_id as f64),
                        Value::Str("close".into()),
                        Value::Num(code as f64),
                        Value::Str(reason.into()),
                        Value::Bool(was_clean),
                    ],
                };
                if let Err(thrown) = self
                    .engine
                    .call_function(&dispatcher, Value::Undefined, &args)
                {
                    let msg = format_value_lossy(self.engine.ctx(), &thrown);
                    if let Some(console) = self.engine.ctx().op_state().get_mut::<ConsoleState>() {
                        console.write_stderr(&format!("Uncaught WebSocket error: {msg}"));
                    }
                }
            }
            CompletionEvent::ReleaseHttpStream { request_id } => {
                if let Some(state) = self.engine.ctx().op_state().get_mut::<EventLoopState>() {
                    state.remove_active_stream(request_id);
                }
            }
            CompletionEvent::ShutdownRequested | CompletionEvent::DrainComplete => {}
        }
        Ok(())
    }
}

/// Best-effort string rendering of a JS value for return values and error reporting.
fn format_value_lossy(ctx: &mut Ctx, value: &Value) -> String {
    match ctx.coerce_string(value) {
        Ok(s) => s.to_string(),
        Err(_) => "<unprintable value>".to_string(),
    }
}

/// Fills `buf` with cryptographically secure random bytes from the OS CSPRNG.
pub fn fill_random_bytes(buf: &mut [u8]) -> Result<(), String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    rng.fill(buf)
        .map_err(|_| "OS CSPRNG failed to generate random bytes".to_string())
}

/// Creates a fresh `lumen` engine configured with Zia's safe default tier (bytecode).
pub fn new_default_engine() -> Engine {
    let mut engine = Engine::new();
    engine.set_tier(Tier::Bytecode);
    engine
}

/// Monotonic origin timestamp stored in `OpState` to back `performance.now()`.
#[derive(Debug, Clone, Copy)]
pub struct MonotonicClock(Instant);

impl MonotonicClock {
    pub fn elapsed_ms(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }
}

/// Computes a Web Crypto digest (`SHA-1`, `SHA-256`, `SHA-384`, `SHA-512`) using `ring`.
pub fn digest_bytes(algorithm: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let alg = match algorithm {
        "SHA-1" => &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-256" => &ring::digest::SHA256,
        "SHA-384" => &ring::digest::SHA384,
        "SHA-512" => &ring::digest::SHA512,
        other => return Err(format!("Unsupported digest algorithm: {other}")),
    };
    Ok(ring::digest::digest(alg, data).as_ref().to_vec())
}

fn hmac_algorithm(hash: &str) -> Result<ring::hmac::Algorithm, String> {
    match hash {
        "SHA-256" => Ok(ring::hmac::HMAC_SHA256),
        "SHA-384" => Ok(ring::hmac::HMAC_SHA384),
        "SHA-512" => Ok(ring::hmac::HMAC_SHA512),
        other => Err(format!("Unsupported HMAC hash: {other}")),
    }
}

/// Computes an HMAC signature using `ring`.
pub fn hmac_sign(hash: &str, key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    let alg = hmac_algorithm(hash)?;
    let signing_key = ring::hmac::Key::new(alg, key);
    Ok(ring::hmac::sign(&signing_key, data).as_ref().to_vec())
}

/// Verifies an HMAC signature in constant time using `ring`.
pub fn hmac_verify(hash: &str, key: &[u8], signature: &[u8], data: &[u8]) -> Result<bool, String> {
    let alg = hmac_algorithm(hash)?;
    let verify_key = ring::hmac::Key::new(alg, key);
    Ok(ring::hmac::verify(&verify_key, data, signature).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_engine_links_and_evaluates_js() {
        let mut engine = new_default_engine();
        let completion = engine.eval("1 + 2", true).expect("script should parse");
        match completion {
            Completion::Value(v) => assert_eq!(v, "3"),
            Completion::Throw { name, message } => {
                panic!("unexpected JS throw: {name}: {message}");
            }
        }
    }
}
