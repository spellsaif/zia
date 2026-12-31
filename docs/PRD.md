# Product Requirements Document (PRD): Zia

**Project Name:** Zia  
**Binary Name:** `zia` (`zia run app.ts`)  
**Document Version:** 1.0 (Architecture R2 Locked — Opt-In Sandbox & JSONC Config)  
**Target Language:** 100% Pure Rust  
**Status:** Architecture Locked — Ready for Phase 1 Implementation  

---

## 1. Executive Summary

**Zia** is a next-generation, memory-safe, pure-Rust JavaScript and TypeScript runtime built for low memory footprint, predictable tail latency, and frictionless developer ergonomics.

Unlike legacy runtimes that bolt a C++ JavaScript engine (V8 or JavaScriptCore) onto a single-threaded readiness-based event loop (`libuv` or `Tokio`), Zia fuses the standalone, zero-dependency pure-Rust **`lumen`** JavaScript engine directly into a **thread-per-core completion-based I/O (`compio`)** architecture (`io_uring` on Linux, `IOCP` on Windows, `kqueue` on macOS).

Zia eliminates the C++ FFI boundary, prevents re-entrancy use-after-free (UAF) bugs at compile time, scales natively across CPU cores without shared locks, and offers Bun-style zero-friction execution by default with an opt-in `--sandbox` capability model configured via `zia.json` / `zia.jsonc`.

---

## 2. Problem Statement & Market Gap

Modern JavaScript runtimes force developers into painful trade-offs:
1. **C++ Engine & FFI Fragility:** Node.js (V8) and Bun (JavaScriptCore) rely on massive C++ engines. Crossing the JS↔OS boundary risks memory corruption and use-after-free crashes when re-entrant JS callbacks (e.g., `.valueOf()`, `.toString()`) detach buffers mid-operation.
2. **Legacy Readiness I/O & Single-Thread Bottlenecks:** Node.js relies on `libuv` (`epoll`/`kqueue` + background thread pools for disk I/O), resulting in high cold-start latency, bloated idle RAM, and manual multi-core clustering.
3. **Always-On JIT Attack Surface & RAM Bloat:** Running speculative multi-tier JIT compilers on every script inflates baseline memory usage and exposes the largest historical class of runtime zero-day vulnerabilities.
4. **All-or-Nothing Security UX:** Bun provides no built-in capability sandboxing, while Deno's default-deny CLI flags cause "flag fatigue" during everyday local development.

**Zia's Solution:** A single-binary, 100% Rust runtime combining `lumen` (100% `test262` compliance, toggleable bytecode/JIT tiers) with `compio` proactor I/O, thread-per-core isolation, compile-time buffer safety, and zero-friction defaults paired with an opt-in `--sandbox` mode.

---

## 3. Core Architectural Pillars (R2 Blueprint)

### 3.1 Pure-Rust Engine Embedding (`lumen` Engine Crate Only)
* Zia embeds **only** the standalone `lumen` JavaScript engine crate (leaving `lumen-runtime` behind).
* Because `lumen` is `!Send`, it maps naturally to Zia's **thread-per-core** model: each pinned OS thread owns its own isolated `lumen` instance with zero cross-thread locks.

### 3.2 Thread-Per-Core Completion I/O (`compio`)
* **Proactor Model:** Uses `compio` for native `io_uring` (Linux), `IOCP` (Windows), and `kqueue` (macOS), with automatic fallback to `epoll` in restricted container (`seccomp`) environments.
* **Multi-Core Scaling:** Spawns one pinned OS worker thread per CPU core, each running its own `compio` ring and sharing listening sockets via `SO_REUSEPORT`.
* **CPU Offload Pool:** Heavy synchronous tasks (hashing, compression, TLS handshakes, SQLite) are routed to `compio::runtime::spawn_blocking` so no core's event loop starves.

