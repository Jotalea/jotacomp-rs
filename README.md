# jotacomp (Rust rewrite)

A standalone X11 compositor that behaves like the C picom fork in the parent directory
running with the repo's `picom.conf`, with that configuration compiled in. No config file,
no command-line options beyond three debug flags, no D-Bus.

```
cargo build --release          # target/release/jotacomp (+ testclient)
./target/release/jotacomp      # replaces: picom --config picom.conf
```

Debug flags (not needed in normal use): `--trace-frames` (per-frame geometry/opacity trace
on stdout), `--no-effects` (plain compositing, used for differential tests),
`--fake-vsync-us N` (frame pacing in nested servers without swap control),
`--test-device-reset N` (pretend the GPU context was lost before frame N, to exercise the
recovery path), `--spike` (the M1 rendering spike). Logging: `RUST_LOG=debug`.

## Signals

| signal | effect |
|---|---|
| `SIGUSR1` | rebuild the GL backend: release every window image and the context, then redirect again and re-bind. picom re-runs its whole session here, mostly to re-read the config file; there is no config file to re-read. |
| `SIGINT`, `SIGTERM` | unredirect the screen and exit cleanly. picom handles only `SIGINT`. |

## GPU loss and suspend/resume

The GL context is checked for loss (`GL_ARB_robustness`) before each frame, as picom does.
When it is lost, jotacomp waits five seconds, rebuilds the backend and carries on. If the
backend cannot be rebuilt yet it stays unredirected, logs, and retries on the next frame, so
the screen keeps working without effects rather than the compositor exiting. Requires both
`GLX_ARB_create_context_robustness` and `GL_ARB_robustness`; the startup log says whether
they are present.

## Running it in place of picom

Stop picom, then start `jotacomp` from the same place (window manager config, xinitrc, or
the autostart entry below). Only one compositor can own the `_NET_WM_CM_S<screen>`
selection; jotacomp exits with a message if another is running, and exits when another
compositor takes the selection.

The package installs `jotacomp.desktop` both as a menu entry
(`/usr/share/applications`) and as an XDG autostart entry (`/etc/xdg/autostart`), which is
what picom does. If your window manager already starts jotacomp itself and your session also
runs XDG autostart, the second instance exits immediately with "Another composite manager is
already running" — harmless, but to silence it disable the autostart entry per user:

```
printf '[Desktop Entry]\nType=Application\nHidden=true\n' \
  > ~/.config/autostart/jotacomp.desktop
```

## Packaging

`pkg/PKGBUILD` builds from this checkout (`cd rewrite/pkg && makepkg -si`).

## What is different from the C build (intentionally)

See `NOTES.md` §3 "Intentional deviations". In short: identical visuals and timing; a few
internal simplifications with identical output (no per-frame texture copy while animating,
FBConfig lookup cached, GL buffers reused), RandR monitor changes are picked up (the C reads
monitors once), and a first-rect-only texture-scaling bug during zooms is fixed.

## What the config really does

Several `picom.conf` options do not do what they say in the C; the rewrite reproduces the C
(`NOTES.md` §1). The ones you will notice:

- `blur` **is** active (the nested `background = false` is never read): dual-Kawase,
  strength 16, behind every translucent window.
- `animation-stiffness = 350` is ignored (wrong key); the spring runs with stiffness 200.
- i3 workspace switches only fade windows; the zoom-out runs only for windows that are
  destroyed.
- A focused fullscreen window is never unredirected (active-opacity 0.99 makes it
  translucent); windows setting `_NET_WM_BYPASS_COMPOSITOR` are.

To change behaviour, edit `src/config.rs` and `src/rules.rs` and rebuild.

## Tests

`tests/` holds the differential harness: `tests/xephyr.sh {c|rust|none} <scenario>` starts a
nested Xephyr, the chosen compositor, and a scenario driven by `testclient`; screenshots are
compared with ImageMagick, animation traces with `tests/compare_trace.py`. The C oracle is
`../build/src/picom`; for frame traces a patched *copy* of the C tree is used (see
`NOTES.md` §5).

## Cleaning up

`./clean.sh` removes the build output (`cargo clean`, makepkg artifacts, `__pycache__`) and
the test harness scratch directories under `/tmp`. `-n` shows what it would remove, `-t`
keeps the compiled output and clears only the scratch directories, and `-k` also stops
nested X servers and test binaries left behind by an interrupted test run. It refuses any
path outside this checkout's build areas, never touches the C tree next door (including
`../build`, the differential-test oracle), and with `-k` only stops binaries that live in
this checkout, so an installed `/usr/bin/jotacomp` compositing your session is safe.

## License

jotacomp is a derivative of the picom fork in the parent directory (a port, not a clean-room
rewrite) and is distributed under `MIT AND MPL-2.0`, the same combination as upstream. The
per-file breakdown, upstream copyright holders and open questions (notably the origin of the
animation code) are in `NOTICE`; license texts are in `LICENSES/`; third-party crates in
`THIRD_PARTY.md`. Relicensing under different or proprietary terms is limited by that
derivation; see `NOTICE` before attempting it.
