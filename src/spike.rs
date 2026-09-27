// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/picom.c init_overlay (MIT).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! M1 spike: prove the GLX/TFP path end to end. Not the real compositor loop (that is M2):
//! it redirects the screen, binds every viewable toplevel and repaints everything on any
//! damage/structure event. Run with `jotacomp --spike`.

use crate::region::Region;
use crate::render::{Image, Renderer};
use crate::x::visual::VisualCache;
use crate::x::XConn;
use std::collections::HashMap;
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::damage::{self, ConnectionExt as _};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, ConnectionExt as _, EventMask, MapState, Window, WindowClass};
use x11rb::protocol::Event;

struct Win {
    id: Window,
    img: Option<Image>,
    damage: damage::Damage,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    border: i32,
    visual: xproto::Visualid,
    mapped: bool,
}

pub fn run() -> Result<(), String> {
    let x = XConn::connect().map_err(|e| format!("{e:?}"))?;
    let conn = &x.conn;
    let root = x.root;
    conn.change_window_attributes(
        root,
        &xproto::ChangeWindowAttributesAux::new().event_mask(
            EventMask::SUBSTRUCTURE_NOTIFY | EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE,
        ),
    )
    .map_err(|e| format!("{e}"))?;

    // overlay (`init_overlay`, picom.c:1182-1222)
    let overlay = conn
        .composite_get_overlay_window(root)
        .map_err(|e| format!("{e}"))?
        .reply()
        .map_err(|e| format!("{e}"))?
        .overlay_win;
    conn.shape_mask(shape::SO::SET, shape::SK::BOUNDING, overlay, 0, 0, x11rb::NONE).map_err(|e| format!("{e}"))?;
    conn.shape_rectangles(shape::SO::SET, shape::SK::INPUT, xproto::ClipOrdering::UNSORTED, overlay, 0, 0, &[])
        .map_err(|e| format!("{e}"))?;
    conn.change_window_attributes(overlay, &xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::EXPOSURE))
        .map_err(|e| format!("{e}"))?;
    conn.map_window(overlay).map_err(|e| format!("{e}"))?;
    conn.composite_redirect_subwindows(root, Redirect::MANUAL).map_err(|e| format!("{e}"))?;
    conn.flush().map_err(|e| format!("{e}"))?;

    let mut visuals = VisualCache::new(&x).map_err(|e| format!("{e}"))?;
    let mut r = Renderer::new(&x, overlay).map_err(|e| e.0)?;
    log::info!("renderer up on overlay {overlay:#x}, {}x{}", r.width, r.height);

    // initial window scan
    let mut wins: Vec<(Window, Win)> = Vec::new();
    let tree = conn.query_tree(root).map_err(|e| format!("{e}"))?.reply().map_err(|e| format!("{e}"))?;
    for &c in &tree.children {
        if c == overlay {
            continue;
        }
        if let Some(w) = add_window(&x, c) {
            wins.push((c, w));
        }
    }
    for (_, w) in wins.iter_mut() {
        bind(&x, &mut r, &mut visuals, w);
    }
    let screen = Region::rect(0, 0, r.width, r.height);
    let mut redraw = true;
    let mut frames = 0u32;
    let start = std::time::Instant::now();
    let max_frames: Option<u32> = std::env::var("SPIKE_FRAMES").ok().and_then(|v| v.parse().ok());
    loop {
        if redraw {
            r.fill([0.0, 0.0, 0.0, 1.0], &screen);
            for (_, w) in wins.iter_mut() {
                if !w.mapped {
                    continue;
                }
                if let Some(img) = w.img.as_mut() {
                    img.opacity = 1.0;
                    img.corner_radius = crate::config::CORNER_RADIUS as f64;
                    let wb = w.w + 2 * w.border;
                    let hb = w.h + 2 * w.border;
                    let bound = Region::rect(w.x, w.y, wb, hb).intersect(&screen);
                    r.compose(img, (w.x, w.y), None, (w.x + wb, w.y + hb), &bound, true);
                }
            }
            r.present(&screen);
            redraw = false;
            frames += 1;
            if let Some(m) = max_frames {
                if frames >= m {
                    break;
                }
            }
        }
        let ev = match conn.wait_for_event() {
            Ok(e) => e,
            Err(e) => return Err(format!("{e}")),
        };
        let mut handle = |ev: Event| {
            match ev {
                Event::DamageNotify(e) => {
                    let _ = conn.damage_subtract(e.damage, x11rb::NONE, x11rb::NONE);
                    redraw = true;
                }
                Event::CreateNotify(e) if e.parent == root && e.window != overlay => {
                    if let Some(w) = add_window(&x, e.window) {
                        wins.push((e.window, w));
                    }
                }
                Event::MapNotify(e) => {
                    if let Some((_, w)) = wins.iter_mut().find(|(id, _)| *id == e.window) {
                        w.mapped = true;
                        if let Some(g) = conn.get_geometry(e.window).ok().and_then(|c| c.reply().ok()) {
                            w.x = g.x as i32;
                            w.y = g.y as i32;
                            w.w = g.width as i32;
                            w.h = g.height as i32;
                            w.border = g.border_width as i32;
                        }
                        bind(&x, &mut r, &mut visuals, w);
                        redraw = true;
                    }
                }
                Event::UnmapNotify(e) => {
                    if let Some((_, w)) = wins.iter_mut().find(|(id, _)| *id == e.window) {
                        w.mapped = false;
                        release(&x, &mut r, w);
                        redraw = true;
                    }
                }
                Event::DestroyNotify(e) => {
                    if let Some(i) = wins.iter().position(|(id, _)| *id == e.window) {
                        let (_, mut w) = wins.remove(i);
                        release(&x, &mut r, &mut w);
                        redraw = true;
                    }
                }
                Event::ConfigureNotify(e) => {
                    if let Some((_, w)) = wins.iter_mut().find(|(id, _)| *id == e.window) {
                        let resized = w.w != e.width as i32 || w.h != e.height as i32 || w.border != e.border_width as i32;
                        w.x = e.x as i32;
                        w.y = e.y as i32;
                        w.w = e.width as i32;
                        w.h = e.height as i32;
                        w.border = e.border_width as i32;
                        if resized && w.mapped {
                            release(&x, &mut r, w);
                            bind(&x, &mut r, &mut visuals, w);
                        }
                        // restack: move to end (top) if above_sibling names another window
                        redraw = true;
                    }
                    // crude restack: rebuild order from the server
                    if let Some(t) = conn.query_tree(root).ok().and_then(|c| c.reply().ok()) {
                        let mut order: HashMap<Window, usize> = HashMap::new();
                        for (i, c) in t.children.iter().enumerate() {
                            order.insert(*c, i);
                        }
                        wins.sort_by_key(|(id, _)| order.get(id).copied().unwrap_or(usize::MAX));
                    }
                }
                Event::Expose(_) => redraw = true,
                _ => {}
            }
        };
        handle(ev);
        while let Ok(Some(ev)) = conn.poll_for_event() {
            handle(ev);
        }
    }
    log::info!("spike: {frames} frames in {:?}", start.elapsed());
    for (_, mut w) in wins {
        release(&x, &mut r, &mut w);
    }
    r.destroy();
    Ok(())
}

