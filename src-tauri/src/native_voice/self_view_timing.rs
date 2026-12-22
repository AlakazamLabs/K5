// The mach clock is read only on macOS.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
//! Self-view timing (0.47.8, off by default): how old your own camera's
//! picture is when each frame is shown, on both the native self-view (the
//! floating window) and the page's own tile, so one wave of a hand in a call
//! gives the number and the slow hop.
//!
//! Switched on per run by the page (`localStorage` `k2.perf.selfViewTiming`
//! = `1`): every window that shows a call calls `voice_self_view_timing_sync
//! {on}`, which sets [`set_on`] and answers kessel-video's clock now (the
//! clock of each frame's `capture_us`), so the page can age its own frames.
//! Off, nothing here runs per frame and nothing is logged.
//!
//! Ages are microseconds from capture, kept per 10 s window (the self-view's
//! [`super::self_view::STATS_EVERY`]; the page's `TIMING_EVERY_MS`)
//! ([`AgeWindow`]) and logged as p50/p95/max/n:
//!
//! - **The native self-view** (`host=panel`), on the sink's thread:
//!   `capture` (the camera sample's own time, `VideoFrame::host_time` on the
//!   mach clock, to our consumer: the camera's pipeline and Sew's hops),
//!   `delivered` (`capture_us`, when kessel-video's delegate got the frame,
//!   to our consumer: Sew's hops only), and `shown` (the sample's time to the
//!   moment the frame is in the display layer, marked to show at once; the
//!   screen takes it at the next refresh).
//! - **The page's tile** (`host=page`, the page reports
//!   [`PageTiming`]): `received` (the frame's bytes in the page: encode, the
//!   plugin's queues and the bridge), `decoded` (WebCodecs' output),
//!   `drawn` (on the canvas) and `painted` (the next animation frame after
//!   it). Its clock is `capture_us`, so it starts at the delegate, not at the
//!   sensor.
//!
//! The lines hold counts and times only, formatted here from numbers (the
//! page sends no text). They go to the app's stderr (dev mode's log) and,
//! because an app opened from the Dock has no stderr anyone reads, to
//! `self-view-timing.log` in K5's home folder (one old copy past 1 MiB),
//! with the self-view's path changes (which picture it draws, and why the
//! page took it back).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Deserialize;

/// The most ages one window keeps (10 s at 60 fps is 600).
pub const AGE_SAMPLES: usize = 1024;

/// The largest age a line reports (60 s): anything above is clamped, so a
/// bad clock never prints a huge number.
pub const AGE_MAX_US: u64 = 60_000_000;

/// The file the lines also go to, in K5's home folder.
pub const LOG_FILE_NAME: &str = "self-view-timing.log";

/// Past this size the file moves to `<name>.1` (one old copy).
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

static ON: AtomicBool = AtomicBool::new(false);

/// The timing switch (the page's `localStorage` flag, through
/// `voice_self_view_timing_sync`).
pub fn set_on(on: bool) {
    let was = ON.swap(on, Ordering::Relaxed);
    if was != on {
        write(&format!("camera self_view timing {} k5={}", if on { "on" } else { "off" }, env!("CARGO_PKG_VERSION")));
    }
}

pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// One window's ages (µs).
#[derive(Debug, Default)]
pub struct AgeWindow {
    samples: Vec<u64>,
}

/// A window's ages: how many, the median, the 95th percentile and the worst
/// (µs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgeSummary {
    pub n: u64,
    pub p50: u64,
    pub p95: u64,
    pub max: u64,
}

impl AgeWindow {
    /// One frame's age; past [`AGE_SAMPLES`] a window keeps its first ones.
    pub fn push(&mut self, us: u64) {
        if self.samples.len() < AGE_SAMPLES {
            self.samples.push(us.min(AGE_MAX_US));
        }
    }

    /// The window's summary (nearest rank, rounding down), and a new window.
    /// `None` when no frame had an age.
    pub fn take(&mut self) -> Option<AgeSummary> {
        let s = &mut self.samples;
        let last = s.len().checked_sub(1)?;
        s.sort_unstable();
        let at = |q: usize| s[last * q / 100];
        let out = AgeSummary { n: s.len() as u64, p50: at(50), p95: at(95), max: s[last] };
        s.clear();
        Some(out)
    }
}

