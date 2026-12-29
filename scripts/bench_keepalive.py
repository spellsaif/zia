#!/usr/bin/env python3
"""Keep-alive wrk benchmark comparing Zia vs Node.js and Bun (plus cold start & RSS)."""

import os
import resource
import shutil
import socket
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ZIA_BIN = Path("target/release/zia")


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def bench_cold_start(cmd: list[str], runs: int = 20) -> tuple[float, float, float]:
    subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    times_ms = []
    for _ in range(runs):
        t0 = time.perf_counter()
        subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        times_ms.append((time.perf_counter() - t0) * 1000.0)
    times_ms.sort()
    p50 = statistics.median(times_ms)
    p99 = times_ms[int(len(times_ms) * 0.99)]
    return min(times_ms), p50, p99


def bench_rss_kb(cmd: list[str]) -> int:
    if Path("/usr/bin/time").exists():
        res = subprocess.run(
            ["/usr/bin/time", "-f", "%M", *cmd],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            check=True,
        )
        return int(res.stderr.strip().splitlines()[-1])
    before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    after = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    return max(after, before)


def wait_for_port(port: int, timeout: float = 5.0) -> None:
    deadline = time.perf_counter() + timeout
    while time.perf_counter() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                return
        except OSError:
            time.sleep(0.05)
    raise RuntimeError(f"server did not bind port {port} within {timeout}s")


def run_wrk(port: int, threads: int, connections: int, duration: str) -> str:
    res = subprocess.run(
        [
            "wrk",
            f"-t{threads}",
            f"-c{connections}",
            f"-d{duration}",
            "--latency",
            f"http://127.0.0.1:{port}/",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        check=True,
    )
    return res.stdout.strip()


def bench_server(
    label: str,
    cmd: list[str],
    port: int,
    threads: int,
    connections: int,
    duration: str,
) -> None:
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    try:
        wait_for_port(port)
        # Short warmup so JIT/caches stabilize before measurement.
        subprocess.run(
            ["wrk", "-t1", "-c8", "-d1s", f"http://127.0.0.1:{port}/"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        out = run_wrk(port, threads, connections, duration)
        print(f"\n=== {label} ===")
        print(out)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


def main() -> None:
    if not ZIA_BIN.exists():
        raise SystemExit("Build target/release/zia first: cargo build --release -p zia-cli")
    if not shutil.which("wrk"):
        raise SystemExit("Install wrk first (e.g. apt-get install wrk / brew install wrk)")

    size_mb = ZIA_BIN.stat().st_size / (1024 * 1024)
    print(f"zia_binary_size_mb: {size_mb:.2f}")

    cores = os.cpu_count() or 1
    wrk_threads = min(max(cores // 2, 1), 4)
    connections = 64
    duration = os.environ.get("BENCH_DURATION", "5s")
    print(f"host_cores: {cores}, wrk_threads: {wrk_threads}, connections: {connections}, duration: {duration}")

    with tempfile.TemporaryDirectory(prefix="zia-bench-") as tmp:
        tmp_dir = Path(tmp)
        hello_js = tmp_dir / "hello.js"
        hello_js.write_text('console.log("hello");\n')

        zia_srv = tmp_dir / "zia_server.js"
        node_srv = tmp_dir / "node_server.js"
        bun_srv = tmp_dir / "bun_server.js"

        for name, cmd in [
            ("zia", [str(ZIA_BIN), "run", str(hello_js)]),
            ("node", ["node", str(hello_js)]),
            ("bun", ["bun", "run", str(hello_js)]),
        ]:
            if not shutil.which(cmd[0]) and not Path(cmd[0]).exists():
                continue
            min_ms, p50_ms, p99_ms = bench_cold_start(cmd)
            rss_kb = bench_rss_kb(cmd)
            print(
                f"cold_start[{name}]: min={min_ms:.2f}ms p50={p50_ms:.2f}ms p99={p99_ms:.2f}ms "
                f"rss={rss_kb / 1024:.2f}MB"
            )

        p1 = find_free_port()
        zia_srv.write_text(
            f'Zia.serve({{ hostname: "127.0.0.1", port: {p1} }}, () => new Response("ok"));\n'
        )
        bench_server(
            "zia serve --workers=1",
            [str(ZIA_BIN), "serve", "--workers=1", str(zia_srv)],
            p1,
            wrk_threads,
            connections,
            duration,
        )

        if cores >= 2:
            workers = min(cores, 4)
            pn = find_free_port()
            zia_srv.write_text(
                f'Zia.serve({{ hostname: "127.0.0.1", port: {pn} }}, () => new Response("ok"));\n'
            )
            bench_server(
                f"zia serve --workers={workers}",
                [str(ZIA_BIN), "serve", f"--workers={workers}", str(zia_srv)],
                pn,
                wrk_threads,
                connections,
                duration,
            )

        if shutil.which("node"):
            p_node = find_free_port()
            node_srv.write_text(
                f'const http = require("http");\n'
                f'http.createServer((req, res) => {{\n'
                f'  res.writeHead(200, {{ "content-type": "text/plain", "content-length": "2" }});\n'
                f'  res.end("ok");\n'
                f'}}).listen({p_node}, "127.0.0.1");\n'
            )
            bench_server(
                "node http.createServer (1 worker)",
                ["node", str(node_srv)],
                p_node,
                wrk_threads,
                connections,
                duration,
            )

        if shutil.which("bun"):
            p_bun = find_free_port()
            bun_srv.write_text(
                f'Bun.serve({{ hostname: "127.0.0.1", port: {p_bun}, fetch: () => new Response("ok") }});\n'
            )
            bench_server(
                "bun Bun.serve (1 worker)",
                ["bun", "run", str(bun_srv)],
                p_bun,
                wrk_threads,
                connections,
                duration,
            )


if __name__ == "__main__":
    main()
