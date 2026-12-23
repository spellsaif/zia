# Zia v0.1 Release Benchmarks

Baseline measurements taken on Linux (release profile: `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, lean default features — `intl`/`temporal` off) using `python3 scripts/bench.py`.

## PRD Targets vs Measured Baseline

| Metric | PRD v1.0 Target | Measured (unstripped release) | Status |
| :--- | :--- | :--- | :--- |
| **Binary Size** | Single lean binary | `14.25 MB` | Baseline recorded |
| **Cold Start (`zia run hello.js`)** | `< 15 ms` | **`9.77 ms` p50** (`7.97 ms` min, `24.62 ms` p99, n=30) | **Beating target** |
| **Peak RSS (bytecode mode)** | `< 20 MB` | **`12.75 MB`** (`13,056 KB`) | **36% under budget** |
| **HTTP `1` worker (`Connection: close`)** | — | `1,252 req/s` (`10.45 ms` p50, `36.72 ms` p99) | Client-limited* |
| **HTTP `4` workers (`SO_REUSEPORT`)** | Beat Node.js under high concurrency | `1,243 req/s` (`10.69 ms` p50, `34.31 ms` p99) | Client-limited* |

> \* **Note on HTTP benchmark harness:** `scripts/bench.py` uses a pure-Python `ThreadPoolExecutor` opening a new TCP socket per request (`Connection: close`). It is a smoke/regression harness, not a saturating load generator; future comparisons against Node.js and Bun should use `oha` or `wrk` with HTTP keep-alive.

## Reproducing

```sh
cargo build --release -p zia-cli
python3 scripts/bench.py
```

## Optimization Ideas Surfaced
1. Switch `zia-cli` global allocator to `lumen::fastalloc::ClassAlloc` (opt-in allocator already exported by `lumen`) and compare RSS + throughput.
2. Add `strip = true` and measure stripped release binary size.
3. Add a keep-alive `oha`/`wrk` benchmark comparing `zia serve` vs Node.js and Bun.
4. Precompile `web_http.js` / `serve.js` / `fetch.js` bootstrap snapshots to cut cold-start p50 even further.