### 3.3 Two-Phase Argument Coercion & Lease-or-Copy Buffer Safety
* **Phase 1 (JS World):** Coerce and validate all JS arguments (`.toString()`, `.valueOf()`, object getters) into plain Rust types *before* acquiring any OS handles or submitting kernel operations.
* **Phase 2 (Pure Rust / OS World):** Execute I/O operations that JS cannot interrupt mid-flight.
* **Buffer Ownership:**
  * **Small payloads (< 4 KB):** Copy directly into pre-registered kernel ring buffers.
  * **Large payloads (≥ 4 KB):** Transfer ownership of pinned `Vec<u8>` allocations to the kernel via `compio`'s `BufResult` model (with future `lumen` fork support for zero-copy `ArrayBuffer` detachment/re-attachment).

### 3.4 Risk-Adaptive JIT Gating
* **Bytecode by Default for Scripts & Sandbox:** `zia run`, `zia eval`, and any execution under `--sandbox` default to `lumen`'s register-based bytecode interpreter (`Tier::Bytecode`), keeping baseline RAM low and removing the JIT attack surface.
* **Auto-JIT for Unsandboxed Servers:** Unsandboxed `zia serve` defaults to `Tier::Jit` when `"jit"` is `"auto"` or unset.
* **Explicit Override:** Passing `--jit` or setting `"jit": "jit"` in `zia.json` / `zia.jsonc` explicitly enables `lumen`'s native x86-64/ARM64 JIT tier (and `"jit": "bytecode"` forces bytecode even for `zia serve`). Note that an explicit `"jit": "jit"` in config is currently respected even when `--sandbox` is passed.

### 3.5 Opt-In Sandbox & Capability Permissions
* **Default Mode (Zero Friction):** `zia run app.ts` runs with full local system access by default (matching Node.js and Bun ergonomics) to avoid CLI flag fatigue.
* **Sandbox Mode (`--sandbox`):** Opt-in default-deny isolation for untrusted scripts, CI pipelines, and production deployments. When `--sandbox` is enabled, scripts start with zero OS privileges and must be granted explicit permissions via CLI flags or `zia.json` / `zia.jsonc`:
  * `--allow-read[=<paths>]`
  * `--allow-write[=<paths>]`
  * `--allow-net[=<hosts>]`
  * `--allow-env[=<vars>]`

### 3.6 JS-Native Configuration (`zia.json` / `zia.jsonc`)
* Supports both `zia.json` and `zia.jsonc` (JSON with `//` comments and trailing commas) with a published JSON Schema (`$schema`) for instant IDE autocomplete and validation.
* Example `zia.jsonc`:
```jsonc
{
  // Opt-in sandbox permissions (enforced when running with --sandbox)
  "permissions": {
    "read": ["./data"],
    "net": ["api.example.com"]
  },
  // Adaptive JIT setting: "auto" | "bytecode" | "jit"
  "jit": "auto"
}
```

### 3.7 Unified Memory-Pressure Governor
* Tracks per-isolate heap usage (via a lightweight telemetry patch to `lumen`), active I/O buffer pools, and cache sizes.
* Dynamically scales cache budgets up on high-RAM servers and aggressively reclaims idle buffers under OS memory pressure.

---

## 4. Workspace & Crate Architecture

Zia is structured as a modular Cargo workspace compiling to a single `zia` binary:

```text
zia/
├── Cargo.toml
├── crates/
│   ├── zia-cli/        # Binary entrypoint, CLI flag & zia.jsonc parsing, worker thread spawning
│   ├── zia-core/       # Thread-local event loop (lumen + compio), Promise table, Memory Governor
│   ├── zia-ops/        # Host APIs (Zia.readFile, Zia.serve, fetch, setTimeout, console)
│   └── zia-ts/         # TypeScript/JSX stripping (oxc-transform) & module resolution (oxc-resolver)
```

---

## 5. Functional Requirements

### 5.1 CLI Interface
* `zia run [flags] <file.js|ts>` — Execute a JavaScript or TypeScript file (unrestricted by default; pass `--sandbox` to enforce capabilities).
* `zia serve [flags] <file.js|ts>` — Run a multi-core HTTP server across all available CPU cores.
* `zia eval "<code>"` — Evaluate inline JS/TS from the command line.
* `zia --version` / `zia --help` — Display version, build info, and flags.

