//! macOS: the self-view's window and its picture.
//!
//! The window is an `NSPanel` of K2's own: borderless, non-activating,
//! rounded, floating above K2's windows (and hidden while K2 isn't the app in
//! front), a child of the K2 window that shows the call so it moves with it,
//! draggable by its picture, with a close button at its top right. It sits at
//! the top right of the call view when the page gives one, else of the
//! window, below the top bar. Made once, on the main thread, and kept for
//! the app's life: shown and hidden, never released.
//!
//! The picture is an `AVSampleBufferDisplayLayer` filling the panel (aspect
//! fill). Each camera frame's `CVPixelBuffer` (borrowed from Sew's frame for
//! the call) goes into a `CMSampleBuffer` marked to show at once and is
//! enqueued from the sink's thread, under one lock: CoreMedia takes its own
//! retains, so nothing here retains or releases the camera's buffer. The
//! mirror is the layer's transform, set on the main thread; while it changes
//! frames are dropped ([`FrameGate`]) so none shows the wrong way round.
//!
//! The zero-hop preview (feature `native-self-view-preview`): when Sew
//! offers the camera's own session ([`PreviewSource`]), the main thread
//! makes an `AVCaptureVideoPreviewLayer` on it ([`reconcile`]), puts it just
//! above the display layer (below the close button) and hides the display
//! layer, in one transaction; from then frames aren't pushed. A new
//! generation's layer replaces the old in that same step; `PreviewGone`, a
//! layer that can't be made, or the sink closing takes it down and shows the
//! display layer again (black until the next frame). The mirror is the
//! preview connection's, set when the layer is made.
//!
//! Instant self-view (0.47.8, Settings → Voice, on by default; the rules in
//! `self_view_instant.rs`): only with it on does a `PreviewReady` make a
//! layer. The frames then keep drawing under a new preview layer for its
//! grace ([`PreviewGrace`]) before their layer hides; a sink that closes
//! keeps its preview layer out of the window for the same source's next
//! sink ([`PreviewKeep`]), released when another source's goes up, its own
//! source goes, or K5's camera goes off or the call ends; and the frames'
//! presentation time is the camera sample's host time. Off, the window
//! draws the frames exactly as 0.47.6 did and no preview layer is made.
//!
//! The layer's own `enqueueSampleBuffer:` / `flush` (deprecated in macOS 15
//! for `sampleBufferRenderer`, which they forward to) work on every macOS K2
//! runs on. Every send is objc2's (`C-unwind`), inside `objc2::exception::catch`,
//! so an Objective-C exception drops that one step instead of aborting.

use std::ffi::{c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};

use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use tauri_plugin_sew_voice::native::NativePayload;

use crate::native_voice::self_view_instant::{
    copy_plane, no_buffer_fails, sample_time, GraceStep, KeepNext, PreviewGrace, PreviewKeep, SampleTime,
};
use tauri_plugin_sew_voice::sew_call_client::kessel_video::{FrameBuffer, PixelFormat, Planes};
use super::{
    panel_frame, path_of, preview_swap, CssRect, FrameGate, FrameOutcome, Gate, PreviewSlot, PreviewSwap, ScreenRect,
    SelfPath, PANEL_H, PANEL_W,
};

pub const SUPPORTED: bool = true;

#[path = "self_view_mac_tile.rs"]
mod tile_host;
pub use tile_host::{apply_frame, forget_window, remember_webview};

type Obj = *mut AnyObject;

/// The panel's corner radius (points).
const RADIUS: f64 = 12.0;
/// The close button's size and inset (points).
const CLOSE_SIZE: f64 = 20.0;
const CLOSE_INSET: f64 = 6.0;

// ── C types with their Objective-C encodings ─────────────────────────────

#[repr(C)]
struct OpaqueSampleBuffer {
    _p: [u8; 0],
}

// SAFETY: CMSampleBufferRef is `^{opaqueCMSampleBuffer=}`.
unsafe impl RefEncode for OpaqueSampleBuffer {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("opaqueCMSampleBuffer", &[]));
}

#[repr(C)]
struct OpaqueCGColor {
    _p: [u8; 0],
}

// SAFETY: CGColorRef is `^{CGColor=}`.
unsafe impl RefEncode for OpaqueCGColor {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGAffineTransform {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    tx: f64,
    ty: f64,
}

// SAFETY: the same layout and encoding as CoreGraphics' (64-bit CGFloat).
unsafe impl Encode for CGAffineTransform {
    const ENCODING: Encoding = Encoding::Struct(
        "CGAffineTransform",
        &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING],
    );
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

const CM_TIME_VALID: u32 = 1;
const CM_TIME_INVALID: CMTime = CMTime { value: 0, timescale: 0, flags: 0, epoch: 0 };

#[repr(C)]
struct CMSampleTimingInfo {
    duration: CMTime,
    pts: CMTime,
    dts: CMTime,
}

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    fn CMVideoFormatDescriptionCreateForImageBuffer(
        allocator: *const c_void,
        image_buffer: *mut c_void,
        format_out: *mut *mut c_void,
    ) -> i32;
    fn CMSampleBufferCreateReadyWithImageBuffer(
        allocator: *const c_void,
        image_buffer: *mut c_void,
        format: *mut c_void,
        timing: *const CMSampleTimingInfo,
        sample_out: *mut *mut OpaqueSampleBuffer,
    ) -> i32;
    fn CMSampleBufferGetSampleAttachmentsArray(sample: *mut OpaqueSampleBuffer, create: u8) -> *const c_void;
    static kCMSampleAttachmentKey_DisplayImmediately: *const c_void;
}

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    fn CVPixelBufferCreate(
        allocator: *const c_void,
        width: usize,
        height: usize,
        format: u32,
        attributes: *const c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn CVPixelBufferLockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddressOfPlane(buffer: *mut c_void, plane: usize) -> *mut c_void;
    fn CVPixelBufferGetBytesPerRowOfPlane(buffer: *mut c_void, plane: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(buffer: *mut c_void, plane: usize) -> usize;
    static kCVPixelBufferIOSurfacePropertiesKey: *const c_void;
}

/// kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange ('420v'), the camera's own.
const PIX_420V: u32 = 0x3432_3076;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    static kCFTypeDictionaryKeyCallBacks: [usize; 6];
    static kCFTypeDictionaryValueCallBacks: [usize; 5];
    fn CFRelease(cf: *const c_void);
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFDictionarySetValue(dict: *const c_void, key: *const c_void, value: *const c_void);
    static kCFBooleanTrue: *const c_void;
}

