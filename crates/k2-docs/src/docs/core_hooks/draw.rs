//! A core's picture, drawn in the `k2-export` worker (its `draw` job), never
//! in the daemon: a drawing's memory and time are the worker's, and the
//! worker is ended when either runs out ([`MEMORY_BYTES`], [`WALL`]). Which
//! program runs is the export worker's ([`export_worker::binary`]); without
//! one a picture is refused, never drawn here.
//!
//! One picture is drawn at a time and [`QUEUE`] wait, each at most
//! [`MAX_WAIT`]; past either the answer is [`HookError::Busy`]. The line is its own, beside the exports' slots.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::Value;

use k2_core::log_debug;
use k2_core::turns::{Turn, Turns};
use k2_export::host::{self, Input, RunError, Spawn};
use k2_export::proto::{DrawAsk, Header, Limits};

use super::super::export_worker;
use super::{HookError, RenderFormat, RenderOpts, Rendered};

/// One picture's memory: enough for a drawing of plain lines at the largest
/// size a live doc has.
pub const MEMORY_BYTES: u64 = 1536 << 20;
/// One picture's time.
pub const WALL: Duration = Duration::from_secs(60);
/// Pictures waiting for the one being drawn.
pub const QUEUE: usize = 4;
/// The longest one waits, well within what `k5 doc view` waits for an answer.
pub const MAX_WAIT: Duration = Duration::from_secs(60);

static LINE: Turns = Turns::new(1, QUEUE);

/// The program that draws, found, and the turn to draw. Taken before the
/// drawing is read, so the ones waiting hold no drawing in memory.
pub struct Ready {
    bin: PathBuf,
    _turn: Turn<'static>,
}

/// Wait for the turn to draw. Without the program that draws nobody waits.
pub fn ready() -> Result<Ready, HookError> {
    ready_in(&LINE)
}

fn ready_in(line: &'static Turns) -> Result<Ready, HookError> {
    let bin = worker().map_err(|why| missing(&why))?;
    let turn = line.take(1, MAX_WAIT).ok_or(HookError::Busy)?;
    Ok(Ready { bin, _turn: turn })
}

/// The limits of one picture of a `size`-byte drawing.
fn limits(size: u64, max_bytes: usize) -> Limits {
    Limits {
        max_input_bytes: size,
        max_output_bytes: max_bytes as u64,
        max_pixels: u64::from(super::MAX_PX) * u64::from(super::MAX_PX),
        max_pages: 1,
        max_wall_ms: WALL.as_millis() as u64,
        memory_bytes: MEMORY_BYTES,
    }
}

/// `pack`'s picture of `doc` as `opts` asks, at most `max_bytes`, in the turn
/// `ready` holds.
pub fn draw(ready: &Ready, pack: &str, doc: &[u8], opts: &RenderOpts, max_bytes: usize) -> Result<Rendered, HookError> {
    draw_within(ready.bin.clone(), pack, doc, opts, limits(doc.len() as u64, max_bytes))
}

/// A picture's own folder, gone with it however the picture ends.
struct JobDir(PathBuf);

impl Drop for JobDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn missing(why: &str) -> HookError {
    log_debug!("[docs] WARN: no picture drawn: {why}");
    HookError::NoWorker
}

fn draw_within(bin: PathBuf, pack: &str, doc: &[u8], opts: &RenderOpts, limits: Limits) -> Result<Rendered, HookError> {
    let id = format!("draw-{}", uuid::Uuid::new_v4().simple());
    let cwd = JobDir(export_worker::jobs_root().join(&id));
    std::fs::create_dir_all(&cwd.0).map_err(|e| {
        log_debug!("[docs] WARN: no folder to draw in: {e}");
        HookError::Failed
    })?;
    let size = doc.len() as u64;
    let header = Header::Draw {
        job: id,
        pack: pack.to_string(),
        limits,
        ask: DrawAsk {
            svg: opts.format == RenderFormat::Svg,
            region: opts.region.clone(),
            layers: opts.layers.clone(),
            max_px: opts.max_px,
            version: opts.version,
        },
        size,
    };
    let mut input = doc;
    let mut out = Vec::new();
    let res = host::run_input(
        &Spawn { bin, cwd: cwd.0.clone() },
        &header,
        Some(Input::Reader(&mut input, size)),
        export_worker::bounds(&limits),
        &AtomicBool::new(false),
        &|_, _| {},
        &mut out,
    );
    match res {
        Ok(done) => match done.report.get("refused") {
            Some(r) => Err(refused(r)),
            None if opts.format == RenderFormat::Png => Ok(Rendered::Png(out)),
            None => String::from_utf8(out)
                .map(Rendered::Svg)
                .map_err(|_| HookError::Unreadable { message: "the core's SVG isn't UTF-8".into() }),
        },
        Err(f) => {
            if !f.stderr.trim().is_empty() {
                log_debug!("[docs] draw worker stderr: {}", f.stderr.trim());
            }
            Err(ended(f.error))
        }
    }
}

