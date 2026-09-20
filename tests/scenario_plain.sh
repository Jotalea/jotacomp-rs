#!/usr/bin/env bash
# M2: several overlapping windows, one ARGB, one override-redirect, one unmapped+remapped,
# one destroyed; screenshot after everything settled.
set -euo pipefail
"$TESTCLIENT" --class a,A --name a --geometry 500x400+100+80 --color c03030 --lifetime-ms 6000 &
sleep 0.3
"$TESTCLIENT" --class b,B --name b --geometry 400x300+350+250 --color 30c030 --argb --lifetime-ms 6000 &
sleep 0.3
"$TESTCLIENT" --class c,C --name c --geometry 300x200+600+100 --color 3030c0 --override-redirect --lifetime-ms 6000 &
sleep 0.3
"$TESTCLIENT" --class d,D --name d --geometry 200x150+50+500 --color c0c030 --unmap-after-ms 800 --remap-after-ms 1600 --lifetime-ms 6000 &
sleep 0.3
"$TESTCLIENT" --class e,E --name e --geometry 200x150+900+500 --color 30c0c0 --lifetime-ms 1500 &
sleep 3
import -window root "$OUT/plain_$WHICH.png"
wait
echo "wrote $OUT/plain_$WHICH.png"
