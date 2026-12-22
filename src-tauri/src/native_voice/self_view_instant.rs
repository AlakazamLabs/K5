// The preview's rules are used only by a platform module with a native
// window: macOS today.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
//! Instant self-view (0.47.8, Settings → Voice, on by default): the pure
//! rules of the zero-hop preview in the self-view's window, after the phone
//! app's (K5 Companion's `K2SelfView.swift`).
//!
//! With the setting on, the window shows an `AVCaptureVideoPreviewLayer` on
//! the camera's own capture session (Sew's `PreviewReady`), drawn by the
//! system straight from the camera, and the camera's frames are only the
//! fallback underneath. Off, none of this runs: the window draws the frames
//! exactly as 0.47.6 did.
//!
//! - [`PreviewGrace`]: a new preview layer goes up above the frames, and the
//!   frames keep drawing under it for [`GRACE_FRAMES`] frames, so the window
//!   never goes blank before the preview draws; then the frames' layer hides.
//! - [`PreviewKeep`]: attaching a preview layer reconfigures the camera's
//!   session (a hitch the far end sees too), so a sink that closes keeps its
//!   layer, out of the window, for the same camera source's next sink. It
//!   goes when another source's preview goes up, when its own source goes,
//!   and when K5's camera goes off or the call ends.
//! - [`no_buffer_fails`]: frames without an OS buffer (kessel-video scaled
//!   them to CPU planes) end the native path only when no preview can stand
//!   in.
//! - [`sample_time`]: the frames' presentation time on the host clock when
//!   the camera stamped one, so "show at once" also means "now" to a display
//!   layer that has no timebase.

/// Frames still drawn under a new preview layer (the phone's 15).
pub const GRACE_FRAMES: u32 = 15;

/// What the window draws now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GraceState {
    /// The camera's frames (no preview layer up).
    #[default]
    Buffers,
    /// A preview layer is up for `generation`; the frames still draw under
    /// it for `left` more frames.
    Grace { generation: u64, left: u32 },
    /// The preview layer draws the picture; the frames' layer is hidden.
    Preview { generation: u64 },
}

/// What one camera frame does ([`PreviewGrace::frame`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraceStep {
    /// Draw it into the frames' layer.
    Draw,
    /// Draw it, then hide the frames' layer under `generation`'s preview
    /// (the main thread, only if that preview is still up).
    DrawThenCover(u64),
    /// The preview draws the picture: the frame isn't needed.
    Skip,
}

/// The grace after a preview layer goes up (sink's thread).
#[derive(Debug, Default)]
pub struct PreviewGrace {
    state: GraceState,
}

impl PreviewGrace {
    #[cfg(test)]
    pub fn state(&self) -> GraceState {
        self.state
    }

    /// `generation`'s layer went up (a new one or a kept one): its own grace.
    pub fn start(&mut self, generation: u64) {
        self.state = GraceState::Grace { generation, left: GRACE_FRAMES };
    }

    /// The preview draws the picture: frames aren't needed (nothing counts).
    pub fn skipping(&self) -> bool {
        matches!(self.state, GraceState::Preview { .. })
    }

    /// The preview layer came down: the frames draw the picture again.
    pub fn stop(&mut self) {
        self.state = GraceState::Buffers;
    }

    pub fn frame(&mut self) -> GraceStep {
        match self.state {
            GraceState::Buffers => GraceStep::Draw,
            GraceState::Preview { .. } => GraceStep::Skip,
            GraceState::Grace { generation, left } => {
                if left <= 1 {
                    self.state = GraceState::Preview { generation };
                    GraceStep::DrawThenCover(generation)
                } else {
                    self.state = GraceState::Grace { generation, left: left - 1 };
                    GraceStep::Draw
                }
            }
        }
    }

    /// The frames' layer hides under `generation` only while that preview is
    /// the one up (a cover that arrives after a swap or a removal is stale).
    pub fn covers(&self, generation: u64) -> bool {
        matches!(self.state, GraceState::Preview { generation: g } if g == generation)
    }
}

/// A preview layer kept out of the window for its camera source's next sink
/// (main thread). `L` is the layer (a +1 pointer in the app, a name in tests);
/// every `L` handed back is the caller's to release, exactly once.
#[derive(Debug)]
pub struct PreviewKeep<L> {
    kept: Option<(u64, L)>,
}

impl<L> Default for PreviewKeep<L> {
    fn default() -> Self {
        PreviewKeep { kept: None }
    }
}

/// What [`PreviewKeep::take`] gives for a generation about to go up.
#[derive(Debug, PartialEq, Eq)]
pub struct Take<L> {
    /// The kept layer for this generation: put it back, make none.
    pub reuse: Option<L>,
    /// Another generation's kept layer: release it.
    pub release: Option<L>,
}