#[link(name = "AVFoundation", kind = "framework")]
extern "C" {
    static AVLayerVideoGravityResizeAspectFill: Obj;
}

// ── CPU planes into a buffer of our own (Instant self-view) ──────────────

/// A pixel buffer we made (+1), released when dropped.
struct OwnedBuffer(*mut c_void);

impl Drop for OwnedBuffer {
    fn drop(&mut self) {
        // SAFETY: made by CVPixelBufferCreate (+1), released exactly once.
        unsafe { CFRelease(self.0 as *const c_void) };
    }
}

/// The frame's CPU NV12 planes and its size, when that is what it holds.
fn nv12_planes(payload: &NativePayload) -> Option<(&Planes, u32, u32)> {
    let NativePayload::Camera(cam) = payload else { return None };
    match &cam.frame.buffer {
        FrameBuffer::Planes(p) if p.format == PixelFormat::Nv12 => Some((p, cam.frame.width, cam.frame.height)),
        _ => None,
    }
}

/// `{ IOSurfaceProperties: {} }`: buffers the display layer takes as they
/// are. Made once, kept for the app's life.
fn surface_attributes() -> *const c_void {
    static ATTRS: OnceLock<usize> = OnceLock::new();
    *ATTRS.get_or_init(|| {
        // SAFETY: CoreFoundation's own callbacks and key; the dictionaries
        // are never released (the app's life).
        unsafe {
            let empty = CFDictionaryCreate(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                kCFTypeDictionaryKeyCallBacks.as_ptr() as *const c_void,
                kCFTypeDictionaryValueCallBacks.as_ptr() as *const c_void,
            );
            if empty.is_null() {
                return 0;
            }
            let keys = [kCVPixelBufferIOSurfacePropertiesKey];
            let values = [empty];
            let attrs = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                kCFTypeDictionaryKeyCallBacks.as_ptr() as *const c_void,
                kCFTypeDictionaryValueCallBacks.as_ptr() as *const c_void,
            );
            // The outer dictionary holds its own retain on the inner one.
            CFRelease(empty);
            attrs as usize
        }
    }) as *const c_void
}

/// NV12 planes copied into a new '420v' pixel buffer. None when it can't be
/// made or the planes don't fit it.
unsafe fn copy_to_pixel_buffer(p: &Planes, width: u32, height: u32) -> Option<OwnedBuffer> {
    let mut out: *mut c_void = std::ptr::null_mut();
    let made = CVPixelBufferCreate(std::ptr::null(), width as usize, height as usize, PIX_420V, surface_attributes(), &mut out);
    if made != 0 || out.is_null() {
        return None;
    }
    let buffer = OwnedBuffer(out);
    if CVPixelBufferLockBaseAddress(out, 0) != 0 {
        return None;
    }
    // Unlocked on every way out, before the buffer is released.
    struct Unlock(*mut c_void);
    impl Drop for Unlock {
        fn drop(&mut self) {
            // SAFETY: locked above, unlocked exactly once.
            unsafe { CVPixelBufferUnlockBaseAddress(self.0, 0) };
        }
    }
    let unlock = Unlock(out);
    for plane in 0..2 {
        let (row, rows) = PixelFormat::Nv12.plane_size(plane, width, height);
        let base = CVPixelBufferGetBaseAddressOfPlane(out, plane) as *mut u8;
        let stride = CVPixelBufferGetBytesPerRowOfPlane(out, plane);
        let dst_rows = CVPixelBufferGetHeightOfPlane(out, plane);
        let len = stride.checked_mul(dst_rows)?;
        if base.is_null() || dst_rows < rows {
            return None;
        }
        // SAFETY: the locked plane is `stride * dst_rows` bytes at `base`.
        let dst = std::slice::from_raw_parts_mut(base, len);
        if !copy_plane(&p.data, p.offsets[plane], p.strides[plane] as usize, dst, stride, row, rows) {
            return None;
        }
    }
    drop(unlock);
    Some(buffer)
}

// ── Faults ───────────────────────────────────────────────────────────────

/// Run `f` so that it never unwinds: an Objective-C exception or a panic is
/// `Err` (described, for the log).
fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(|| objc2::exception::catch(AssertUnwindSafe(f)))) {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(exception)) => {
            std::mem::forget(exception);
            Err("objc_exception".into())
        }
        Err(payload) => {
            std::mem::forget(payload);
            Err("panic".into())
        }
    }
}

fn cls(name: &CStr) -> Result<&'static AnyClass, String> {
    AnyClass::get(name).ok_or_else(|| format!("no_class:{}", name.to_string_lossy()))
}

unsafe fn ns_string(s: &CStr) -> Obj {
    match AnyClass::get(c"NSString") {
        Some(c) => msg_send![c, stringWithUTF8String: s.as_ptr()],
        None => std::ptr::null_mut(),
    }
}

// ── The zero-hop preview's source ────────────────────────────────────────

/// A camera source's own capture session, which makes preview layers:
/// kessel-video's `ApplePreview` (Sew's `PreviewHandle`).
pub trait PreviewSource: Send + Sync + 'static {
    /// A new `AVCaptureVideoPreviewLayer *` on the session, mirrored as
    /// asked, owned by the caller (+1). Err: a code for the log.
    ///
    /// # Safety
    /// The main thread only; the caller releases the layer exactly once.
    unsafe fn new_layer(&self, mirrored: bool) -> Result<NonNull<c_void>, String>;
}

