#!/usr/bin/env bash
# M7: unredirect-if-possible. Run with PRE=tests/pre_windows.sh (screen redirected first).
# 1. an opaque, unframed (=focused-by-rule, opacity 1.0 -> SOLID) fullscreen window -> unredirect
# 2. it goes away -> redirect again
# 3. the same with class slop -> excluded, stays redirected
# 4. a bypass-compositor window that is NOT on top -> unredirect anyway
set -euo pipefail
W=1280; H=800
"$TESTCLIENT" --class fs,FS --name fs --geometry ${W}x${H}+0+0 --color 3030c0 --fullscreen-state --lifetime-ms 2500 &
sleep 1.5
import -window root "$OUT/unredir1_$WHICH.png"
sleep 2      # fs destroyed at 2.5
import -window root "$OUT/unredir2_$WHICH.png"
"$TESTCLIENT" --class slop,slop --name slop --geometry ${W}x${H}+0+0 --color 30c030 --fullscreen-state --lifetime-ms 2500 &
sleep 1.5
import -window root "$OUT/unredir3_$WHICH.png"
sleep 2
"$TESTCLIENT" --class byp,Byp --name byp --geometry 300x200+100+100 --color c0c030 --bypass-compositor --lifetime-ms 2500 &
sleep 0.3
"$TESTCLIENT" --class top,Top --name top --geometry 300x200+500+300 --color c03030 --lifetime-ms 2200 &
sleep 1.5
import -window root "$OUT/unredir4_$WHICH.png"
sleep 2
import -window root "$OUT/unredir5_$WHICH.png"
