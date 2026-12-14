#!/usr/bin/env python3
"""Run one command inside the port's RAM budget and report the peak of its process tree.

    python3 rust/testkit/capped.py [--repo DIR] [--ram-gb N] [--minutes N] [--label TEXT] -- CMD [ARGS...]

Before the command starts: the kernel memory level is at least 50 and the disk under the
repository has at least 15 GiB free, else exit 95 (not started). When the
sentinel's STOP marker exists the command is not started either (exit 99).

While it runs the process tree is read four times a second for the first half minute and then
every second (RSS of the command and of every process below it). Above the RAM cap for three
seconds in a row: SIGTERM to the process group this script
started, SIGKILL to the group ten seconds later (exit 97). Past the time cap: the same (exit 98).
The STOP marker appears: the same (exit 99). No other process is ever signalled.

Its last stderr line is also appended to <scratch>/ramplan/heavy.tsv:
    CAPPED label=<label> peak=<GB> procs=<n> secs=<s> exit=<code>
"""
import argparse
import os
import shutil
import signal
import subprocess
import sys
import time

PAGE = 16384
STATE = os.path.join(os.environ.get("HERMES_SCRATCH", os.path.expanduser("~/.hermes/cache/scratch")), "ramplan")
STOP = os.path.join(STATE, "STOP")
NOT_STARTED, RAM_CAP, TIME_CAP, SENTINEL = 95, 97, 98, 99


def memory():
    """The kernel's memory level (0 to 100) and the free memory in GiB."""
    level = subprocess.run(["sysctl", "-n", "kern.memorystatus_level"], capture_output=True, text=True).stdout
    vm = subprocess.run(["vm_stat"], capture_output=True, text=True).stdout
    pages = 0
    for line in vm.splitlines():
        if line.startswith(("Pages free:", "Pages speculative:")):
            pages += int(line.split(":")[1].strip().rstrip("."))
    return int(level.strip() or 0), pages * PAGE / 2 ** 30


def tree_mb(root):
    """(sum of the RSS in MiB, number of processes) of the tree rooted at `root`."""
    rows = subprocess.run(["ps", "-axo", "pid=,ppid=,rss="], capture_output=True, text=True).stdout
    below, rss = {}, {}
    for row in rows.splitlines():
        parts = row.split()
        if len(parts) == 3:
            pid, parent = int(parts[0]), int(parts[1])
            rss[pid] = int(parts[2])
            below.setdefault(parent, []).append(pid)
    total = count = 0
    stack = [root]
    while stack:
        pid = stack.pop()
        if pid not in rss:
            continue
        total += rss[pid]
        count += 1
        stack.extend(below.get(pid, ()))
    return total / 1024, count


def ensure_sentinel():
    """Start rust/testkit/sentinel.py unless its pid file names a live process."""
    pid_file = os.path.join(STATE, "sentinel.pid")
    try:
        os.kill(int(open(pid_file).read().strip()), 0)
        return
    except (OSError, ValueError):
        pass
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(STATE, "sentinel.log"), "a") as log:
        subprocess.Popen([sys.executable, os.path.join(here, "sentinel.py"), pid_file],
                         stdout=log, stderr=log, start_new_session=True)


def signal_group(proc, sig):
    try:
        os.killpg(proc.pid, sig)
    except ProcessLookupError:
        pass


def main():
    parser = argparse.ArgumentParser(description="run a command under the port's RAM budget")
    parser.add_argument("--repo", default=os.getcwd(), help="the disk checked before the start")
    parser.add_argument("--ram-gb", type=float, default=8.0)
    parser.add_argument("--minutes", type=float, default=20.0)
    parser.add_argument("--label", default="")
    parser.add_argument("cmd", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    cmd = args.cmd[1:] if args.cmd[:1] == ["--"] else args.cmd
    if not cmd:
        parser.error("no command after --")
    os.makedirs(STATE, exist_ok=True)
    label = args.label or os.path.basename(cmd[0])

    if os.path.exists(STOP):
        print(f"CAPPED not started: {STOP} exists (read {STATE}/sentinel.log; the sentinel removes it "
              "when memory is back)", file=sys.stderr)
        return SENTINEL
    level, free = memory()
    disk = shutil.disk_usage(args.repo).free / 2 ** 30
    # Only the kernel's level gates the start: the free-page count stays near zero while the file
    # cache fills, with the machine healthy (2026-12-13: 0.14 GiB free at level 92).
    if level < 50 or disk < 15:
        print(f"CAPPED not started: memory level {level}, disk {disk:.1f} GiB free (free pages {free:.1f} GiB)",
              file=sys.stderr)
        return NOT_STARTED
    ensure_sentinel()

    proc = subprocess.Popen(cmd, start_new_session=True)

    def forward(signum, _frame):
        """capped.py was interrupted: the command it started goes with it."""
        signal_group(proc, signal.SIGTERM)
        time.sleep(5)
        signal_group(proc, signal.SIGKILL)
        sys.exit(128 + signum)

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, forward)

    started = time.monotonic()
    peak = procs = 0
    over_since = None
    code = why = None
    while proc.poll() is None:
        size, count = tree_mb(proc.pid)
        peak, procs = max(peak, size), max(procs, count)
        now = time.monotonic()
        if os.path.exists(STOP):
            code, why = SENTINEL, "the sentinel's STOP marker"
        elif size > args.ram_gb * 1024:
            over_since = over_since or now
            if now - over_since >= 3:
                code, why = RAM_CAP, f"the RAM cap ({args.ram_gb:g} GB)"
        else:
            over_since = None
        if code is None and now - started > args.minutes * 60:
            code, why = TIME_CAP, f"the time cap ({args.minutes:g} min)"
        if code is not None:
            print(f"CAPPED stopping the command it started: {why}", file=sys.stderr)
            signal_group(proc, signal.SIGTERM)
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                pass
            signal_group(proc, signal.SIGKILL)  # ProcessLookupError once the group is gone
            proc.wait()
            break
        # Four reads a second for the first half minute (a short command peaks and ends between
        # two one-second reads), then one read a second.
        time.sleep(0.25 if now - started < 30 else 1)
    if code is None:
        code = proc.returncode if proc.returncode >= 0 else 128 - proc.returncode
    secs = time.monotonic() - started
    line = f"CAPPED label={label} peak={peak / 1024:.2f} procs={procs} secs={secs:.0f} exit={code}"
    print(line, file=sys.stderr)
    with open(os.path.join(STATE, "heavy.tsv"), "a") as log:
        log.write(f"{time.strftime('%Y-%m-%d %H:%M:%S')}\t{peak / 1024:.2f}\t{procs}\t{secs:.0f}\t{code}"
                  f"\t{label}\t{' '.join(cmd)[:200]}\n")
    return code


if __name__ == "__main__":
    sys.exit(main())
