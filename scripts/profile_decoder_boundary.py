#!/usr/bin/env python3
"""Collect alternating release-test processes for the internal decoder diagnostic."""
import argparse
import json
import math
from pathlib import Path
import statistics
import subprocess


def executable(path):
    matches = []
    for line in path.read_text().splitlines():
        record = json.loads(line)
        if (record.get("reason") == "compiler-artifact" and
            record.get("target", {}).get("name") == "zia_ops" and
            record.get("profile", {}).get("test") and record.get("executable")):
            matches.append(record["executable"])
    if len(matches) != 1:
        raise ValueError(f"Expected one zia-ops test executable, got {matches}")
    return matches[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    pairs = [("baseline", executable(args.baseline)),
             ("candidate", executable(args.candidate))]
    report = {"method": "test-only native view and actual decoder op vs JS wrapper; stages not additive",
              "samples": {"baseline": [], "candidate": []}}
    for i in range(7):
        for label, binary in pairs if i % 2 == 0 else reversed(pairs):
            run = subprocess.run([binary, "--exact", "decoder_boundary_profile::decoder_boundary_evidence",
                                  "--ignored", "--nocapture"], check=True, text=True,
                                 capture_output=True, timeout=90)
            rows = [line.split("ZIA_DECODER_BOUNDARY ", 1)[1] for line in run.stdout.splitlines()
                    if "ZIA_DECODER_BOUNDARY " in line]
            if len(rows) != 1:
                raise ValueError(f"Expected one diagnostic row: {run.stdout}")
            sample = json.loads(rows[0])
            if sample["operations"] != 3000 or sample["bytes"] != 4096:
                raise ValueError(sample)
            if any(not math.isfinite(sample[key]) or sample[key] <= 0
                   for key in ("wrapper", "direct", "view")):
                raise ValueError(sample)
            sample["warmup"] = i == 0
            report["samples"][label].append(sample)
    report["median_ms"] = {
        label: {key: statistics.median(s[key] for s in samples if not s["warmup"])
                for key in ("wrapper", "direct", "view")}
        for label, samples in report["samples"].items()}
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report["median_ms"], indent=2))


if __name__ == "__main__":
    main()