#[cfg(feature = "native-self-view-preview")]
impl PreviewSource for tauri_plugin_sew_voice::sew_call_client::PreviewHandle {
    unsafe fn new_layer(&self, mirrored: bool) -> Result<NonNull<c_void>, String> {
        // SAFETY: our caller's contract is new_preview_layer's (the main
        // thread; it releases the +1 layer once). `Some`: K2's mirror rule,
        // not kessel-video's front-camera-only default.
        unsafe { self.new_preview_layer(Some(mirrored)) }.map_err(|e| e.code().to_string())
    }
}

/// What Sew offers: the source, and the mirror K2 wants on its layer.
#[derive(Clone)]
struct Offer {
    source: Arc<dyn PreviewSource>,
    mirror: bool,
}

// ── The display: frames, on the sink's thread ────────────────────────────

struct Inner {
    gate: FrameGate,
    /// The AVSampleBufferDisplayLayer (the panel keeps it), 0 until the
    /// panel exists.
    layer: usize,
    /// The preview Sew offers now (sink's thread); its layer is made on the
    /// main thread.
    preview: PreviewSlot<Offer>,
    /// The generation whose preview layer is up (set on the main thread):
    /// frames aren't pushed while one is.
    installed: Option<u64>,
    /// The frame path's line is in the log for this sink.
    buffers_logged: bool,
    /// The copied frames' line is in the log for this sink.
    copied_logged: bool,
    /// Instant self-view, for this sink (set before it opens).
    instant: bool,
    /// The frames under a new preview layer (Instant self-view).
    grace: PreviewGrace,
    /// The sink closed: the preview layer that comes down next is kept, not
    /// released (Instant self-view).
    closing: KeepNext,
}

type MainRunner = Box<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;

pub struct Display {
    inner: Arc<Mutex<Inner>>,
    main: MainRunner,
}

/// The panel's objects (main thread only), made once.
struct Panel {
    panel: usize,
    /// The window it is a child of now, 0 while hidden.
    parent: usize,
    s: Surface,
}

/// What a host (the panel, or the view in your call tile) draws into, made
/// once and kept for the app's life (so a layer pointer never dangles).
pub(super) struct Surface {
    /// The AVSampleBufferDisplayLayer.
    pub(super) layer: usize,
    /// The preview layer that is up: its generation and the layer (+1, ours).
    pub(super) preview: Option<(u64, usize)>,
    /// A preview layer kept out of the window for its source's next sink
    /// (+1, ours).
    pub(super) kept: PreviewKeep<usize>,
}

static PANEL: Mutex<Option<Panel>> = Mutex::new(None);

/// Run `f` on the host's surface the self-view draws into in this mode:
/// your call tile's with Instant self-view, else the panel's. PANEL or the
/// tile's lock, then (inside `f`) Inner.
fn with_surface(tile: bool, f: impl FnOnce(&mut Surface)) {
    if tile {
        tile_host::with_surface(f);
    } else {
        let mut slot = PANEL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = slot.as_mut() {
            f(&mut p.s);
        }
    }
}

/// Both hosts' surfaces, one at a time (a kept layer may be in either).
fn each_surface(mut f: impl FnMut(&mut Surface)) {
    with_surface(false, &mut f);
    with_surface(true, &mut f);
}

impl Display {
    pub fn new<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Display {
        let main: MainRunner = Box::new(move |f| {
            let _ = app.run_on_main_thread(f);
        });
        Display::with_main(main)
    }

    /// With `main` running what must run on the main thread.
    fn with_main(main: MainRunner) -> Display {
        let inner = Inner {
            gate: FrameGate::default(),
            layer: 0,
            preview: PreviewSlot::default(),
            installed: None,
            buffers_logged: false,
            copied_logged: false,
            instant: false,
            grace: PreviewGrace::default(),
            closing: KeepNext::default(),
        };
        Display { inner: Arc::new(Mutex::new(inner)), main }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        lock_inner(&self.inner)
    }

    /// Instant self-view for the next sink (before it opens).
    pub fn set_instant(&self, on: bool) {
        {
            let mut inner = self.lock();
            inner.instant = on;
            inner.grace.stop();
            inner.closing.reset();
        }
        if !on {
            // Off: no layer is kept for a sink that won't use one.
            self.release_kept();
        }
    }

    /// A frame without an OS buffer ends the native path, unless Instant
    /// self-view's preview is offered or up.
    pub fn no_buffer_fails(&self) -> bool {
        let inner = self.lock();
        no_buffer_fails(inner.instant, inner.preview.wanted_generation().is_some() || inner.installed.is_some())
    }

    /// K5's camera went off or the call ended: the kept preview layer goes
    /// (main thread).
    pub fn release_kept(&self) {
        (self.main)(Box::new(|| {
            each_surface(|s| {
                if let Some(layer) = s.kept.release() {
                    // SAFETY: the kept layer is ours (+1), out of every tree.
                    unsafe { CFRelease(layer as *const c_void) };
                    super::timing::note("camera self_view kept preview released");
                }
            });
        }));
    }

    /// Sew's `PreviewReady` (sink's thread): the main thread makes its layer,
    /// with Instant self-view on; off, it is ignored (as 0.47.6, which never
    /// heard it).
    #[cfg_attr(not(feature = "native-self-view-preview"), allow(dead_code))]
    pub fn preview_ready(&self, source: Arc<dyn PreviewSource>, mirror: bool, generation: u64) {
        let changed = {
            let mut inner = self.lock();
            if !inner.instant {
                return;
            }
            inner.closing.reset();
            inner.preview.ready(generation, Offer { source, mirror })
        };
        if changed {
            self.post_reconcile();
        } else {
            super::timing::note(&format!("camera self_view preview {generation} ignored (stale)"));
        }
    }

