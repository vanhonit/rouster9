#!/usr/bin/env bash
# Starts the standalone Rust server for a trial, on its own data folder. Stop it with Ctrl+C.
# Usage: bash rust/tools/start-test.sh [PORT] [DATA_FOLDER]   (20441, ~/9router-rust-test)
# The dashboard password is 123456, as in 9router, until you set your own in Settings. It only opens
# from this machine. Accounts, API keys, combos and the login sessions stay in the folder.
set -euo pipefail

port="${1:-20441}"
data="${2:-$HOME/9router-rust-test}"
rust="$(cd "$(dirname "$0")/.." && pwd)"
# server.sh names its installed copy.
server="${NROUTER_SERVER_FILE:-$rust/app/target/debug/record-launcher}"
# The dashboard pages, made by rust/tools/build-dashboard.sh; without them only the API works.
pages="${NROUTER_PAGES:-$rust/app/target/dashboard}"
[ -x "$server" ] || { echo "Build it first: cargo build --manifest-path rust/app/Cargo.toml" >&2; exit 1; }
if curl -s -o /dev/null "http://127.0.0.1:$port/"; then
  echo "Port $port is in use. Stop the old server first (Ctrl+C in its terminal)." >&2
  exit 1
fi
# Taken over here, while no server uses the old pages. Those stay in dashboard.old.
if [ -f "$pages.new/manifest.json" ]; then
  rm -rf "$pages.old"
  [ ! -d "$pages" ] || mv "$pages" "$pages.old"
  mv "$pages.new" "$pages"
fi
mkdir -p "$data"
# The folder holds account logins and keys.
chmod 700 "$data"

# Made once, so a restart does not end the login sessions.
secrets="$data/secrets.env"
for name in JWT_SECRET API_KEY_SECRET MACHINE_ID_SALT; do
  value="$(sed -n "s/^$name=//p" "$secrets" 2>/dev/null || true)"
  if [ -z "$value" ]; then
    value="$(openssl rand -hex 24)"
    (umask 077 && echo "$name=$value" >>"$secrets")
  fi
  export "$name=$value"
done
# An own INITIAL_PASSWORD of 12 or more characters still works; without one it is 123456.
if [ -n "${INITIAL_PASSWORD:-}" ]; then
  echo "Dashboard password: your INITIAL_PASSWORD, or the one you set in Settings"
else
  echo "Dashboard password: 123456, or the one you set in Settings"
fi
echo "Address: http://127.0.0.1:$port"
if [ -f "$pages/manifest.json" ]; then
  export NROUTER_DASHBOARD_DIR="$pages"
  echo "Dashboard: http://127.0.0.1:$port/dashboard"
fi

export NROUTER_RUN_MODE=standalone NODE_ENV=production NR_RUST_LOGINS=1
export HOST=127.0.0.1 PORT="$port" DATA_DIR="$data"
exec "$server"
