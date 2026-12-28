#!/usr/bin/env bash
# Installs and runs Rouster9: an installed copy, so building and testing in this repo never
# touches the server you work with. It keeps running when the terminal closes, not after a reboot.
# Usage: bash rust/tools/server.sh COMMAND
#   install   builds the code of this repo and installs it; the running server is not touched
#   start     backs up the database, then starts or restarts with the newest installed version
#   back      goes back to the version before and restarts
#   stop      stops it
#   status    shows what runs
#   set-key PROVIDER  saves an API key by hand; asks for the key, which is never shown
#   copy-node copies combos, API keys, models and settings from the Node server's database, which is
#             only read. Account logins such as Claude and Codex stay as they are here.
# Settings: NROUTER_APP_PORT (20128, the port of the Node server), NROUTER_APP_DATA (~/9router-rust-test, where the accounts
# are), NROUTER_APP_HOME (~/9router-rust), NROUTER_NODE_DATA (~/.9router).
set -euo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
home="${NROUTER_APP_HOME:-$HOME/9router-rust}"
data="${NROUTER_APP_DATA:-$HOME/9router-rust-test}"
port="${NROUTER_APP_PORT:-20128}"
node_data="${NROUTER_NODE_DATA:-$HOME/.9router}"
log="$home/server.log"
pid_file="$home/server.pid"
keep=5

fail() { echo "$1" >&2; exit 1; }
version_of() { basename "$(readlink "$home/$1" 2>/dev/null || echo none)"; }
# The program file of an installed version: a new install is rouster9, an older one server.
program_of() {
  local name
  for name in rouster9 server; do
    if [ -x "$1/$name" ]; then
      echo "$1/$name"
      return
    fi
  done
  echo "$1/server"
}
# Our own process must hold the port: a Node server there answers the health check too.
ours() { [ -n "$(running)" ] && lsof -nP -a -p "$(running)" -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; }
healthy() { ours && curl -fs -m 2 -o /dev/null "http://127.0.0.1:$port/api/health"; }
# All names in a folder but the newest ones; every name starts with its date.
oldest_of() { ls "$1" | sort -r | awk -v keep="$keep" 'NR > keep'; }

# The process of this server, or nothing. A number left from before a reboot can belong to any program.
running() {
  local pid
  pid="$(cat "$pid_file" 2>/dev/null || true)"
  [ -n "$pid" ] || return 0
  case "$(ps -o command= -p "$pid" 2>/dev/null || true)" in
    "$home/versions/"*/server* | "$home/versions/"*/rouster9*) echo "$pid" ;;
  esac
}

install_version() {
  local built="$repo/rust/app/target" pages name new
  CARGO_TARGET_DIR="$built" bash "$repo/rust/testkit/heavy.sh" --ram-gb 8 --minutes 30 --label server-build \
    cargo build --release --manifest-path "$repo/rust/app/Cargo.toml"
  pages="$built/dashboard"
  [ ! -f "$pages.new/manifest.json" ] || pages="$pages.new"
  [ -f "$pages/manifest.json" ] || fail "No dashboard pages. Run: bash rust/tools/build-dashboard.sh"
  name="$(date +%Y%m%d-%H%M%S)-$(git -C "$repo" rev-parse --short HEAD)"
  [ -z "$(git -C "$repo" status --porcelain -- rust ui)" ] || name="$name-changed"
  new="$home/versions/$name"
  mkdir -p "$new"
  chmod 700 "$home"
  cp "$built/release/rouster9" "$new/rouster9"
  cp -R "$pages" "$new/dashboard"
  cp "$repo/rust/tools/start-test.sh" "$new/run.sh"
  ln -sfn "$new" "$home/newest"
  echo "Installed $name. Use it with: bash rust/tools/server.sh start"
}

# The accounts and settings, without stopping the server.
backup() {
  local file="$data/db/data.sqlite" folder="$home/backups"
  [ -f "$file" ] || return 0
  mkdir -p "$folder"
  chmod 700 "$folder"
  (umask 077 && sqlite3 "$file" ".backup '$folder/$(date +%Y%m%d-%H%M%S).sqlite'")
  oldest_of "$folder" | while read -r old; do rm -f "$folder/${old:?}"; done
}

