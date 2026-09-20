#!/usr/bin/env bash
# M8 soak: continuous churn for $SOAK_SECONDS (default 7200): framed and unframed windows
# opening, moving, resizing, unmapping/remapping, reparent-cycling (i3 restart), dying
# mid-animation, fullscreen unredirect/redirect cycles, focus changes, a RandR mode change,
# and a shape change. The compositor's RSS and CPU are sampled every 30 s into $OUT/soak_rss.log.
# Run with PRE=tests/pre_windows.sh.
set -uo pipefail
secs=${SOAK_SECONDS:-7200}
end=$(( $(date +%s) + secs ))
comp_pid=${COMP_PID:-$(pgrep -n -x jotacomp)}
echo "soak: compositor pid $comp_pid for ${secs}s" | tee "$OUT/soak_rss.log"
mon() {
  while kill -0 "$comp_pid" 2>/dev/null; do
    rss=$(awk '/VmRSS/ {print $2}' /proc/$comp_pid/status 2>/dev/null)
    cpu=$(ps -o %cpu= -p "$comp_pid" 2>/dev/null)
    echo "$(date +%s) rss_kb=$rss cpu=$cpu" >> "$OUT/soak_rss.log"
    sleep 30
  done
}
mon &
mon_pid=$!
i=0
while [ "$(date +%s)" -lt "$end" ]; do
  i=$((i+1))
  x=$(( (i * 97) % 900 )); y=$(( (i * 61) % 500 )); w=$(( 200 + (i * 37) % 400 )); h=$(( 150 + (i * 23) % 300 ))
  col=$(printf '%02x%02x%02x' $(( (i*50)%256 )) $(( (i*90)%256 )) $(( (i*130)%256 )))
  case $((i % 9)) in
    0) "$TESTCLIENT" --framed --class code,code --geometry ${w}x${h}+$x+$y --color $col --lifetime-ms 2600 --resize-after-ms 900 --resize-to 300x260 --move-to 400,300 & ;;
    1) "$TESTCLIENT" --framed --class a,A --geometry ${w}x${h}+$x+$y --color $col --lifetime-ms 2200 --unmap-after-ms 700 --remap-after-ms 1300 & ;;
    2) "$TESTCLIENT" --class m,M --geometry 220x120+$x+$y --color $col --override-redirect --lifetime-ms 900 & ;;
    3) "$TESTCLIENT" --framed --class b,B --geometry ${w}x${h}+$x+$y --color $col --argb --lifetime-ms 2000 --reparent-cycle-after-ms 800 & ;;
    4) "$TESTCLIENT" --class fs,FS --geometry 1280x800+0+0 --color $col --fullscreen-state --lifetime-ms 700 & ;;
    5) "$TESTCLIENT" --framed --class c,C --geometry ${w}x${h}+$x+$y --color $col --lifetime-ms 120 & ;;   # dies mid-animation
    6) "$TESTCLIENT" --framed --class g,G --geometry ${w}x${h}+$x+$y --color $col --gtk-frame-extents --lifetime-ms 1800 --print-id >"$OUT/soak_id" &
       sleep 0.5
       sid=$(cat "$OUT/soak_id" 2>/dev/null)
       [ -n "$sid" ] && "$TESTCLIENT" --set-active "$sid" 300 &
       ;;
    7) "$TESTCLIENT" --framed --class polybar,Polybar --type dock --geometry 1280x30+0+0 --color $col --lifetime-ms 1500 & ;;
    8) if [ $((i % 45)) -eq 8 ]; then xrandr -s 1024x768 2>/dev/null; sleep 1; xrandr -s 1280x800 2>/dev/null; fi
       "$TESTCLIENT" --framed --class d,D --geometry ${w}x${h}+$x+$y --color $col --lifetime-ms 1500 --transient-for 1 &
       ;;
  esac
  sleep 0.4
  if ! kill -0 "$comp_pid" 2>/dev/null; then echo "COMPOSITOR DIED at iteration $i" | tee -a "$OUT/soak_rss.log"; break; fi
done
sleep 4
kill $mon_pid 2>/dev/null
if kill -0 "$comp_pid" 2>/dev/null; then echo "soak: compositor alive after $i iterations" | tee -a "$OUT/soak_rss.log"; fi
