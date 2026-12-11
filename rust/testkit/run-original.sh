#!/bin/sh
# Start and stop the isolated production Node server.
set -eu
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
ROOT=/Users/honnguyen/Workspace/9router
NODE=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin/node
SCR="$ROOT/rust/testkit/.scratch/run"
PIDFILE="$SCR/app.pid"
LOG="$SCR/app.log"
health_url=http://127.0.0.1:20231/api/health

port_free() {
  ! curl -fsS --max-time 0.2 "$health_url" >/dev/null 2>&1
}
now_ns() {
  python3 -c 'import time; print(time.time_ns())'
}
start() {
  port_free || { echo "20231 already in use" >&2; exit 2; }
  rm -rf "$SCR"
  mkdir -p "$SCR/home/.9router" "$SCR/data"
  start_ns=$(now_ns)
  (
    env \
      HOME="$SCR/home" DATA_DIR="$SCR/data" PORT=20231 HOSTNAME=127.0.0.1 \
      NODE_ENV=production JWT_SECRET=TEST-JWT-ONLY-000000000000000000000000 \
      INITIAL_PASSWORD=TEST-PASSWORD-ONLY API_KEY_SECRET=TEST-API-SECRET-ONLY \
      MACHINE_ID_SALT=TEST-SALT-ONLY REQUIRE_API_KEY=false \
      NEXT_PUBLIC_BASE_URL=http://127.0.0.1:20231 \
      NO_PROXY=127.0.0.1,localhost HTTP_PROXY= HTTPS_PROXY= ALL_PROXY= \
      "$NODE" "$ROOT/.next/standalone/custom-server.js" --port 20231
  ) >"$LOG" 2>&1 &
  echo $! >"$PIDFILE"
  wait_ready "$start_ns"
}
wait_ready() {
  start_ns=$1
  while :; do
    now=$(now_ns)
    if curl -fsS --max-time 1 "$health_url" >/dev/null 2>&1; then
      python3 - "$start_ns" "$now" "$SCR/startup-ms" <<'PY'
import sys
from pathlib import Path
Path(sys.argv[3]).write_text(f"{(int(sys.argv[2])-int(sys.argv[1]))/1_000_000:.3f}\n")
PY
      echo "started pid $(cat "$PIDFILE") entry=.next/standalone/custom-server.js"
      return
    fi
    [ $((now - start_ns)) -lt 120000000000 ] || { tail -80 "$LOG" >&2; exit 1; }
    sleep 0.02
  done
}
stop() {
  if [ -f "$PIDFILE" ]; then
    pid=$(cat "$PIDFILE")
    kill "$pid" 2>/dev/null || true
    for _ in $(seq 1 80); do
      kill -0 "$pid" 2>/dev/null || break
      sleep .1
    done
    rm -f "$PIDFILE"
  fi
}
status() {
  curl -fsS "$health_url"
  echo
}
case "${1:-}" in
  start) start ;;
  stop) stop ;;
  status) status ;;
  *) echo "usage: $0 {start|stop|status}" >&2; exit 2 ;;
esac
