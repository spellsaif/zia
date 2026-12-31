#!/usr/bin/env python3
"""Paired, bounded local application evidence; benchmark-only pinned Hono.

Each binary runs on the same runner, using the same fixture and package lock.
This is a single-worker loopback workload, not a production load test.
"""
import argparse
import json
import math
from pathlib import Path
import statistics
import subprocess
import tempfile
import threading
import time

HONO_VERSION = "5.0.7"
ROUNDS = 6
RESULT_PREFIX = "ZIA_EVIDENCE_RESULT "
JS = r"""
import { Hono } from "hono";

const mode = "__MODE__";
let stage = "initializing Hono";
const app = new Hono();
const decoder = new TextDecoder();
const payload = "Zia 日本語 😀 café ".repeat(220);
let entered, finished;
app.post("/echo", async c => {
  // Use the shared baseline/candidate input contract for the timed workload.
  // ArrayBuffer compatibility is evaluated separately by the pinned decoder WPT.
  const bytes = new Uint8Array(await c.req.raw.arrayBuffer());
  const body = JSON.parse(decoder.decode(bytes));
  return c.json({id: body.id, text: body.text});
});
app.get("/delayed", async c => {
  entered();
  await new Promise(resolve => setTimeout(resolve, 15));
  finished();
  return c.json({ok:true});
});

async function main() {
  stage = "starting server";
  const server = Zia.serve({hostname:"127.0.0.1",port:0}, req => app.fetch(req));
  const url = "http://127.0.0.1:" + server.port;
  const requests = [];
  const cancels = [];
  const streams = [];
  let splitCorrect = null;
  try {
    async function batch(count, record) {
      let next = 0;
      async function worker() {
        while (next < count) {
          const id = next++;
          const init = {method:"POST", headers:{"content-type":"application/json"},
                        body:JSON.stringify({id,text:payload})};
          if (mode === "event") init.signal = new AbortController().signal;
          const start = performance.now();
          const res = await fetch(url + "/echo", init);
          const data = await res.json();
          if (res.status !== 200 || data.id !== id || data.text !== payload)
            throw new Error("Hono echo mismatch");
          if (record) requests.push(performance.now() - start);
        }
      }
      await Promise.all([worker(), worker(), worker(), worker()]);
    }
    stage = "echo warmup";
    await batch(20, false);
    stage = "measured echo";
    const requestStart = performance.now();
    await batch(200, true);
    const requestElapsed = performance.now() - requestStart;
    if (mode === "event") {
      stage = "in-flight cancellation";
      for (let i = 0; i < 20; i++) {
        const arrived = new Promise(resolve => { entered = resolve; });
        const complete = new Promise(resolve => { finished = resolve; });
        const c = new AbortController();
        const result = fetch(url + "/delayed", {signal:c.signal})
          .then(() => ({resolved:true}), reason => ({resolved:false, reason}));
        await arrived;
        const start = performance.now();
        c.abort("fixture-stop");
        const outcome = await result;
        cancels.push(performance.now() - start);
        if (outcome.resolved || outcome.reason !== "fixture-stop")
          throw new Error("in-flight cancellation mismatch");
        await complete;
      }
      // Ensure subsequent ordinary requests still work after cancellations.
      stage = "post-cancellation echo";
      await batch(4, false);
    } else {
      // Identical aligned chunks for performance, split code points only for correctness.
      stage = "stream decoding";
      const encoder = new TextEncoder();
      const pieces = ["Hello ", "日本語", " and ", "😀 café", "\n"];
      const bytes = pieces.map(piece => encoder.encode(piece));
      const expected = pieces.join("");
      for (let i = 0; i < 1000; i++) {
        const d = new TextDecoder();
        let result = "";
        const start = performance.now();
        for (let j = 0; j < bytes.length; j++)
          result += d.decode(bytes[j], {stream:true});
        result += d.decode();
        streams.push(performance.now() - start);
        if (result !== expected) throw new Error("aligned stream mismatch");
      }
      const d = new TextDecoder();
      splitCorrect = d.decode(new Uint8Array([0xf0,0x9f]), {stream:true}) +
        d.decode(new Uint8Array([0x98,0x80]), {stream:true}) + d.decode() === "😀";
    }
    return {requests,cancels,streams,splitCorrect,requestElapsed};
  } finally {
    server.close();
  }
}
// Use an explicit promise chain rather than relying on top-level await
// completion being observed by the CLI's module evaluator.
main().then(
  result => console.log("ZIA_EVIDENCE_RESULT " + JSON.stringify(result)),
  error => {
    console.error("fixture failed during " + stage + ": " + String(error));
    console.log("ZIA_EVIDENCE_RESULT " + JSON.stringify({error:String(error),stage}));
  }
);
"""

