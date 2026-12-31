#!/usr/bin/env python3
"""Bounded loopback streaming comparison; Linux process RSS snapshots only."""
import argparse
import http.client
import json
import os
import random
import selectors
import statistics
import subprocess
import tempfile
import threading
import time
from pathlib import Path

PAYLOAD = 2 * 1024 * 1024
FIXTURE = r'''
const chunk = new TextEncoder().encode("x".repeat(65536));
const server = Zia.serve({hostname: "127.0.0.1", port: 0}, () => {
    let remaining = 32;
    return new Response(new ReadableStream({
        pull(controller) {
            if (remaining-- > 0) controller.enqueue(chunk);
            else controller.close();
        }
    }));
});
console.log("PORT:" + server.port);
'''


def rss_kib(pid):
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1])
    except (FileNotFoundError, ProcessLookupError):
        return None
    return None


def trial(binary, fixture, delay):
    proc = subprocess.Popen(
        [str(binary), "run", str(fixture)],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    stop = threading.Event()
    samples = []
    sampler = None
    client = None
    try:
        with selectors.DefaultSelector() as sel:
            sel.register(proc.stdout, selectors.EVENT_READ)
            deadline = time.monotonic() + 15
            port = None
            while time.monotonic() < deadline and port is None:
                if not sel.select(timeout=max(0, deadline - time.monotonic())):
                    break
                line = proc.stdout.readline()
                if not line:
                    break
                if line.startswith("PORT:"):
                    port = int(line.split(":", 1)[1])
            if port is None:
                raise RuntimeError(f"fixture did not report a port: {binary}")
        initial = rss_kib(proc.pid)

        def sample():
            while not stop.is_set():
                rss = rss_kib(proc.pid)
                if rss is not None:
                    samples.append(rss)
                stop.wait(0.005)

        sampler = threading.Thread(target=sample)
        sampler.start()
        client = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
        start = time.perf_counter()
        client.request("GET", "/")
        response = client.getresponse()
        if response.status != 200:
            raise RuntimeError(f"unexpected status {response.status}")
        received = 0
        first = None
        while True:
            chunk = response.read(16384)
            if not chunk:
                break
            if first is None:
                first = time.perf_counter() - start
            if chunk != b"x" * len(chunk):
                raise RuntimeError("body integrity failure")
            received += len(chunk)
            if received > PAYLOAD:
                raise RuntimeError("unexpected body length")
            if delay:
                time.sleep(delay)
        elapsed = time.perf_counter() - start
        if received != PAYLOAD:
            raise RuntimeError(f"unexpected body length {received}")
        rss = rss_kib(proc.pid)
        if rss is not None:
            samples.append(rss)
        stop.set()
        sampler.join()
        if initial is None or not samples:
            raise RuntimeError("no Linux RSS measurement")
        return {
            "bytes": received, "elapsed_ms": elapsed * 1000,
            "first_read_ms": first * 1000,
            "mib_per_second": received / (1024 * 1024) / elapsed,
            "initial_rss_kib": initial, "sampled_peak_rss_kib": max(samples + [initial]),
            "rss_sample_count": len(samples),
        }
    finally:
        stop.set()
        if sampler:
            sampler.join()
        if client:
            client.close()
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        proc.stdout.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--repeats", type=int, default=5, choices=range(2, 11))
    parser.add_argument("--output", type=Path, default=Path("stream-comparison.json"))
    args = parser.parse_args()
    binaries = {"baseline": args.baseline.resolve(), "candidate": args.candidate.resolve()}
    rng = random.Random(42)
    rows = []
    with tempfile.TemporaryDirectory() as directory:
        fixture = Path(directory) / "stream.js"
        fixture.write_text(FIXTURE)
        for repeat in range(args.repeats):
            order = [(name, mode) for name in binaries for mode in ("fast", "paced")]
            rng.shuffle(order)
            for name, mode in order:
                result = trial(binaries[name], fixture, 0.001 if mode == "paced" else 0)
                rows.append({"binary": name, "mode": mode, "repeat": repeat, **result})
    summary = {}
    for name in binaries:
        for mode in ("fast", "paced"):
            subset = [r for r in rows if r["binary"] == name and r["mode"] == mode]
            summary[f"{name}/{mode}"] = {
                key: statistics.median(r[key] for r in subset)
                for key in ("elapsed_ms", "first_read_ms", "mib_per_second",
                            "initial_rss_kib", "sampled_peak_rss_kib")
            }
    report = {"platform": os.uname()._asdict() if hasattr(os.uname(), "_asdict") else list(os.uname()),
              "payload_bytes": PAYLOAD, "seed": 42, "samples": rows, "medians": summary,
              "note": "RSS sampled every 5ms, not true peak or heap accounting; one loopback request at a time."}
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
