#!/usr/bin/env bash
# M5/M6: run with PRE=tests/pre_windows.sh so the screen is already redirected (otherwise the
# first map skips its fade-in, in both compositors). One framed window: map (zoom-in +
# fade-in), unmap/remap (fade only), resize+move while mapped (spring), destroy (zoom-out).
# Per-frame traces (stderr for the C copy, stdout for jotacomp) go to tests/compare_trace.py.
set -euo pipefail
"$TESTCLIENT" --framed --class a,A --name a --geometry 400x300+300+200 --color c03030 \
  --unmap-after-ms 3000 --remap-after-ms 4500 --resize-after-ms 7000 --resize-to 500x350 --move-to 200,150 \
  --lifetime-ms 9500 &
sleep 11
