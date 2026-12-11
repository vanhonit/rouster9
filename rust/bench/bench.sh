#!/bin/sh
# Run validated baseline measurements for the isolated original Node gateway.
set -eu
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
ROOT=/Users/honnguyen/Workspace/9router
TK="$ROOT/rust/testkit"
OUT="$ROOT/rust/bench"
RAW="$OUT/raw"
NODE="$ROOT/rust/bench/loadgen.mjs"
mkdir -p "$RAW"
# Every raw file is written by this run; outputs of earlier runs must not be mistaken for them.
find "$RAW" -type f ! -name 'bench-run.log' -delete

stop_app() { "$TK/run-original.sh" stop || true; }
start_app() { "$TK/run-original.sh" start >"$RAW/app-start.txt"; }
wait_mock() { curl -fsS http://127.0.0.1:20240/health >/dev/null; }
config_mock() {
  curl -fsS -X POST http://127.0.0.1:20240/__config \
    -H 'content-type: application/json' -d "$1" >/dev/null
}
start_mock() {
  if ! curl -fsS http://127.0.0.1:20240/health >/dev/null 2>&1; then
    node "$TK/mock-upstream.mjs" >"$RAW/mock.log" 2>&1 &
    echo $! >"$RAW/mock.pid"
    for _ in $(seq 1 100); do wait_mock && return; sleep .02; done
    echo "mock did not become ready" >&2
    exit 1
  fi
}
stop_mock() {
  if [ -f "$RAW/mock.pid" ]; then kill "$(cat "$RAW/mock.pid")" 2>/dev/null || true; fi
}
cleanup() { stop_app; stop_mock; }
trap cleanup EXIT INT TERM
stop_app
start_mock

startup_runs=""
for run in 1 2 3 4 5; do
  start_app
  startup_runs="$startup_runs $(cat "$TK/.scratch/run/startup-ms")"
  stop_app
done
start_app
node "$TK/seed.mjs" >"$RAW/seed.txt"

# Idle profile of a freshly started instance (120 s), before any load.
node "$OUT/idle.mjs" --pid-file "$TK/.scratch/run/app.pid" --seconds 120 >"$RAW/idle.json"

config_mock '{"delayMs":0,"chunks":20,"chunkDelayMs":2,"status":200}'
node "$NODE" json --conc 1 --count 50 >"$RAW/warmup.json"
for conc in 1 16 64; do
  count=2000
  [ "$conc" -eq 1 ] && count=500
  node "$NODE" json --conc "$conc" --count "$count" >"$RAW/json-$conc.json"
done
config_mock '{"delayMs":0,"chunks":500,"chunkDelayMs":2,"status":200}'
for conc in 1 100 500; do
  node "$NODE" stream --conc "$conc" --expect-chunks 500 >"$RAW/stream-$conc.json"
done
for mode in translate-anthropic translate-responses; do
  for conc in 1 50; do node "$NODE" "$mode" --conc "$conc" >"$RAW/$mode-$conc.json"; done
done
node "$NODE" dashboard >"$RAW/dashboard.json"

config_mock '{"delayMs":0,"chunks":2000,"chunkDelayMs":0,"chunkBytes":32768,"status":200}'
node "$NODE" backpressure >"$RAW/backpressure.json"
config_mock '{"delayMs":0,"chunks":500,"chunkDelayMs":20,"chunkBytes":1,"status":200}'
node "$NODE" disconnect >"$RAW/disconnect.json"
for suffix in err429 err401 err500; do
  node "$NODE" error --suffix "$suffix" >"$RAW/error-$suffix.json"
  sleep 3
done
# Memory 60 s after the last request: what the process keeps once the load is gone.
echo "bench: waiting 60 s for the post-load memory sample" >&2
sleep 60
node "$OUT/idle.mjs" --pid-file "$TK/.scratch/run/app.pid" --seconds 5 --label after-load \
  >"$RAW/after-load.json"
config_mock '{"delayMs":0,"chunks":20,"chunkDelayMs":2,"chunkBytes":1,"status":200}'
node "$TK/scan-secrets.mjs" --selftest >"$RAW/secret-selftest.txt"
node "$TK/scan-secrets.mjs" "$TK" "$OUT" >"$RAW/secret-scan.txt"
python3 "$OUT/write-baseline.py" $startup_runs "$OUT" "$RAW"
python3 - "$OUT/baseline-node.json" <<'PY'
import json
import sys
from pathlib import Path
path = Path(sys.argv[1])
data = json.loads(path.read_text())
invalid = []
for section in ("warmup", "nonStreaming", "streaming", "translation"):
    value = data.get(section, {})
    items = value.values() if isinstance(value, dict) else [value]
    for item in items:
        if isinstance(item, dict) and "valid" in item and not item["valid"].endswith(" valid"):
            invalid.append(section)
        if isinstance(item, dict) and "valid" in item and not item["valid"].split("/")[0] == item["valid"].split("/")[1].split()[0]:
            invalid.append(section)
if invalid:
    print("invalid benchmark phases: " + ",".join(sorted(set(invalid))), file=sys.stderr)
    raise SystemExit(1)
PY
