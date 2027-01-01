<p align="center">
  <img src="docs/logo.png" width="120" alt="Zia">
</p>

<h1 align="center">Zia</h1>

<p align="center">
  A pure-Rust JavaScript and TypeScript runtime built on <a href="https://github.com/lucid-softworks/lumen">lumen</a>, completion-based I/O (<code>compio</code>), and Oxc.
</p>

<p align="center">
  <a href="https://spellsaif.github.io/zia/">Documentation</a> ·
  <a href="https://github.com/spellsaif/zia/releases/tag/v0.1.0">Releases</a> ·
  <a href="docs/COMPATIBILITY.md">Compatibility</a> ·
  <a href="docs/BENCHMARKS.md">Benchmarks</a> ·
  <a href="SECURITY.md">Security</a>
</p>

---

Zia is a single-binary, Web-Standards-first JS/TS runtime in pure Rust. It pairs the [`lumen`](https://github.com/lucid-softworks/lumen) engine (`v0.2.0`) with thread-per-core completion I/O (`compio`), zero-config TypeScript stripping (`oxc_transformer` + `oxc_resolver`), and an opt-in `--sandbox` capability model.

> **Status: alpha (`v0.1.0`).** APIs and performance are still evolving. Zia intentionally targets a narrower Web-standard surface than Node.js or Bun—see [Scope & Non-Goals](#scope--non-goals) below.

## At a Glance (`v0.1.0`)

Measured on a 4-vCPU, 15 GiB Linux VM against release builds with `lumen v0.2.0`:

| Metric | Value | Notes |
| :--- | :--- | :--- |
| Stripped binary | **`16.23 MiB`** | `6.26–7.07 MiB` compressed release archives |
| Cold start (`hello.js`) | **`9.04 ms` p50** | `8.16 ms` min, `10.46 ms` p99 (`n=40`) |
| Peak RSS (`hello.js`) | **`12.25 MiB`** | `os.wait4` median |
| Idle `zia serve` | **`0.0%` CPU** | Event-driven shutdown (0 wakeups/s); `11.26 MiB` RSS (1w), `15.62 MiB` (4w) |
| HTTP/1.1 plaintext (1w / 4w) | **`39.5k` / `58.7k req/s`** | `c=64` keep-alive; `p50 1.52 / 0.96 ms`, `15.5 / 21.6 MiB` RSS |
| HTTP/1.1 JSON (1w / 4w) | **`37.5k` / `55.2k req/s`** | `c=64` keep-alive; `p50 1.57 / 0.98 ms`, `15.4 / 20.8 MiB` RSS |

<details>
<summary>Benchmark caveats</summary>

* Loopback single-host microbenchmarks measure the current lean runtime and are **not** feature-equivalent comparisons against Node.js or Bun.
* In a separate non-interleaved cold-start run on the same VM, Zia measured `9.99 ms` vs Bun 1.2.14 (`27.45 ms`) and Node.js v22.23.5 (`65.26 ms`).
* Historical PR #17 numbers and the repeatable harness (`scripts/bench_multicore.py`) are documented in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

</details>

## Install

**Linux / macOS** (Linux glibc x64/ARM64 and Apple Silicon):

```sh
curl -fsSL https://spellsaif.github.io/zia/install.sh | sh
```

**Windows x64** (PowerShell):

```powershell
irm https://spellsaif.github.io/zia/install.ps1 | iex
```

Both installers download the latest published release and verify the archive's SHA-256 checksum. No administrator privileges needed. Review the [shell installer](website/dist/install.sh) or [PowerShell installer](website/dist/install.ps1) before executing it. See the [installation guide](https://spellsaif.github.io/zia/docs/#installation) for version pinning, custom install directories, and PATH configuration.

Alternatively, download a prebuilt archive (with `.sha256` checksums) from the [v0.1.0 release](https://github.com/spellsaif/zia/releases/tag/v0.1.0):

| Platform | Archive |
| :--- | :--- |
| Linux (`x86_64`) | `zia-x86_64-unknown-linux-gnu.tar.gz` |
| Linux (`aarch64`) | `zia-aarch64-unknown-linux-gnu.tar.gz` |
| macOS (`aarch64`) | `zia-aarch64-apple-darwin.tar.gz` |
| Windows (`x86_64`) | `zia-x86_64-pc-windows-msvc.zip` |

Or build from source (requires Rust `1.88+`):

```sh
git clone https://github.com/spellsaif/zia.git
cd zia
cargo build --release
# Binary is at ./target/release/zia
```

## Quickstart

```sh
# Execute JavaScript or TypeScript (unrestricted by default)
zia run app.ts

# Inline evaluation
zia eval 'console.log("hello", 21 * 2)'

# Multi-core HTTP server (defaults to CPU core count via SO_REUSEPORT)
zia serve --workers=4 server.ts

# Opt-in capability sandbox
zia run --sandbox --allow-read=./data --allow-net=127.0.0.1:8080 app.ts

# Explicitly opt in to lumen's native JIT tier
zia run --jit compute.ts
```

## Examples

### HTTP Server, Streaming, and WebSockets

```ts
Zia.serve({ hostname: "127.0.0.1", port: 8000 }, (req) => {
  const url = new URL(req.url);

  if (url.pathname === "/ws") {
    const { socket, response } = Zia.upgradeWebSocket(req);
    socket.onmessage = (event) => {
      if (socket.bufferedAmount < 65_536) {
        socket.send(`echo: ${event.data}`);
      }
    };
    return response;
  }

  if (url.pathname === "/stream") {
    const encoder = new TextEncoder();
    const stream = new ReadableStream({
      start(controller) {
        controller.enqueue(encoder.encode("hello "));
        controller.enqueue(encoder.encode("zia"));
        controller.close();
      },
    });
    return new Response(stream, {
      headers: { "content-type": "text/plain; charset=utf-8" },
    });
  }

  return Response.json({ hello: "world", worker: Zia.workerId });
});
```

Pass `{ cert, key }` in `Zia.serve(...)` to enable `rustls` TLS with ALPN `h2` (cleartext `h2c` is also supported). Worker count is configured via `--workers=<n>` on the CLI. Shutdown on `SIGINT` / `SIGTERM` / Ctrl+C drains active HTTP/1.1, HTTP/2 (`GOAWAY`), and WebSocket (`1001`) connections without polling.

### Streaming `fetch()`

```ts
const res = await fetch("http://127.0.0.1:8000/stream");
const decoder = new TextDecoder();
let out = "";

for await (const chunk of res.body!) {
  out += decoder.decode(chunk, { stream: true });
}
out += decoder.decode();
console.log(out);
```

### Opt-in Sandbox Configuration (`zia.jsonc`)

Use `zia run --sandbox` with auto-discovered `zia.json` / `zia.jsonc` (or `--config=<path>`). Schema is at [docs/zia.schema.json](docs/zia.schema.json):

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

## Capabilities

| Area | Implemented APIs & Features |
| :--- | :--- |
| **Core** | `console` (`log` / `warn` / `error`), `queueMicrotask`, `setTimeout` / `setInterval` (+ `clear*`), `atob` / `btoa`, `performance.now()`, `structuredClone`, `AbortController`, `AbortSignal`, `DOMException` |
| **Host (`Zia.*`)** | `Zia.readFile`, `Zia.readTextFile`, `Zia.writeFile`, `Zia.stat` (async `compio::fs`), `Zia.env` (`get`, `has`, `toObject`), `Zia.serve`, `Zia.upgradeWebSocket`, `Zia.workerId` / `Zia.workerCount`, `Zia.kv` (byte-bounded in-process TTL KV across workers) |
| **Web & HTTP** | `URL`, `URLSearchParams`, `Headers` (incl. `getSetCookie()`), `Request`, `Response`, `fetch()` (`http://` & `https://`, pull-based streaming `ReadableStream` bodies, mid-stream `AbortSignal`), `Blob`, `File`, `FormData` (RFC 7578 multipart & urlencoded) |
| **Streams & Encoding** | `ReadableStream`, `WritableStream`, `TransformStream`, `TextEncoderStream`, `TextDecoderStream`, `TextEncoder`, `TextDecoder` (`UTF-8`, `UTF-16LE`, `UTF-16BE`) |
| **WebSockets** | `WebSocket` (`ws://` & `wss://` client + HTTP/HTTPS server upgrade), bounded send queues, control-frame priority, `bufferedAmount` |
| **WebCrypto (`ring`)** | `crypto.randomUUID()`, `crypto.getRandomValues()`, `CryptoKey`, `crypto.subtle` (`digest`, `HMAC`, `ECDSA` P-256/P-384, `Ed25519`, `AES-GCM` 128/256, `HKDF`, `PBKDF2`) |
| **TypeScript & ESM** | Zero-config TS/JSX stripping (`oxc_transformer`) and module resolution (`oxc_resolver`, `tsconfig.json` `paths`, `.js` → `.ts`/`.tsx`, pure-ESM `node_modules`) |
| **Reliability** | Per-worker connection caps, HTTP/TLS/fetch timeouts, chunked request decoding (`413` on oversized bodies), native-vs-JS memory accounting with backoff, event-driven graceful shutdown |

Tested pure-ESM packages (`hono`, `zod`, `valibot`, `jose`) are tracked in [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md).

## Architecture

Zia keeps a thread-per-core design with no global connection locks, no second async runtime, and no C++ engine FFI boundary. `compio` drives `io_uring` on Linux (with `polling` fallback), `IOCP` on Windows, and `kqueue` on macOS.

| Crate | Responsibility | Safety |
| :--- | :--- | :--- |
| `crates/zia-cli` | `zia` binary (`run`, `serve`, `eval`), `ClassAlloc`, CLI flags, `zia.jsonc` discovery, fail-fast worker spawning | `#![forbid(unsafe_code)]` |
| `crates/zia-core` | `lumen` + lazy `compio` event loop, HTTP/1.1 + HTTP/2 (`h2`) + `rustls` TLS, RFC 6455 WebSocket codec, `ring` WebCrypto, graceful shutdown, `Permissions`, `MemoryGovernor` | Adapter boundary for `lumen` |
| `crates/zia-ops` | Host APIs (`console`, timers, `Zia.*`, Web Streams, `Blob`/`File`/`FormData`, Web HTTP, `Zia.serve`, `fetch`, WebCrypto, WebSocket) | `#![forbid(unsafe_code)]` |
| `crates/zia-ts` | TypeScript/JSX stripping (`oxc_transformer`) & module resolution (`oxc_resolver`) | Pure Rust |

See [docs/PRD.md](docs/PRD.md) and [docs/ENGINEERING.md](docs/ENGINEERING.md) for the locked design constraints.

## Scope & Non-Goals

To keep Zia small, predictable, and focused on Web Standards, it does **not** currently provide:

* Node.js built-ins (`node:*`), CommonJS (`require()`), or N-API native addons
* A built-in package manager, bundler, or test runner
* OS-level isolation — `--sandbox` is an in-process capability boundary (canonical symlink/traversal-safe paths and pre-DNS host checks), not a VM, container, or `seccomp` jail

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Optional `lumen` features are re-exported on `zia-core` and stay disabled by default to keep binaries and cold starts lean:

```sh
cargo test -p zia-core --features intl,temporal
```

## Security & License

* Report vulnerabilities privately via GitHub Private Vulnerability Reporting — see [SECURITY.md](SECURITY.md).
* Licensed under the [MIT License](LICENSE).
* Built on [`lumen`](https://github.com/lucid-softworks/lumen), [`compio`](https://github.com/compio-rs/compio), and [`oxc`](https://github.com/oxc-project/oxc).
