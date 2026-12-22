// The tile's rules are used only by a platform module with a native view:
// macOS today.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
//! Your picture in your own call tile (0.47.8, part of Instant self-view):
//! the pure rules of the native view the Mac draws over the page, at the
//! rect your tile has there, after the phone app's (K5 Companion's
//! `K2SelfView.swift`, `nativeSelfView.ts`).
//!
//! The page keeps the tile (its edge, ring, name chip and controls) and
//! reports where its picture is ([`TileFrame`], window px of the calling
//! webview, which are its points: the app zoom is CSS zoom, already in
//! `getBoundingClientRect`), already clipped by what scrolls or clips it,
//! with the radius in window px and the holes: what the page draws over the
//! picture (the chips) and what covers it (menus, popovers, toasts). The
//! view goes at that rect, above the webview, with clicks passing through;
//! its layer is masked to the rounded rect minus the holes, so the page's
//! own pixels show there.
//!
//! - [`placement`]: the frame inside the webview, the radius capped, the
//!   holes inside the tile and made disjoint ([`disjoint`]: an even-odd mask
//!   would paint the picture back over two holes that overlap).
//! - [`to_layer`]: a rect from the tile's top left to its layer's space
//!   (bottom left).
//! - [`Latest`]: the page sends a rect on every layout change; the main
//!   thread applies only each window's newest, with at most one closure
//!   waiting.
//! - [`needs_restack`]: the view is moved only when it isn't already just
//!   above the webview.

use std::sync::Mutex;

use serde::Deserialize;

/// A rect in window px from the webview's top left.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    /// No area, or not a number anywhere.
    pub fn is_empty(&self) -> bool {
        !(self.w > 0.0 && self.h > 0.0) || ![self.x, self.y, self.w, self.h].iter().all(|v| v.is_finite())
    }
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        if self.is_empty() || o.is_empty() {
            return None;
        }
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = Rect { x, y, w: self.right().min(o.right()) - x, h: self.bottom().min(o.bottom()) - y };
        (!r.is_empty()).then_some(r)
    }
}

/// Something drawn over the picture, with its own corner radius.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hole {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub radius: f64,
}

impl Hole {
    pub fn rect(&self) -> Rect {
        Rect { x: self.x, y: self.y, w: self.w, h: self.h }
    }
}

/// What the page reports for your tile's picture (`voice_self_view_frame`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TileFrame {
    /// Show the view (false: the tile is gone, paused, covered or off
    /// screen).
    pub visible: bool,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    #[serde(default)]
    pub radius: f64,
    #[serde(default)]
    pub holes: Vec<Hole>,
    /// The window's backing scale (devicePixelRatio): a move to another
    /// display sends a new frame, and the layers follow it.
    #[serde(default)]
    pub scale: f64,
}

/// The most holes a frame may carry; more are dropped.
pub const MAX_HOLES: usize = 32;

/// Where the view goes, in the webview's points, with its holes from the
/// tile's own top left, disjoint.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub rect: Rect,
    pub radius: f64,
    pub holes: Vec<Hole>,
    pub scale: f64,
}

/// The frame in a webview of `bounds` (its width and height): None when
/// hidden, empty, or off the webview.
pub fn placement(frame: &TileFrame, bounds: (f64, f64)) -> Option<Placed> {
    if !frame.visible {
        return None;
    }
    let tile = Rect { x: frame.x, y: frame.y, w: frame.w, h: frame.h };
    let view = Rect { x: 0.0, y: 0.0, w: bounds.0, h: bounds.1 };
    let rect = tile.intersect(&view)?;
    let radius = if frame.radius.is_finite() { frame.radius.clamp(0.0, rect.w.min(rect.h) / 2.0) } else { 0.0 };
    let inside: Vec<Hole> = frame
        .holes
        .iter()
        .take(MAX_HOLES)
        .filter_map(|h| {
            let r = h.rect().intersect(&rect)?;
            // Clipped by the tile: its corners are the tile's there.
            let clipped = r != h.rect();
            let radius = if clipped || !h.radius.is_finite() { 0.0 } else { h.radius.clamp(0.0, r.w.min(r.h) / 2.0) };
            Some(Hole { x: r.x - rect.x, y: r.y - rect.y, w: r.w, h: r.h, radius })
        })
        .collect();
    let scale = if frame.scale.is_finite() && frame.scale > 0.0 { frame.scale.clamp(0.5, 8.0) } else { 1.0 };
    Some(Placed { rect, radius, holes: disjoint(&inside), scale })
}

