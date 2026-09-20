#!/usr/bin/env python3
"""Compare per-frame traces of the C oracle and jotacomp.

Trace line: TRACE <t_ms> <wid> <x> <y> <w> <h> <opacity> <progress>
Segments are detected per window from progress dropping to 0 (animation start) and from
opacity moving away from a settled value (fade start). Reported per segment: duration until
progress reaches 1, frame count, peak overshoot of width/height beyond the destination,
and the fade duration (first opacity change -> opacity == final)."""
import sys, collections

def load(path):
    frames = collections.defaultdict(list)
    for line in open(path):
        if not line.startswith("TRACE "):
            continue
        p = line.split()
        t, wid = int(p[1]), int(p[2], 16)
        x, y, w, h = map(int, p[3:7])
        op, pr = float(p[7]), float(p[8])
        frames[wid].append((t, x, y, w, h, op, pr))
    return frames

def segments(fr):
    """split into animation segments: start when progress < 1 first seen after being 1"""
    segs = []
    cur = None
    prev_pr = 1.0
    for f in fr:
        t, x, y, w, h, op, pr = f
        if pr < 1.0 and prev_pr >= 1.0:
            cur = [f]
            segs.append(cur)
        elif cur is not None:
            cur.append(f)
            if pr >= 1.0:
                cur = None
        prev_pr = pr
    return segs

def summarize(seg):
    t0 = seg[0][0]
    dest_w, dest_h = seg[-1][3], seg[-1][4]
    peak_w = max(f[3] for f in seg) - dest_w
    peak_h = max(f[4] for f in seg) - dest_h
    min_w = min(f[3] for f in seg)
    # time at which |w - dest_w| <= 1 for the rest of the segment (visual settle)
    settle = None
    for i, f in enumerate(seg):
        if all(abs(g[3] - dest_w) <= 1 and abs(g[4] - dest_h) <= 1 for g in seg[i:]):
            settle = f[0] - t0
            break
    return dict(frames=len(seg), duration_ms=seg[-1][0] - t0, settle_ms=settle,
                start=(seg[0][1], seg[0][2], seg[0][3], seg[0][4]),
                end=(seg[-1][1], seg[-1][2], dest_w, dest_h), peak_w=peak_w, peak_h=peak_h, min_w=min_w,
                op_start=seg[0][5], op_end=seg[-1][5])

def fades(fr):
    """opacity runs: sequences where opacity changes between consecutive frames"""
    runs = []
    cur = None
    for a, b in zip(fr, fr[1:]):
        if b[5] != a[5]:
            if cur is None:
                cur = [a]
                runs.append(cur)
            cur.append(b)
        else:
            cur = None
    return [dict(from_op=r[0][5], to_op=r[-1][5], duration_ms=r[-1][0] - r[0][0], steps=len(r) - 1) for r in runs]

def main(c_path, r_path):
    c, r = load(c_path), load(r_path)
    # match windows by order of first appearance (ids differ between runs)
    cw = sorted(c, key=lambda w: c[w][0][0])
    rw = sorted(r, key=lambda w: r[w][0][0])
    ok = True
    for i, (a, b) in enumerate(zip(cw, rw)):
        sa, sb = [summarize(s) for s in segments(c[a])], [summarize(s) for s in segments(r[b])]
        fa, fb = fades(c[a]), fades(r[b])
        print(f"window #{i}: C {a:#x} ({len(c[a])} frames), R {b:#x} ({len(r[b])} frames)")
        print(f"  animation segments: C {len(sa)}  R {len(sb)}")
        for j, (x, y) in enumerate(zip(sa, sb)):
            print(f"  seg {j}: C {x}")
            print(f"         R {y}")
            d = abs(x['duration_ms'] - y['duration_ms'])
            if x['settle_ms'] is not None and y['settle_ms'] is not None:
                ds = abs(x['settle_ms'] - y['settle_ms'])
            else:
                ds = 0
            # duration until progress==1 includes an invisible tail (geometry static, converging to the
            # 1e-9 threshold) that depends on step size; only its order of magnitude is compared.
            far = lambda p, q: abs(p[0]-q[0]) > 8 or abs(p[1]-q[1]) > 8 or abs(p[2]-q[2]) > 8 or abs(p[3]-q[3]) > 8
            if d > max(400, 0.4 * x['duration_ms']) or abs(x['peak_w'] - y['peak_w']) > 4 or abs(x['peak_h'] - y['peak_h']) > 4 or ds > 60 or far(x['start'], y['start']) or far(x['end'], y['end']):
                ok = False
                print("  !! segment mismatch")
        if len(sa) != len(sb):
            ok = False
        print(f"  fades: C {fa}")
        print(f"         R {fb}")
        for x, y in zip(fa, fb):
            if abs(x['duration_ms'] - y['duration_ms']) > 30 or abs(x['from_op'] - y['from_op']) > 0.05 or abs(x['to_op'] - y['to_op']) > 0.05:
                ok = False
                print("  !! fade mismatch")
        if len(fa) != len(fb):
            ok = False
    if len(cw) != len(rw):
        ok = False
        print(f"window count differs: C {len(cw)} R {len(rw)}")
    print("RESULT:", "OK" if ok else "MISMATCH")
    return 0 if ok else 1

if __name__ == "__main__":
    sys.exit(main(sys.argv[1], sys.argv[2]))
