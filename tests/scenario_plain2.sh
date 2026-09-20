#!/usr/bin/env bash
# M2: pre-existing windows (PRE hook), then move/resize/raise with xdotool, an ARGB window on
# top, and a window unmapped at the end.
set -euo pipefail
ids=()
i=0
for spec in "a,A 400x300+50+50 c03030" "b,B 400x300+250+150 30c030" "c,C 300x200+500+300 3030c0"; do
  set -- $spec
  "$TESTCLIENT" --class "$1" --geometry "$2" --color "$3" --lifetime-ms 9000 --print-id >"$OUT/id$i" &
  sleep 0.4
  ids+=("$(cat "$OUT/id$i")")
  i=$((i+1))
done
sleep 0.5
xdotool windowmove "${ids[0]}" 120 90
xdotool windowsize "${ids[1]}" 300 220
xdotool windowraise "${ids[0]}"
sleep 0.3
"$TESTCLIENT" --class e,E --geometry 250x180+300+60 --color c030c0 --argb --lifetime-ms 9000 &
sleep 0.3
xdotool windowmove "${ids[2]}" 700 100
xdotool windowraise "${ids[1]}"
sleep 0.3
xdotool windowunmap "${ids[2]}"
sleep 2
import -window root "$OUT/plain2_$WHICH.png"
wait
echo "wrote $OUT/plain2_$WHICH.png"
