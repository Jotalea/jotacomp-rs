#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Copyright (c) 2026 Jotalea
#
# Render a fixed scene in a nested Xephyr and screenshot it, for comparing two builds
# (`compare -metric AE a/shot.png b/shot.png null:`; ~40 px of noise is the cursor) and
# for reading `--perf` lines out of `<outdir>/jotacomp.log`. Needs Xephyr, maim, xprop.
#
# usage: tests/perf-scene.sh <jotacomp> <testclient> <outdir> <basic|steady|shaped|fullscreen> [VAR=val ...]
#   basic       dock, solid, ARGB, framed and plain windows; screenshot after the animations
#   steady      basic plus a 32×32 square blinking at 60 Hz, far from any blurred window
#   shaped      two overlapping windows with borders
#   fullscreen  a 0.99-opacity fullscreen window; shot2.png after it is focused
JC=$1; TC=$2; OUT=$3; SC=$4; shift 4
D=:77
mkdir -p "$OUT"
pkill -f "Xephyr $D" 2>/dev/null; sleep 0.3
Xephyr $D -screen 1280x720 -nolisten tcp -noreset -ac >"$OUT/xephyr.log" 2>&1 &
XP=$!
sleep 1.2
export DISPLAY=$D
xsetroot -solid '#202830' 2>/dev/null
env RUST_LOG=debug "$@" "$JC" --fake-vsync-us 16667 >"$OUT/jotacomp.log" 2>&1 &
JP=$!
sleep 0.7
pids=()
case $SC in
  basic)
    "$TC" --type dock --class polybar,Polybar --geometry 1280x30+0+0 --color 101418 & pids+=($!); sleep 0.4
    "$TC" --geometry 500x400+50+60 --color 3060c0 --border 2 & pids+=($!); sleep 0.4
    "$TC" --argb --opacity 0.6 --geometry 400x300+300+220 --color 40c070 & pids+=($!); sleep 0.4
    "$TC" --framed --border 2 --geometry 300x200+700+420 --color c04040 & pids+=($!); sleep 0.4
    "$TC" --geometry 200x150+900+100 --color e0e0e0 --class foo,code & pids+=($!); sleep 0.4
    ;;
  fullscreen)
    "$TC" --geometry 500x400+50+60 --color 3060c0 & pids+=($!); sleep 0.4
    sleep 0.5
    "$TC" --fullscreen-state --opacity 0.99 --geometry 1280x720+0+0 --color 702090 --print-id >"$OUT/fsid" & pids+=($!); sleep 0.4
    ;;
  steady)
    "$TC" --type dock --class polybar,Polybar --geometry 1280x30+0+0 --color 101418 & pids+=($!); sleep 0.4
    "$TC" --geometry 500x400+50+60 --color 3060c0 --border 2 & pids+=($!); sleep 0.4
    "$TC" --argb --opacity 0.6 --geometry 400x300+300+220 --color 40c070 & pids+=($!); sleep 0.4
    "$TC" --framed --border 2 --geometry 300x200+700+500 --color c04040 & pids+=($!); sleep 0.4
    "$TC" --geometry 200x100+1070+20 --color e0e0e0 --blink-ms 16 & pids+=($!); sleep 0.4
    sleep 6
    ;;
  shaped)
    "$TC" --geometry 500x400+50+60 --color 3060c0 & pids+=($!); sleep 0.4
    "$TC" --argb --opacity 0.5 --geometry 400x300+300+220 --color 40c070 --border 3 & pids+=($!); sleep 0.4
    ;;
esac
sleep 3.5
maim "$OUT/shot.png" 2>>"$OUT/xephyr.log"
if [ "$SC" = fullscreen ]; then
  # focus the fullscreen window (the last mapped toplevel) through _NET_ACTIVE_WINDOW
  W=$(grep -o '0x[0-9a-fA-F]*' "$OUT/fsid" | head -1)
  xprop -root -f _NET_ACTIVE_WINDOW 32x -set _NET_ACTIVE_WINDOW "$W" 2>>"$OUT/xephyr.log"
  sleep 2.5
  maim "$OUT/shot2.png" 2>>"$OUT/xephyr.log"
fi
kill "${pids[@]}" 2>/dev/null
sleep 0.3
kill $JP 2>/dev/null; wait $JP 2>/dev/null; echo "jotacomp exit: $?" >>"$OUT/jotacomp.log"
kill $XP 2>/dev/null; wait $XP 2>/dev/null
grep -ciE "panic|GL error" "$OUT/jotacomp.log" | sed 's/^/errors: /'
