//! Zia CLI binary entrypoint (`zia`).
//!
//! Enforces `#![forbid(unsafe_code)]` per the Zia PRD memory-safety requirement.

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use zia_core::{Permissions, Runtime, RuntimeConfig, SharedKv, Tier, WorkerInfo, ZiaConfig};
use zia_ops::install_core;

#[cfg(not(target_arch = "wasm32"))]
#[global_allocator]
static GLOBAL_ALLOC: zia_core::ClassAlloc = zia_core::ClassAlloc;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
Zia - Pure-Rust JavaScript & TypeScript runtime

Usage:
  zia run [flags] <file>   Execute a JavaScript or TypeScript file
  zia serve [flags] <file> Run a multi-core HTTP server (SO_REUSEPORT)
  zia eval [flags] <code>  Evaluate inline JavaScript
  zia --version, -V        Print version information
  zia --help, -h           Print this help message

Flags:
  --sandbox                Enable opt-in default-deny capability sandbox
  --allow-read[=<paths>]   Grant read access (comma-separated paths, or all if omitted)
  --allow-write[=<paths>]  Grant write access (comma-separated paths, or all if omitted)
  --allow-net[=<hosts>]    Grant network access (comma-separated hosts, or all if omitted)
  --allow-env[=<vars>]     Grant env access (comma-separated names, or all if omitted)
  --jit                    Enable lumen's native JIT tier
  --workers=<n>            Worker count for `zia serve` (default: CPU core count)
  --config=<path>          Load config from an explicit zia.json / zia.jsonc path";

#[derive(Default, Clone)]
struct CliFlags {
    sandbox: bool,
    jit: bool,
    workers: Option<usize>,
    config_path: Option<PathBuf>,
    allow_read_all: bool,
    allow_read: Vec<String>,
    allow_write_all: bool,
    allow_write: Vec<String>,
    allow_net_all: bool,
    allow_net: Vec<String>,
    allow_env_all: bool,
    allow_env: Vec<String>,
}

enum Command {
    Run { flags: CliFlags, file: String },
    Serve { flags: CliFlags, file: String },
    Eval { flags: CliFlags, code: String },
    Version,
    Help,
}

fn split_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn parse_flags_and_target(
    args: impl Iterator<Item = String>,
    missing_target_msg: &str,
) -> Result<(CliFlags, String), String> {
    let mut flags = CliFlags::default();
    let mut target: Option<String> = None;

    for arg in args {
        if target.is_some() {
            return Err(format!("unexpected extra argument: {arg}"));
        }
        if arg == "--sandbox" {
            flags.sandbox = true;
        } else if arg == "--jit" {
            flags.jit = true;
        } else if arg == "--allow-read" {
            flags.allow_read_all = true;
        } else if let Some(list) = arg.strip_prefix("--allow-read=") {
            flags.allow_read.extend(split_list(list));
        } else if arg == "--allow-write" {
            flags.allow_write_all = true;
        } else if let Some(list) = arg.strip_prefix("--allow-write=") {
            flags.allow_write.extend(split_list(list));
        } else if arg == "--allow-net" {
            flags.allow_net_all = true;
        } else if let Some(list) = arg.strip_prefix("--allow-net=") {
            flags.allow_net.extend(split_list(list));
        } else if arg == "--allow-env" {
            flags.allow_env_all = true;
        } else if let Some(list) = arg.strip_prefix("--allow-env=") {
            flags.allow_env.extend(split_list(list));
        } else if let Some(n) = arg.strip_prefix("--workers=") {
            let parsed = n
                .parse::<usize>()
                .ok()
                .filter(|v| *v >= 1)
                .ok_or_else(|| format!("invalid --workers value: {n}"))?;
            flags.workers = Some(parsed);
        } else if let Some(path) = arg.strip_prefix("--config=") {
            flags.config_path = Some(PathBuf::from(path));
        } else if arg.starts_with('-') {
            return Err(format!("unknown flag: {arg}"));
        } else {
            target = Some(arg);
        }
    }

    let target = target.ok_or_else(|| missing_target_msg.to_string())?;
    Ok((flags, target))
}

fn parse_args(args: Vec<String>) -> Result<Command, String> {
    let mut iter = args.into_iter();
    let Some(cmd) = iter.next() else {
        return Err("missing command".to_string());
    };

    match cmd.as_str() {
        "--version" | "-V" => Ok(Command::Version),
        "--help" | "-h" => Ok(Command::Help),
        "run" => {
            let (flags, file) = parse_flags_and_target(iter, "missing file path for `zia run`")?;
            Ok(Command::Run { flags, file })
        }
        "serve" => {
            let (flags, file) = parse_flags_and_target(iter, "missing file path for `zia serve`")?;
            Ok(Command::Serve { flags, file })
        }
        "eval" => {
            let (flags, code) =
                parse_flags_and_target(iter, "missing code argument for `zia eval`")?;
            Ok(Command::Eval { flags, code })
        }
        other => Err(format!("unknown command: {other}")),
    }
}