    /// Sew's `PreviewGone` (sink's thread): its layer comes down.
    #[cfg_attr(not(feature = "native-self-view-preview"), allow(dead_code))]
    pub fn preview_gone(&self, generation: u64) {
        let gone = {
            let mut inner = self.lock();
            inner.closing.reset();
            inner.preview.gone(generation)
        };
        if gone {
            self.post_reconcile();
        }
        // A layer kept for that source goes too.
        (self.main)(Box::new(move || {
            each_surface(|s| {
                if let Some(layer) = s.kept.gone(generation) {
                    // SAFETY: the kept layer is ours (+1), out of every tree.
                    unsafe { CFRelease(layer as *const c_void) };
                }
            });
        }));
    }

    /// The sink closed: any preview comes down, and the next sink starts afresh.
    pub fn preview_clear(&self) {
        let had = {
            let mut inner = self.lock();
            let had = inner.preview.wanted_generation().is_some() || inner.installed.is_some();
            inner.preview.clear();
            inner.buffers_logged = false;
            inner.copied_logged = false;
            // Instant self-view keeps the layer that comes down.
            let instant = inner.instant;
            inner.closing.sink_closed(had, instant);
            had
        };
        if had {
            self.post_reconcile();
        }
    }

    fn post_reconcile(&self) {
        let shared = self.inner.clone();
        // The host of the sink this is for (a mode change closes the old
        // sink first: its reconcile is the old host's).
        let tile = self.lock().instant;
        (self.main)(Box::new(move || {
            let mut done = false;
            with_surface(tile, |s| {
                reconcile(&shared, s);
                done = true;
            });
            if !done {
                // No host yet, so no layer to keep.
                lock_inner(&shared).closing.reset();
            }
        }));
    }

    /// One camera frame (its buffer borrowed for this call).
    pub fn frame(
        &self,
        payload: &NativePayload,
        mirror: bool,
        discontinuity: bool,
        timestamp_us: u64,
        host_ns: Option<u64>,
    ) -> FrameOutcome {
        let (installed, instant, in_grace) = {
            let inner = self.lock();
            let instant = inner.instant;
            if instant && inner.installed.is_some() {
                // Under a new preview the frames draw for its grace (each
                // frame drawn, or one that has no buffer to draw, counts),
                // then their layer hides (on the main thread).
                if inner.grace.skipping() {
                    return FrameOutcome::Preview;
                }
                (None, instant, true)
            } else {
                (inner.installed, instant, false)
            }
        };
        if matches!(path_of(installed), SelfPath::Preview { .. }) {
            return FrameOutcome::Preview;
        }
        let native = payload.apple_pixel_buffer().filter(|p| !p.is_null());
        // Instant self-view also draws frames kessel-video scaled to CPU NV12
        // planes, copied into a buffer of its own (only when one is pushed).
        let planes = if native.is_none() && instant { nv12_planes(payload) } else { None };
        if native.is_none() && planes.is_none() {
            if in_grace {
                let step = self.lock().grace.frame();
                if let GraceStep::DrawThenCover(generation) = step {
                    self.post_cover(generation, instant);
                }
            }
            return FrameOutcome::NoBuffer;
        }
        let mut inner = self.lock();
        let layer = inner.layer as Obj;
        if layer.is_null() {
            return FrameOutcome::Dropped;
        }
        match inner.gate.frame(mirror, discontinuity) {
            Gate::Drop => FrameOutcome::Dropped,
            Gate::Mirror(on) => {
                let _ = guarded(|| unsafe { flush_layer(layer, true) });
                let shared = self.inner.clone();
                let layer_addr = layer as usize;
                (self.main)(Box::new(move || {
                    let _ = guarded(|| unsafe { set_mirror(layer_addr as Obj, on) });
                    shared.lock().unwrap_or_else(|e| e.into_inner()).gate.mirrored();
                }));
                FrameOutcome::Dropped
            }
            Gate::Push { flush } => {
                let pts = sample_time(instant, host_ns, timestamp_us);
                // The copy (if any) lives until the layer has its own retain.
                let copy = match (native, planes) {
                    (Some(_), _) => None,
                    (None, Some((p, w, h))) => match guarded(|| unsafe { copy_to_pixel_buffer(p, w, h) }) {
                        Ok(Some(c)) => {
                            if !inner.copied_logged {
                                inner.copied_logged = true;
                                super::timing::note("camera self_view frames copied from CPU planes (instant self-view)");
                            }
                            Some(c)
                        }
                        _ => return FrameOutcome::Dropped,
                    },
                    (None, None) => return FrameOutcome::NoBuffer,
                };
                let Some(buffer) = native.or(copy.as_ref().map(|c| c.0)) else { return FrameOutcome::NoBuffer };
                match guarded(|| unsafe { push(layer, buffer, flush, pts) }) {
                    Ok(true) => {
                        if !inner.buffers_logged {
                            inner.buffers_logged = true;
                            super::timing::note("camera self_view path=buffers (the camera's frames)");
                        }
                        if in_grace {
                            // Posted after this frame is in: the cover takes
                            // the lock, so it runs once this frame is done.
                            if let GraceStep::DrawThenCover(generation) = inner.grace.frame() {
                                // `inner` is held here: the mode goes in, never
                                // read again under a lock this thread holds.
                                self.post_cover(generation, instant);
                            }
                        }
                        FrameOutcome::Shown
                    }
                    _ => FrameOutcome::Dropped,
                }
            }
        }
    }

    /// Which picture the window draws now, for the log.
    pub fn path_name(&self) -> &'static str {
        match path_of(self.lock().installed) {
            SelfPath::Buffers => "buffers",
            SelfPath::Preview { .. } => "preview",
        }
    }

    /// The grace is over: the frames' layer hides under `generation`'s
    /// preview, if that is still the one up (main thread).
    /// `tile`: the sink's mode (the caller may hold Inner).
    fn post_cover(&self, generation: u64, tile: bool) {
        let shared = self.inner.clone();
        (self.main)(Box::new(move || with_surface(tile, |p| cover(&shared, p, generation))));
    }
}

