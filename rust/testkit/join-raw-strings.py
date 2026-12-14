#!/usr/bin/env python3
"""Put a `concat!` of raw string pieces back into one raw string literal.

The inverse of shorten-raw-strings.py, for a run that went wrong. It finds every

    <code>concat!(
        r"...",
        r"...",
    )<rest>

whose pieces are all raw string literals with the same number of hashes, and replaces it with
the single literal they make. A last piece that wrongly carries the literal's closing quote
(the fault of the first version of shorten-raw-strings.py, which counted characters where the
gate counts bytes) loses it.

Usage: python3 rust/testkit/join-raw-strings.py <crate-name-under-rust> [--write]
Without --write it only counts.
"""
import glob
import re
import sys

OPEN = re.compile(r"^(?P<head>[ ]+.*?)concat!\($")


def pieces_of(lines, first):
    """The raw string pieces that follow line `first`, and the index of the line after them."""
    pieces = []
    index = first + 1
    hashes = None
    while index < len(lines):
        line = lines[index]
        if re.match(r"^[ ]+\)+;?", line) and pieces:
            return pieces, index + 1
        match = re.match(r'^[ ]+r(#{0,2})"(.*)$', line)
        if not match:
            return [], first + 1
        this_hashes, rest = match.group(1), match.group(2)
        closing = '"' + this_hashes
        if not (rest.endswith(closing + ",") or rest.endswith(closing)):
            return [], first + 1
        body = rest[: -len(closing) - (1 if rest.endswith(closing + ",") else 0)]
        if hashes is None:
            hashes = this_hashes
        elif hashes != this_hashes:
            return [], first + 1
        pieces.append(body)
        index += 1
    return [], first + 1


def join_file(path, write):
    lines = open(path, encoding="utf-8").read().split("\n")
    out = []
    index = 0
    joined = 0
    while index < len(lines):
        opened = OPEN.match(lines[index])
        if not opened:
            out.append(lines[index])
            index += 1
            continue
        pieces, after = pieces_of(lines, index)
        if not pieces:
            out.append(lines[index])
            index += 1
            continue
        closing = lines[after - 1].strip()
        # The inner `)` closed the concat!: what follows it belongs to the call.
        rest = closing[1:]
        # A last piece that carries the literal's closing quote loses it.
        if len(pieces) > 1 and pieces[-1].endswith('"') and closing.endswith('")'):
            pieces[-1] = pieces[-1][:-1]
        hashes = re.match(r'^[ ]+r(#{0,2})"', lines[index + 1]).group(1)
        head = opened.group("head")
        body = "".join(pieces)
        out.append(f'{head}r{hashes}"{body}"{hashes}{rest}')
        joined += 1
        index = after
    if write:
        open(path, "w", encoding="utf-8").write("\n".join(out))
    return joined


def main():
    crate = sys.argv[1]
    write = "--write" in sys.argv
    total = 0
    for path in [f"rust/{crate}/src/port.rs", *sorted(glob.glob(f"rust/{crate}/src/port/*.rs"))]:
        if path.endswith("pinned.rs"):
            continue
        total += join_file(path, write)
    print(f"{total} concat!(...) block(s) {'joined' if write else 'to join'}")


if __name__ == "__main__":
    main()