/// The program that draws. The unit tests build it for themselves.
fn worker() -> Result<PathBuf, String> {
    #[cfg(test)]
    return Ok(k2_core::test_env::built_workspace_bin("k2-export", export_worker::BINARY_NAME));
    #[cfg(not(test))]
    export_worker::binary()
}

/// The pack's own refusal, as the worker reports it.
fn refused(r: &Value) -> HookError {
    let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    match s("kind").as_str() {
        "bad" => HookError::Bad { code: s("code"), message: s("message") },
        "unsupported" => HookError::UnsupportedFile { message: s("message") },
        _ => HookError::Unreadable { message: s("message") },
    }
}

/// How the worker ended, for the caller.
fn ended(e: RunError) -> HookError {
    match e {
        RunError::Limit("output bytes") => HookError::Stopped { limit: "size" },
        RunError::Limit("time") => HookError::Stopped { limit: "time" },
        RunError::Limit(_) => HookError::Stopped { limit: "memory" },
        // The worker's allocator says so itself before it ends.
        RunError::Kit(v) if v["details"]["limit"] == "memory" => HookError::Stopped { limit: "memory" },
        RunError::Spawn(m) => missing(&m),
        other => {
            log_debug!("[docs] WARN: the draw worker failed: {other:?}");
            HookError::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::cad::CAD;
    use super::super::{CoreHooks, EmptyDocOpts, MAX_RENDER_BYTES};
    use super::*;

    fn drawing() -> Vec<u8> {
        CAD.empty_doc(&EmptyDocOpts { ext: "dxf".into(), name: "a.dxf".into(), options: Default::default() }).expect("a drawing")
    }

    /// `drawing` with 20,000 lines: its picture takes longer than the host
    /// lets pass between two looks at a worker's time.
    fn long_drawing() -> Vec<u8> {
        let mut s = String::from_utf8(drawing()).expect("DXF text");
        let at = s.find("ENTITIES").expect("ENTITIES");
        let at = at + s[at..].find('\n').expect("the section's line ends") + 1;
        let lines: String = (0..20_000)
            .map(|i| {
                format!("0\nLINE\n5\n{:X}\n100\nAcDbEntity\n8\n0\n100\nAcDbLine\n10\n{i}\n20\n0\n30\n0\n11\n0\n21\n{i}\n31\n0\n", 0x10_0000 + i)
            })
            .collect();
        s.insert_str(at, &lines);
        s.into_bytes()
    }

    fn within(pack: &str, doc: &[u8], opts: &RenderOpts, limits: Limits) -> Result<Rendered, HookError> {
        draw_within(worker().expect("the worker builds"), pack, doc, opts, limits)
    }

    fn png() -> RenderOpts {
        RenderOpts { format: RenderFormat::Png, region: None, layers: vec![], max_px: 400, version: 1 }
    }

    #[test]
    fn a_picture_over_its_memory_or_time_is_stopped_and_the_next_one_draws() {
        let doc = drawing();
        let l = limits(doc.len() as u64, MAX_RENDER_BYTES);
        let small = Limits { memory_bytes: 64 << 10, ..l };
        assert_eq!(within("dxf", &doc, &png(), small), Err(HookError::Stopped { limit: "memory" }));
        let long = long_drawing();
        let short = Limits { max_wall_ms: 1, ..limits(long.len() as u64, MAX_RENDER_BYTES) };
        assert_eq!(within("dxf", &long, &png(), short), Err(HookError::Stopped { limit: "time" }));
        assert!(matches!(within("dxf", &doc, &png(), l), Ok(Rendered::Png(_))), "the first drawing within its limits");
    }

    /// The turn is held from before the drawing is read until its picture is
    /// done: the next one waits for it.
    #[test]
    fn a_picture_waits_for_the_one_before_it() {
        // A line of its own: other tests draw through the daemon's.
        static OWN: Turns = Turns::new(1, QUEUE);
        let first = ready_in(&OWN).expect("a turn");
        let (tx, rx) = std::sync::mpsc::channel();
        let next = std::thread::spawn(move || tx.send(ready_in(&OWN).map(drop)));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "the next one waits");
        let doc = drawing();
        assert!(matches!(draw(&first, "dxf", &doc, &png(), MAX_RENDER_BYTES), Ok(Rendered::Png(_))), "the first one draws");
        drop(first);
        assert_eq!(rx.recv_timeout(MAX_WAIT * 2).expect("its turn comes"), Ok(()));
        next.join().expect("the next one").expect("sent");
    }

    #[test]
    fn a_pack_the_worker_doesn_t_draw_is_a_failure_not_a_picture() {
        let doc = drawing();
        assert_eq!(within("nope", &doc, &png(), limits(doc.len() as u64, MAX_RENDER_BYTES)), Err(HookError::Failed));
    }
}