fn build_runtime_config(flags: &CliFlags, auto_jit: bool) -> Result<RuntimeConfig, String> {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let loaded = match &flags.config_path {
        Some(path) => {
            let cfg = ZiaConfig::load_file(path).map_err(|e| e.to_string())?;
            let base = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| cwd.clone());
            Some((base, cfg))
        }
        None => ZiaConfig::discover_in_dir(&cwd)
            .map_err(|e| e.to_string())?
            .map(|(path, cfg)| {
                let base = path
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| cwd.clone());
                (base, cfg)
            }),
    };

    let mut tier = match loaded.as_ref().map(|(_, cfg)| cfg.jit) {
        Some(zia_core::JitMode::Jit) => Tier::Jit,
        Some(zia_core::JitMode::Bytecode) => Tier::Bytecode,
        Some(zia_core::JitMode::Auto) | None => {
            if auto_jit && !flags.sandbox {
                Tier::Jit
            } else {
                Tier::Bytecode
            }
        }
    };
    if flags.jit {
        tier = Tier::Jit;
    }

    let permissions = if flags.sandbox {
        let mut perms = Permissions::sandboxed();
        if let Some((base_dir, cfg)) = &loaded {
            cfg.apply_permissions(&mut perms, base_dir);
        }
        if flags.allow_read_all {
            perms.allow_all_read();
        } else {
            for p in &flags.allow_read {
                perms.allow_read(p, &cwd);
            }
        }
        if flags.allow_write_all {
            perms.allow_all_write();
        } else {
            for p in &flags.allow_write {
                perms.allow_write(p, &cwd);
            }
        }
        if flags.allow_net_all {
            perms.allow_all_net();
        } else {
            for h in &flags.allow_net {
                perms.allow_net(h);
            }
        }
        if flags.allow_env_all {
            perms.allow_all_env();
        } else {
            for v in &flags.allow_env {
                perms.allow_env(v);
            }
        }
        perms
    } else {
        Permissions::unrestricted()
    };

    Ok(RuntimeConfig {
        tier,
        permissions,
        ..RuntimeConfig::default()
    })
}

fn execute_source(source: &str, flags: &CliFlags) -> ExitCode {
    let config = match build_runtime_config(flags, false) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(1);
        }
    };

    let mut rt = Runtime::with_config(config);
    install_core(&mut rt);
    match rt.eval_script(source) {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

struct PreparedModule {
    entry_key: Arc<str>,
    source: Arc<str>,
    base_config: RuntimeConfig,
}

fn prepare_module(
    path: &std::path::Path,
    flags: &CliFlags,
    auto_jit: bool,
) -> Result<PreparedModule, ExitCode> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = match fs::read_to_string(&canonical) {
        Ok(source) => source,
        Err(err) => {
            eprintln!("error: failed to read '{}': {err}", path.display());
            return Err(ExitCode::from(1));
        }
    };
    let source = match zia_ts::strip_typescript(&raw, &canonical) {
        Ok(js) => js,
        Err(err) => {
            eprintln!("SyntaxError: {err}");
            return Err(ExitCode::from(1));
        }
    };
    let base_config = match build_runtime_config(flags, auto_jit) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("error: {err}");
            return Err(ExitCode::from(1));
        }
    };
    Ok(PreparedModule {
        entry_key: Arc::from(canonical.to_string_lossy().into_owned()),
        source: Arc::from(source),
        base_config,
    })
}

