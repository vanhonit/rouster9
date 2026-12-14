#!/bin/bash
# Run the next bridge-and-record wave once the previous wave's log ends with DONE.
PREV="$1"; LIST="$2"
while ! grep -q '^DONE$' "$PREV" 2>&1; do sleep 10; done
bash /Users/honnguyen/.hermes/cache/scratch/lead2/bridge-wave.sh "$LIST"
