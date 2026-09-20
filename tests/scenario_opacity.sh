#!/usr/bin/env bash
# M3: opacity truth table. Non-overlapping framed windows on a black background so blur has
# nothing to smear; screenshot after fades/animations settle.
set -euo pipefail
mk() { # name args... -> prints client id
  local n=$1; shift
  "$TESTCLIENT" --framed --print-id --lifetime-ms 40000 "$@" >"$OUT/id_$n" &
  sleep 0.4
  cat "$OUT/id_$n"
}
A=$(mk a --class a,A --name a --geometry 200x150+20+20 --color c03030)            # normal, unfocused -> 0.9
B=$(mk b --class b,B --name b --geometry 200x150+260+20 --color c03030)           # normal, focused -> 0.99
C1=$(mk c1 --class code,code --name c1 --geometry 200x150+500+20 --color c03030) # code unfocused -> 0.8
D=$(mk d --class d,D --name d --geometry 200x150+740+20 --color c03030 --opacity 0.5) # prop -> 0.5
P=$(mk p --class polybar,Polybar --name polybar --geometry 200x150+980+20 --color c03030 --type dock) # dock -> 1.0
L1=$(mk l1 --class l1,L1 --name l1 --geometry 200x150+20+220 --color c03030)
L2=$(mk l2 --class l2,L2 --name l2 --geometry 200x150+260+220 --color c03030 --leader "$L1") # group of L1
E=$(mk e --class e,E --name e --geometry 200x150+500+220 --color c03030 --type dialog)  # dialog: wintype focus -> 1.0
S=$(mk s --class slop,slop --name slop --geometry 200x150+740+220 --color c03030)   # focus-excluded -> 1.0
sleep 0.5
"$TESTCLIENT" --set-active "$B" 500
sleep 4
import -window root "$OUT/opacity1_$WHICH.png"
# focus moves to L1: L2 (same leader) becomes opaque, B drops to 0.9
"$TESTCLIENT" --set-active "$L1" 500
sleep 4
import -window root "$OUT/opacity2_$WHICH.png"
# focus a code window: rule 90 (not 0.99)
"$TESTCLIENT" --set-active "$C1" 500
sleep 4
import -window root "$OUT/opacity3_$WHICH.png"
echo "wrote $OUT/opacity{1,2,3}_$WHICH.png"
