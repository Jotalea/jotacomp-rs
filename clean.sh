#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Copyright (c) 2026 Jotalea
#
# Remove everything the build and the test harness generate. Original work; see NOTICE.
#
# What it never touches:
#   - anything tracked by git (sources, tests, notes, packaging files)
#   - the C tree next door, including ../build (that is the differential-test oracle, and
#     rebuilding it needs libev and libconfig installed)
#   - a compositor running from anywhere but this checkout, so an installed
#     /usr/bin/jotacomp compositing your session is safe even with --kill

set -uo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# Nested X servers the harness uses (tests/xephyr.sh XEPHYR_DISPLAY, default :77).
test_displays=":77 :78 :79 :80 :81 :82 :83"
# Scratch directories the scenarios write to.
tmp_dirs="/tmp/jotacomp-test /tmp/jotacomp-soak /tmp/jotacomp-soak-c /tmp/jotacomp-soak2 /tmp/jotacomp-dbg /tmp/jc-old"
tmp_globs="/tmp/jc-c-*"

dry=0 tests_only=0 do_kill=0

usage() {
	cat <<EOF
usage: ${0##*/} [-n] [-t] [-k]

  (no flags)  remove build output (cargo target/, makepkg artifacts, __pycache__)
              and the test harness scratch directories
  -n, --dry-run    print what would be removed, remove nothing
  -t, --tests-only only the test scratch directories; keep compiled output
  -k, --kill       also stop leftover nested X servers and test compositors from
                   an interrupted test run (never an installed compositor)
  -h, --help       this text

Leaves the C oracle (../build) alone; delete it by hand if you really mean to.
EOF
	exit "${1:-0}"
}

for a in "$@"; do
	case "$a" in
	-n | --dry-run) dry=1 ;;
	-t | --tests-only) tests_only=1 ;;
	-k | --kill) do_kill=1 ;;
	-h | --help) usage 0 ;;
	*)
		echo "${0##*/}: unknown option $a" >&2
		usage 2
		;;
	esac
done

freed=0
size_of() { du -sk --apparent-size "$1" 2>/dev/null | awk '{print $1}'; }

# Refuse to delete anything that is not build output under this checkout or a known
# scratch directory, whatever the caller passes in.
rm_path() {
	local p=$1 kb
	[ -e "$p" ] || return 0
	case "$p" in
	"$here"/target | "$here"/target/* | "$here"/pkg/pkg | "$here"/pkg/src | "$here"/pkg/*.pkg.tar.* | "$here"/tests/__pycache__ | /tmp/jotacomp-* | /tmp/jc-*) ;;
	*)
		echo "refusing to remove $p (outside the build and scratch areas)" >&2
		return 1
		;;
	esac
	kb=$(size_of "$p")
	freed=$((freed + ${kb:-0}))
	if [ "$dry" = 1 ]; then
		printf '  would remove %s (%s)\n' "$p" "$(numfmt --to=iec --from-unit=1024 "${kb:-0}")"
	else
		printf '  removing %s (%s)\n' "$p" "$(numfmt --to=iec --from-unit=1024 "${kb:-0}")"
		rm -rf -- "$p"
	fi
}

stop_leftovers() {
	local pid cmd exe found=0
	for pid in $(pgrep -x Xephyr 2>/dev/null); do
		cmd=$(tr '\0' ' ' <"/proc/$pid/cmdline" 2>/dev/null) || continue
		for d in $test_displays; do
			case " $cmd " in
			*" $d "*)
				found=1
				if [ "$dry" = 1 ]; then
					echo "  would stop Xephyr $pid ($d)"
				else
					echo "  stopping Xephyr $pid ($d)"
					kill "$pid" 2>/dev/null
				fi
				break
				;;
			esac
		done
	done
	# Only processes whose binary lives in this checkout: never an installed compositor.
	for pid in $(pgrep -x 'jotacomp|testclient' 2>/dev/null); do
		exe=$(readlink -f "/proc/$pid/exe" 2>/dev/null) || continue
		case "$exe" in
		"$here"/target/*)
			found=1
			if [ "$dry" = 1 ]; then
				echo "  would stop $pid ($exe)"
			else
				echo "  stopping $pid ($exe)"
				kill "$pid" 2>/dev/null
			fi
			;;
		esac
	done
	[ "$found" = 0 ] && echo "  nothing left over"
	return 0
}

if [ "$dry" = 1 ]; then echo "jotacomp clean (dry run)"; else echo "jotacomp clean"; fi

if [ "$do_kill" = 1 ]; then
	echo "leftover test processes:"
	stop_leftovers
fi

if [ "$tests_only" = 0 ]; then
	echo "build output:"
	if [ -d "$here/target" ]; then
		if [ "$dry" = 1 ]; then
			printf '  would run cargo clean (%s)\n' "$(numfmt --to=iec --from-unit=1024 "$(size_of "$here/target")")"
			freed=$((freed + $(size_of "$here/target")))
		else
			printf '  cargo clean (%s)\n' "$(numfmt --to=iec --from-unit=1024 "$(size_of "$here/target")")"
			freed=$((freed + $(size_of "$here/target")))
			(cd "$here" && cargo clean) || rm_path "$here/target"
		fi
	fi
	rm_path "$here/pkg/pkg"
	rm_path "$here/pkg/src"
	for f in "$here"/pkg/*.pkg.tar.*; do rm_path "$f"; done
	rm_path "$here/tests/__pycache__"
fi

echo "test scratch:"
for d in $tmp_dirs; do rm_path "$d"; done
for d in $tmp_globs; do rm_path "$d"; done

printf 'freed %s\n' "$(numfmt --to=iec --from-unit=1024 "$freed")"
[ "$dry" = 1 ] && echo "(dry run: nothing was removed)"
exit 0
