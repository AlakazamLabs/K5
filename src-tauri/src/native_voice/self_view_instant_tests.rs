//! Instant self-view's pure rules: the grace, the kept layer, when frames
//! without a buffer end the native path, and the frames' presentation time.

use super::*;

#[test]
fn a_new_preview_keeps_the_frames_drawing_for_fifteen_frames_then_covers_them_once() {
    let mut g = PreviewGrace::default();
    assert_eq!(g.frame(), GraceStep::Draw, "no preview: the frames draw");
    g.start(4);
    let steps: Vec<GraceStep> = (0..GRACE_FRAMES + 3).map(|_| g.frame()).collect();
    let draws = steps.iter().filter(|s| **s == GraceStep::Draw).count();
    assert_eq!(draws as u32, GRACE_FRAMES - 1);
    assert_eq!(steps[(GRACE_FRAMES - 1) as usize], GraceStep::DrawThenCover(4), "the 15th frame draws, then covers");
    assert!(steps[GRACE_FRAMES as usize..].iter().all(|s| *s == GraceStep::Skip), "then the preview draws the picture");
    assert!(g.covers(4));
    assert!(g.skipping());
    assert!(!g.covers(3), "another generation's cover is stale");
}

#[test]
fn a_replace_or_a_removal_resets_the_grace() {
    let mut g = PreviewGrace::default();
    g.start(1);
    for _ in 0..5 {
        g.frame();
    }
    g.start(2);
    assert_eq!(g.state(), GraceState::Grace { generation: 2, left: GRACE_FRAMES }, "a new generation gets its own grace");
    assert!(!g.covers(1));
    g.stop();
    assert_eq!(g.state(), GraceState::Buffers);
    assert_eq!(g.frame(), GraceStep::Draw);
    assert!(!g.covers(2), "removed: a late cover changes nothing");
}

#[test]
fn a_closed_sinks_layer_is_kept_and_put_back_for_the_same_source() {
    let mut k: PreviewKeep<&str> = PreviewKeep::default();
    assert_eq!(k.take(7), Take { reuse: None, release: None }, "nothing kept: make one");
    assert_eq!(k.keep(7, "layer-7"), None);
    assert_eq!(k.take(7), Take { reuse: Some("layer-7"), release: None }, "the same source: no new layer");
    assert_eq!(k.kept_generation(), None, "taken");
}

#[test]
fn another_source_or_its_own_going_releases_the_kept_layer() {
    let mut k: PreviewKeep<&str> = PreviewKeep::default();
    k.keep(7, "layer-7");
    assert_eq!(k.take(8), Take { reuse: None, release: Some("layer-7") }, "a flip or a reopen makes a new one");

    k.keep(8, "layer-8");
    assert_eq!(k.gone(9), None, "another source's Gone leaves it");
    assert_eq!(k.gone(8), Some("layer-8"));
    assert_eq!(k.kept_generation(), None);

    k.keep(9, "layer-9");
    assert_eq!(k.keep(10, "layer-10"), Some("layer-9"), "keeping another hands the older back");
}

#[test]
fn camera_off_and_the_end_of_the_call_release_the_kept_layer() {
    let mut k: PreviewKeep<&str> = PreviewKeep::default();
    k.keep(3, "layer-3");
    assert_eq!(k.release(), Some("layer-3"));
    assert_eq!(k.release(), None, "released once");
    assert_eq!(k.take(3), Take { reuse: None, release: None });
}

#[test]
fn frames_without_a_buffer_end_the_native_path_unless_a_preview_stands_in() {
    assert!(no_buffer_fails(false, false));
    assert!(no_buffer_fails(false, true), "off: exactly as 0.47.6");
    assert!(no_buffer_fails(true, false), "on, but no preview: the page keeps its own");
    assert!(!no_buffer_fails(true, true));
}

#[test]
fn the_frames_take_the_host_clock_only_with_instant_on_and_a_sample_time() {
    assert_eq!(sample_time(true, Some(5_000_000_000), 1_000_000), SampleTime { value: 5_000_000_000, timescale: 1_000_000_000 });
    assert_eq!(sample_time(true, None, 1_000_000), SampleTime { value: 90_000, timescale: 90_000 }, "no sample time: as before");
    assert_eq!(sample_time(false, Some(5_000_000_000), 1_000_000), SampleTime { value: 90_000, timescale: 90_000 }, "off: as before");
    assert_eq!(sample_time(true, Some(u64::MAX), 0).value, i64::MAX);
}

#[test]
fn a_plane_copies_row_by_row_across_strides_and_refuses_a_short_side() {
    // 3 rows of 2 bytes, the source with a stride of 4 after a 1-byte offset.
    let src = [9, 1, 2, 0, 0, 3, 4, 0, 0, 5, 6, 0, 0];
    let mut dst = [0u8; 9];
    assert!(copy_plane(&src, 1, 4, &mut dst, 3, 2, 3));
    assert_eq!(dst, [1, 2, 0, 3, 4, 0, 5, 6, 0]);

    let mut short = [0u8; 7];
    assert!(!copy_plane(&src, 1, 4, &mut short, 3, 2, 3), "a destination too short copies nothing");
    assert_eq!(short, [0u8; 7]);
    let mut dst = [0u8; 9];
    assert!(!copy_plane(&src[..9], 1, 4, &mut dst, 3, 2, 3), "a source too short copies nothing");
    assert!(!copy_plane(&src, 1, 1, &mut dst, 3, 2, 3), "a stride shorter than its row");
    assert!(copy_plane(&src, 0, 4, &mut dst, 3, 2, 0), "no rows: nothing to do");
}

#[test]
fn only_a_close_right_before_the_removal_keeps_the_layer() {
    let mut k = KeepNext::default();
    assert!(!k.take(), "nothing closed: release");
    k.sink_closed(true, true);
    assert!(k.take(), "our sink closed with a layer up: keep it");
    assert!(!k.take(), "once");
    k.sink_closed(true, false);
    assert!(!k.take(), "Instant self-view off: release");
    k.sink_closed(false, true);
    assert!(!k.take(), "no layer up or offered");
    // A new sink, an offer, a Gone or a reconcile that removed nothing came
    // first: the next removal isn't the close's.
    k.sink_closed(true, true);
    k.reset();
    assert!(!k.take(), "a stale close never keeps a dead layer");
}

#[test]
fn while_in_grace_the_frames_are_needed() {
    let mut g = PreviewGrace::default();
    assert!(!g.skipping());
    g.start(1);
    assert!(!g.skipping(), "in grace: the frames still draw");
}
