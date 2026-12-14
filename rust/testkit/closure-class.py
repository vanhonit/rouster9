#!/usr/bin/env python3
"""The record recipe class of a source file (ADR-036), from its local import closure.

    python3 rust/testkit/closure-class.py open-sse/translator/request/claude-to-openai.js   # one letter

    H  the file is open-sse/translator/index.js: never recorded (29.4 GB and a frozen machine on 2026-12-12)
    W  its closure reaches open-sse/translator/index.js: --count 10 to 30, no test run
    L  60 local files or more, without the hub: --count 100
    S  fewer: --count 200
Relative imports only (the recorder's fingerprint pass walks the local imports); the count goes to stderr.
"""
import os
import re
import sys

HUB = "open-sse/translator/index.js"


def closure(first):
    seen, stack = set(), [os.path.normpath(first)]
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        try:
            with open(current, errors="replace") as handle:
                source = handle.read()
        except OSError:
            continue
        folder = os.path.dirname(current)
        for match in re.finditer(r"""(?:from\s+|import\s*\(\s*|import\s+)['"](\.{1,2}/[^'"]+)['"]""", source):
            target = os.path.normpath(os.path.join(folder, match.group(1)))
            for candidate in (target, target + ".js", os.path.join(target, "index.js")):
                if os.path.isfile(candidate):
                    stack.append(candidate)
                    break
    return seen


def main():
    path = os.path.normpath(sys.argv[1])
    files = closure(path)
    if path == HUB:
        klass = "H"
    elif HUB in files:
        klass = "W"
    elif len(files) >= 60:
        klass = "L"
    else:
        klass = "S"
    print(f"{path}: {len(files)} local files, class {klass}", file=sys.stderr)
    print(klass)


if __name__ == "__main__":
    main()