/// ` name_us=p50/p95/max name_n=n`, or ` name_n=0`.
pub fn age_words(name: &str, age: Option<AgeSummary>) -> String {
    match age {
        Some(a) => format!(
            " {name}_us={}/{}/{} {name}_n={}",
            a.p50.min(AGE_MAX_US),
            a.p95.min(AGE_MAX_US),
            a.max.min(AGE_MAX_US),
            a.n
        ),
        None => format!(" {name}_n=0"),
    }
}

/// The native self-view's ages for one window, on the sink's thread.
#[derive(Debug, Default)]
pub struct NativeAges {
    pub capture: AgeWindow,
    pub delivered: AgeWindow,
    pub shown: AgeWindow,
}

/// One frame's ages as the native self-view measured them: `capture_ns` the
/// sample's mach time (when the backend stamped one), `now_ns` mach now,
/// `capture_us` / `now_us` kessel-video's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameClock {
    pub capture_ns: Option<u64>,
    pub now_ns: Option<u64>,
    pub capture_us: u64,
    pub now_us: u64,
}

impl FrameClock {
    /// From the sample's own time, when both mach times are known.
    pub fn since_sample_us(&self) -> Option<u64> {
        let (c, n) = (self.capture_ns?, self.now_ns?);
        n.checked_sub(c).map(|ns| ns / 1000)
    }

    /// From kessel-video's delegate.
    pub fn since_delegate_us(&self) -> Option<u64> {
        self.now_us.checked_sub(self.capture_us)
    }
}

impl NativeAges {
    /// A frame reached our consumer.
    pub fn arrived(&mut self, clock: &FrameClock) {
        if let Some(us) = clock.since_sample_us() {
            self.capture.push(us);
        }
        if let Some(us) = clock.since_delegate_us() {
            self.delivered.push(us);
        }
    }

    /// A frame went into the display layer: from the sample's time when
    /// known, else from the delegate.
    pub fn shown(&mut self, clock: &FrameClock) {
        if let Some(us) = clock.since_sample_us().or_else(|| clock.since_delegate_us()) {
            self.shown.push(us);
        }
    }

    /// The log line for this window, and a new window. `no_buffer`: frames
    /// that came without an OS buffer (the camera's frames were scaled to
    /// CPU planes: the page takes the self-view back), `dropped`: frames the
    /// window didn't draw.
    pub fn line(&mut self, path: &str, no_buffer: u64, dropped: u64) -> String {
        format!(
            "camera self_view timing host=panel path={path}{}{}{} no_buffer={no_buffer} dropped={dropped}",
            age_words("capture", self.capture.take()),
            age_words("delivered", self.delivered.take()),
            age_words("shown", self.shown.take()),
        )
    }
}

/// Shared between the sink's thread (pushes) and the self-view's thread
/// (the line).
#[derive(Debug, Default)]
pub struct SharedAges(pub Mutex<NativeAges>);

