// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Original work. See NOTICE for the license status of original files.

//! Minimal X client for differential tests: maps a window with a chosen WM_CLASS,
//! _NET_WM_WINDOW_TYPE, _NET_WM_WINDOW_OPACITY, WM_TRANSIENT_FOR, override-redirect,
//! and a solid fill colour, then optionally unmaps/destroys after a delay.
//!
//! usage: testclient [--class INSTANCE,CLASS] [--name NAME] [--type dock|desktop|dialog|normal|...]
//!                   [--opacity 0..1] [--transient-for WID] [--override-redirect] [--argb]
//!                   [--geometry WxH+X+Y] [--color RRGGBB] [--lifetime-ms N] [--unmap-after-ms N]
//!                   [--remap-after-ms N] [--print-id]

use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

struct Opts {
    class: (String, String),
    name: String,
    wtype: Option<String>,
    opacity: Option<f64>,
    transient_for: Option<u32>,
    override_redirect: bool,
    argb: bool,
    geometry: (u16, u16, i16, i16),
    color: u32,
    lifetime_ms: Option<u64>,
    unmap_after_ms: Option<u64>,
    remap_after_ms: Option<u64>,
    print_id: bool,
    /// emulate a reparenting WM: a frame window on root with the client as a child that
    /// carries WM_STATE (what i3 looks like to a compositor)
    framed: bool,
    leader: Option<u32>,
    border: u16,
    resize_after_ms: Option<u64>,
    resize_to: (u16, u16),
    move_to: Option<(i16, i16)>,
    fullscreen_state: bool,
    bypass_compositor: bool,
    gtk_frame_extents: bool,
    /// emulate `i3 restart`: reparent the client to root, destroy the frame, then build a
    /// new frame and reparent the client into it
    reparent_cycle_after_ms: Option<u64>,
    /// repaint a 32×32 square at (8,8) in alternating colours every N ms: a steady,
    /// small damage source like a blinking cursor or a clock
    blink_ms: Option<u64>,
}

