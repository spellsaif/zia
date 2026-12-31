#!/usr/bin/env python3
"""Run a pinned, curated synchronous WPT encoding subset.

This deliberately uses a small adapter, not the full WPT harness; it makes
no browser-wide or WinterTC compliance claim. No network access is required.
"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

REVISION = "c2ded94c20d9e7b6fdba62966c3036960099d871"
FILES = {
    "encoding/textdecoder-fatal.any.js": 36,
    "encoding/textencoder-utf16-surrogates.any.js": 7,
}
ADAPTER = r"""const __results = [];
function assert_equals(actual, expected, message) {
  if (!Object.is(actual, expected))
    throw new Error(message || ("expected " + String(expected) + ", got " + String(actual)));
}
function assert_true(value, message) { assert_equals(value, true, message); }
function assert_false(value, message) { assert_equals(value, false, message); }
function assert_throws_js(expected, callback, message) {
  try { callback(); } catch (error) {
    if (error && error.constructor === expected) return;
    throw new Error(message || "unexpected exception type: " + String(error));
  }
  throw new Error(message || "expected an exception");
}
function test(callback, name) {
  try {
    callback();
    __results.push({name: String(name), status: "pass"});
  } catch (error) {
    __results.push({name: String(name), status: "fail", detail: String(error)});
  }
}
"""
TAIL = "\nconsole.log(JSON.stringify(__results));\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wpt", type=Path, required=True, help="local WPT git checkout")
    parser.add_argument("--runtime", choices=["zia", "node"], default="zia")
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    binary = str(args.binary.resolve()) if args.binary else (
        str(Path("target/release/zia").resolve()) if args.runtime == "zia" else "node"
    )
    version = subprocess.run([binary, "--version"], text=True, capture_output=True,
                             timeout=10, check=True).stdout.strip()
    report = {"revision": REVISION, "runtime": args.runtime, "version": version,
              "adapter": "curated synchronous encoding subset", "files": {}}
    failed = False
    with tempfile.TemporaryDirectory(prefix="zia-wpt-") as directory:
        for path, count in FILES.items():
            source = subprocess.run(
                ["git", "-C", str(args.wpt), "show", f"{REVISION}:{path}"],
                text=True, capture_output=True, check=True, timeout=15,
            ).stdout
            script = Path(directory) / Path(path).name
            script.write_text(ADAPTER + "\n" + source + TAIL, encoding="utf-8")
            command = [binary] + (["run"] if args.runtime == "zia" else []) + [str(script)]
            try:
                completed = subprocess.run(command, capture_output=True, text=True, timeout=30)
                cases = json.loads(completed.stdout)
                if completed.returncode or not isinstance(cases, list) or len(cases) != count:
                    raise ValueError("unexpected exit or test count")
                if any(c.get("status") not in ("pass", "fail") for c in cases):
                    raise ValueError("invalid case result")
                report["files"][path] = {"cases": cases}
                failed |= any(c["status"] != "pass" for c in cases)
            except (ValueError, subprocess.TimeoutExpired) as error:
                failed = True
                report["files"][path] = {"error": str(error)}
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
