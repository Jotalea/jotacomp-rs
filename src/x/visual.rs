// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/x.c (MPL-2.0).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! `x_get_visual_info` / `x_get_visual_depth` (`src/x.c:751-777`, `264-280`): colour channel
//! sizes from the XRender pict format of a visual, plus the visual's depth.

use super::XConn;
use std::collections::HashMap;
use x11rb::protocol::render::{self, ConnectionExt as _, PictType};
use x11rb::protocol::xproto::Visualid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisualInfo {
    pub red_size: i32,
    pub green_size: i32,
    pub blue_size: i32,
    pub alpha_size: i32,
    pub visual_depth: i32,
    pub visual: Visualid,
}

pub struct VisualCache {
    formats: render::QueryPictFormatsReply,
    depths: HashMap<Visualid, i32>,
    cache: HashMap<Visualid, VisualInfo>,
}

impl VisualCache {
    pub fn new(x: &XConn) -> Result<VisualCache, x11rb::errors::ReplyError> {
        let formats = x.conn.render_query_pict_formats()?.reply()?;
        let mut depths = HashMap::new();
        for d in &x.screen().allowed_depths {
            for v in &d.visuals {
                depths.insert(v.visual_id, d.depth as i32);
            }
        }
        Ok(VisualCache { formats, depths, cache: HashMap::new() })
    }

    /// `x_get_visual_depth`: -1 if unknown.
    pub fn depth(&self, visual: Visualid) -> i32 {
        self.depths.get(&visual).copied().unwrap_or(-1)
    }

    /// `x_get_visual_info`: `{-1,-1,-1,-1,-1,0}`-style failure is represented by sizes -1.
    pub fn info(&mut self, visual: Visualid) -> VisualInfo {
        if let Some(v) = self.cache.get(&visual) {
            return *v;
        }
        let fail = VisualInfo {
            red_size: -1,
            green_size: -1,
            blue_size: -1,
            alpha_size: -1,
            visual_depth: -1,
            visual: 0,
        };
        // pict format of visual
        let mut fmt_id = None;
        'outer: for s in &self.formats.screens {
            for d in &s.depths {
                for pv in &d.visuals {
                    if pv.visual == visual {
                        fmt_id = Some(pv.format);
                        break 'outer;
                    }
                }
            }
        }
        let info = match fmt_id.and_then(|id| self.formats.formats.iter().find(|f| f.id == id)) {
            Some(f) if f.type_ == PictType::DIRECT => VisualInfo {
                red_size: f.direct.red_mask.count_ones() as i32,
                green_size: f.direct.green_mask.count_ones() as i32,
                blue_size: f.direct.blue_mask.count_ones() as i32,
                alpha_size: f.direct.alpha_mask.count_ones() as i32,
                visual_depth: self.depth(visual),
                visual,
            },
            _ => fail,
        };
        self.cache.insert(visual, info);
        info
    }

    /// `x_get_pictform_for_visual(...)->direct.alpha_mask != 0` (used by `win_has_alpha`).
    pub fn has_alpha(&mut self, visual: Visualid) -> bool {
        self.info(visual).alpha_size > 0
    }
}
