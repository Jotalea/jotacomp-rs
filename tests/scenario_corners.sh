#!/usr/bin/env bash
# M4: rounded corners and their excludes. Windows >500 px apart so blur cannot bleed.
set -euo pipefail
"$TESTCLIENT" --framed --class a,A --name a --geometry 300x200+20+20 --color c03030 --lifetime-ms 20000 &
sleep 0.3
"$TESTCLIENT" --framed --class rofi,rofi --name rofi --geometry 300x200+900+20 --color c03030 --lifetime-ms 20000 &
sleep 0.3
"$TESTCLIENT" --framed --class polybar,Polybar --name polybar --geometry 300x200+20+560 --color c03030 --type dock --lifetime-ms 20000 &
sleep 0.3
"$TESTCLIENT" --class d,D --name d --geometry 300x200+900+560 --color c03030 --type desktop --lifetime-ms 20000 &
sleep 0.3
# unframed override-redirect popup (menu-like): rounded like any other window
"$TESTCLIENT" --class m,M --name m --geometry 200x100+520+330 --color 30c030 --override-redirect --lifetime-ms 20000 &
sleep 4
import -window root "$OUT/corners_$WHICH.png"
echo "wrote $OUT/corners_$WHICH.png"
