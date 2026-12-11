#!/usr/bin/env python3
# Aggregate validated load-generator artifacts into the baseline JSON.
import datetime
import json
import os
import platform
import statistics
import subprocess
import sys
from pathlib import Path

startup = [float(value) for value in sys.argv[1:6]]
out = Path(sys.argv[6])
raw = Path(sys.argv[7])
def load(name):
    return json.loads((raw / name).read_text())

def du(path):
    return int(subprocess.check_output(["du", "-sk", path], text=True).split()[0]) * 1024

def command(*cmd):
    return subprocess.check_output(cmd, text=True).strip()

repo = out.parent.parent
values = {
    "environment": {
        "os": platform.platform(), "chip": platform.machine(), "cores": os.cpu_count(),
        "ramBytes": int(command("sysctl", "-n", "hw.memsize")),
        "nodeVersion": command("node", "--version"),
        "commit": command("git", "-C", str(repo), "rev-parse", "--short", "HEAD"),
        "date": datetime.datetime.now().isoformat(),
        "acPower": subprocess.run(["pmset", "-g", "batt"], capture_output=True, text=True).stdout,
        "sqliteDriver": "node:sqlite (src/lib/db/driver.js:23-27 skips better-sqlite3 on Node >= 24)",
    },
    "productionEntry": ".next/standalone/custom-server.js",
    "startupMs": {"runs": startup, "median": statistics.median(startup), "max": max(startup)},
    "idle": load("idle.json"),
    "afterLoad": load("after-load.json"),
    "warmup": load("warmup.json"),
    "nonStreaming": {str(c): load(f"json-{c}.json") for c in (1, 16, 64)},
    "streaming": {str(c): load(f"stream-{c}.json") for c in (1, 100, 500)},
    "translation": {
        mode: {str(c): load(f"{mode}-{c}.json") for c in (1, 50)}
        for mode in ("translate-anthropic", "translate-responses")
    },
    "dashboard": load("dashboard.json"),
    "backpressure": load("backpressure.json"),
    "disconnect": load("disconnect.json"),
    "errors": {suffix: load(f"error-{suffix}.json") for suffix in ("err429", "err401", "err500")},
    "disk": {
        "standaloneBytes": du(str(repo / ".next/standalone")),
        "nodeModulesBytes": du(str(repo / ".next/standalone/node_modules")),
        "nodeBinaryBytes": os.path.getsize("/Users/honnguyen/.nvm/versions/node/v24.19.0/bin/node"),
    },
}
(out / "baseline-node.json").write_text(json.dumps(values, indent=2) + "\n")
print(json.dumps(values, indent=2))