fn parse() -> Opts {
    let mut o = Opts {
        class: ("testclient".into(), "Testclient".into()),
        name: "testclient".into(),
        wtype: None,
        opacity: None,
        transient_for: None,
        override_redirect: false,
        argb: false,
        geometry: (300, 200, 100, 100),
        color: 0x3060c0,
        lifetime_ms: None,
        unmap_after_ms: None,
        remap_after_ms: None,
        print_id: false,
        framed: false,
        leader: None,
        border: 0,
        resize_after_ms: None,
        resize_to: (0, 0),
        move_to: None,
        fullscreen_state: false,
        bypass_compositor: false,
        gtk_frame_extents: false,
        reparent_cycle_after_ms: None,
        blink_ms: None,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    let next = |i: &mut usize| -> String {
        *i += 1;
        args.get(*i).cloned().unwrap_or_default()
    };
    while i < args.len() {
        match args[i].as_str() {
            "--class" => {
                let v = next(&mut i);
                let mut p = v.splitn(2, ',');
                let a = p.next().unwrap_or("").to_string();
                let b = p.next().unwrap_or(&a).to_string();
                o.class = (a, b);
            }
            "--name" => o.name = next(&mut i),
            "--type" => o.wtype = Some(next(&mut i)),
            "--opacity" => o.opacity = next(&mut i).parse().ok(),
            "--transient-for" => {
                let v = next(&mut i);
                o.transient_for = u32::from_str_radix(v.trim_start_matches("0x"), if v.starts_with("0x") { 16 } else { 10 }).ok();
            }
            "--override-redirect" => o.override_redirect = true,
            "--argb" => o.argb = true,
            "--geometry" => {
                let v = next(&mut i);
                // WxH+X+Y
                let (wh, xy) = v.split_once('+').unwrap_or((&v, "0+0"));
                let (w, h) = wh.split_once('x').unwrap_or(("300", "200"));
                let (x, y) = xy.split_once('+').unwrap_or(("0", "0"));
                o.geometry = (w.parse().unwrap_or(300), h.parse().unwrap_or(200), x.parse().unwrap_or(0), y.parse().unwrap_or(0));
            }
            "--color" => o.color = u32::from_str_radix(&next(&mut i), 16).unwrap_or(0x3060c0),
            "--lifetime-ms" => o.lifetime_ms = next(&mut i).parse().ok(),
            "--unmap-after-ms" => o.unmap_after_ms = next(&mut i).parse().ok(),
            "--remap-after-ms" => o.remap_after_ms = next(&mut i).parse().ok(),
            "--print-id" => o.print_id = true,
            "--framed" => o.framed = true,
            "--fullscreen-state" => o.fullscreen_state = true,
            "--gtk-frame-extents" => o.gtk_frame_extents = true,
            "--reparent-cycle-after-ms" => o.reparent_cycle_after_ms = next(&mut i).parse().ok(),
            "--bypass-compositor" => o.bypass_compositor = true,
            "--blink-ms" => o.blink_ms = next(&mut i).parse().ok(),
            "--resize-after-ms" => o.resize_after_ms = next(&mut i).parse().ok(),
            "--resize-to" => {
                let v = next(&mut i);
                let (w, h) = v.split_once('x').unwrap_or(("300", "200"));
                o.resize_to = (w.parse().unwrap_or(300), h.parse().unwrap_or(200));
            }
            "--move-to" => {
                let v = next(&mut i);
                let (x, y) = v.split_once(',').unwrap_or(("0", "0"));
                o.move_to = Some((x.parse().unwrap_or(0), y.parse().unwrap_or(0)));
            }
            "--border" => o.border = next(&mut i).parse().unwrap_or(0),
            "--leader" => {
                let v = next(&mut i);
                o.leader = u32::from_str_radix(v.trim_start_matches("0x"), if v.starts_with("0x") { 16 } else { 10 }).ok();
            }
            other => {
                eprintln!("unknown arg {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    o
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `testclient --set-active WID`: set _NET_ACTIVE_WINDOW on the root and exit
    let argv: Vec<String> = std::env::args().collect();
    if (argv.len() == 3 || argv.len() == 4) && argv[1] == "--set-active" {
        let v = &argv[2];
        let wid = u32::from_str_radix(v.trim_start_matches("0x"), if v.starts_with("0x") { 16 } else { 10 })?;
        let (conn, screen_num) = RustConnection::connect(None)?;
        let root = conn.setup().roots[screen_num].root;
        let a = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW")?.reply()?.atom;
        conn.change_property32(PropMode::REPLACE, root, a, AtomEnum::WINDOW, &[wid])?;
        conn.flush()?;
        // XLibre drops root properties when the writing client disconnects; a WM stays
        // connected, so optionally hold the connection open for N ms.
        if let Some(hold) = argv.get(3).and_then(|v| v.parse::<u64>().ok()) {
            std::thread::sleep(Duration::from_millis(hold));
        }
        return Ok(());
    }
    let o = parse();
    let (conn, screen_num) = RustConnection::connect(None)?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let win = conn.generate_id()?;
    let (w, h, x, y) = o.geometry;

    let (depth, visual, colormap) = if o.argb {
        let mut found = None;
        for d in &screen.allowed_depths {
            if d.depth == 32 {
                if let Some(v) = d.visuals.first() {
                    found = Some(v.visual_id);
                }
            }
        }
        let vis = found.ok_or("no 32-bit visual")?;
        let cmap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, cmap, root, vis)?;
        (32, vis, cmap)
    } else {
        (screen.root_depth, screen.root_visual, screen.default_colormap)
    };
    let bg = if o.argb { 0xc0000000 | (o.color & 0xffffff) } else { o.color };
    let (parent, cx, cy) = if o.framed {
        let frame = conn.generate_id()?;
        // frame: 2px darker band around the client, like an i3 border
        conn.create_window(
            screen.root_depth,
            frame,
            root,
            x,
            y,
            w + 4,
            h + 4,
            o.border,
            WindowClass::INPUT_OUTPUT,
            screen.root_visual,
            &CreateWindowAux::new().background_pixel(0x202020).border_pixel(0x606060).event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
        )?;
        (frame, 2i16, 2i16)
    } else {
        (root, x, y)
    };
    conn.create_window(
        depth,
        win,
        parent,
        cx,
        cy,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        visual,
        &CreateWindowAux::new()
            .background_pixel(bg)
            .border_pixel(0)
            .colormap(colormap)
            .override_redirect(o.override_redirect as u32)
            .event_mask(EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY),
    )?;
    let class_bytes: Vec<u8> = {
        let mut v = o.class.0.clone().into_bytes();
        v.push(0);
        v.extend_from_slice(o.class.1.as_bytes());
        v.push(0);
        v
    };
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, &class_bytes)?;
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, o.name.as_bytes())?;
    let net_wm_name = conn.intern_atom(false, b"_NET_WM_NAME")?.reply()?.atom;
    let utf8 = conn.intern_atom(false, b"UTF8_STRING")?.reply()?.atom;
    conn.change_property8(PropMode::REPLACE, win, net_wm_name, utf8, o.name.as_bytes())?;
    if let Some(t) = &o.wtype {
        let a = conn.intern_atom(false, b"_NET_WM_WINDOW_TYPE")?.reply()?.atom;
        let v = conn
            .intern_atom(false, format!("_NET_WM_WINDOW_TYPE_{}", t.to_ascii_uppercase()).as_bytes())?
            .reply()?
            .atom;
        conn.change_property32(PropMode::REPLACE, win, a, AtomEnum::ATOM, &[v])?;
    }
    if let Some(op) = o.opacity {
        let a = conn.intern_atom(false, b"_NET_WM_WINDOW_OPACITY")?.reply()?.atom;
        let v = (op.clamp(0.0, 1.0) * u32::MAX as f64) as u32;
        conn.change_property32(PropMode::REPLACE, win, a, AtomEnum::CARDINAL, &[v])?;
    }
    if let Some(t) = o.transient_for {
        conn.change_property32(PropMode::REPLACE, win, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[t])?;
    }
    if o.fullscreen_state {
        let st = conn.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
        let fs = conn.intern_atom(false, b"_NET_WM_STATE_FULLSCREEN")?.reply()?.atom;
        conn.change_property32(PropMode::REPLACE, win, st, AtomEnum::ATOM, &[fs])?;
    }
    if o.gtk_frame_extents {
        let a = conn.intern_atom(false, b"_GTK_FRAME_EXTENTS")?.reply()?.atom;
        conn.change_property32(PropMode::REPLACE, win, a, AtomEnum::CARDINAL, &[10, 10, 10, 10])?;
    }
    if o.bypass_compositor {
        let a = conn.intern_atom(false, b"_NET_WM_BYPASS_COMPOSITOR")?.reply()?.atom;
        conn.change_property32(PropMode::REPLACE, win, a, AtomEnum::CARDINAL, &[1])?;
    }
    if let Some(l) = o.leader {
        let a = conn.intern_atom(false, b"WM_CLIENT_LEADER")?.reply()?.atom;
        conn.change_property32(PropMode::REPLACE, win, a, AtomEnum::WINDOW, &[l])?;
    }
    if o.framed {
        let wm_state = conn.intern_atom(false, b"WM_STATE")?.reply()?.atom;
        conn.change_property32(PropMode::REPLACE, win, wm_state, wm_state, &[1, 0])?;
        conn.map_window(win)?;
        conn.map_window(parent)?;
    } else {
        conn.map_window(win)?;
    }
    conn.flush()?;
    if o.print_id {
        println!("0x{win:08x}");
    }
    let start = Instant::now();
    let blink_gc = conn.generate_id()?;
    if o.blink_ms.is_some() {
        conn.create_gc(blink_gc, win, &CreateGCAux::new().foreground(0xffffff))?;
    }
    let mut blinks: u64 = 0;
    let mut unmapped = false;
    let mut remapped = false;
    let mut resized = false;
    let mut recycled = false;
    let mut parent = parent;
    loop {
        let now = start.elapsed();
        if let Some(l) = o.lifetime_ms {
            if now >= Duration::from_millis(l) {
                if o.framed {
                    conn.unmap_window(parent)?;
                    conn.destroy_window(parent)?;
                } else {
                    conn.destroy_window(win)?;
                }
                conn.flush()?;
                return Ok(());
            }
        }
        if let (Some(r), false) = (o.reparent_cycle_after_ms, recycled) {
            if now >= Duration::from_millis(r) && o.framed {
                // like i3 restart: client -> root (unmapped), old frame destroyed, new frame
                conn.unmap_window(parent)?;
                conn.reparent_window(win, root, x, y)?;
                conn.destroy_window(parent)?;
                let frame = conn.generate_id()?;
                conn.create_window(
                    screen.root_depth, frame, root, x, y, w + 4, h + 4, o.border, WindowClass::INPUT_OUTPUT,
                    screen.root_visual,
                    &CreateWindowAux::new().background_pixel(0x202020).border_pixel(0x606060).event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
                )?;
                conn.reparent_window(win, frame, 2, 2)?;
                conn.map_window(win)?;
                conn.map_window(frame)?;
                conn.flush()?;
                parent = frame;
                recycled = true;
            }
        }
        if let (Some(r), false) = (o.resize_after_ms, resized) {
            if now >= Duration::from_millis(r) {
                // resize (and optionally move) the toplevel, like a tiling WM re-laying out
                let top = if o.framed { parent } else { win };
                let (nw, nh) = o.resize_to;
                let mut aux = ConfigureWindowAux::new().width(nw as u32 + if o.framed { 4 } else { 0 }).height(nh as u32 + if o.framed { 4 } else { 0 });
                if let Some((mx, my)) = o.move_to {
                    aux = aux.x(mx as i32).y(my as i32);
                }
                conn.configure_window(top, &aux)?;
                if o.framed {
                    conn.configure_window(win, &ConfigureWindowAux::new().width(nw as u32).height(nh as u32))?;
                }
                conn.flush()?;
                resized = true;
            }
        }
        if let (Some(u), false) = (o.unmap_after_ms, unmapped) {
            if now >= Duration::from_millis(u) {
                conn.unmap_window(if o.framed { parent } else { win })?;
                conn.flush()?;
                unmapped = true;
            }
        }
        if let (Some(r), true, false) = (o.remap_after_ms, unmapped, remapped) {
            if now >= Duration::from_millis(r) {
                conn.map_window(if o.framed { parent } else { win })?;
                conn.flush()?;
                remapped = true;
            }
        }
        if let Some(b) = o.blink_ms {
            let due = now.as_millis() as u64 / b;
            if due > blinks {
                blinks = due;
                let c = if blinks % 2 == 0 { 0xffffff } else { 0x000000 };
                conn.change_gc(blink_gc, &ChangeGCAux::new().foreground(c))?;
                conn.poly_fill_rectangle(win, blink_gc, &[Rectangle { x: 8, y: 8, width: 32, height: 32 }])?;
                conn.flush()?;
            }
        }
        if let Some(ev) = conn.poll_for_event()? {
            if let x11rb::protocol::Event::DestroyNotify(_) = ev {
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