/// `a` minus `b`: up to four rects that cover the rest of `a`.
pub fn subtract(a: &Rect, b: &Rect) -> Vec<Rect> {
    let Some(i) = a.intersect(b) else { return vec![*a] };
    let mut out = Vec::with_capacity(4);
    let mut push = |r: Rect| {
        if !r.is_empty() {
            out.push(r);
        }
    };
    // Above and below the overlap, the full width; beside it, its height.
    push(Rect { x: a.x, y: a.y, w: a.w, h: i.y - a.y });
    push(Rect { x: a.x, y: i.bottom(), w: a.w, h: a.bottom() - i.bottom() });
    push(Rect { x: a.x, y: i.y, w: i.x - a.x, h: i.h });
    push(Rect { x: i.right(), y: i.y, w: a.right() - i.right(), h: i.h });
    out
}

/// Holes that cover the same area and never overlap. A hole that stays
/// whole keeps its radius; the pieces of one that overlapped an earlier hole
/// are square (they meet the earlier one's edge).
pub fn disjoint(holes: &[Hole]) -> Vec<Hole> {
    let mut out: Vec<Hole> = Vec::new();
    for h in holes {
        let mut pieces = vec![h.rect()];
        for kept in &out {
            pieces = pieces.iter().flat_map(|p| subtract(p, &kept.rect())).collect();
        }
        if pieces.len() == 1 && pieces[0] == h.rect() {
            out.push(*h);
        } else {
            out.extend(pieces.into_iter().map(|r| Hole { x: r.x, y: r.y, w: r.w, h: r.h, radius: 0.0 }));
        }
    }
    out
}

/// A rect from the top left of a box `height` tall to its layer's space,
/// whose origin is the bottom left.
pub fn to_layer(r: &Rect, height: f64) -> Rect {
    Rect { x: r.x, y: height - r.y - r.h, w: r.w, h: r.h }
}

/// The view is just above the webview among their parent's subviews (the
/// list back to front) unless this says otherwise.
pub fn needs_restack(webview_at: Option<usize>, view_at: Option<usize>) -> bool {
    match (webview_at, view_at) {
        (Some(w), Some(v)) => v != w + 1,
        _ => true,
    }
}

/// A mailbox with one slot per window: each window's newest value wins,
/// one window never overwrites another's, and only the first put after a
/// take asks for a closure to take them.
#[derive(Debug, Default)]
pub struct Latest<V> {
    slot: Mutex<(Vec<(String, V)>, bool)>,
}

impl<V> Latest<V> {
    pub const fn new() -> Self {
        Latest { slot: Mutex::new((Vec::new(), false)) }
    }

    /// `key`'s newest value. True: post one closure that calls
    /// [`Latest::take_all`].
    pub fn put(&self, key: &str, value: V) -> bool {
        let mut s = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        match s.0.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => s.0.push((key.to_string(), value)),
        }
        let post = !s.1;
        s.1 = true;
        post
    }

    /// Every window's newest value, in the order they first came.
    pub fn take_all(&self) -> Vec<(String, V)> {
        let mut s = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        s.1 = false;
        std::mem::take(&mut s.0)
    }
}

#[cfg(test)]
#[path = "self_view_tile_tests.rs"]
mod tests;
