#!/usr/bin/env python3
"""Reproducible benchmark harness for Zia release builds (cold start, RSS, HTTP)."""

import concurrent.futures
import os
import resource
import socket
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

BIN = Path("target/release/zia")


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def bench_cold_start(script: Path, runs: int = 30) -> tuple[float, float, float]:
    # Warm up filesystem cache once.
    subprocess.run([str(BIN), "run", str(script)], stdout=subprocess.DEVNULL, check=True)
    times_ms = []
    for _ in range(runs):
        t0 = time.perf_counter()
        subprocess.run([str(BIN), "run", str(script)], stdout=subprocess.DEVNULL, check=True)
        times_ms.append((time.perf_counter() - t0) * 1000.0)
    times_ms.sort()
    p50 = statistics.median(times_ms)
    p99 = times_ms[int(len(times_ms) * 0.99)]
    return min(times_ms), p50, p99


def bench_rss_kb(script: Path) -> int:
    # Measure peak RSS via /proc or GNU time fallback.
    if Path("/usr/bin/time").exists():
        res = subprocess.run(
            ["/usr/bin/time", "-f", "%M", str(BIN), "run", str(script)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            check=True,
        )
        return int(res.stderr.strip().splitlines()[-1])
    # Measure the individual child's peak RSS via wait4() on Unix so earlier children don't pollute it.
    if hasattr(os, "wait4"):
        proc = subprocess.Popen(
            [str(BIN), "run", str(script)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        _, status, ru = os.wait4(proc.pid, 0)
        if status != 0:
            raise subprocess.CalledProcessError(status, proc.args)
        return ru.ru_maxrss
    before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    subprocess.run([str(BIN), "run", str(script)], stdout=subprocess.DEVNULL, check=True)
    after = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    return max(after, before)


def bench_http(workers: int, total_requests: int = 1000, concurrency: int = 16) -> tuple[float, float, float]:
    port = find_free_port()
    with tempfile.NamedTemporaryFile("w", suffix=".ts", delete=False) as f:
        f.write(
            f"""
            const srv = Zia.serve({{ hostname: "127.0.0.1", port: {port} }}, () => new Response("ok"));
            console.log("READY:" + srv.port);
            """
        )
        server_path = Path(f.name)

    proc = subprocess.Popen(
        [str(BIN), "serve", f"--workers={workers}", str(server_path)],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        ready = proc.stdout.readline().strip()
        assert ready == f"READY:{port}", f"unexpected startup: {ready!r}"
        time.sleep(0.1)

        req = b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"

        def send_batch(count: int) -> list[float]:
            latencies = []
            for _ in range(count):
                t0 = time.perf_counter()
                with socket.create_connection(("127.0.0.1", port), timeout=5) as s:
                    s.sendall(req)
                    data = b""
                    while True:
                        chunk = s.recv(4096)
                        if not chunk:
                            break
                        data += chunk
                if b"200 OK" not in data:
                    raise RuntimeError(f"bad response: {data[:80]!r}")
                latencies.append((time.perf_counter() - t0) * 1000.0)
            return latencies

        per_worker = total_requests // concurrency
        t_start = time.perf_counter()
        all_lat = []
        with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as ex:
            for batch in ex.map(send_batch, [per_worker] * concurrency):
                all_lat.extend(batch)
        elapsed = time.perf_counter() - t_start
        all_lat.sort()
        rps = len(all_lat) / elapsed
        p50 = statistics.median(all_lat)
        p99 = all_lat[int(len(all_lat) * 0.99)]
        return rps, p50, p99
    finally:
        proc.terminate()
        proc.wait(timeout=5)
        server_path.unlink(missing_ok=True)


def main() -> None:
    if not BIN.exists():
        raise SystemExit("Build target/release/zia first: cargo build --release -p zia-cli")

    size_mb = BIN.stat().st_size / (1024 * 1024)
    print(f"binary_size_mb: {size_mb:.2f}")

    with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False) as f:
        f.write('console.log("hello");\n')
        hello_js = Path(f.name)

    try:
        min_ms, p50_ms, p99_ms = bench_cold_start(hello_js)
        print(f"cold_start_ms: min={min_ms:.2f} p50={p50_ms:.2f} p99={p99_ms:.2f}")

        rss_kb = bench_rss_kb(hello_js)
        print(f"peak_rss_mb: {rss_kb / 1024:.2f} ({rss_kb} KB)")
    finally:
        hello_js.unlink(missing_ok=True)

    cores = os.cpu_count() or 1
    rps_1, p50_1, p99_1 = bench_http(workers=1)
    print(f"http_1_worker: rps={rps_1:.0f} p50_ms={p50_1:.2f} p99_ms={p99_1:.2f}")
    if cores >= 2:
        rps_n, p50_n, p99_n = bench_http(workers=min(cores, 4))
        print(f"http_{min(cores, 4)}_workers: rps={rps_n:.0f} p50_ms={p50_n:.2f} p99_ms={p99_n:.2f}")


if __name__ == "__main__":
    main()
