#!/usr/bin/env python3
"""How much of the PORTED functions the recorded cases ran, for one bridged crate.

`rust-anything gate` proves a port against its recording, and the recording can be thin: the
generated cases of nr-utils-ollama-transform (88 of them, all matching) never entered the body
of its one function (11 of 76 lines). The recorder stores what it ran in `recorded-from.json`
(`coverage.files[].missed`, line ranges of the unit's file); the crate's README lists each
export with its first line and says which exports stayed in JavaScript. This script intersects
the two: the lines of each ported function, and how many of them the cases ran.

Usage: python3 rust/testkit/coverage-of-ported.py <crate-name-under-rust> [--list]
Prints one line: `covered: R of L lines of the ported functions (P%)` and, under 60%, a warning;
with --list, one line per ported function.
"""
import json
import re
import sys

TOP_LEVEL = re.compile(r"^(export\s+(default\s+)?|async\s+function\s+|function\s+|const\s+|let\s+|class\s+)")
EXPORT = re.compile(r"^- `(?P<name>\w+)` \(`(?P<path>[^:`]+):(?P<line>\d+)`\)(?P<rest>.*)$")


def missed_ranges(text):
    missed = set()
    for part in text.split(","):
        part = part.strip()
        if not part:
            continue
        if "-" in part:
            first, last = part.split("-")
            missed.update(range(int(first), int(last) + 1))
        elif part.isdigit():
            missed.add(int(part))
    return missed


def main():
    crate = sys.argv[1]
    listing = "--list" in sys.argv
    root = f"rust/{crate}"
    try:
        recorded = json.load(open(f"{root}/recorded-from.json", encoding="utf-8"))
    except (OSError, ValueError):
        print("    covered: no recording")
        return
    unit = recorded.get("unit")
    file_coverage = next((f for f in (recorded.get("coverage") or {}).get("files", []) if f["file"] == unit), None)
    if file_coverage is None:
        print("    covered: no line data for the unit's file")
        return
    missed = missed_ranges(file_coverage.get("missed", ""))
    try:
        source = open(unit, encoding="utf-8").read().split("\n")
    except OSError:
        print("    covered: the unit's file cannot be read")
        return
    declarations = [index + 1 for index, line in enumerate(source) if TOP_LEVEL.match(line)]
    total = reached = 0
    rows = []
    for line in open(f"{root}/README.md", encoding="utf-8"):
        match = EXPORT.match(line.strip())
        if not match or ":" in match.group("rest"):
            continue  # an export that stayed in JavaScript
        start = int(match.group("line"))
        end = next((d for d in declarations if d > start), len(source) + 1)
        lines = set(range(start, end))
        # Blank lines, comment lines and the closing brace are not executable: count a line of
        # the function as run when the recorder does not list it as missed.
        ran = len(lines - missed)
        total += len(lines)
        reached += ran
        rows.append((match.group("name"), ran, len(lines)))
    share = 100 * reached // total if total else 0
    warning = "  <- THIN: the recording never ran most of the ported functions" if share < 60 else ""
    if listing:
        for name, ran, count in rows:
            flag = "  <- never entered" if ran <= 2 else ""
            print(f"    {name}: {ran} of {count} lines ran{flag}")
    print(f"    covered: {reached} of {total} lines of the ported functions ({share}%){warning}")


if __name__ == "__main__":
    main()
