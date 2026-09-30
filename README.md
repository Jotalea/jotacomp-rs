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
