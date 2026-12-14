#!/usr/bin/env python3
"""Summaries of `rust-anything diff <crate> --json`: every distinct difference with its example.

Usage: diff-groups.py <json-file>
The JSON report is written by: rust-anything diff rust/<crate> --json > <file>
"""
import json
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
text = path.read_text(encoding="utf-8", errors="replace")
report = json.loads(text[text.find("{"):])
print("summary:", {k: report[k] for k in ("total", "passed", "failed", "missing") if k in report})
for index, group in enumerate(report.get("groups") or [], 1):
    head = {k: v for k, v in group.items() if not isinstance(v, (list, dict))}
    example = group.get("example") if isinstance(group, dict) else None
    print(f"\n== group {index}: {head}")
    if example:
        print("    example:", json.dumps(example)[:1000])
if not report.get("groups"):
    for item in (report.get("mismatches") or [])[:10]:
        print("   ", json.dumps(item)[:900])
