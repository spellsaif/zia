#!/usr/bin/env python3
"""Phase-level abort microbenchmarks; not a sampling profiler or end-to-end test.

Each stage runs in a fresh process, with setup/verification outside the timed
region. Baseline/candidate order alternates; keep every sample. Stages are
independent and their medians must not be added/subtracted as a CPU profile.
"""
import json
import math
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

N = 10000
ROUNDS = 7
PREPARE = """
const controllers = [];
for (let i = 0; i < N; i++) controllers.push(new AbortController());
"""
REGISTER = """
let calls = 0;
const callback = () => { calls++; };
for (let i = 0; i < N; i++)
  controllers[i].signal.addEventListener("abort", callback, {once:true});
"""
VERIFY_ABORTED = """
for (let i = 0; i < N; i++)
  if (!controllers[i].signal.aborted) throw new Error("signal not aborted");
"""
VERIFY_EXPLICIT = VERIFY_ABORTED + """
for (let i = 0; i < N; i++)
  if (controllers[i].signal.reason !== "stop") throw new Error("wrong reason");
"""
VERIFY_DEFAULT = VERIFY_ABORTED + """
for (let i = 0; i < N; i++)
  if (controllers[i].signal.reason.name !== "AbortError") throw new Error("wrong reason");
"""
VERIFY_CALLBACKS = """
if (calls !== N) throw new Error("wrong listener count");
"""
STAGES = {
    "construct_controller": (
        "const controllers = [];",
        "for (let i = 0; i < N; i++) controllers.push(new AbortController());",
        """
if (controllers.length !== N) throw new Error("wrong controller count");
for (let i = 0; i < N; i++)
  if (controllers[i].signal.aborted) throw new Error("already aborted");
""",
    ),
    "register_once_listener": (
        PREPARE + "let calls = 0; const callback = () => { calls++; };",
        """
for (let i = 0; i < N; i++)
  controllers[i].signal.addEventListener("abort", callback, {once:true});
""",
        'for (let i = 0; i < N; i++) controllers[i].abort("stop");' + VERIFY_CALLBACKS,
    ),
    "abort_no_listener_explicit": (
        PREPARE,
        'for (let i = 0; i < N; i++) controllers[i].abort("stop");',
        VERIFY_EXPLICIT,
    ),
    "abort_no_listener_default": (
        PREPARE,
        "for (let i = 0; i < N; i++) controllers[i].abort();",
        VERIFY_DEFAULT,
    ),
    "abort_once_listener_explicit": (
        PREPARE + REGISTER,
        'for (let i = 0; i < N; i++) controllers[i].abort("stop");',
        VERIFY_EXPLICIT + VERIFY_CALLBACKS,
    ),
    "abort_once_listener_default": (
        PREPARE + REGISTER,
        "for (let i = 0; i < N; i++) controllers[i].abort();",
        VERIFY_DEFAULT + VERIFY_CALLBACKS,
    ),
    "remove_listener": (
        PREPARE + REGISTER,
        """
for (let i = 0; i < N; i++)
  controllers[i].signal.removeEventListener("abort", callback);
""",
        """
for (let i = 0; i < N; i++) controllers[i].abort("stop");
if (calls !== 0) throw new Error("removed listener fired");
""",
    ),
}
CANDIDATE_ONLY = {
    "construct_event": (
        "const events = [];",
        'for (let i = 0; i < N; i++) events.push(new Event("abort"));',
        """
if (events.length !== N) throw new Error("wrong event count");
for (let i = 0; i < N; i++)
  if (events[i].type !== "abort") throw new Error("wrong event type");
""",
    ),
    "dispatch_existing_event": (
        """
const target = new EventTarget();
const event = new Event("abort");
let calls = 0;
target.addEventListener("abort", () => { calls++; });
""",
        "for (let i = 0; i < N; i++) target.dispatchEvent(event);",
        VERIFY_CALLBACKS,
    ),
}

def measure(binary, script):
    begin = time.perf_counter()
    p = subprocess.run([binary, "run", str(script)], capture_output=True, text=True,
                       timeout=90, check=True)
    elapsed = (time.perf_counter() - begin) * 1000
    sample = json.loads(p.stdout)
    if sample["operations"] != N or not math.isfinite(sample["elapsed_ms"]) or sample["elapsed_ms"] <= 0:
        raise ValueError(f"Invalid sample: {sample}")
    sample["process_ms"] = elapsed
    return sample


def run_stage(name, parts, binaries, directory):
    setup, body, verify = parts
    source = (
        f"const N = {N};\n" + setup +
        "\nconst start = performance.now();\n" + body +
        "\nconst elapsed = performance.now() - start;\n" + verify +
        "\nconsole.log(JSON.stringify({elapsed_ms:elapsed, operations:N}));\n"
    )
    script = directory / (name + ".js")
    script.write_text(source, encoding="utf-8")
    samples = {label: [] for label, _ in binaries}
    for i in range(ROUNDS):
        order = binaries if i % 2 == 0 else list(reversed(binaries))
        for label, binary in order:
            sample = measure(binary, script)
            sample["warmup"] = i == 0
            samples[label].append(sample)
    medians = {
        label: statistics.median(s["elapsed_ms"] for s in runs if not s["warmup"])
        for label, runs in samples.items()
    }
    result = {"samples": samples, "median_ms": medians}
    if "baseline" in medians:
        result["candidate_over_baseline"] = medians["candidate"] / medians["baseline"]
    return result


def main():
    baseline, candidate = sys.argv[1:]
    report = {"operations": N, "rounds": ROUNDS, "warmup_rounds": 1,
              "method": "independent phase-level wall-clock microbenchmarks",
              "paired_stages": {}, "candidate_only_stages": {}}
    with tempfile.TemporaryDirectory(prefix="zia-abort-profile-") as temp:
        directory = Path(temp)
        for name, parts in STAGES.items():
            report["paired_stages"][name] = run_stage(
                name, parts, [("baseline", baseline), ("candidate", candidate)], directory)
        for name, parts in CANDIDATE_ONLY.items():
            report["candidate_only_stages"][name] = run_stage(
                name, parts, [("candidate", candidate)], directory)
    output = Path("target/abort-lifecycle-profile.json")
    output.parent.mkdir(exist_ok=True)
    output.write_text(json.dumps(report, indent=2) + "\n")
    for section in ("paired_stages", "candidate_only_stages"):
        for name, result in report[section].items():
            print(name, json.dumps(result["median_ms"]),
                  "ratio", result.get("candidate_over_baseline", "n/a"))


if __name__ == "__main__":
    main()
