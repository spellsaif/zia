import json, statistics, subprocess, sys, time
from pathlib import Path

mode, baseline, candidate = sys.argv[1:]
source = {
    "decoder": """
const decoder = new TextDecoder();
const bytes = new Uint8Array(4096);
bytes.fill(65);
let total = 0;
const start = performance.now();
for (let i = 0; i < 3000; i++) total += decoder.decode(bytes).length;
if (total !== 12288000) throw new Error("unexpected decode length");
console.log(JSON.stringify({elapsed: performance.now() - start, count: total}));
""",
    "event": """
let total = 0;
const begin = performance.now();
for (let i = 0; i < 10000; i++) {
  const c = new AbortController();
  c.signal.addEventListener("abort", () => total++, {once:true});
  c.abort();
}
if (total !== 10000) throw new Error("unexpected event count");
console.log(JSON.stringify({elapsed: performance.now() - begin, count: total}));
"""
}[mode]
script = Path("target/web-api-compare.js")
script.parent.mkdir(exist_ok=True)
script.write_text(source)
results = {"mode": mode, "baseline": [], "candidate": []}
for i in range(7):
    pairs = [("baseline", baseline), ("candidate", candidate)]
    if i % 2:
        pairs.reverse()
    for label, binary in pairs:
        begin = time.perf_counter()
        proc = subprocess.run([binary, "run", str(script)], capture_output=True,
                              text=True, timeout=90, check=True)
        elapsed = (time.perf_counter() - begin) * 1000
        sample = json.loads(proc.stdout)
        sample["process_ms"] = elapsed
        sample["warmup"] = i == 0
        results[label].append(sample)
for label in ("baseline", "candidate"):
    samples = [s for s in results[label] if not s["warmup"]]
    results[label + "_median_ms"] = statistics.median(s["elapsed"] for s in samples)
    results[label + "_process_median_ms"] = statistics.median(s["process_ms"] for s in samples)
Path("target/web-api-comparison.json").write_text(json.dumps(results, indent=2) + "\n")
print(json.dumps(results, indent=2))