fn run_prepared_module(source: &str, entry_key: &str, config: RuntimeConfig) -> ExitCode {
    let permissions = config.permissions.clone();
    let resolver = zia_ts::ModuleResolver::new();
    let mut rt = Runtime::with_config(config);
    install_core(&mut rt);

    let result = rt.eval_module_with_loader(source, entry_key, move |specifier, referrer, attr| {
        let referrer_path = std::path::Path::new(referrer);
        let resolved = resolver.resolve(specifier, referrer_path).ok()?;
        // Only the explicitly selected entry is loaded by the CLI. All imports
        // share the same read policy, including data modules and dynamic imports.
        let resolved = fs::canonicalize(resolved).ok()?;
        permissions.check_read(&resolved).ok()?;
        let key = resolved.to_string_lossy().into_owned();

        match attr {
            Some("bytes") => {
                let bytes = fs::read(&resolved).ok()?;
                let latin1: String = bytes.into_iter().map(char::from).collect();
                Some((key, latin1))
            }
            Some("json") | Some("text") => {
                let text = fs::read_to_string(&resolved).ok()?;
                Some((key, text))
            }
            _ => zia_ts::load_module_source(&resolved).ok(),
        }
    });

    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn execute_module(path: &std::path::Path, flags: &CliFlags) -> ExitCode {
    let prepared = match prepare_module(path, flags, false) {
        Ok(p) => p,
        Err(code) => return code,
    };
    run_prepared_module(&prepared.source, &prepared.entry_key, prepared.base_config)
}

#[cfg(target_os = "linux")]
fn cgroup_v2_cpu_limit() -> Option<usize> {
    let content = fs::read_to_string("/sys/fs/cgroup/cpu.max").ok()?;
    let mut parts = content.split_whitespace();
    let quota_str = parts.next()?;
    if quota_str == "max" {
        return None;
    }
    let quota: u64 = quota_str.parse().ok()?;
    let period: u64 = parts.next()?.parse().ok()?;
    if period == 0 {
        return None;
    }
    Some(quota.div_ceil(period).max(1) as usize)
}

fn default_worker_count() -> usize {
    #[cfg(windows)]
    {
        // Windows lacks kernel SO_REUSEPORT load-balancing; default to 1 worker.
        1
    }
    #[cfg(not(windows))]
    {
        let host = std::thread::available_parallelism().map_or(1, usize::from);
        #[cfg(target_os = "linux")]
        if let Some(limit) = cgroup_v2_cpu_limit() {
            return host.min(limit).max(1);
        }
        host
    }
}

fn execute_serve(file: String, flags: CliFlags) -> ExitCode {
    let workers = flags.workers.unwrap_or_else(default_worker_count);

    #[cfg(windows)]
    if workers > 1 {
        eprintln!(
            "warning: Windows does not support kernel SO_REUSEPORT load-balancing; consider --workers=1"
        );
    }

    // Read, strip TypeScript, and validate config once before spawning any worker threads.
    let prepared = match prepare_module(std::path::Path::new(&file), &flags, true) {
        Ok(p) => p,
        Err(code) => return code,
    };

    let shared_kv = SharedKv::new();
    let shutdown = zia_core::install_signal_handlers();

    if workers == 1 {
        let mut cfg = prepared.base_config;
        cfg.worker = WorkerInfo { id: 0, count: 1 };
        cfg.kv = shared_kv;
        cfg.shutdown = Some(shutdown);
        return run_prepared_module(&prepared.source, &prepared.entry_key, cfg);
    }

    let mut handles = Vec::with_capacity(workers);
    for idx in 0..workers {
        let source = Arc::clone(&prepared.source);
        let entry_key = Arc::clone(&prepared.entry_key);
        let mut cfg = prepared.base_config.clone();
        cfg.worker = WorkerInfo {
            id: idx,
            count: workers,
        };
        cfg.kv = shared_kv.clone();
        let worker_shutdown = shutdown.clone();
        cfg.shutdown = Some(worker_shutdown.clone());

        let handle = std::thread::Builder::new()
            .name(format!("zia-worker-{idx}"))
            .spawn(move || {
                struct WorkerExitGuard {
                    shutdown: zia_core::ShutdownSignal,
                    completed_cleanly: bool,
                }
                impl Drop for WorkerExitGuard {
                    fn drop(&mut self) {
                        if !self.completed_cleanly {
                            self.shutdown.request();
                        }
                    }
                }
                let mut guard = WorkerExitGuard {
                    shutdown: worker_shutdown,
                    completed_cleanly: false,
                };
                let code = run_prepared_module(&source, &entry_key, cfg);
                if code == ExitCode::SUCCESS {
                    guard.completed_cleanly = true;
                }
                code
            });
        match handle {
            Ok(h) => handles.push(h),
            Err(err) => {
                eprintln!("error: failed to spawn worker {idx}: {err}");
                shutdown.request();
                for h in handles {
                    let _ = h.join();
                }
                return ExitCode::from(1);
            }
        }
    }

    let mut exit_code = ExitCode::SUCCESS;
    for handle in handles {
        match handle.join() {
            Ok(code) => {
                if code != ExitCode::SUCCESS {
                    exit_code = code;
                }
            }
            Err(_) => exit_code = ExitCode::from(1),
        }
    }
    exit_code
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let command = match parse_args(args) {
        Ok(cmd) => cmd,
        Err(msg) => {
            eprintln!("error: {msg}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match command {
        Command::Version => {
            println!("zia {VERSION}");
            ExitCode::SUCCESS
        }
        Command::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Command::Run { flags, file } => execute_module(std::path::Path::new(&file), &flags),
        Command::Serve { flags, file } => execute_serve(file, flags),
        Command::Eval { flags, code } => execute_source(&code, &flags),
    }
}