PREFLIGHT = r"""
__IMPORT__
const handler = __HANDLER__;
async function smoke() {
  const server = Zia.serve({hostname:"127.0.0.1",port:0}, handler);
  try {
    const response = await fetch("http://127.0.0.1:" + server.port + "/ping");
    if (response.status !== 200 || (await response.text()) !== "ok")
      throw new Error("HTTP probe response mismatch");
  } finally {
    server.close();
  }
}
smoke().then(
  () => console.log('ZIA_EVIDENCE_RESULT {"ok":true}'),
  error => console.log("ZIA_EVIDENCE_RESULT " + JSON.stringify({error:String(error)}))
);
"""


def sampled_run(binary, script, fixture, label):
    cmd = [binary, "run", "--sandbox", "--allow-net=127.0.0.1",
           "--allow-read=" + str(fixture), str(script)]
    start = time.perf_counter()
    process = subprocess.Popen(cmd, cwd=fixture, text=True,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    samples = []
    stop = threading.Event()

    def sampler():
        status = Path(f"/proc/{process.pid}/status")
        while not stop.is_set():
            try:
                for line in status.read_text().splitlines():
                    if line.startswith("VmRSS:"):
                        samples.append(int(line.split()[1]))
                        break
            except (FileNotFoundError, ProcessLookupError, PermissionError):
                pass
            stop.wait(0.01)

    thread = threading.Thread(target=sampler, daemon=True)
    thread.start()
    try:
        try:
            stdout, stderr = process.communicate(timeout=90)
        except subprocess.TimeoutExpired as exc:
            process.kill()
            stdout, stderr = process.communicate()
            raise RuntimeError(
                f"{label}/{script.name}: timed out; stdout={stdout[-4000:]!r}; "
                f"stderr={stderr[-4000:]!r}"
            ) from exc
        context = (f"{label}/{script.name}: exit={process.returncode}; "
                   f"stdout={stdout[-4000:]!r}; stderr={stderr[-4000:]!r}")
        if process.returncode:
            raise RuntimeError(context)
        lines = [line[len(RESULT_PREFIX):] for line in stdout.splitlines()
                 if line.startswith(RESULT_PREFIX)]
        if len(lines) != 1:
            raise RuntimeError(f"expected exactly one result marker; {context}")
        try:
            result = json.loads(lines[0])
        except json.JSONDecodeError as exc:
            raise RuntimeError(f"invalid result JSON; {context}") from exc
        if not isinstance(result, dict) or "error" in result:
            raise RuntimeError(f"fixture returned an error; {context}")
    finally:
        stop.set()
        thread.join()
    result["process_ms"] = (time.perf_counter() - start) * 1000
    result["sampled_peak_rss_kib"] = max(samples) if samples else None
    result["rss_sample_count"] = len(samples)
    return result


def percentiles(values):
    if not values:
        return None
    if any(not math.isfinite(value) or value < 0 for value in values):
        raise ValueError("invalid latency sample")
    ordered = sorted(values)
    return {f"p{p}_ms": ordered[math.ceil(len(ordered)*p/100)-1]
            for p in (50, 95, 99)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["decoder", "event"])
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    binaries = [("baseline", str(args.baseline.resolve())),
                ("candidate", str(args.candidate.resolve()))]
    report = {"mode": args.mode, "hono_version": HONO_VERSION,
              "rounds": ROUNDS, "warmup_rounds": 1,
              "configuration": "single-process loopback, four concurrent clients, 200 measured requests",
              "rss_method": "Linux process VmRSS sampled every 10ms; not an allocation limit",
              "samples": {"baseline": [], "candidate": []}}
    with tempfile.TemporaryDirectory(prefix="zia-hono-fixture-") as temp:
        fixture = Path(temp)
        (fixture / "package.json").write_text('{"private":true,"type":"module"}\n')
        subprocess.run(["npm", "install", "--ignore-scripts", "--no-audit", "--no-fund",
                        "--save-exact", "hono@" + HONO_VERSION],
                       cwd=fixture, check=True, timeout=120)
        lock = json.loads((fixture / "package-lock.json").read_text())
        package = lock["packages"]["node_modules/hono"]
        if package["version"] != HONO_VERSION:
            raise ValueError("unexpected Hono version")
        report["hono_integrity"] = package.get("integrity")
        app = fixture / "app.js"
        app.write_text(JS.replace("__MODE__", args.mode), encoding="utf-8")
        startup = fixture / "startup.js"
        startup.write_text('console.log(\'ZIA_EVIDENCE_RESULT {"ok":true}\');\n')
        direct_probe = fixture / "http_probe.js"
        direct_probe.write_text(PREFLIGHT.replace("__IMPORT__", "").replace(
            "__HANDLER__", 'req => new Response("ok")'))
        hono_probe = fixture / "hono_probe.js"
        hono_probe.write_text(PREFLIGHT.replace(
            "__IMPORT__", 'import { Hono } from "hono";\n'
            'const app = new Hono();\napp.get("/ping", c => c.text("ok"));'
        ).replace("__HANDLER__", "req => app.fetch(req)"))
        for label, binary in binaries:
            for probe in (direct_probe, hono_probe):
                print(f"preflight {label}/{probe.name}", flush=True)
                if sampled_run(binary, probe, fixture, label).get("ok") is not True:
                    raise ValueError(f"{label}/{probe.name}: preflight failed")
        for i in range(ROUNDS):
            order = binaries if i % 2 == 0 else list(reversed(binaries))
            for label, binary in order:
                boot = sampled_run(binary, startup, fixture, label)
                if boot.get("ok") is not True:
                    raise ValueError("startup fixture failed")
                sample = sampled_run(binary, app, fixture, label)
                if len(sample["requests"]) != 200:
                    raise ValueError("unexpected request count")
                if args.mode == "event" and len(sample["cancels"]) != 20:
                    raise ValueError("unexpected cancellation count")
                if args.mode == "decoder" and (len(sample["streams"]) != 1000 or
                    (label == "candidate" and sample["splitCorrect"] is not True)):
                    raise ValueError("unexpected decoder result")
                sample["warmup"] = i == 0
                sample["startup_process_ms"] = boot["process_ms"]
                sample["request_rps"] = 200 * 1000 / sample["requestElapsed"]
                for kind in ("requests", "cancels", "streams"):
                    sample[kind + "_percentiles"] = percentiles(sample[kind])
                report["samples"][label].append(sample)
    report["summary"] = {}
    for label, all_samples in report["samples"].items():
        samples = [sample for sample in all_samples if not sample["warmup"]]
        report["summary"][label] = {}
        for key in ("startup_process_ms","request_rps","process_ms","sampled_peak_rss_kib"):
            values = [sample[key] for sample in samples if sample[key] is not None]
            report["summary"][label][key + "_median"] = statistics.median(values) if values else None
        for kind in ("requests","cancels","streams"):
            report["summary"][label][kind] = {
                key: statistics.median(sample[kind + "_percentiles"][key] for sample in samples)
                for key in ("p50_ms","p95_ms","p99_ms")
            } if samples[0][kind] else None
        if args.mode == "decoder":
            report["summary"][label]["split_correct"] = all(s["splitCorrect"] is True for s in samples)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report["summary"], indent=2))


if __name__ == "__main__":
    main()
