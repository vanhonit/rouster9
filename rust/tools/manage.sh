#!/usr/bin/env bash
# API keys, combos and provider keys of the standalone Rust server, which has no dashboard pages yet.
set -euo pipefail

usage() {
  cat >&2 <<'EOF'
Usage: bash rust/tools/manage.sh [-p PORT] COMMAND      (PORT: 20128)

  keys list
  keys create NAME [usd|tokens AMOUNT never|daily|weekly|monthly]
  keys delete NAME
  combos list
  combos create NAME MODEL [MODEL...]     the first model is tried first
  combos set NAME MODEL [MODEL...]        replaces the models
  combos delete NAME
  providers list
  providers add PROVIDER [NAME]           asks for the key; PROVIDER: glm, openrouter, ds, ...
  providers delete PROVIDER [NAME]
EOF
  exit 2
}

port=20128
if [ "${1:-}" = -p ]; then
  port="${2:-}"
  shift 2 || usage
fi
[ $# -ge 2 ] || usage
command -v jq >/dev/null || { echo "This tool needs jq." >&2; exit 1; }
kind="$1" action="$2"
shift 2
case "$kind $action $#" in
  "keys list 0" | "keys create 1" | "keys create 4" | "keys delete 1") ;;
  "combos list 0" | "combos delete 1") ;;
  "providers list 0" | "providers add "[12] | "providers delete "[12]) ;;
  "combos create "[01] | "combos set "[01] | "combos create 0" | "combos set 0") usage ;;
  "combos create "* | "combos set "*) ;;
  *) usage ;;
esac

base="http://127.0.0.1:$port"
# shellcheck source=session.sh
. "$(dirname "$0")/session.sh"
sign_in

# Prints the answer, or the server's error and stops.
checked() {
  local error
  error="$(jq -r '.error // empty' <<<"$1")"
  [ -z "$error" ] || { echo "Error: $error" >&2; exit 1; }
  printf '%s' "$1"
}

id_of() {
  local all ids
  all="$(checked "$(api GET "/api/$kind")")"
  ids="$(jq -r --arg kind "$kind" --arg name "$1" '.[$kind][] | select(.name == $name) | .id' <<<"$all")"
  case "$(grep -c . <<<"$ids")" in
    1) printf '%s' "$ids" ;;
    0) echo "No entry of $kind is named $1." >&2; exit 1 ;;
    *) echo "More than one entry of $kind is named $1." >&2; exit 1 ;;
  esac
}

warn_unknown() {
  local known
  known="$(api GET /v1/models | jq -r '.data[]?.id')"
  for model in "$@"; do
    grep -qxF -- "$model" <<<"$known" || echo "Note: $model is not in the model list; check the name." >&2
  done
}

provider_id() {
  local all ids
  all="$(checked "$(api GET /api/providers)")"
  ids="$(jq -r --arg provider "$1" --arg name "${2:-}" '.connections[]
    | select((.provider == $provider or ($provider == "ds" and .provider == "deepseek"))
      and ($name == "" or .name == $name)) | .id' <<<"$all")"
  case "$(grep -c . <<<"$ids")" in
    1) printf '%s' "$ids" ;;
    0) echo "No such provider connection." >&2; exit 1 ;;
    *) echo "$1 has more than one connection: add its NAME." >&2; exit 1 ;;
  esac
}

case "$kind $action" in
  "providers list")
    answer="$(checked "$(api GET /api/providers)")"
    jq -r '.connections[] | [.provider, (.name // .email // "-"), .authType,
      (if .isActive then "on" else "off" end), (.testStatus // "-")] | @tsv' <<<"$answer"
    ;;
  "providers add")
    read -r -s -p "API key of $1 (hidden): " secret
    echo >&2
    # Through standard input, so the key is in no process list.
    body="$(printf '%s' "$secret" | jq -Rs --arg provider "$1" --arg name "${2:-main}" \
      '{provider: $provider, name: $name} + {"apiKey": gsub("^\\s+|\\s+$"; "")}')"
    unset secret
    answer="$(checked "$(api POST /api/providers "$body")")"
    jq -r '"Saved " + .connection.provider + " (" + .connection.name + ")"' <<<"$answer"
    ;;
  "providers delete")
    id="$(provider_id "$@")"
    checked "$(api DELETE "/api/providers/$id")" >/dev/null
    echo "Deleted $1."
    ;;
  "keys list")
    answer="$(checked "$(api GET /api/keys)")"
    jq -r '.keys[] | [.name, (.key[:6] + "..." + .key[-4:]),
      (if .isActive then "on" else "off" end),
      (if .limit then "\(.limitStatus.used) of \(.limit.value) \(.limit.type), \(.limit.reset)" else "no limit" end)] | @tsv' <<<"$answer"
    ;;
  "keys create")
    body="$(jq -n --arg name "$1" '{name: $name}')"
    if [ $# -eq 4 ]; then
      body="$(jq --arg t "$2" --arg v "$3" --arg r "$4" '.limit = {type: $t, value: $v, reset: $r}' <<<"$body")"
    fi
    answer="$(checked "$(api POST /api/keys "$body")")"
    echo "Created. Keep this key private:" >&2
    jq -r .key <<<"$answer"
    ;;
  "combos list")
    answer="$(checked "$(api GET /api/combos)")"
    jq -r '.combos[] | .name + ": " + (.models | join(", "))' <<<"$answer"
    ;;
  "combos create" | "combos set")
    name="$1"
    shift
    models="$(jq -n '$ARGS.positional' --args -- "$@")"
    if [ "$action" = create ]; then
      body="$(jq --arg name "$name" '{name: $name, models: .}' <<<"$models")"
      answer="$(checked "$(api POST /api/combos "$body")")"
    else
      id="$(id_of "$name")"
      answer="$(checked "$(api PUT "/api/combos/$id" "$(jq '{models: .}' <<<"$models")")")"
    fi
    jq -r '"Saved " + .name + ": " + (.models | join(", "))' <<<"$answer"
    warn_unknown "$@"
    ;;
  *" delete")
    id="$(id_of "$1")"
    checked "$(api DELETE "/api/$kind/$id")" >/dev/null
    echo "Deleted $1."
    ;;
esac
