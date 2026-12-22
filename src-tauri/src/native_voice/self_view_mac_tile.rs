//! macOS: your picture in your own call tile (0.47.8, Instant self-view).
//!
//! One view of K5's own (`K2SelfViewTileView`, an NSView whose `hitTest:`
//! answers nil, so every click goes to the page), made once and kept for the
//! app's life, put just above the calling window's WKWebView in its parent
//! view, at the rect the page reports for your tile's picture
//! (`self_view_tile.rs`). Its layer holds the frames' AVSampleBufferDisplayLayer
//! and, above it, the camera's own preview layer (the same `Surface` rules as
//! the panel's: `reconcile`, the grace, the kept layer). Its mask is the
//! rounded rect minus the holes the page reports (the chips on the picture,
//! menus and toasts over it), disjoint, even-odd, so the page's own pixels
//! show there.
//!
//! The view is hidden until the page reports a visible rect for the window
//! it is on, and whenever the page says hidden. It retains the webview it
//! sits on while it is there (a closing window can't leave it pointing at a
//! freed one) and lets go when it moves or hides. Everything here runs on
//! the main thread.

use std::ffi::c_void;
use std::sync::Mutex;

use objc2::encode::{Encoding, RefEncode};
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::native_voice::self_view_tile::{needs_restack, placement, to_layer, Placed, Rect, TileFrame};
use super::{cls, guarded, Obj, PreviewKeep, Surface, AVLayerVideoGravityResizeAspectFill};

#[repr(C)]
struct OpaqueCGPath {
    _p: [u8; 0],
}

// SAFETY: CGPathRef / CGMutablePathRef is `^{CGPath=}`.
unsafe impl RefEncode for OpaqueCGPath {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGPath", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPathCreateMutable() -> *mut OpaqueCGPath;
    fn CGPathAddRect(path: *mut OpaqueCGPath, m: *const c_void, rect: NSRect);
    fn CGPathAddRoundedRect(path: *mut OpaqueCGPath, m: *const c_void, rect: NSRect, w: f64, h: f64);
    fn CGPathRelease(path: *mut OpaqueCGPath);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "QuartzCore", kind = "framework")]
extern "C" {
    static kCAFillRuleEvenOdd: Obj;
}

struct Tile {
    view: usize,
    /// The view's mask (a CAShapeLayer).
    mask: usize,
    s: Surface,
    /// The WKWebView it sits on (+1 while there), 0 while hidden.
    webview: usize,
    /// That webview's window.
    label: String,
}

static TILE: Mutex<Option<Tile>> = Mutex::new(None);

/// Each window's WKWebView (+1), by label: a window says it wants the
/// self-view before the view goes on it.
static WEBVIEWS: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());

/// The newest rect each window's page reported.
static FRAMES: Mutex<Vec<(String, TileFrame)>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Run `f` on the tile's surface, if the view exists.
pub(super) fn with_surface(f: impl FnOnce(&mut Surface)) {
    if let Some(t) = lock(&TILE).as_mut() {
        f(&mut t.s);
    }
}

/// Main thread: `label`'s WKWebView (borrowed for the call: retained here).
pub fn remember_webview(label: &str, webview: *mut c_void) {
    if webview.is_null() {
        return;
    }
    let mut list = lock(&WEBVIEWS);
    if list.iter().any(|(l, w)| l == label && *w == webview as usize) {
        return;
    }
    // SAFETY: a live WKWebView handed over on the main thread; +1 ours.
    unsafe { CFRetain(webview as *const c_void) };
    if let Some(i) = list.iter().position(|(l, _)| l == label) {
        let (_, old) = list.remove(i);
        // SAFETY: the +1 taken when it was remembered.
        unsafe { CFRelease(old as *const c_void) };
    }
    list.push((label.to_string(), webview as usize));
}

/// Main thread: `label`'s window closed. The view leaves it, and nothing of
/// it is kept.
pub fn forget_window(label: &str) {
    {
        let mut slot = lock(&TILE);
        if let Some(t) = slot.as_mut().filter(|t| t.label == label) {
            detach(t);
        }
    }
    lock(&FRAMES).retain(|(l, _)| l != label);
    let mut list = lock(&WEBVIEWS);
    if let Some(i) = list.iter().position(|(l, _)| l == label) {
        let (_, w) = list.remove(i);
        // SAFETY: the +1 taken when it was remembered.
        unsafe { CFRelease(w as *const c_void) };
    }
}