/// Main thread, the host's surface held: the grace is over, the frames'
/// layer hides under `generation`'s preview if that is still the one up.
fn cover(shared: &Mutex<Inner>, p: &Surface, generation: u64) {
    if p.preview.map(|(g, _)| g) != Some(generation) {
        return;
    }
    // Held across the hide and the flush (the host's lock, then Inner, as in
    // show and reconcile): the sink's thread enqueues under it, so no frame
    // goes in while the layer is flushed.
    let inner = lock_inner(shared);
    if !inner.grace.covers(generation) {
        return;
    }
    let display = p.layer as Obj;
    // SAFETY: the host's live display layer, on the main thread.
    let _ = guarded(|| unsafe {
        if let Ok(t) = cls(c"CATransaction") {
            let _: () = msg_send![t, begin];
            let _: () = msg_send![t, setDisableActions: true];
            let _: () = msg_send![display, setHidden: true];
            let _: () = msg_send![t, commit];
        } else {
            let _: () = msg_send![display, setHidden: true];
        }
        flush_layer(display, true)
    });
    drop(inner);
    super::timing::note(&format!("camera self_view preview {generation} covers the frames"));
}

impl Display {
    /// Drop what the layer holds (`remove_image`: show nothing).
    pub fn flush(&self, remove_image: bool) {
        let inner = self.lock();
        let layer = inner.layer as Obj;
        if !layer.is_null() {
            let _ = guarded(|| unsafe { flush_layer(layer, remove_image) });
        }
    }

    /// Main thread: the panel on `window`'s, placed by `anchor`.
    pub fn show<R: tauri::Runtime>(&self, window: &tauri::Window<R>, anchor: Option<CssRect>) -> Result<(), String> {
        if self.lock().instant {
            // Instant self-view: your picture in your own call tile.
            let layer = tile_host::show(window.label())?;
            self.use_layer(layer);
            with_surface(true, |s| reconcile(&self.inner, s));
            self.lock().gate.set_showing(true);
            return Ok(());
        }
        let parent = window.ns_window().map_err(|_| "no_ns_window".to_string())? as Obj;
        if parent.is_null() {
            return Err("no_ns_window".into());
        }
        let mut slot = PANEL.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            let made = guarded(|| unsafe { make_panel() })??;
            *slot = Some(made);
        }
        let Some(p) = slot.as_mut() else { return Err("no_panel".into()) };
        self.use_layer(p.s.layer);
        // A preview offered before the panel existed goes up now.
        reconcile(&self.inner, &mut p.s);
        let (panel, old_parent) = (p.panel as Obj, p.parent as Obj);
        guarded(|| unsafe { place(panel, parent, old_parent, anchor) })?;
        p.parent = parent as usize;
        {
            let mut inner = self.lock();
            inner.gate.set_showing(true);
        }
        Ok(())
    }

    /// Main thread: frames go to `layer` (a host's display layer) from now.
    /// Another host's layer starts unmirrored, and the gate with it.
    fn use_layer(&self, layer: usize) {
        let mut inner = self.lock();
        if inner.layer == layer {
            return;
        }
        if layer != 0 {
            let _ = guarded(|| unsafe { set_mirror(layer as Obj, false) });
        }
        inner.layer = layer;
        inner.gate = FrameGate::default();
    }

    /// Main thread: hide the panel and the tile's view (they stay made).
    pub fn hide(&self) {
        {
            let mut inner = self.lock();
            inner.gate.set_showing(false);
            let layer = inner.layer as Obj;
            if !layer.is_null() {
                let _ = guarded(|| unsafe { flush_layer(layer, true) });
            }
        }
        tile_host::hide();
        let mut slot = PANEL.lock().unwrap_or_else(|e| e.into_inner());
        let Some(p) = slot.as_mut() else { return };
        let (panel, parent) = (p.panel as Obj, p.parent as Obj);
        let _ = guarded(|| unsafe {
            if !parent.is_null() {
                let _: () = msg_send![parent, removeChildWindow: panel];
            }
            let null: Obj = std::ptr::null_mut();
            let _: () = msg_send![panel, orderOut: null];
        });
        p.parent = 0;
    }
}

fn lock_inner(inner: &Mutex<Inner>) -> std::sync::MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(|e| e.into_inner())
}

// ── The preview layer (main thread) ──────────────────────────────────────

