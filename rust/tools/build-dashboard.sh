#!/usr/bin/env bash
# Builds the dashboard pages for the standalone Rust server with Vite (ui/, ADR-059): a few seconds
# and under 1 GB of memory. The pages in use are not touched; the next start of start-test.sh takes
# the new ones.
# Usage: bash rust/tools/build-dashboard.sh      then restart start-test.sh
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
new="$root/rust/app/target/dashboard.new"
cd "$root"
[ -d node_modules/react ] || { echo "Run npm install in $root first." >&2; exit 1; }
[ -d ui/node_modules/vite ] || npm --prefix ui ci

rm -rf "$new.partial"
UI_OUT="$new.partial" bash rust/testkit/heavy.sh --ram-gb 4 --minutes 5 --label "ui build" npm --prefix ui run build
rm -rf "$new"
mv "$new.partial" "$new"
echo "Done. Restart the server to use the new pages."
