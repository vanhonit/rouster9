#!/bin/bash
# Prove the RAM budget tools are live (ADR-036): four lines, PASS or FAIL each; exit 1 on a FAIL.
# 1. the cap stops a command that grows past it  2. a command under the cap runs to its end
# 3. the sentinel writes STOP at its (test) threshold  4. the sentinel removes STOP
# It never pressures the machine's memory: the hog is stopped at 2 GB and the sentinel runs with
# test thresholds.
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
T="${HERMES_SCRATCH:-/Users/honnguyen/.hermes/cache/scratch}/ramplan-selftest-$$"
mkdir -p "$T"
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
CAPPED="python3 $REPO/rust/testkit/capped.py --repo $REPO"
fail=0

out=$($CAPPED --ram-gb 2 --minutes 2 --label selftest-over node "$REPO/rust/testkit/ram-hog.mjs" 3 2>&1 >/dev/null)
code=$?
line=$(printf '%s\n' "$out" | grep -o 'CAPPED label=.*')
if [ "$code" = 97 ] && printf '%s' "$line" | grep -Eq 'peak=(2|3)\.'; then
  echo "PASS 1 the 2 GB cap stopped a 3 GB hog: $line"
else
  echo "FAIL 1 cap: exit $code: $out"; fail=1
fi

out=$($CAPPED --ram-gb 4 --minutes 2 --label selftest-under node "$REPO/rust/testkit/ram-hog.mjs" 1 2>&1 >/dev/null)
code=$?
line=$(printf '%s\n' "$out" | grep -o 'CAPPED label=.*')
if [ "$code" = 0 ] && printf '%s' "$line" | grep -q 'exit=0'; then
  echo "PASS 2 a 1 GB hog under the 4 GB cap ran its minute: $line"
else
  echo "FAIL 2 under the cap: exit $code: $out"; fail=1
fi

python3 "$REPO/rust/testkit/sentinel.py" "$T/sentinel.pid" --stop-level 101 --for-seconds 12
if [ -f "$T/STOP" ]; then
  echo "PASS 3 the sentinel wrote STOP (test threshold): $(grep -c 'STOP written' "$T/sentinel.log") line"
else
  echo "FAIL 3 no STOP marker after 12 s: $(cat "$T/sentinel.log")"; fail=1
fi

python3 "$REPO/rust/testkit/sentinel.py" "$T/sentinel.pid" --clear-level 0 --for-seconds 40
if [ ! -f "$T/STOP" ]; then
  echo "PASS 4 the sentinel removed STOP (test threshold): $(grep -c 'STOP removed' "$T/sentinel.log") line"
else
  echo "FAIL 4 STOP still there after 40 s: $(cat "$T/sentinel.log")"; fail=1
fi
exit $fail