/// Main thread, with the panel: bring the preview layer that is up to the
/// one Sew offers now. The offer is read under the lock, the layer made
/// outside it, and the offer checked again before it goes up (a newer one
/// may have come meanwhile: then round again).
fn reconcile(shared: &Mutex<Inner>, p: &mut Surface) {
    let display = p.layer as Obj;
    loop {
        let wanted = lock_inner(shared).preview.wanted();
        let installed = p.preview.map(|(g, _)| g);
        let (generation, offer) = match preview_swap(installed, wanted.as_ref().map(|(g, _)| *g)) {
            PreviewSwap::Keep => {
                lock_inner(shared).closing.reset();
                return;
            }
            PreviewSwap::Remove(old) => {
                let old_layer = p.preview.take().map_or(std::ptr::null_mut(), |(_, l)| l as Obj);
                let keep = {
                    let mut inner = lock_inner(shared);
                    inner.installed = None;
                    inner.grace.stop();
                    inner.closing.take()
                };
                // SAFETY: the main thread; `old_layer` is ours (+1) and in
                // the panel's tree, `display` the panel's display layer.
                // Kept (Instant self-view, our sink closed): out of the tree,
                // still ours, for the same source's next sink.
                let _ = guarded(|| unsafe { swap_layers(display, old_layer, !keep, None, true) });
                if keep && !old_layer.is_null() {
                    if let Some(older) = p.kept.keep(old, old_layer as usize) {
                        // SAFETY: an older kept layer, ours (+1), in no tree.
                        unsafe { CFRelease(older as *const c_void) };
                    }
                    super::timing::note(&format!("camera self_view path=buffers (preview {old} kept for the next sink)"));
                } else {
                    super::timing::note(&format!("camera self_view path=buffers (preview {old} gone)"));
                }
                return;
            }
            PreviewSwap::Install(new) | PreviewSwap::Replace { new, .. } => {
                lock_inner(shared).closing.reset();
                match wanted {
                    Some((_, offer)) => (new, offer),
                    None => return,
                }
            }
        };
        // The layer kept for this source goes back up instead of a new one
        // (a new one reconfigures the camera's session); another source's
        // kept layer goes.
        let take = p.kept.take(generation);
        if let Some(other) = take.release {
            // SAFETY: a kept layer, ours (+1), in no tree.
            unsafe { CFRelease(other as *const c_void) };
        }
        let reused = take.reuse.is_some();
        let new_layer = match take.reuse {
            Some(layer) => layer as Obj,
            // SAFETY: the main thread (every caller of reconcile is on it);
            // the +1 layer is ours: released in swap_layers when it comes
            // down, or below if it never goes up.
            None => match guarded(|| unsafe { offer.source.new_layer(offer.mirror) }) {
                Ok(Ok(layer)) => layer.as_ptr() as Obj,
                Ok(Err(why)) | Err(why) => {
                    super::timing::note(&format!(
                        "camera self_view preview {generation} failed ({}): path=buffers",
                        super::code(&why)
                    ));
                    lock_inner(shared).preview.failed(generation);
                    continue;
                }
            },
        };
        let mut inner = lock_inner(shared);
        if inner.preview.wanted_generation() != Some(generation) {
            drop(inner);
            // SAFETY: the +1 layer from new_layer, never put up: released once.
            unsafe { CFRelease(new_layer as *const c_void) };
            continue;
        }
        let old_layer = p.preview.take().map_or(std::ptr::null_mut(), |(_, l)| l as Obj);
        // Instant self-view: the frames keep drawing under it for its grace.
        let grace = inner.instant;
        // SAFETY: the main thread; `display` is the panel's display layer,
        // `old_layer` ours (+1, or null), `new_layer` ours (+1) and live.
        match guarded(|| unsafe { swap_layers(display, old_layer, true, Some(new_layer), !grace) }) {
            Ok(()) => {
                p.preview = Some((generation, new_layer as usize));
                inner.installed = Some(generation);
                if grace {
                    inner.grace.start(generation);
                } else {
                    // The display layer is hidden: drop what it holds, so a
                    // fallback starts black, never on an old frame.
                    // SAFETY: the panel's live display layer, on the main thread.
                    let _ = guarded(|| unsafe { flush_layer(display, true) });
                }
                drop(inner);
                super::timing::note(&format!(
                    "camera self_view path=preview generation={generation} mirror={} reused={reused} (zero hop)",
                    offer.mirror
                ));
                return;
            }
            Err(why) => {
                inner.installed = None;
                inner.preview.failed(generation);
                drop(inner);
                super::timing::note(&format!("camera self_view preview {generation} failed ({why}): path=buffers"));
                // A layer that may or may not be in the tree: out, then
                // released. The old one (if any) was released in the step
                // that failed or is still ours: an exception there leaks it
                // rather than releasing it twice.
                // SAFETY: the main thread; `new_layer` is ours (+1).
                let _ = guarded(|| unsafe { swap_layers(display, new_layer, true, None, true) });
                continue;
            }
        }
    }
}

/// Main thread, one transaction: `old` (a preview layer, ours: +1) out of
/// the tree, and released unless `release_old` is false (kept: still ours);
/// `new` (ours, +1, kept by the panel) in just above the display layer and
/// filling the panel; the display layer hidden while a preview is up when
/// `hide_display` (Instant self-view hides it after the grace instead), and
/// shown again when none is.
unsafe fn swap_layers(display: Obj, old: Obj, release_old: bool, new: Option<Obj>, hide_display: bool) {
    let txn = cls(c"CATransaction").ok();
    if let Some(t) = txn {
        let _: () = msg_send![t, begin];
        let _: () = msg_send![t, setDisableActions: true];
    }
    if let Some(new) = new {
        let root: Obj = msg_send![display, superlayer];
        if !root.is_null() {
            let _: () = msg_send![new, setVideoGravity: AVLayerVideoGravityResizeAspectFill];
            let bounds: NSRect = msg_send![root, bounds];
            let _: () = msg_send![new, setFrame: bounds];
            // At the host's backing scale (2 on a Retina display), never a
            // new layer's 1.
            let scale: f64 = msg_send![root, contentsScale];
            let _: () = msg_send![new, setContentsScale: scale];
            // kCALayerWidthSizable (2) | kCALayerHeightSizable (16).
            let _: () = msg_send![new, setAutoresizingMask: 18u32];
            // Just above the display layer: below the close button's layer.
            let _: () = msg_send![root, insertSublayer: new, above: display];
        }
    }
    if !old.is_null() {
        let _: () = msg_send![old, removeFromSuperlayer];
        if release_old {
            CFRelease(old as *const c_void);
        }
    }
    let _: () = msg_send![display, setHidden: new.is_some() && hide_display];
    if let Some(t) = txn {
        let _: () = msg_send![t, commit];
    }
}

// ── The layer ────────────────────────────────────────────────────────────

unsafe fn flush_layer(layer: Obj, remove_image: bool) {
    if remove_image {
        let _: () = msg_send![layer, flushAndRemoveImage];
    } else {
        let _: () = msg_send![layer, flush];
    }
}

unsafe fn set_mirror(layer: Obj, on: bool) {
    let t = if on {
        CGAffineTransform { a: -1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 }
    } else {
        CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 }
    };
    let Ok(txn) = cls(c"CATransaction") else { return };
    let _: () = msg_send![txn, begin];
    let _: () = msg_send![txn, setDisableActions: true];
    let _: () = msg_send![layer, setAffineTransform: t];
    let _: () = msg_send![txn, commit];
}

