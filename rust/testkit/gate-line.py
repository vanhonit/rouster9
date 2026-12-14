#!/usr/bin/env python3
"""One line per crate from `rust-anything gate --json` (read from a file or stdin).

Usage: gate-line.py <json-file> [<json-file>...]
Prints: <crate> GATE pass|FAIL behavior <match>/<total> failed: <check names> | <comparison>
The `passed` flag of the gate is quoted as the tool computed it; the comparison line lists every
loosening (a tolerance, accepted differences, dropped inputs): a pass with one is a weaker pass.
"""
import json
import pathlib
import sys


def one(path: pathlib.Path) -> str:
    text = path.read_text(encoding="utf-8", errors="replace")
    start = text.find("{")
    try:
        report = json.loads(text[start:])
    except ValueError:
        return f"{path.stem} GATE unreadable (no JSON report: first line: {text.splitlines()[0][:120]})"
    checks = report.get("checks", [])
    failed = [check.get("name") for check in checks if not check.get("passed")]
    behavior = next((c for c in checks if c.get("name") == "behavior"), {})
    detail = behavior.get("detail", "not run")
    verdict = "pass" if report.get("passed") else "FAIL"
    if failed == ["runtime"]:
        # ADR-033: the only admitted red check is the registry artifact of nr-catalog (a shared
        # static table proved by rust/testkit/d1-capabilities-diff.mjs). Printed as FAIL still,
        # with the reason, so nothing reads it as a clean pass.
        runtime = next(c for c in checks if c.get("name") == "runtime")
        findings = [
            line for line in str(runtime.get("detail", "")).splitlines()[1:]
            if "is read like the port" not in line
        ]
        if findings and all(
            "provider_registry.normalized.json" in line and "includes" in line for line in findings
        ):
            verdict = "FAIL (ADR-033: only the nr-catalog registry artifact is flagged)"
    comparison = report.get("comparison") or {}
    loosened = (comparison.get("dropped") or comparison.get("known_diffs")
                or comparison.get("ignore_key_order") or comparison.get("float_tolerance") is not None)
    loosening = f" | loosened: {json.dumps(comparison, sort_keys=True)}" if loosened else ""
    name = report.get("crate") or path.stem
    return f"{name} GATE {verdict} behavior {detail}{loosening}" + (
        f" failed: {', '.join(failed)}" if failed else ""
    )


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    for argument in sys.argv[1:]:
        print(one(pathlib.Path(argument)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