/// Main thread: the newest rect from `label`'s page.
pub fn apply_frame(label: &str, frame: TileFrame) {
    // Only for a window that said it wants the self-view (a closed one's
    // late rect leaves nothing behind).
    if !lock(&WEBVIEWS).iter().any(|(l, _)| l == label) {
        return;
    }
    {
        let mut frames = lock(&FRAMES);
        frames.retain(|(l, _)| l != label);
        frames.push((label.to_string(), frame.clone()));
    }
    let mut slot = lock(&TILE);
    if let Some(t) = slot.as_mut().filter(|t| t.label == label && t.webview != 0) {
        let _ = guarded(|| unsafe { place(t, &frame) });
    }
}

/// Main thread: the view on `label`'s webview (made the first time),
/// hidden until its page reports a visible rect. Answers the display layer
/// the frames go to.
pub(super) fn show(label: &str) -> Result<usize, String> {
    let webview = lock(&WEBVIEWS).iter().find(|(l, _)| l == label).map(|(_, w)| *w).ok_or("no_webview")?;
    let mut slot = lock(&TILE);
    if slot.is_none() {
        *slot = Some(guarded(|| unsafe { make_tile() })??);
    }
    let Some(t) = slot.as_mut() else { return Err("no_tile".into()) };
    if t.webview != webview {
        detach(t);
        // SAFETY: a remembered, live WKWebView; +1 while the view is on it.
        unsafe { CFRetain(webview as *const c_void) };
        t.webview = webview;
        t.label = label.to_string();
    }
    let last = lock(&FRAMES).iter().find(|(l, _)| l == label).map(|(_, f)| f.clone());
    let hidden = TileFrame { visible: false, x: 0.0, y: 0.0, w: 0.0, h: 0.0, radius: 0.0, holes: vec![], scale: 0.0 };
    guarded(|| unsafe { place(t, last.as_ref().unwrap_or(&hidden)) })?;
    Ok(t.s.layer)
}

/// Main thread: the view hides and leaves the webview it was on.
pub(super) fn hide() {
    if let Some(t) = lock(&TILE).as_mut() {
        detach(t);
    }
}

fn detach(t: &mut Tile) {
    let view = t.view as Obj;
    let _ = guarded(|| unsafe {
        let _: () = msg_send![view, setHidden: true];
        let _: () = msg_send![view, removeFromSuperview];
    });
    if t.webview != 0 {
        // SAFETY: the +1 taken when the view went on it.
        unsafe { CFRelease(t.webview as *const c_void) };
        t.webview = 0;
    }
    t.label.clear();
}

/// The view's class: an NSView that never takes a click.
fn view_class() -> Result<&'static AnyClass, String> {
    extern "C-unwind" fn hit_test(_this: *mut AnyObject, _sel: Sel, _point: NSPoint) -> *mut AnyObject {
        std::ptr::null_mut()
    }
    if let Some(c) = AnyClass::get(c"K2SelfViewTileView") {
        return Ok(c);
    }
    let base = cls(c"NSView")?;
    let mut builder = ClassBuilder::new(c"K2SelfViewTileView", base).ok_or("no_tile_class")?;
    // SAFETY: `hitTest:` is `@@:{CGPoint=dd}`, as `hit_test` is.
    unsafe {
        builder.add_method(sel!(hitTest:), hit_test as extern "C-unwind" fn(*mut AnyObject, Sel, NSPoint) -> *mut AnyObject);
    }
    Ok(builder.register())
}

unsafe fn make_tile() -> Result<Tile, String> {
    let class = view_class()?;
    let view: Obj = msg_send![class, alloc];
    let zero = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
    let view: Obj = msg_send![view, initWithFrame: zero];
    if view.is_null() {
        return Err("no_tile_view".into());
    }
    let _: () = msg_send![view, setWantsLayer: true];
    let _: () = msg_send![view, setHidden: true];
    let root: Obj = msg_send![view, layer];
    if root.is_null() {
        return Err("no_layer".into());
    }
    let _: () = msg_send![root, setMasksToBounds: true];
    let layer: Obj = msg_send![cls(c"AVSampleBufferDisplayLayer")?, new];
    if layer.is_null() {
        return Err("no_display_layer".into());
    }
    let _: () = msg_send![layer, setVideoGravity: AVLayerVideoGravityResizeAspectFill];
    let _: () = msg_send![root, addSublayer: layer];
    let mask: Obj = msg_send![cls(c"CAShapeLayer")?, new];
    if mask.is_null() {
        return Err("no_mask".into());
    }
    let _: () = msg_send![mask, setFillRule: kCAFillRuleEvenOdd];
    let _: () = msg_send![root, setMask: mask];
    Ok(Tile {
        view: view as usize,
        mask: mask as usize,
        s: Surface { layer: layer as usize, preview: None, kept: PreviewKeep::default() },
        webview: 0,
        label: String::new(),
    })
}

