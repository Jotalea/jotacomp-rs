# jotacomp-rs

an X11 compositor with the intentions of mimicking Hyprland, designed to run alongside [jotawm](https://github.com/jotalea/jotawm).

## build

```
cd pkg/ && makepkg -si
```

## hardware

OpenGL 3.3 core is used when the driver offers it. Otherwise the renderer falls back to
OpenGL 2.1 (+ `GL_ARB_framebuffer_object`) with GLSL 1.20 shaders that produce the same pixels:
Intel GMA X3100 through Ironlake, Radeon R300–R500, GeForce 6/7, and Mali-400/450 through
Mesa's `lima` driver on X11. Set `JOTACOMP_GL_COMPAT=1` to force the fallback on a modern GPU;
`MESA_GL_VERSION_OVERRIDE=2.1 MESA_GLSL_VERSION_OVERRIDE=120` makes Mesa itself behave like a
2.1 driver. The log line `profile: Core33` / `profile: Compat21` says which path is active.

## performance

Everything is drawn into a persistent offscreen texture: only the pixels that changed are
repainted, each blurred window keeps its blur result in a texture and recomputes only the part
whose inputs changed, and a GPU fence replaces picom's `glFinish` so the event loop keeps
running while a game or an encoder owns the GPU. `PERFORMANCE.md` has the audit; `NOTES.md` §3
(17–28) lists what differs from picom.

- `--perf` or `JOTACOMP_PERF=1` logs per-frame timings (CPU stages, GPU time, server grabs,
  damage fetches, painted / presented fraction of the screen) every 120 frames.
- `JOTACOMP_GL_DEBUG=1` checks `glGetError` after every draw (a pipeline sync each; off by default).
- The compositor asks for `SCHED_RR` and falls back to `nice -10`; both need a limit in
  `/etc/security/limits.conf` (`rtprio` / `nice`) or `CAP_SYS_NICE`. The log says what it got.
- `tests/perf-scene.sh` renders fixed scenes in Xephyr for screenshot comparison between builds.

## fork history

jotacomp-rs (jotalea) is a rust rewrite of jotacomp (jotalea)
jotacomp is a fork of picom-simpleanims-next (fdev31)
picom-simpleanims-next is a branch on picom-simpleanims (fdev31)
picom-simpleanims (fdev31) is a fork of picom (r0-zero)
picom (r0-zero) is a fork of picom (yshui)
picom (yshui) is a fork of compton (chjj)
compton (chjj) is a fork of xcompmgr-dana
xcompmgr-dana is a fork of xcompmgr

## license

jotacomp is distributed under MIT and MPL-2.0, the same combination as upstream forks. The
per-file breakdown, upstream copyright holders and open questions (notably the origin of the
animation code) are in `NOTICE`; license texts are in `LICENSES/`; third-party crates in
`THIRD_PARTY.md`. Relicensing under different or proprietary terms is limited by that
derivation; see `NOTICE` before attempting it.
