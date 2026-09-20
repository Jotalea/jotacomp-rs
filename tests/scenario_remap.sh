#!/usr/bin/env bash
set -euo pipefail
"$TESTCLIENT" --class d,D --name d --geometry 200x150+50+500 --color c0c030 --unmap-after-ms 800 --remap-after-ms 1600 --lifetime-ms 4000 &
sleep 3
import -window root "$OUT/remap_$WHICH.png"
wait
