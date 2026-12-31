#!/usr/bin/env python3
"""Pinned synchronous standalone EventTarget subset, not full WPT."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

REVISION = "c2ded94c20d9e7b6fdba62966c3036960099d871"
FILES = {"dom/events/EventTarget-addEventListener.any.js": 1,
         "dom/events/EventTarget-constructible.any.js": 3}
ADAPTER = r"""
const results = [];
let failure = null;
function assert_equals(actual, expected) {
  if (!Object.is(actual, expected)) {
    failure = "assert_equals failed";
    throw new Error(failure);
  }
}
function assert_array_equals(actual, expected) {
  assert_equals(actual.length, expected.length);
  for (let i = 0; i < expected.length; i++) assert_equals(actual[i], expected[i]);
}
function test(callback, name) {
  failure = null;
  try { callback(); } catch (err) { failure = String(err); }
  results.push({name, status: failure === null ? "pass" : "fail", detail: failure});
}
"""
def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wpt", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    report = {"revision": REVISION, "files": {}}
    failed = False
    with tempfile.TemporaryDirectory() as directory:
        for path, count in FILES.items():
            source = subprocess.run(["git", "-C", str(args.wpt), "show", f"{REVISION}:{path}"],
                                    capture_output=True, text=True, check=True).stdout
            script = Path(directory) / Path(path).name
            script.write_text(ADAPTER + "\n" + source + "\nconsole.log(JSON.stringify(results));\n")
            proc = subprocess.run([str(args.binary.resolve()), "run", str(script)],
                                  capture_output=True, text=True, check=True, timeout=30)
            cases = json.loads(proc.stdout)
            if len(cases) != count or any(case["status"] != "pass" for case in cases):
                failed = True
            report["files"][path] = cases
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))
    return int(failed)

if __name__ == "__main__":
    raise SystemExit(main())
