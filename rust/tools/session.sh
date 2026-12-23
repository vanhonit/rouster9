# Sourced by the tools next to it: a dashboard session with the local Rust server.
# Sets `jar` (the cookie file) and `api METHOD PATH [JSON]`; needs `base`.
jar="$(mktemp)"
trap 'rm -f "$jar"' EXIT

api() {
  if [ $# -ge 3 ]; then
    printf '%s' "$3" | curl -sS -b "$jar" -X "$1" -H 'content-type: application/json' --data-binary @- "$base$2"
  else
    curl -sS -b "$jar" -X "$1" "$base$2"
  fi
}

# Asks for the dashboard password when the server wants a login.
sign_in() {
  local status password code
  status="$(curl -s -o /dev/null -w '%{http_code}' "$base/api/keys" || true)"
  case "$status" in
    200) return ;;
    401) ;;
    *) echo "No Rust 9router answers on $base ($status)." >&2; exit 1 ;;
  esac
  read -r -s -p "9router dashboard password: " password
  echo >&2
  password="${password//\\/\\\\}"
  password="${password//\"/\\\"}"
  # Through standard input, so the password is in no process list.
  code="$(printf '{"password":"%s"}' "$password" |
    curl -sS -o /dev/null -w '%{http_code}' -c "$jar" -H 'content-type: application/json' --data-binary @- "$base/api/auth/login")"
  [ "$code" = 200 ] || { echo "The dashboard login failed ($code)." >&2; exit 1; }
}
