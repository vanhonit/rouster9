#!/usr/bin/env python3
"""Write the STOP marker while the machine is short of RAM, remove it when memory is back.

    python3 rust/testkit/sentinel.py <pidfile>    (started by capped.py; run by hand for the selftest)

Every two seconds it reads the kernel memory level (kern.memorystatus_level, 0 to 100). Three
reads in a row below 25 write <pidfile dir>/STOP and one line to sentinel.log; fifteen reads in a
row at 45 or more remove the marker. It signals no process: capped.py reads the marker and stops
the command it started.

The free-page count and the swap use are logged, never acted on: on macOS the free pages stay
near zero while the file cache fills, with the machine healthy (2026-12-13: 0.14 GiB free at
level 92, and a free-page rule stopped two healthy commands). The kernel's level is the one
number that means what it says.
    --stop-level N --clear-level N    thresholds (selftest only; other --name value pairs are ignored)
    --for-seconds N                   exit by itself after N seconds (selftest only)
"""
import os
import re
import subprocess
import sys
import time

PAGE = 16384


def read():
    level = subprocess.run(["sysctl", "-n", "kern.memorystatus_level"], capture_output=True, text=True).stdout
    vm = subprocess.run(["vm_stat"], capture_output=True, text=True).stdout
    pages = 0
    for line in vm.splitlines():
        if line.startswith(("Pages free:", "Pages speculative:")):
            pages += int(line.split(":")[1].strip().rstrip("."))
    return int(level.strip() or 0), pages * PAGE / 2 ** 30


def swap_used_gb():
    swap = subprocess.run(["sysctl", "-n", "vm.swapusage"], capture_output=True, text=True).stdout
    match = re.search(r"used\s*=\s*([\d.]+)M", swap)
    return float(match.group(1)) / 1024 if match else 0.0


def main():
    args = sys.argv[1:]
    limits = {}
    pid_file = None
    while args:
        if args[0].startswith("--"):
            limits[args[0][2:]] = float(args[1])
            args = args[2:]
        else:
            pid_file = args[0]
            args = args[1:]
    if pid_file is None:
        raise SystemExit("missing pidfile")
    stop_level, clear_level = limits.get("stop-level", 25), limits.get("clear-level", 45)
    for_seconds = limits.get("for-seconds")
    state = os.path.dirname(pid_file)
    os.makedirs(state, exist_ok=True)
    stop, log = os.path.join(state, "STOP"), os.path.join(state, "sentinel.log")
    with open(pid_file, "w") as handle:
        handle.write(str(os.getpid()))

    def note(text):
        with open(log, "a") as handle:
            handle.write(f"{time.strftime('%Y-%m-%d %H:%M:%S')} pid {os.getpid()}: {text}\n")

    def state_line(level, free):
        return f"level {level} free {free:.1f} GiB swap {swap_used_gb():.1f} GiB"

    note("watching")
    began = time.monotonic()
    low = high = 0
    try:
        while for_seconds is None or time.monotonic() - began < for_seconds:
            level, free = read()
            if level < stop_level:
                low, high = low + 1, 0
                if low == 3 and not os.path.exists(stop):
                    with open(stop, "w") as handle:
                        handle.write(f"{time.strftime('%Y-%m-%d %H:%M:%S')} {state_line(level, free)}\n")
                    note(f"STOP written: {state_line(level, free)}")
            else:
                low = 0
                high = high + 1 if level >= clear_level else 0
                if high == 15 and os.path.exists(stop):
                    os.remove(stop)
                    note(f"STOP removed: {state_line(level, free)}")
            time.sleep(2)
    except KeyboardInterrupt:
        pass
    finally:
        try:
            os.remove(pid_file)
        except OSError:
            pass


if __name__ == "__main__":
    main()
