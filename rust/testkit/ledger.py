#!/usr/bin/env python3
"""The port's ledger, read from the tool's own verdict files (never from a report).

    python3 rust/testkit/ledger.py            one line per crate, then the totals
    python3 rust/testkit/ledger.py open       only the crates that are not exact yet

A crate is EXACT when `.rust-anything/last-gate.json` says `passed` or when its only failing
check is `runtime` naming `rust/nr-catalog/src/lib.rs` (the catalog's registry table: the data
decision that is still open, see rust/DECISIONS.md); its behavior line must read N/N. Every
other state is listed with the checks that failed and the stubs left in its port.
"""
import glob
import json
import os
import re
import sys

RUST = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
STUB = re.compile(r"^[ \t]*(unimplemented|todo)!", re.M)


def stubs(crate_dir):
    n = 0
    for path in [os.path.join(crate_dir, "src", "port.rs")] + glob.glob(
        os.path.join(crate_dir, "src", "port", "*.rs")
    ):
        if os.path.exists(path):
            n += len(STUB.findall(open(path, errors="replace").read()))
    return n


def behavior(checks):
    for check in checks:
        if check.get("name") == "behavior":
            return str(check.get("detail", ""))
    return ""


def classify(crate_dir):
    """-> (state, detail). state: exact | catalog-runtime | boundary | fail | ungated | infra"""
    gate = os.path.join(crate_dir, ".rust-anything", "last-gate.json")
    manifest = os.path.join(crate_dir, "rust-anything.json")
    if not os.path.exists(manifest):
        return "infra", "not a bridged unit"
    if not os.path.exists(gate):
        return "ungated", f"stubs={stubs(crate_dir)}"
    try:
        report = json.load(open(gate))
    except Exception as error:  # a half-written verdict
        return "ungated", f"verdict unreadable: {error}"
    checks = report.get("checks", [])
    failing = [c for c in checks if not c.get("ok", c.get("passed", True))]
    names = [c.get("name") for c in failing]
    beh = behavior(checks)
    if report.get("passed"):
        return "exact", beh
    if names == ["runtime"] and "nr-catalog/src/lib.rs" in str(failing[0].get("detail", "")):
        return "catalog-runtime", beh
    # A boundary (ADR-038): every recorded case matches and the only failing checks are the ones
    # rust/<crate>/BOUNDARY.txt names (first line: the check names; second line: the ADR), a
    # difference from the original the lead decided to document rather than chase.
    boundary = os.path.join(crate_dir, "BOUNDARY.txt")
    if os.path.exists(boundary) and names:
        lines = [line.strip() for line in open(boundary) if line.strip()]
        if lines and set(names) <= set(lines[0].split()):
            if "behavior" in names and not behavior_boundary(crate_dir, beh, lines):
                return "fail", f"{beh}; failed: {', '.join(names)}; boundary not documented"
            return "boundary", f"{beh}; documented: {lines[1] if len(lines) > 1 else 'BOUNDARY.txt'}"
    return "fail", f"{beh}; failed: {', '.join(names)}; stubs={stubs(crate_dir)}"


def behavior_boundary(crate_dir, beh, lines):
    """ADR-043: a `behavior` boundary is accepted only when the behavior line reads N-1/N, the
    third BOUNDARY.txt line names that one case as `<fn> args <JSON>`, and last-diff.json lists
    exactly that mismatch with the value equal on both sides and the difference on stdout."""
    match = re.match(r"^(\d+)/(\d+) ", beh)
    if not match or len(lines) < 3 or int(match.group(1)) != int(match.group(2)) - 1:
        return False
    diff_path = os.path.join(crate_dir, ".rust-anything", "last-diff.json")
    try:
        mismatches = json.load(open(diff_path)).get("mismatches", [])
    except Exception:
        return False
    if len(mismatches) != 1:
        return False
    case = mismatches[0]
    named = f"{case.get('fn')} args {json.dumps(case.get('args'))}"
    at = case.get("at")
    channels = {str(at.get("channel"))} if isinstance(at, dict) else {str(step.get("channel")) for step in at}
    values_equal = case.get("expected", {}).get("ok") == case.get("actual", {}).get("ok")
    return named == lines[2] and channels == {"stdout"} and values_equal


def main():
    only_open = len(sys.argv) > 1 and sys.argv[1] == "open"
    rows = []
    for crate_dir in sorted(glob.glob(os.path.join(RUST, "nr-*") + os.sep)):
        if crate_dir.rstrip(os.sep).endswith(("nr-xlate-shared", "nr-xlate-consts", "nr-jsw")):
            continue
        state, detail = classify(crate_dir)
        rows.append((state, os.path.basename(crate_dir.rstrip(os.sep)), detail))
    order = {"fail": 0, "ungated": 1, "catalog-runtime": 2, "boundary": 3, "exact": 4, "infra": 5}
    rows.sort(key=lambda row: (order[row[0]], row[1]))
    counts = {}
    for state, name, detail in rows:
        counts[state] = counts.get(state, 0) + 1
        if only_open and state in ("exact", "infra"):
            continue
        print(f"{state:15} {name:44} {detail}")
    print(
        " | ".join(
            f"{state} {counts.get(state, 0)}"
            for state in ("exact", "catalog-runtime", "boundary", "fail", "ungated", "infra")
        )
    )


if __name__ == "__main__":
    main()
