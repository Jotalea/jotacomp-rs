#!/usr/bin/env bash
# Differential test harness: starts a nested Xephyr with GLX, runs either the C reference
# picom (from ../build/src/picom, with ../picom.conf) or the Rust build inside it, then runs
# the given scenario script with $DISPLAY pointing at the nested server.
#
# usage: tests/xephyr.sh {c|rust} <scenario.sh> [args...]
# env:   XEPHYR_DISPLAY (default :77), XEPHYR_SIZE (default 1280x800), KEEP=1 to leave Xephyr up
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
which=${1:?c|rust}; shift
scenario=${1:?scenario script}; shift
disp=${XEPHYR_DISPLAY:-:77}
size=${XEPHYR_SIZE:-1280x800}
out=${OUT:-/tmp/jotacomp-test}
mkdir -p "$out"

case ${XSERVER:-xephyr} in
  xephyr) Xephyr "$disp" -screen "$size" -ac -br +extension GLX +extension Composite +extension RANDR ${XEPHYR_GLAMOR:+-glamor} >"$out/xephyr.log" 2>&1 & ;;
  xvfb) Xvfb "$disp" -screen 0 "${size}x24" -ac +extension GLX +extension Composite +extension RANDR >"$out/xephyr.log" 2>&1 & ;;
esac
xephyr_pid=$!
cleanup() {
  [ -n "${comp_pid:-}" ] && kill "$comp_pid" 2>/dev/null || true
  if [ "${KEEP:-0}" != 1 ]; then kill "$xephyr_pid" 2>/dev/null || true; fi
}
trap cleanup EXIT
for _ in $(seq 50); do
  if DISPLAY=$disp xprop -root >/dev/null 2>&1; then break; fi
  sleep 0.1
done
export DISPLAY=$disp
# a plain root background so screenshots are deterministic
xsetroot -solid '#202020' 2>/dev/null || true
export OUT="$out" WHICH="$which" TESTCLIENT="$repo/rewrite/target/release/testclient"
if [ -n "${PRE:-}" ]; then bash "$PRE"; fi

case $which in
  c)
    "${C_BIN:-$repo/build/src/picom}" --config "${C_CONF:-$repo/picom.conf}" ${C_ARGS:-} >"$out/comp.log" 2>&1 &
    comp_pid=$! ;;
  rust)
    "${RUST_BIN:-$repo/rewrite/target/release/jotacomp}" "$@" >"$out/comp.log" 2>&1 &
    comp_pid=$! ;;
  none)
    comp_pid= ;;
  *) echo "unknown compositor $which" >&2; exit 2 ;;
esac
sleep 0.7
export OUT="$out" WHICH="$which" TESTCLIENT="$repo/rewrite/target/release/testclient" COMP_PID="${comp_pid:-}"
bash "$scenario"