impl SharedAges {
    pub fn with(&self, f: impl FnOnce(&mut NativeAges)) {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

/// What the page reports for its own tile of your camera, every 10 s while
/// the switch is on: numbers only.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageTiming {
    pub received: Option<AgeSummary>,
    pub decoded: Option<AgeSummary>,
    pub drawn: Option<AgeSummary>,
    pub painted: Option<AgeSummary>,
    /// The most chunks WebCodecs held at once in the window.
    pub decode_queue_peak: u32,
    /// Frames the page dropped in the window.
    pub dropped: u64,
    /// The page's clock offset was measured with this round trip (µs): the
    /// ages are good to about half of it.
    pub clock_rtt_us: u64,
}

/// The log line for a page report.
pub fn page_line(t: &PageTiming) -> String {
    format!(
        "camera self_view timing host=page path=webview{}{}{}{} decode_queue_peak={} dropped={} clock_rtt_us={}",
        age_words("received", t.received),
        age_words("decoded", t.decoded),
        age_words("drawn", t.drawn),
        age_words("painted", t.painted),
        t.decode_queue_peak,
        t.dropped,
        t.clock_rtt_us.min(AGE_MAX_US),
    )
}

/// A page report: logged while the switch is on, dropped otherwise.
pub fn page_report(t: &PageTiming) -> bool {
    if !is_on() {
        return false;
    }
    write(&page_line(t));
    true
}

/// One of the self-view's own lines (a path change), also kept in the file
/// while the switch is on.
pub fn note(line: &str) {
    if is_on() {
        write(line);
    } else {
        log_debug!("[native-voice] {line}");
    }
}

/// A line to stderr and to the file.
pub fn write(line: &str) {
    let line = line.replace(['\r', '\n'], " ");
    log_debug!("[native-voice] {line}");
    if let Some(path) = log_path() {
        append_capped(&path, &format!("{} {line}", k2_client::log_timestamp()), MAX_LOG_BYTES);
    }
}

#[cfg(not(test))]
fn log_path() -> Option<PathBuf> {
    // K5 before the first screen's choice writes nothing to any home.
    if crate::k5_home_held() {
        return None;
    }
    // The home in use (its override included); a malformed override costs
    // the file, never the call.
    let home = k2_client::paths::k2_home_from(
        k2_client::env_names::first_set_os(k2_client::env_names::HOME_OVERRIDE),
        k2_client::paths::home_dir,
    )
    .ok()
    .flatten()?;
    Some(home.join(LOG_FILE_NAME))
}

/// Tests never write to a home.
#[cfg(test)]
fn log_path() -> Option<PathBuf> {
    None
}

/// One writer at a time (the IPC, the self-view's, the sink's and the main
/// threads all log): a rotation never races another, and lines never tear.
static WRITE: Mutex<()> = Mutex::new(());

/// Append `line` to `path`; past `cap` bytes the file first moves to
/// `<path>.1`. Never through a link or onto anything but a plain file; a new
/// file is the person's alone (0600). Best-effort: IO errors cost the line,
/// never the call.
pub fn append_capped(path: &Path, line: &str, cap: u64) {
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let record = format!("{line}\n");
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => return,
        Ok(meta) if meta.len().saturating_add(record.len() as u64) > cap => {
            let mut rotated = path.as_os_str().to_owned();
            rotated.push(".1");
            // rename replaces whatever `.1` is (a link included), never
            // follows it.
            let _ = fs::rename(path, PathBuf::from(rotated));
        }
        _ => {}
    }
    let mut open = OpenOptions::new();
    open.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    if let Ok(mut f) = open.open(path) {
        let _ = f.write_all(record.as_bytes());
    }
}

/// Mach now in ns (the clock of `VideoFrame::host_time` on Apple). None
/// elsewhere.
#[cfg(target_os = "macos")]
pub fn mach_now_ns() -> Option<u64> {
    use std::sync::OnceLock;

    #[repr(C)]
    #[derive(Default)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }
    extern "C" {
        fn mach_absolute_time() -> u64;
        fn mach_timebase_info(info: *mut Timebase) -> i32;
    }
    static TIMEBASE: OnceLock<(u32, u32)> = OnceLock::new();
    let (numer, denom) = *TIMEBASE.get_or_init(|| {
        let mut info = Timebase::default();
        // SAFETY: `info` is a valid, writable mach_timebase_info_data_t.
        let kr = unsafe { mach_timebase_info(&mut info) };
        if kr == 0 && info.denom != 0 {
            (info.numer, info.denom)
        } else {
            (1, 1)
        }
    });
    // SAFETY: no arguments; reads the clock.
    Some(mach_ticks_to_ns(unsafe { mach_absolute_time() }, numer, denom))
}

#[cfg(not(target_os = "macos"))]
pub fn mach_now_ns() -> Option<u64> {
    None
}

/// mach ticks to ns with the timebase (`numer / denom`). A zero `denom`
/// counts ticks as ns.
pub fn mach_ticks_to_ns(ticks: u64, numer: u32, denom: u32) -> u64 {
    if denom == 0 {
        return ticks;
    }
    u64::try_from(u128::from(ticks) * u128::from(numer) / u128::from(denom)).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "self_view_timing_tests.rs"]
mod tests;