fn ns_rect(r: &Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

/// The view at the page's rect (or hidden), in one transaction.
unsafe fn place(t: &mut Tile, frame: &TileFrame) {
    let view = t.view as Obj;
    let webview = t.webview as Obj;
    let parent: Obj = if webview.is_null() { std::ptr::null_mut() } else { msg_send![webview, superview] };
    if parent.is_null() {
        let _: () = msg_send![view, setHidden: true];
        return;
    }
    let bounds: NSRect = msg_send![webview, bounds];
    let Some(at) = placement(frame, (bounds.size.width, bounds.size.height)) else {
        let _: () = msg_send![view, setHidden: true];
        return;
    };
    restack(view, webview, parent);
    let r: NSRect = msg_send![webview, convertRect: ns_rect(&at.rect), toView: parent];
    let txn = cls(c"CATransaction").ok();
    if let Some(c) = txn {
        let _: () = msg_send![c, begin];
        let _: () = msg_send![c, setDisableActions: true];
    }
    let _: () = msg_send![view, setFrame: r];
    let root: Obj = msg_send![view, layer];
    if !root.is_null() {
        lay_out(t, root, &at);
    }
    if let Some(c) = txn {
        let _: () = msg_send![c, commit];
    }
    let _: () = msg_send![view, setHidden: false];
}

/// Just above the webview among its parent's subviews, only when it isn't.
unsafe fn restack(view: Obj, webview: Obj, parent: Obj) {
    let subviews: Obj = msg_send![parent, subviews];
    let at = |v: Obj| -> Option<usize> {
        let i: usize = msg_send![subviews, indexOfObjectIdenticalTo: v];
        // NSNotFound is NSIntegerMax.
        (i != isize::MAX as usize).then_some(i)
    };
    if needs_restack(at(webview), at(view)) {
        // NSWindowAbove = 1.
        let _: () = msg_send![parent, addSubview: view, positioned: 1isize, relativeTo: webview];
    }
}

/// The root's corners and scale, the frames' layer centred (its mirror is
/// its transform), the preview filling it, and the mask: the rounded rect
/// minus the holes.
unsafe fn lay_out(t: &Tile, root: Obj, at: &Placed) {
    let (w, h) = (at.rect.w, at.rect.h);
    let full = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h));
    let _: () = msg_send![root, setCornerRadius: at.radius];
    let _: () = msg_send![root, setContentsScale: at.scale];
    let display = t.s.layer as Obj;
    if !display.is_null() {
        let _: () = msg_send![display, setBounds: full];
        let _: () = msg_send![display, setPosition: NSPoint::new(w / 2.0, h / 2.0)];
        let _: () = msg_send![display, setContentsScale: at.scale];
    }
    if let Some((_, preview)) = t.s.preview {
        let preview = preview as Obj;
        let _: () = msg_send![preview, setFrame: full];
        let _: () = msg_send![preview, setContentsScale: at.scale];
    }
    let mask = t.mask as Obj;
    if mask.is_null() {
        return;
    }
    let _: () = msg_send![mask, setFrame: full];
    let _: () = msg_send![mask, setContentsScale: at.scale];
    let path = CGPathCreateMutable();
    if path.is_null() {
        return;
    }
    CGPathAddRoundedRect(path, std::ptr::null(), full, at.radius, at.radius);
    for hole in &at.holes {
        let r = to_layer(&hole.rect(), h);
        if hole.radius > 0.0 {
            CGPathAddRoundedRect(path, std::ptr::null(), ns_rect(&r), hole.radius, hole.radius);
        } else {
            CGPathAddRect(path, std::ptr::null(), ns_rect(&r));
        }
    }
    let _: () = msg_send![mask, setPath: path];
    CGPathRelease(path);
}
