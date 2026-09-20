#!/usr/bin/env bash
# M8 short checks vs the C: i3-restart-style reparent cycle, _GTK_FRAME_EXTENTS blur exclusion,
# a client dying mid-animation, a RandR mode change (root resize -> backend rebuild).
set -euo pipefail
"$TESTCLIENT" --framed --class a,A --geometry 400x300+100+100 --color c03030 --lifetime-ms 20000 --reparent-cycle-after-ms 1500 &
sleep 0.3
"$TESTCLIENT" --framed --class g,G --geometry 300x200+300+250 --color 30c030 --gtk-frame-extents --lifetime-ms 20000 &
sleep 0.3
"$TESTCLIENT" --framed --class h,H --geometry 300x200+700+250 --color 3030c0 --lifetime-ms 20000 &
sleep 0.3
"$TESTCLIENT" --framed --class die,Die --geometry 300x200+700+500 --color c0c030 --lifetime-ms 100 &
sleep 4
import -window root "$OUT/hard1_$WHICH.png"
xrandr -s 1024x768
sleep 3
import -window root "$OUT/hard2_$WHICH.png"
xrandr -s 1280x800
sleep 3
import -window root "$OUT/hard3_$WHICH.png"
