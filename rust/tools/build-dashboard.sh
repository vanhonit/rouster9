#!/usr/bin/env bash
# Builds the dashboard pages from the current source for the standalone Rust server. The normal
# .next folder is not touched. Close other programs first: the build needs free memory, and
# testkit/heavy.sh does not start it on a loaded machine.
# Usage: bash rust/tools/build-dashboard.sh      then restart start-test.sh
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
target="$root/rust/app/target"
pages="$target/dashboard"
cd "$root"
# Relative, because Next puts it below the project folder. The build gets throwaway data.
export NEXT_DIST_DIR=rust/app/target/next-build NEXT_TELEMETRY_DISABLED=1
DATA_DIR="$(mktemp -d)"
export DATA_DIR
bash rust/testkit/heavy.sh --label "dashboard build" npx next build --webpack

rm -rf "$pages.new"
node --no-warnings --import ./rust/testkit/d1-loader-register.mjs rust/tools/export-dashboard.mjs "$NEXT_DIST_DIR" "$pages.new"
rm -rf "$pages"
mv "$pages.new" "$pages"
echo "Done. Restart the server to use the new pages."
