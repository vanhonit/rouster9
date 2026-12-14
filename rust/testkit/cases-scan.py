#!/usr/bin/env python3
"""What a crate's recording holds, read before a port is dispatched.

    python3 rust/testkit/cases-scan.py <crate>...

Per crate: the cases per function, how many threw, how many hold a machine-dependent value (a
UUID, a path of this machine, the recorder's working directory: such a case can never match from
another run), and the exports of the crate that have no case at all.
"""
import collections
import json
import os
import re
import sys

UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
PATH = re.compile(r"/Users/|rust-anything-|/tmp/|/var/folders/")
# A crate recorded under the crypto preload (rust/testkit/crypto-global-register.mjs in its
# node-args.txt) holds ids drawn from the PINNED generator: a uuid in its cases is reproducible,
# so only a path of the machine counts there (the same goes for one recorded under the
# environment pin, rust/testkit/env-pin-register.mjs: `/9router-pin/` is not a path of a machine).
REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

for crate in sys.argv[1:]:
    folder = os.path.join(REPO, "rust", crate)
    total, dependent, threw = collections.Counter(), collections.Counter(), collections.Counter()
    machine = PATH
    try:
        with open(os.path.join(folder, "node-args.txt")) as handle:
            if "crypto-global-register" in handle.read():
                pass
    except OSError:
        machine = re.compile(UUID.pattern + r"|" + PATH.pattern)
    try:
        with open(os.path.join(folder, "cases.jsonl")) as handle:
            for line in handle:
                if not line.strip():
                    continue
                case = json.loads(line)
                fn = case.get("fn", "?")
                total[fn] += 1
                if case.get("error") is not None or case.get("err") is not None:
                    threw[fn] += 1
                # The environment pin's paths (`/9router-pin/tmp/...`) are inputs, not a machine;
                # a path of the machine inside an ARGUMENT is a recorded input like any other
                # string: only what the original ANSWERED can fail to match from another machine.
                answer = json.dumps(
                    {k: case.get(k) for k in ("ok", "args_after", "after", "error") if k in case}
                ).replace("/9router-pin/", "PIN:")
                if machine.search(answer):
                    dependent[fn] += 1
    except FileNotFoundError:
        print(f"{crate}: no cases.jsonl")
        continue
    exports = []
    try:
        with open(os.path.join(folder, "rust-anything.json")) as handle:
            manifest = json.load(handle)
        exports = [entry["name"] if isinstance(entry, dict) else entry for entry in manifest.get("exports", [])]
    except (OSError, ValueError, KeyError):
        pass
    missing = [name for name in exports if name not in total]
    count = sum(total.values())
    print(
        f"{crate}: {count} cases in {len(total)} functions; threw {sum(threw.values())}; "
        f"machine-dependent {sum(dependent.values())}; exports without a case: {missing or 'none'}"
    )
    for fn in sorted(total):
        print(f"    {fn}: {total[fn]} cases, {threw[fn]} threw, {dependent[fn]} machine-dependent")