### 5.2 Core Web & Runtime APIs (MVP)
* **Console & Timers:** `console.log/warn/error`, `setTimeout`, `clearTimeout`, `setInterval`, `queueMicrotask`.
* **Filesystem (`Zia.*`):** `Zia.readFile`, `Zia.writeFile`, `Zia.readTextFile`, `Zia.stat` (all async, `compio`-backed, enforced when `--sandbox` is active).
* **Networking:** `Zia.serve(options, handler)` (HTTP/1.1 & HTTP/2, multi-core `SO_REUSEPORT`), Web-standard `fetch()`, `Request`, `Response`, `Headers`, `URL`.
* **TypeScript:** Zero-config `.ts` and `.tsx` execution via `oxc-transform` (type stripping, no slow type-checking at runtime).
* **ES Modules:** Native `import` / `export` resolution via `oxc-resolver`.

---

## 6. Non-Goals (Explicitly Out of Scope for v1.0)

To prevent scope creep and ensure Zia ships:
1. **No Full `node:*` Compatibility Layer:** Zia will not chase 100% drop-in Node.js API or C++ N-API native addon compatibility in v1.0. Web-standard APIs come first.
2. **No Built-in Package Manager, Bundler, or Linter:** Zia is a focused runtime, not a monolithic dev suite like Bun.
3. **No Built-in TypeScript Type-Checker:** Type stripping only; users run `tsc` or an IDE for static type checking.
4. **No Browser DOM / CSS / GPU Rendering:** Zia is strictly a server, CLI, and edge JavaScript/TypeScript runtime.

---

## 7. Non-Functional Requirements & Targets

| Metric | v1.0 Target | Measurement Method |
| :--- | :--- | :--- |
| **Cold Start Time** | `< 15 ms` (hello world) | `hyperfine 'zia run hello.js'` |
| **Idle Memory Footprint** | `< 20 MB` RSS (bytecode mode) | `/usr/bin/time -v` / OS RSS profiler |
| **HTTP Tail Latency (P99)** | Beat Node.js `libuv` under high concurrency | `oha` / `wrk` multi-core HTTP benchmark |
| **Memory Safety** | `0` unsafe blocks in `zia-ops` & `zia-cli` | `#![forbid(unsafe_code)]` lint enforcement |
| **ECMAScript Compliance** | Inherit `lumen`'s `test262` baseline | Automated CI test suite |

---

## 8. Phased Implementation Roadmap

### Phase 1: Walking Skeleton (Weeks 1–2)
* Scaffold the 4-crate Cargo workspace (`zia-cli`, `zia-core`, `zia-ops`, `zia-ts`).
* Embed the standalone `lumen` engine crate inside `zia-core`.
* Implement `zia run hello.js` with `console.log` and `queueMicrotask`.
* **Exit Gate:** `zia run hello.js` executes cleanly and exits with code 0.

### Phase 2: Async Proactor & Opt-In Sandbox (Weeks 3–4)
* Integrate `compio` into `zia-core`'s thread-local event loop.
* Implement the Promise resolution table bridging `compio` completions to `lumen` Promises.
* Build `setTimeout`, `Zia.readFile`, and `Zia.writeFile` using Two-Phase Argument Coercion, plus `zia.jsonc` parsing and `--sandbox` permission enforcement.
* **Exit Gate:** Async file I/O and timers work concurrently; unauthorized file reads fail with `PermissionDenied` when `--sandbox` is enabled.

### Phase 3: TypeScript & Multi-Core HTTP Server (Month 2)
* Wire `oxc-transform` and `oxc-resolver` into `zia-ts` for native `.ts` and ES module execution.
* Implement `Zia.serve()` with thread-per-core worker spawning and `SO_REUSEPORT`.
* Implement Web-standard `Request`, `Response`, `Headers`, and `fetch()`.
* **Exit Gate:** `zia serve app.ts` handles concurrent HTTP requests across all CPU cores.

### Phase 4: Benchmarking, Memory Governor & Hardening (Month 3+)
* Benchmark Zia against Node.js and Bun on cold start, RSS memory, and P99 HTTP latency.
* Add heap-byte accounting to a lightweight `lumen` fork to activate the Unified Memory-Pressure Governor.
* Add `--jit` risk-adaptive tier toggling and CI fuzzing for Two-Phase Coercion edge cases.
* **Exit Gate:** Public v0.1 binary release via GitHub Releases (Linux, macOS, Windows).