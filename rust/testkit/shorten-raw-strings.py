#!/usr/bin/env python3
"""Split a raw string literal that makes a line longer than 130 characters into `concat!`.

The gate refuses a line over 130 characters unless it is a string literal line; a long regex
pattern written as `Regex::new(r"....")` is neither. cargo fmt cannot break a string, so this
tool rewrites the literal as

    Regex::new(concat!(
        r"...first piece...",
        r"...second piece...",
    ))

which is the same string at compile time. Only a raw string literal (`r"`, `r#"`, `r##"`) on a
line over the limit is touched; any other long line is listed for a hand edit.

Usage: python3 rust/testkit/shorten-raw-strings.py <crate-name-under-rust> [--write]
Without --write it only lists what it would change.
"""
import glob
import re
import sys

LIMIT = 130  # bytes, as the gate's `awk length` counts them (a full-width mark is three)
PIECE = 72
RAW_START = re.compile(r'r(#{0,2})"')


def size(text):
    return len(text.encode("utf-8"))


def raw_literal(line, start):
    """The span of the raw string literal that starts at `start` in `line`, or None."""
    match = RAW_START.match(line, start)
    if not match:
        return None
    hashes = match.group(1)
    closing = '"' + hashes
    position = match.end()
    while True:
        end = line.find(closing, position)
        if end < 0:
            return None
        after = end + len(closing)
        # The terminator is followed by no further '#'.
        if line[after : after + 1] != "#":
            return match.start(), after, hashes
        position = end + 1


def pieces(body, width):
    out = []
    current = ""
    for character in body:
        current += character
        if size(current) >= width and character != '"':
            out.append(current)
            current = ""
    if current:
        out.append(current)
    return out or [""]


def shorten(line):
    """The line with its first raw string literal replaced by a `concat!`, or None."""
    start = 0
    while True:
        found = RAW_START.search(line, start)
        if not found:
            return None
        span = raw_literal(line, found.start())
        if span is None:
            start = found.end()
            continue
        first, last, hashes = span
        break
    indent = line[: len(line) - len(line.lstrip())]
    body = line[first + 1 + len(hashes) + 1 : last]
    parts = pieces(body, PIECE - size(hashes) - 3)
    if len(parts) < 2:
        return None
    replacement = "concat!(\n" + ",\n".join(
        f"{indent}    r{hashes}\"{part}\"{hashes}" for part in parts
    ) + f",\n{indent})"
    return line[:first] + replacement + line[last:]


def main():
    crate = sys.argv[1]
    write = "--write" in sys.argv
    changed = 0
    left = []
    for path in [f"rust/{crate}/src/port.rs", *sorted(glob.glob(f"rust/{crate}/src/port/*.rs"))]:
        if path.endswith("pinned.rs"):
            continue
        try:
            lines = open(path, encoding="utf-8").read().split("\n")
        except OSError:
            continue
        for index, line in enumerate(lines):
            if size(line) <= LIMIT or line.lstrip().startswith('"'):
                continue
            new = shorten(line)
            if new is None:
                left.append(f"{path}:{index + 1}: {line.strip()[:90]}")
                continue
            if any(size(part) > LIMIT for part in new.split("\n")):
                left.append(f"{path}:{index + 1}: (a piece is still long) {line.strip()[:70]}")
                continue
            lines[index] = new
            changed += 1
            if not write:
                print(f"would change {path}:{index + 1}")
        if write:
            open(path, "w", encoding="utf-8").write("\n".join(lines))
    print(f"{changed} line(s) {'changed' if write else 'to change'}; {len(left)} left for a hand edit")
    for entry in left:
        print("   ", entry)


if __name__ == "__main__":
    main()
