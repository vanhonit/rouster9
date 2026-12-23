#!/usr/bin/env bash
# Adds a Codex (OpenAI) account to the standalone Rust server through the browser.
# Usage: bash rust/tools/connect-codex.sh [port]   (default 20128)
# The server must run with NR_RUST_LOGINS=1. Your OpenAI password is typed only on OpenAI's page.
set -euo pipefail

base="http://127.0.0.1:${1:-20128}"
# shellcheck source=session.sh
. "$(dirname "$0")/session.sh"

ask() { api GET "/api/oauth/codex/$1"; }
field() { sed -n "s/.*\"$1\":\"\\([^\"]*\\)\".*/\\1/p"; }

sign_in
started="$(ask authorize)"
url="$(printf '%s' "$started" | field authUrl)"
state="$(printf '%s' "$started" | field state)"
[ -n "$url" ] || { echo "The sign-in did not start: $started" >&2; exit 1; }

echo "Opening the OpenAI sign-in page. If no browser opens, use this link:"
echo "$url"
{ open "$url" || xdg-open "$url"; } >/dev/null 2>&1 || true

for _ in $(seq 1 150); do
  sleep 2
  answer="$(ask "poll-status?state=$state")"
  case "$(printf '%s' "$answer" | field status)" in
    done) echo "Connected: $(printf '%s' "$answer" | field email)"; exit 0 ;;
    pending) ;;
    *) echo "The sign-in failed: $answer" >&2; exit 1 ;;
  esac
done
echo "No answer within five minutes. Start again." >&2
exit 1