fn add_window(x: &XConn, id: Window) -> Option<Win> {
    let conn = &x.conn;
    let a = conn.get_window_attributes(id).ok()?.reply().ok()?;
    if a.class == WindowClass::INPUT_ONLY {
        return None;
    }
    let g = conn.get_geometry(id).ok()?.reply().ok()?;
    let dmg = conn.generate_id().ok()?;
    conn.damage_create(dmg, id, damage::ReportLevel::NON_EMPTY).ok()?;
    let _ = conn.change_window_attributes(
        id,
        &xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE | EventMask::SUBSTRUCTURE_NOTIFY),
    );
    Some(Win {
        id,
        img: None,
        damage: dmg,
        x: g.x as i32,
        y: g.y as i32,
        w: g.width as i32,
        h: g.height as i32,
        border: g.border_width as i32,
        visual: a.visual,
        mapped: a.map_state == MapState::VIEWABLE,
    })
}

fn bind(x: &XConn, r: &mut Renderer, visuals: &mut VisualCache, w: &mut Win) {
    if w.img.is_some() || !w.mapped {
        return;
    }
    let conn = &x.conn;
    let Ok(pixmap) = conn.generate_id() else { return };
    if let Err(e) = conn.composite_name_window_pixmap(w.id, pixmap) {
        log::warn!("name_window_pixmap: {e}");
        return;
    }
    let _ = conn.flush();
    match r.bind_pixmap(x, visuals, pixmap, w.visual, true) {
        Ok(img) => w.img = Some(img),
        Err(e) => {
            let a = conn.get_window_attributes(w.id).ok().and_then(|c| c.reply().ok());
            log::warn!("bind_pixmap failed for {:#x} ({}x{}+{}+{} mapped={} attrs={:?}): {}", w.id, w.w, w.h, w.x, w.y, w.mapped, a.map(|a| (a.map_state, a.override_redirect, a.class)), e.0)
        }
    }
}

fn release(x: &XConn, r: &mut Renderer, w: &mut Win) {
    if let Some(img) = w.img.take() {
        if let Some(p) = r.release_image(img) {
            let _ = x.conn.free_pixmap(p);
        }
    }
    let _ = w.damage;
}