# Two servers must never share a login: each renewal ends the one before it. So only accounts with an
# API key are copied. Usage history stays with Node.
copy_node() {
  local from="$node_data/db/data.sqlite" to="$data/db/data.sqlite" folder tables
  [ -f "$from" ] || fail "No Node database at $from"
  [ -f "$to" ] || fail "Start Rouster9 once first, so that its database exists."
  [ -z "$(running)" ] || fail "Stop the server first: bash rust/tools/server.sh stop"
  mkdir -p "$home"
  chmod 700 "$home"
  folder="$(mktemp -d "$home/copy.XXXXXX")"
  # shellcheck disable=SC2064
  trap "rm -rf '$folder'" EXIT
  # A copy, because Node is using the file and may run in a container.
  cp "$from" "$folder/node.sqlite"
  [ ! -f "$from-wal" ] || cp "$from-wal" "$folder/node.sqlite-wal"
  [ "$(sqlite3 "$folder/node.sqlite" 'PRAGMA integrity_check')" = ok ] || fail "Node was writing at that moment. Try again."
  tables="SELECT name, sql FROM sqlite_master WHERE name IN ('settings','providerConnections','providerNodes','proxyPools','apiKeys','combos','kv') ORDER BY name"
  [ "$(sqlite3 "$folder/node.sqlite" "$tables")" = "$(sqlite3 "$to" "$tables")" ] || fail "The two databases have a different format. Nothing was changed."
  backup
  sqlite3 -bail "$to" <<EOF
ATTACH '$folder/node.sqlite' AS node;
BEGIN IMMEDIATE;
DELETE FROM settings;
INSERT INTO settings SELECT * FROM node.settings;
-- These name logins of the Node server.
UPDATE settings SET data = json_remove(data, '\$.claudeAutoPing', '\$.codexAutoPing');
DELETE FROM providerConnections WHERE authType = 'apikey' AND EXISTS (SELECT 1 FROM node.providerConnections n
  WHERE n.provider = providerConnections.provider AND json_extract(n.data, '\$.apiKey') = json_extract(providerConnections.data, '\$.apiKey'));
INSERT OR REPLACE INTO providerConnections SELECT * FROM node.providerConnections WHERE authType = 'apikey';
INSERT OR REPLACE INTO providerNodes SELECT * FROM node.providerNodes;
INSERT OR REPLACE INTO proxyPools SELECT * FROM node.proxyPools;
INSERT OR REPLACE INTO apiKeys SELECT * FROM node.apiKeys;
DELETE FROM combos WHERE name IN (SELECT name FROM node.combos);
INSERT OR REPLACE INTO combos SELECT * FROM node.combos;
INSERT OR REPLACE INTO kv SELECT * FROM node.kv WHERE scope IN ('modelAliases', 'customModels', 'mitmAlias', 'pricing');
COMMIT;
EOF
  echo "Copied. Combos: $(sqlite3 "$to" "SELECT group_concat(name, ', ') FROM combos")"
  echo "Accounts: $(sqlite3 "$to" "SELECT group_concat(provider || ' (' || authType || ')', ', ') FROM providerConnections WHERE isActive = 1")"
  echo "The dashboard password is now the one of your Node server. Start: bash rust/tools/server.sh start"
}

