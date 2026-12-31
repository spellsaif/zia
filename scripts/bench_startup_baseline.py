#!/usr/bin/env python3
"""Repeatable startup baseline. Times fresh processes with warm OS caches.

This is a startup-only harness, not an HTTP throughput or RSS benchmark.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import random
import shutil
import subprocess
import tempfile
import time


def percentile(samples, p):
    ordered = sorted(samples)
    return ordered[max(0, math.ceil(len(ordered) * p) - 1)]


def measure(command, timeout):
    start = time.perf_counter_ns()
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return {"error": "timeout"}
    elapsed_ms = (time.perf_counter_ns() - start) / 1e6
    if result.returncode or result.stdout.strip() != "zia-bench-ok":
        return {"error": "unexpected exit or output", "exit": result.returncode,
                "stdout": result.stdout, "stderr": result.stderr}
    return {"ms": elapsed_ms}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--zia", default="target/release/zia")
    parser.add_argument("--runtimes", nargs="+", choices=["zia", "node", "bun", "deno"],
                        default=["zia", "node", "bun", "deno"])
    parser.add_argument("--runs", type=int, default=30)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument("--timeout", type=float, default=10)
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.runs < 1 or args.warmup < 0 or args.timeout <= 0:
        parser.error("invalid run count, warmup count or timeout")
    if len(set(args.runtimes)) != len(args.runtimes):
        parser.error("duplicate runtimes")
    info = {"platform": platform.platform(), "machine": platform.machine(),
            "cpu_count": os.cpu_count(), "seed": args.seed, "runs": args.runs,
            "warmup": args.warmup, "workload": 'console.log("zia-bench-ok")',
            "method": "wall time including process creation and captured output",
            "runtimes": {}, "order": []}
    rng = random.Random(args.seed)
    failed = False
    with tempfile.TemporaryDirectory(prefix="zia-startup-") as directory:
        source = Path(directory) / "hello.js"
        source.write_text(info["workload"] + "\n", encoding="utf-8")
        commands = {}
        for name in args.runtimes:
            binary = Path(args.zia).resolve() if name == "zia" else shutil.which(name)
            if not binary or not Path(binary).is_file():
                parser.error(f"runtime unavailable: {name}")
            binary = str(Path(binary).resolve())
            version = subprocess.run([binary, "--version"], capture_output=True,
                                     text=True, timeout=args.timeout, check=True).stdout.strip()
            digest = hashlib.sha256()
            with open(binary, "rb") as file:
                for chunk in iter(lambda: file.read(1024 * 1024), b""):
                    digest.update(chunk)
            command = [binary] + (["run"] if name in ("zia", "deno") else []) + [str(source)]
            commands[name] = command
            info["runtimes"][name] = {"version": version, "binary": binary,
                                       "sha256": digest.hexdigest(), "command": command,
                                       "warmups": [], "samples": []}
        for phase, count in (("warmups", args.warmup), ("samples", args.runs)):
            for _ in range(count):
                names = list(commands)
                rng.shuffle(names)
                info["order"].append({"phase": phase, "runtimes": names})
                for name in names:
                    record = measure(commands[name], args.timeout)
                    info["runtimes"][name][phase].append(record)
                    failed |= "error" in record
    for record in info["runtimes"].values():
        samples = [entry["ms"] for entry in record["samples"] if "ms" in entry]
        if samples:
            record["summary_ms"] = {"min": min(samples), "p50": percentile(samples, .5),
                                    "p99": percentile(samples, .99), "max": max(samples),
                                    "successful": len(samples)}
    args.output.write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
