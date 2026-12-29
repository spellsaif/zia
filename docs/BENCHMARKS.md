# Zia v0.1 Release Benchmarks

Measurements taken on Linux (4 CPU cores, release profile: `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = true`, lean default features — `intl`/`temporal` off) using `python3 scripts/bench_keepalive.py` (`wrk 4.1.0`, `-t2 -c64 -d5s --latency`) comparing Zia (`Tier::Bytecode`) against Node.js `v22.23.5` and Bun `1.2.14`.

## Cold Start, Peak RSS & Binary Size

| Runtime | Binary Size | Cold Start (min / p50 / p99, n=20) | Peak RSS |
| :--- | :--- | :--- | :--- |
| **Zia (`perf/zia-optimizations`, `ClassAlloc`, stripped)** | **`15.04 MB`** | **`7.03 / 7.33 / 8.26 ms`** | **`12.12 MB`** |
| Zia (PR #15 `ClassAlloc`, stripped) | `15.00 MB` | `6.84 / 7.11 / 7.51 ms` | `12.12 MB` |
| Zia (system allocator, stripped) | `14.64 MB` | `7.31 / 8.10 / 13.05 ms` | `12.00 MB` |
| Bun `1.2.14` | — | `24.72 / 25.65 / 28.41 ms` | `23.24 MB` |
| Node.js `v22.23.5` | — | `56.16 / 60.76 / 69.98 ms` | `23.24 MB` |

> Zia beats the PRD `< 15 ms` cold-start target by **more than 2×** (`7.33 ms` p50, **8.3× faster than Node.js**, **3.5× faster than Bun**) and stays **39% under** the `< 20 MB` peak RSS budget (**nearly half** of Node.js and Bun).

## Keep-Alive HTTP Throughput (`wrk -t2 -c64 -d5s --latency`)

### Run C — `perf/zia-optimizations` (lazy headers, flat `Response`, sync fast path, `PreparedModule`, `ClassAlloc`)

| Server | Throughput | Ratio vs Node (1w) | Latency (p50 / p99) |
| :--- | :--- | :--- | :--- |
| **Zia `--workers=4` (`SO_REUSEPORT`, `ClassAlloc`)** | **`72,399 req/s`** | **`4.15×`** (`1.28×` Bun 1w) | **`0.60 ms` / `3.35 ms`** |
| **Zia `--workers=1` (`ClassAlloc`)** | **`46,804 req/s`** | **`2.68×`** (`0.83×` Bun 1w) | **`1.28 ms` / `2.61 ms`** |
| Node.js `v22.23.5` (`http.createServer`, 1 worker) | `17,452 req/s` | `1.00×` | `3.57 ms` / `11.05 ms` |
| Bun `1.2.14` (`Bun.serve`, 1 worker) | `56,688 req/s` | `3.25×` | `1.04 ms` / `2.57 ms` |

> Compared with PR #15 (`13,656` / `34,067 req/s`), the HTTP fast-path optimizations lifted single-worker `Zia.serve()` by **`3.43×`** (cutting p99 latency from `16.36 ms` → `2.61 ms`) and 4-worker `Zia.serve()` by **`2.13×`** (cutting p99 latency from `14.95 ms` → `3.35 ms`) — with both `Set-Cookie` and post-reply `req.headers` edge cases preserved.

### Run B — PR #15 `lumen::fastalloc::ClassAlloc` (before HTTP fast-path patch)

| Server | Throughput | Ratio vs Node (1w) | Latency (p50 / p99) |
| :--- | :--- | :--- | :--- |
| Zia `--workers=4` (`SO_REUSEPORT`, `ClassAlloc`) | `34,067 req/s` | `2.08×` | `1.57 ms` / `14.95 ms` |
| Zia `--workers=1` (`ClassAlloc`) | `13,656 req/s` | `0.83×` | `4.07 ms` / `16.36 ms` |
| Node.js `v22.23.5` (`http.createServer`, 1 worker) | `16,365 req/s` | `1.00×` | `3.82 ms` / `5.26 ms` |
| Bun `1.2.14` (`Bun.serve`, 1 worker) | `54,022 req/s` | `3.30×` | `1.06 ms` / `3.39 ms` |

### Run A — System Allocator Baseline (before `ClassAlloc`)

| Server | Throughput | Ratio vs Node (1w) | Latency (p50 / p99) |
| :--- | :--- | :--- | :--- |
| Zia `--workers=4` (`SO_REUSEPORT`, sysalloc) | `27,544 req/s` | `2.00×` | `1.78 ms` / `20.08 ms` |
| Zia `--workers=1` (sysalloc) | `9,049 req/s` | `0.66×` | `5.74 ms` / `30.66 ms` |
| Node.js `v22.23.5` (`http.createServer`, 1 worker) | `13,770 req/s` | `1.00×` | `4.16 ms` / `18.93 ms` |
| Bun `1.2.14` (`Bun.serve`, 1 worker) | `42,255 req/s` | `3.07×` | `1.27 ms` / `5.10 ms` |

### Allocator Decision: Keep `lumen::fastalloc::ClassAlloc`

- Relative to Node.js in the same host run, `ClassAlloc` lifted single-worker `Zia.serve()` from **`0.66×` → `0.83×` (+26% relative gain)** and 4-worker `Zia.serve()` from **`2.00×` → `2.08×`**, while cutting single-worker p99 latency nearly in half (`30.66 ms` → `16.36 ms`).
- Enables `lumen::fastalloc::trim()` invoked by `lumen`'s cycle collector after large sweeps (`garbage >= 50_000`).
- Trade-off: `+0.36 MB` stripped binary size (`14.64 MB` → `15.00 MB`) and `+0.12 MB` peak RSS (`12.00 MB` → `12.12 MB`), with zero `unsafe` code added to `zia-cli`.

> **Note:** Zia achieves these numbers in pure bytecode interpreter mode (`Tier::Bytecode`), without enabling `--jit`.

## Historical Smoke Baseline (`scripts/bench.py`, `Connection: close`)

| Metric | Value |
| :--- | :--- |
| Unstripped binary size (pre-PR #11) | `14.25 MB` |
| Cold start (n=30) | `9.77 ms` p50 (`7.97 ms` min, `24.62 ms` p99) |
| Peak RSS | `12.75 MB` (`13,056 KB`) |
| HTTP 1w / 4w (`Connection: close`, Python client) | `1,252 req/s` / `1,243 req/s` (client-limited) |

## Reproducing

```sh
cargo build --release -p zia-cli
python3 scripts/bench_keepalive.py   # requires wrk (optional: node, bun)
python3 scripts/bench.py             # pure-Python smoke regression harness
```

## Post-v0.1 Optimization Ideas
1. Precompile `web_http.js` / `serve.js` / `fetch.js` bootstrap snapshots to cut cold-start p50 even further.
2. Benchmark `--jit` mode and HTTP/2 multiplexed `h2c` workloads (`h2load` / `oha`).
3. Reduce per-request JS object allocations in `serve.js` (`new Request` / `Headers` fast path) to close the single-worker gap with Node.js and Bun.
