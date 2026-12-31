# Zia

A pure-Rust JavaScript and TypeScript runtime fusing the standalone [`lumen`](https://github.com/lucid-softworks/lumen) engine with thread-per-core completion I/O (`compio`), opt-in `--sandbox` capabilities, and zero-config TypeScript via Oxc.

**Status: alpha.** API coverage and behavior are evolving. Take the early benchmark numbers with a grain of salt: Zia's current lean implementation has a narrower scope than Bun or Node.js, so the tests are not feature-equivalent or a measure of production performance. The four-worker figures are historical results reported in [PR #17](https://github.com/spellsaif/zia/pull/17); its exact launch scripts were not committed. For repeatable new multi-core tests, see [the multi-core benchmark harness](scripts/bench_multicore.py). See the [website and documentation](https://spellsaif.github.io/zia/).

See [docs/PRD.md](docs/PRD.md) for the locked architecture and [docs/BENCHMARKS.md](docs/BENCHMARKS.md) for measured release numbers.

## Highlights

* **Pure Rust, single binary:** No C++ V8/JSC FFI boundary (`#![forbid(unsafe_code)]` enforced in `zia-cli` and `zia-ops`).
* **Early measurements (v0.1.0 alpha, `ClassAlloc`):** **`7.33 ms` p50 cold start** (measured against `60.76 ms` for Node.js v22.23.5 and `25.65 ms` for Bun 1.2.14 in this specific test), **`12.12 MB` peak RSS** in bytecode mode, **`15.04 MB` stripped binary**.
* **Proactor I/O:** `compio` (`io_uring` on Linux with `polling` fallback, `IOCP` on Windows, `kqueue` on macOS).
* **Multi-core HTTP/1.1, HTTP/2 & TLS:** `zia serve` spawns isolated thread-per-core workers sharing one port via `SO_REUSEPORT` (historical reported project-run microbenchmarks: **`70,426 req/s` 1w plaintext**, **`111,066 req/s` 4w high-concurrency plaintext** at `23.3 MB` RSS, **`82,326 req/s` 4w JSON** at `18.2 MB` RSS; see the full benchmark notes, including cases where Bun or Node.js leads), with auto-JIT (bytecode under `--sandbox`), `rustls` TLS (`{ cert, key }`), cleartext `h2c`, and TLS ALPN `h2`.
* **Native TypeScript & ESM:** `oxc_transformer` type stripping + `oxc_resolver` (`tsconfig.json` `paths`, `.js` → `.ts`/`.tsx` aliases, pure-ESM `node_modules`).
* **Opt-in Sandbox:** Zero-friction defaults; pass `--sandbox` to enforce `zia.json` / `zia.jsonc` and `--allow-*` capabilities (canonical symlink/traversal-safe paths, pre-DNS net checks).

## Quickstart

```sh
# Execute JavaScript or TypeScript (unrestricted by default)
zia run app.ts

# Inline evaluation
zia eval 'console.log("hello", 21 * 2)'

# Multi-core HTTP server (defaults to CPU core count)
zia serve --workers=4 server.ts

# Opt-in capability sandbox
zia run --sandbox --allow-read=./data --allow-net=127.0.0.1:8080 app.ts

# Explicitly opt in to lumen's native JIT tier
zia run --jit compute.ts
```

Example `zia.jsonc` (schema at [docs/zia.schema.json](docs/zia.schema.json)):

```jsonc
{
  "$schema": "./docs/zia.schema.json",
  "permissions": {
    "read": ["./data"],
    "write": ["./out"],
    "net": ["127.0.0.1:8080"],
    "env": ["API_KEY"]
  },
  "jit": "auto" // "auto" | "bytecode" | "jit"
}
```

## Implemented APIs

* **Core:** `console.log` / `warn` / `error`, `queueMicrotask`, `setTimeout`, `clearTimeout`, `setInterval`, `clearInterval`, `atob`, `btoa`, `performance.now()`, `structuredClone`, `AbortController`, `AbortSignal`, `DOMException`
* **Host (`Zia.*`):** `Zia.readFile`, `Zia.readTextFile`, `Zia.writeFile`, `Zia.stat` (async `compio::fs`, Two-Phase Argument Coercion), `Zia.env` (`get`, `has`, `toObject` under `--allow-env`), `Zia.serve(options, handler)` (HTTP/1.1 incl. chunked uploads/streaming, `h2c`, TLS ALPN `h2`, event-driven graceful `SIGINT`/`SIGTERM`/Ctrl+C draining; worker count is set via CLI `--workers=<n>`), `Zia.upgradeWebSocket(req)`, `Zia.workerId` / `Zia.workerCount`, `Zia.kv` (byte-bounded in-process TTL KV across workers)
* **Web & Networking:** `URL`, `URLSearchParams`, `Headers` (incl. `getSetCookie()`), `Request`, `Response`, `fetch()` (`http://` & `https://`, pull-based streaming `ReadableStream` bodies with mid-stream `AbortSignal` cancellation), `TextEncoder`, `TextDecoder` (`UTF-8`, `UTF-16LE`, `UTF-16BE`), `ReadableStream` / `WritableStream` / `TransformStream` / `TextEncoderStream` / `TextDecoderStream`, `Blob`, `File`, `FormData` (RFC 7578 multipart & urlencoded), `WebSocket` (`ws://` & `wss://` client + HTTP/HTTPS server upgrade, bounded queue + `bufferedAmount`), `crypto.randomUUID()`, `crypto.getRandomValues()`, `CryptoKey`, `crypto.subtle` (`digest`, `HMAC`, `ECDSA` P-256/P-384, `Ed25519`, `AES-GCM` 128/256, `HKDF`, `PBKDF2` via `ring`)

See [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md) for real-world npm package test results (`hono`, `zod`, `valibot`, `jose`).

## Workspace Layout

| Crate | Purpose | Safety |
| :--- | :--- | :--- |
| `crates/zia-cli` | `zia` binary (`run`, `serve`, `eval`), `ClassAlloc`, CLI flags, `zia.jsonc` discovery, fail-fast worker spawning | `#![forbid(unsafe_code)]` |
| `crates/zia-core` | `lumen` + lazy `compio` event loop, HTTP/1.1 + HTTP/2 (`h2`) + `rustls` TLS, RFC 6455 WebSocket codec, `ring` WebCrypto, graceful shutdown, `PromiseTable`, `Permissions`, `ZiaConfig`, `MemoryGovernor` (cycle GC) | Adapter boundary for `lumen` |
| `crates/zia-ops` | Host APIs (`console`, timers, `Zia.*`, Web Streams, `Blob`/`File`/`FormData`, Web HTTP, `Zia.serve`, `fetch`, WebCrypto, WebSocket) | `#![forbid(unsafe_code)]` |
| `crates/zia-ts` | TypeScript/JSX stripping (`oxc_transformer`) & module resolution (`oxc_resolver`) | Pure Rust |

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Optional `lumen` features are re-exported on `zia-core` (disabled by default to keep binaries and cold starts lean):

```sh
cargo test -p zia-core --features intl,temporal
```

## License

Zia is licensed under the [MIT License](LICENSE).