/// One frame onto the layer. False: the layer couldn't take it now.
unsafe fn push(layer: Obj, buffer: *mut c_void, flush_first: bool, pts: SampleTime) -> bool {
    if flush_first {
        flush_layer(layer, false);
    }
    // A failed layer (or one the system interrupted) takes nothing until it
    // is flushed; each camera frame stands alone.
    let status: isize = msg_send![layer, status];
    let needs_flush = {
        let responds: bool = msg_send![layer, respondsToSelector: sel!(requiresFlushToResumeDecoding)];
        responds && {
            let r: bool = msg_send![layer, requiresFlushToResumeDecoding];
            r
        }
    };
    if status == 2 || needs_flush {
        flush_layer(layer, false);
    }
    let ready: bool = msg_send![layer, isReadyForMoreMediaData];
    if !ready {
        return false;
    }
    let mut format: *mut c_void = std::ptr::null_mut();
    if CMVideoFormatDescriptionCreateForImageBuffer(std::ptr::null(), buffer, &mut format) != 0 || format.is_null() {
        return false;
    }
    let timing = CMSampleTimingInfo {
        duration: CM_TIME_INVALID,
        pts: CMTime { value: pts.value, timescale: pts.timescale, flags: CM_TIME_VALID, epoch: 0 },
        dts: CM_TIME_INVALID,
    };
    let mut sample: *mut OpaqueSampleBuffer = std::ptr::null_mut();
    let made = CMSampleBufferCreateReadyWithImageBuffer(std::ptr::null(), buffer, format, &timing, &mut sample);
    CFRelease(format);
    if made != 0 || sample.is_null() {
        return false;
    }
    // Live video keeps no clock: show each frame when it arrives.
    let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, 1);
    if !attachments.is_null() && CFArrayGetCount(attachments) > 0 {
        let dict = CFArrayGetValueAtIndex(attachments, 0);
        CFDictionarySetValue(dict, kCMSampleAttachmentKey_DisplayImmediately, kCFBooleanTrue);
    }
    let _: () = msg_send![layer, enqueueSampleBuffer: sample];
    CFRelease(sample as *const c_void);
    true
}

// ── The panel (main thread) ──────────────────────────────────────────────

/// The close button's target: a tiny class of K2's own.
fn close_target() -> Result<Obj, String> {
    static TARGET: OnceLock<usize> = OnceLock::new();
    let addr = *TARGET.get_or_init(|| {
        extern "C-unwind" fn on_close(_this: *mut AnyObject, _sel: Sel, _sender: *mut AnyObject) {
            let _ = catch_unwind(super::dismiss);
        }
        let class = match AnyClass::get(c"K2SelfViewCloseTarget") {
            Some(c) => c,
            None => {
                let Some(base) = AnyClass::get(c"NSObject") else { return 0 };
                let Some(mut builder) = ClassBuilder::new(c"K2SelfViewCloseTarget", base) else { return 0 };
                // SAFETY: `k2SelfViewClose:` is `v@:@`, as `on_close` is.
                unsafe {
                    builder.add_method(
                        sel!(k2SelfViewClose:),
                        on_close as extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject),
                    );
                }
                builder.register()
            }
        };
        // SAFETY: a plain NSObject subclass; kept for the app's life.
        unsafe {
            let obj: Obj = msg_send![class, alloc];
            let obj: Obj = msg_send![obj, init];
            obj as usize
        }
    });
    if addr == 0 {
        Err("no_close_target".into())
    } else {
        Ok(addr as Obj)
    }
}

