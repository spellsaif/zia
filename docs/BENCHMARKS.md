# Zia v0.1 Alpha Benchmarks

> **Alpha benchmark disclaimer — take these numbers with a grain of salt.** Zia is still an alpha runtime with a much narrower implementation scope than Bun and Node.js. Its lean default build omits optional Intl and Temporal features and does not yet carry the same breadth of APIs, compatibility layers, ecosystem integrations or tooling. These project-run microbenchmarks are limited to the documented test setup; they are not feature-equivalent comparisons, independent validation or a predictor of real-world performance. The numbers may change as Zia matures. Bun leads in several four-worker scenarios, and both Bun and Node.js lead Zia in the measured four-worker URL + Headers and POST JSON echo workloads.

**Reproducibility note:** The historical Run D values below were reported in [PR #17](https://github.com/spellsaif/zia/pull/17); the exact multi-process launch commands and workload implementation for that run were not committed. The original `scripts/bench_keepalive.py` tests plaintext only, with one and four Zia workers, and one Node.js/Bun server process each. Do not treat it as reproducing the complete Run D table. A four-way comparison is possible with Node.js [`cluster`](https://nodejs.org/api/cluster.html) processes and Bun [`reusePort`](https://bun.com/guides/http/cluster) processes. The new `scripts/bench_multicore.py` makes those configurations and workload definitions explicit for future runs; it is not the original Run D implementation, and numbers have not been remeasured by this change.

Measurements taken on Linux (4 CPU cores, release profile: `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = true`, lean default features — `intl`/`temporal` off); the original plaintext harness uses `python3 scripts/bench_keepalive.py` and Run D reports `wrk 4.1.0` (`-t2 -c64 -d5s --latency`) comparing Zia (bytecode for the startup/RSS measurements and earlier HTTP runs; auto-JIT for the unrestricted Run D HTTP tests) against Node.js `v22.23.5` and Bun `1.2.14`.

## Cold Start, Peak RSS & Binary Size

| Runtime | Binary Size | Cold Start (min / p50 / p99, n=20) | Peak RSS |
| :--- | :--- | :--- | :--- |
| **Zia (`perf/zia-optimizations`, `ClassAlloc`, stripped)** | **`15.04 MB`** | **`7.03 / 7.33 / 8.26 ms`** | **`12.12 MB`** |
| Zia (PR #15 `ClassAlloc`, stripped) | `15.00 MB` | `6.84 / 7.11 / 7.51 ms` | `12.12 MB` |
| Zia (system allocator, stripped) | `14.64 MB` | `7.31 / 8.10 / 13.05 ms` | `12.00 MB` |
| Bun `1.2.14` | — | `24.72 / 25.65 / 28.41 ms` | `23.24 MB` |
| Node.js `v22.23.5` | — | `56.16 / 60.76 / 69.98 ms` | `23.24 MB` |

> Zia beats the PRD `< 15 ms` cold-start target by **more than 2×** (`7.33 ms` p50, **8.3× faster than Node.js**, **3.5× faster than Bun**) and stays **39% under** the `< 20 MB` peak RSS budget (**nearly half** of Node.js and Bun).

## Keep-Alive HTTP Throughput (`wrk --latency`, Linux 4 cores)

### Historical Run D (reported in PR #17; exact original launch scripts unavailable) — `perf/http-and-runtime-fast-paths` (lazy `URL.searchParams` + `URLSearchParams` raw scan, fast `http://` URL parse, lazy `Headers._rawFlat`, `Response.json()` fast path, auto-JIT on unsandboxed `zia serve`)

| Scenario | Zia `0.1.0` (auto-JIT) | Node.js `v22.23.5` | Bun `1.2.14` | vs Node | vs Bun |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Plaintext 1w** (`-t2 -c64`) | **`70,426 req/s`** (`0.81/1.43ms`, `12.7MB`) | `18,160` (`40.9MB`) | `59,071` (`22.4MB`) | **3.88×** | **1.19×** |
| **Plaintext 4w** (`-t2 -c64`) | `80,939 req/s` (`0.50/2.68ms`, `18.0MB`) | `69,403` (`179.4MB`) | **`120,565`** (`105.5MB`) | **1.17×** | `0.67×` |
| **Plaintext 4w high-conc** (`-t4 -c256`) | `111,066 req/s` (`1.61/7.06ms`, `23.3MB`) | `57,333` (`195.2MB`, `219ms` p99) | **`140,238`** (`105.9MB`) | **1.94×** | `0.79×` |
| **JSON 1w** (`-t2 -c64`) | `59,617 req/s` (`0.96/1.82ms`, `12.7MB`) | `16,101` (`41.7MB`) | **`60,124`** (`23.2MB`) | **3.70×** | **0.99×** |
| **JSON 4w** (`-t2 -c64`) | `82,326 req/s` (`0.49/3.64ms`, `18.2MB`) | `66,166` (`178.4MB`) | **`106,435`** (`108.2MB`) | **1.24×** | `0.77×` |
| **URL + Headers 1w** (`-t2 -c64`) | `30,994 req/s` (`1.81/9.27ms`, `24.2MB`) | `14,396` (`41.9MB`) | **`38,370`** (`26.2MB`) | **2.15×** | **0.81×** |
| **URL + Headers 4w** (`-t2 -c64`) | `53,604 req/s` (`0.84/9.84ms`, `74.1MB`) | `56,070` (`177.7MB`) | **`88,869`** (`119.7MB`) | `0.96×` | `0.60×` |
| **POST JSON echo 1w** (`-t2 -c64`) | `28,950 req/s` (`1.98/9.06ms`, `18.3MB`) | `12,526` (`41.3MB`) | **`30,846`** (`38.2MB`) | **2.31×** | **0.94×** |
| **POST JSON echo 4w** (`-t2 -c64`) | `48,601 req/s` (`0.97/12.37ms`, `52.8MB`) | `51,751` (`175.0MB`) | **`84,790`** (`157.1MB`) | `0.94×` | `0.57×` |
| **`Connection: close` 4w** (`-t2 -c64`) | `22,693 req/s` (`1.06/8.48ms`, `24.1MB`, 0 err) | `7,511` (`185.6MB`) | `27,684` (`100.9MB`, 111k err) | **3.02×** | `0.82×` |

> **Key wins over PR #16:** `JSON 1w` jumped `27,732 → 59,617 req/s` (**2.15×**, RSS halved `23.8 → 12.7 MB`), `JSON 4w` jumped `48,245 → 82,326 req/s` (**1.71×**, RSS dropped **`63.6 → 18.2 MB`, −71%**), `URL + Headers 1w` jumped `11,825 → 30,994 req/s` (**2.62×**), and `POST JSON 1w` jumped `16,012 → 28,950 req/s` (**1.81×**).

### Run C — PR #16 `perf/zia-optimizations` (lazy headers, flat `Response`, sync fast path, `PreparedModule`, `ClassAlloc`, `Tier::Bytecode`)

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

> **Note:** The startup/RSS results and earlier HTTP runs used bytecode; Run D used auto-JIT for unrestricted `zia serve`.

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
python3 scripts/bench_keepalive.py   # plaintext; requires wrk (optional: node, bun)
python3 scripts/bench_multicore.py   # new Linux harness; requires wrk, node, bun
python3 scripts/bench.py             # pure-Python smoke regression harness
```

## Post-v0.1 Optimization Ideas
1. Precompile `web_http.js` / `serve.js` / `fetch.js` bootstrap snapshots to cut cold-start p50 even further.
2. Benchmark `--jit` mode and HTTP/2 multiplexed `h2c` workloads (`h2load` / `oha`).
3. Reduce per-request JS object allocations in `serve.js` (`new Request` / `Headers` fast path) to close the single-worker gap with Node.js and Bun.
