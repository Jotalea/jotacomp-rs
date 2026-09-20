#!/usr/bin/env bash
# Smoke: one window, wait for animations/fades to settle, screenshot root.
set -euo pipefail
"$TESTCLIENT" --class foo,Foo --name smoke --geometry 400x300+200+150 --color c03030 --lifetime-ms 4000 &
sleep 3
import -window root "$OUT/smoke_$WHICH.png"
wait
echo "wrote $OUT/smoke_$WHICH.png"