unsafe fn make_panel() -> Result<Panel, String> {
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(PANEL_W, PANEL_H));
    // Borderless (0) | NSWindowStyleMaskNonactivatingPanel (1 << 7).
    let style: usize = 1 << 7;
    let panel: Obj = msg_send![cls(c"NSPanel")?, alloc];
    // NSBackingStoreBuffered = 2.
    let panel: Obj = msg_send![panel, initWithContentRect: rect, styleMask: style, backing: 2usize, defer: false];
    if panel.is_null() {
        return Err("no_panel".into());
    }
    let color = cls(c"NSColor")?;
    let clear: Obj = msg_send![color, clearColor];
    let _: () = msg_send![panel, setReleasedWhenClosed: false];
    let _: () = msg_send![panel, setOpaque: false];
    let _: () = msg_send![panel, setBackgroundColor: clear];
    let _: () = msg_send![panel, setHasShadow: true];
    let _: () = msg_send![panel, setFloatingPanel: true];
    let _: () = msg_send![panel, setHidesOnDeactivate: true];
    let _: () = msg_send![panel, setBecomesKeyOnlyIfNeeded: true];
    let _: () = msg_send![panel, setMovableByWindowBackground: true];
    // NSWindowCollectionBehaviorFullScreenAuxiliary (1 << 8): over a full
    // screen K2 window too.
    let _: () = msg_send![panel, setCollectionBehavior: (1usize << 8)];
    let title = ns_string(c"Your camera");
    if !title.is_null() {
        let _: () = msg_send![panel, setTitle: title];
    }

    // The content: rounded, black until the first frame.
    let content: Obj = msg_send![panel, contentView];
    if content.is_null() {
        return Err("no_content_view".into());
    }
    let _: () = msg_send![content, setWantsLayer: true];
    let root: Obj = msg_send![content, layer];
    if root.is_null() {
        return Err("no_layer".into());
    }
    let black: Obj = msg_send![color, blackColor];
    let black_cg: *mut OpaqueCGColor = msg_send![black, CGColor];
    let _: () = msg_send![root, setBackgroundColor: black_cg];
    let _: () = msg_send![root, setCornerRadius: RADIUS];
    let _: () = msg_send![root, setMasksToBounds: true];

    // The picture.
    let layer: Obj = msg_send![cls(c"AVSampleBufferDisplayLayer")?, new];
    if layer.is_null() {
        return Err("no_display_layer".into());
    }
    let _: () = msg_send![layer, setVideoGravity: AVLayerVideoGravityResizeAspectFill];
    let bounds: NSRect = msg_send![root, bounds];
    let _: () = msg_send![layer, setFrame: bounds];
    // kCALayerWidthSizable (2) | kCALayerHeightSizable (16).
    let _: () = msg_send![layer, setAutoresizingMask: 18u32];
    let _: () = msg_send![root, addSublayer: layer];

    // The close button, top right (the content view's origin is its bottom left).
    let target = close_target()?;
    let action = sel!(k2SelfViewClose:);
    let image_cls = cls(c"NSImage")?;
    let symbol = ns_string(c"xmark.circle.fill");
    let what = ns_string(c"Hide your camera window");
    let image: Obj = msg_send![image_cls, imageWithSystemSymbolName: symbol, accessibilityDescription: what];
    let button_cls = cls(c"NSButton")?;
    let button: Obj = if image.is_null() {
        let x = ns_string(c"\xC3\x97");
        msg_send![button_cls, buttonWithTitle: x, target: target, action: action]
    } else {
        msg_send![button_cls, buttonWithImage: image, target: target, action: action]
    };
    if !button.is_null() {
        let _: () = msg_send![button, setBordered: false];
        // NSImageScaleProportionallyUpOrDown = 3.
        let _: () = msg_send![button, setImageScaling: 3usize];
        let white: Obj = msg_send![color, whiteColor];
        let _: () = msg_send![button, setContentTintColor: white];
        if !what.is_null() {
            let _: () = msg_send![button, setToolTip: what];
            let _: () = msg_send![button, setAccessibilityLabel: what];
        }
        let frame = NSRect::new(
            NSPoint::new(PANEL_W - CLOSE_SIZE - CLOSE_INSET, PANEL_H - CLOSE_SIZE - CLOSE_INSET),
            NSSize::new(CLOSE_SIZE, CLOSE_SIZE),
        );
        let _: () = msg_send![button, setFrame: frame];
        // NSViewMinXMargin (1) | NSViewMinYMargin (8): stays at the top right.
        let _: () = msg_send![button, setAutoresizingMask: 9usize];
        let _: () = msg_send![content, addSubview: button];
    }
    Ok(Panel { panel: panel as usize, parent: 0, s: Surface { layer: layer as usize, preview: None, kept: PreviewKeep::default() } })
}

/// On `parent` (a child of it, so it moves with it), placed by `anchor`.
unsafe fn place(panel: Obj, parent: Obj, old_parent: Obj, anchor: Option<CssRect>) {
    if !old_parent.is_null() && old_parent != parent {
        let _: () = msg_send![old_parent, removeChildWindow: panel];
    }
    let content: Obj = msg_send![parent, contentView];
    let content_rect: NSRect = if content.is_null() {
        msg_send![parent, frame]
    } else {
        let local: NSRect = msg_send![content, frame];
        msg_send![parent, convertRectToScreen: local]
    };
    let at = panel_frame(
        ScreenRect {
            x: content_rect.origin.x,
            y: content_rect.origin.y,
            w: content_rect.size.width,
            h: content_rect.size.height,
        },
        anchor,
    );
    let frame = NSRect::new(NSPoint::new(at.x, at.y), NSSize::new(at.w, at.h));
    let _: () = msg_send![panel, setFrame: frame, display: true];
    if old_parent != parent {
        // NSWindowAbove = 1.
        let _: () = msg_send![parent, addChildWindow: panel, ordered: 1isize];
    }
    let null: Obj = std::ptr::null_mut();
    let _: () = msg_send![panel, orderFront: null];
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tauri_plugin_sew_voice::sew_call_client::kessel_video::{Facing, PixelFormat, VideoFrame};
    use tauri_plugin_sew_voice::sew_call_client::CameraFrame;

    use crate::native_voice::self_view_instant::GRACE_FRAMES;

    /// The grace's last frame posts the cover while the frame lock is held:
    /// it must not take that lock again (a deadlock that froze every call
    /// with Instant self-view half a second in).
    #[test]
    fn the_grace_ends_without_the_sink_thread_waiting_on_itself() {
        let posted = Arc::new(AtomicUsize::new(0));
        let p = posted.clone();
        let display = Arc::new(Display::with_main(Box::new(move |_f| {
            p.fetch_add(1, Ordering::SeqCst);
        })));
        // SAFETY: a plain layer, made and kept for the test's life.
        let layer: Obj = unsafe { objc2::msg_send![cls(c"AVSampleBufferDisplayLayer").expect("the class"), new] };
        assert!(!layer.is_null());
        {
            let mut inner = display.lock();
            inner.layer = layer as usize;
            inner.instant = true;
            inner.installed = Some(7);
            inner.grace.start(7);
            inner.gate.set_showing(true);
        }
        let frame = VideoFrame::filled(PixelFormat::Nv12, 64, 36, [16, 128, 128], 1).expect("a frame");
        let payload = NativePayload::Camera(CameraFrame::new(frame, Facing::Unknown));
        let d = display.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let sink = std::thread::spawn(move || {
            let mut shown = 0;
            for _ in 0..GRACE_FRAMES + 5 {
                if d.frame(&payload, false, false, 1, None) == FrameOutcome::Shown {
                    shown += 1;
                }
            }
            let _ = tx.send(shown);
        });
        let shown = rx.recv_timeout(Duration::from_secs(10)).expect("the sink's thread finished (no deadlock)");
        sink.join().expect("the sink's thread ended cleanly");
        assert_eq!(shown, GRACE_FRAMES, "the grace's frames draw, then the preview does");
        assert_eq!(posted.load(Ordering::SeqCst), 1, "one cover posted");
        // SAFETY: the test's own +1 layer, no longer used.
        unsafe { CFRelease(layer as *const c_void) };
    }
}