impl<L> PreviewKeep<L> {
    /// Our sink closed with `generation`'s layer up: keep it. Hands back an
    /// older kept layer to release.
    pub fn keep(&mut self, generation: u64, layer: L) -> Option<L> {
        self.kept.replace((generation, layer)).map(|(_, l)| l)
    }

    /// `generation`'s layer is about to go up.
    pub fn take(&mut self, generation: u64) -> Take<L> {
        match self.kept.take() {
            Some((g, l)) if g == generation => Take { reuse: Some(l), release: None },
            Some((_, l)) => Take { reuse: None, release: Some(l) },
            None => Take { reuse: None, release: None },
        }
    }

    /// `generation`'s camera source went: its kept layer, to release.
    pub fn gone(&mut self, generation: u64) -> Option<L> {
        match &self.kept {
            Some((g, _)) if *g == generation => self.kept.take().map(|(_, l)| l),
            _ => None,
        }
    }

    /// K5's camera went off, or the call ended: the kept layer, to release
    /// (a closed sink never hears its source go).
    pub fn release(&mut self) -> Option<L> {
        self.kept.take().map(|(_, l)| l)
    }

    #[cfg(test)]
    pub fn kept_generation(&self) -> Option<u64> {
        self.kept.as_ref().map(|(g, _)| *g)
    }
}

/// Whether the preview layer that comes down next is kept for the camera's
/// next sink: only right after our own sink closed with Instant self-view on
/// and a layer up or offered. Anything that happens first (a new sink, an
/// offer, a Gone, no window to hold a layer, a reconcile that removed
/// nothing) means the next removal isn't the close's, and that layer is
/// released: a kept layer holds its camera session open.
#[derive(Debug, Default)]
pub struct KeepNext {
    on: bool,
}

impl KeepNext {
    /// Our sink closed.
    pub fn sink_closed(&mut self, had_layer: bool, instant: bool) {
        self.on = had_layer && instant;
    }

    /// Something else came first.
    pub fn reset(&mut self) {
        self.on = false;
    }

    /// A layer comes down: keep it (once)?
    pub fn take(&mut self) -> bool {
        std::mem::take(&mut self.on)
    }
}

/// A frame without an OS buffer ends the native path (the page takes its
/// tile back) unless Instant self-view is on and a preview is offered or up:
/// the preview needs no frames.
pub fn no_buffer_fails(instant: bool, preview_offered_or_up: bool) -> bool {
    !(instant && preview_offered_or_up)
}

/// A sample's presentation time: `value / timescale` seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleTime {
    pub value: i64,
    pub timescale: i32,
}

/// The frames' presentation time. With Instant self-view on and the camera's
/// own sample time on the host clock (`host_ns`, mach ns, the clock a display
/// layer without a timebase reads), that, in ns. Otherwise as before: the
/// capture time in µs on a 90 kHz clock.
pub fn sample_time(instant: bool, host_ns: Option<u64>, timestamp_us: u64) -> SampleTime {
    match (instant, host_ns) {
        (true, Some(ns)) => SampleTime { value: i64::try_from(ns).unwrap_or(i64::MAX), timescale: 1_000_000_000 },
        _ => SampleTime { value: super::self_view::pts_90k(timestamp_us), timescale: 90_000 },
    }
}

/// One plane's rows from CPU planes into an OS buffer's plane: `rows` rows of
/// `row` bytes, each side with its own stride (and the source its offset).
/// False, with nothing copied, when either side is too short. (Instant
/// self-view: when kessel-video scaled the camera's frames to CPU NV12
/// planes, the window still draws them, copied into a buffer of its own.)
pub fn copy_plane(src: &[u8], src_offset: usize, src_stride: usize, dst: &mut [u8], dst_stride: usize, row: usize, rows: usize) -> bool {
    if rows == 0 || row == 0 {
        return true;
    }
    let src_end = src_stride.checked_mul(rows - 1).and_then(|n| n.checked_add(src_offset)).and_then(|n| n.checked_add(row));
    let dst_end = dst_stride.checked_mul(rows - 1).and_then(|n| n.checked_add(row));
    match (src_end, dst_end) {
        (Some(se), Some(de)) if se <= src.len() && de <= dst.len() && src_stride >= row && dst_stride >= row => {}
        _ => return false,
    }
    for r in 0..rows {
        let s = src_offset + r * src_stride;
        let d = r * dst_stride;
        dst[d..d + row].copy_from_slice(&src[s..s + row]);
    }
    true
}

#[cfg(test)]
#[path = "self_view_instant_tests.rs"]
mod tests;
