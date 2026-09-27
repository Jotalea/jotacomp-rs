# jotacomp-rs

an X11 compositor with the intentions of mimicking Hyprland, designed to run alongside [jotawm](https://github.com/jotalea/jotawm).

## build

```
cd pkg/ && makepkg -si
```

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