# Saves an API key without the dashboard. The key is read here and never shown or kept.
set_key() {
  local provider="$1" id count
  [ $# -ge 1 ] && [ -n "$provider" ] || fail "Name the provider, for example: bash rust/tools/server.sh set-key openrouter"
  [ -z "$(running)" ] || fail "Stop the server first: bash rust/tools/server.sh stop"
  backup
  count="$(sqlite3 "$data/db/data.sqlite" "SELECT count(*) FROM providerConnections WHERE provider = '$provider' AND authType = 'apikey'")"
  [ "$count" = 1 ] || fail "$count API-key accounts of $provider: use the dashboard when there is more than one."
  id="$(sqlite3 "$data/db/data.sqlite" "SELECT id FROM providerConnections WHERE provider = '$provider' AND authType = 'apikey'")"
  read -r -s -p "API key of $provider (hidden): " key
  echo >&2
  # Pasted keys often end in a line break.
  key="${key//$'\r'/}"
  key="${key#"${key%%[![:space:]]*}"}"
  key="${key%"${key##*[![:space:]]}"}"
  # `graph` of bash matches letters with marks too; a key is plain ASCII without a space.
  case "$(LC_ALL=C printf '%s' "$key" | LC_ALL=C grep -c '[^!-~]')" in 0) ;; *) unset key; fail "That is not a key: it has a space, a line break inside or nothing." ;; esac
  sqlite3 -bail "$data/db/data.sqlite" "UPDATE providerConnections
    SET data = json_set(json_remove(data, '\$.testStatus', '\$.lastError', '\$.lastErrorAt', '\$.errorCode'), '\$.apiKey', '$key', '\$.testStatus', 'active')
    WHERE id = '$id';"
  unset key
  echo "Saved. Start: bash rust/tools/server.sh start"
}

stop_server() {
  local pid
  pid="$(running)"
  [ -n "$pid" ] || return 0
  kill "$pid"
  for _ in $(seq 1 60); do [ -n "$(running)" ] || { rm -f "$pid_file"; return 0; }; sleep 0.5; done
  fail "The server (process $pid) does not stop."
}

# Starts what `current` names.
start_server() {
  local folder
  folder="$(readlink "$home/current")"
  [ ! -f "$log" ] || mv "$log" "$log.old"
  (
    cd "$home"
    umask 077
    # A password set in the terminal for something else would quietly replace 123456.
    NROUTER_SERVER_FILE="$(program_of "$folder")" NROUTER_PAGES="$folder/dashboard" \
      nohup env -u INITIAL_PASSWORD bash "$folder/run.sh" "$port" "$data" >"$log" 2>&1 </dev/null &
    echo $! >"$pid_file"
  )
  for _ in $(seq 1 60); do
    if healthy; then
      echo "Running $(version_of current)"
      echo "Dashboard: http://127.0.0.1:$port/dashboard   API: http://127.0.0.1:$port/v1"
      return
    fi
    sleep 0.5
  done
  stop_server
  fail "It did not start. Reason: $log. Go back with: bash rust/tools/server.sh back"
}

# Asked before anything is stopped.
check_port() {
  ours || [ -z "$(lsof -nP -iTCP:"$port" -sTCP:LISTEN -t 2>/dev/null)" ] ||
    fail "Port $port is in use by another server, such as Node in Docker. Stop that one first. Nothing was changed."
}

case "${1:-}" in
  install) install_version ;;
  start)
    [ -x "$(program_of "$home/newest")" ] || fail "Install it first: bash rust/tools/server.sh install"
    check_port
    backup
    stop_server
    if [ "$(version_of current)" != "$(version_of newest)" ]; then
      [ "$(version_of current)" = none ] || ln -sfn "$(readlink "$home/current")" "$home/previous"
      ln -sfn "$(readlink "$home/newest")" "$home/current"
    fi
    start_server
    # Old versions, but never one that is still named.
    oldest_of "$home/versions" | while read -r old; do
      case "$old" in "$(version_of current)" | "$(version_of previous)" | "$(version_of newest)") ;; *) rm -rf "$home/versions/${old:?}" ;; esac
    done
    ;;
  back)
    [ -x "$(program_of "$home/previous")" ] || fail "There is no version before this one."
    check_port
    stop_server
    bad="$(readlink "$home/current")"
    ln -sfn "$(readlink "$home/previous")" "$home/current"
    ln -sfn "$bad" "$home/previous"
    start_server
    ;;
  stop) stop_server; echo "Stopped." ;;
  copy-node) copy_node ;;
  set-key) shift; set_key "${1:-}" "${2:-}" ;;
  status)
    if healthy; then
      echo "Running on port $port"
    elif [ -n "$(running)" ]; then
      echo "Running, but not on port $port"
    else
      echo "Not running"
    fi
    echo "Version: $(version_of current), before: $(version_of previous), newest installed: $(version_of newest)"
    echo "Log: $log"
    ;;
  *) sed -n '4,14p' "$0" | cut -c3- >&2; exit 2 ;;
esac
