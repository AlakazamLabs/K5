//! Your picture in your own call tile: where the view goes, its holes, its
//! layer space, its place among the webview's siblings, and the rect's
//! one-slot mailbox.

use super::*;

fn frame(x: f64, y: f64, w: f64, h: f64) -> TileFrame {
    TileFrame { visible: true, x, y, w, h, radius: 12.0, holes: vec![], scale: 2.0 }
}

fn area(holes: &[Hole]) -> f64 {
    holes.iter().map(|h| h.w * h.h).sum()
}

fn overlaps(a: &Hole, b: &Hole) -> bool {
    a.rect().intersect(&b.rect()).is_some()
}

#[test]
fn the_view_goes_at_the_tile_inside_the_webview_with_its_radius_capped() {
    let p = placement(&frame(10.0, 20.0, 300.0, 169.0), (1200.0, 800.0)).expect("placed");
    assert_eq!(p.rect, Rect { x: 10.0, y: 20.0, w: 300.0, h: 169.0 });
    assert_eq!(p.radius, 12.0);
    assert_eq!(p.scale, 2.0);

    let mut f = frame(1100.0, -50.0, 300.0, 169.0);
    f.radius = 500.0;
    let p = placement(&f, (1200.0, 800.0)).expect("partly on the webview");
    assert_eq!(p.rect, Rect { x: 1100.0, y: 0.0, w: 100.0, h: 119.0 }, "clipped to the webview");
    assert_eq!(p.radius, 50.0, "at most half the short side");
}

#[test]
fn hidden_empty_or_off_the_webview_places_nothing() {
    let mut f = frame(10.0, 20.0, 300.0, 169.0);
    f.visible = false;
    assert_eq!(placement(&f, (1200.0, 800.0)), None);
    assert_eq!(placement(&frame(10.0, 20.0, 0.0, 169.0), (1200.0, 800.0)), None);
    assert_eq!(placement(&frame(1300.0, 20.0, 300.0, 169.0), (1200.0, 800.0)), None);
    assert_eq!(placement(&frame(f64::NAN, 20.0, 300.0, 169.0), (1200.0, 800.0)), None);
    assert_eq!(placement(&frame(10.0, 20.0, f64::INFINITY, 169.0), (1200.0, 800.0)), None);
    let mut f = frame(10.0, 20.0, 300.0, 169.0);
    f.holes = vec![Hole { x: f64::NAN, y: 0.0, w: 10.0, h: 10.0, radius: 0.0 }];
    assert!(placement(&f, (1200.0, 800.0)).expect("placed").holes.is_empty(), "a hole that isn't a number is dropped");
}

#[test]
fn holes_are_inside_the_tile_from_its_top_left_and_a_clipped_one_is_square() {
    let mut f = frame(100.0, 100.0, 300.0, 169.0);
    f.holes = vec![
        Hole { x: 106.0, y: 247.0, w: 80.0, h: 16.0, radius: 8.0 },
        // Half off the tile's right edge.
        Hole { x: 350.0, y: 110.0, w: 100.0, h: 40.0, radius: 6.0 },
        // Nowhere near it.
        Hole { x: 900.0, y: 600.0, w: 50.0, h: 50.0, radius: 0.0 },
    ];
    let p = placement(&f, (1200.0, 800.0)).expect("placed");
    assert_eq!(
        p.holes,
        vec![Hole { x: 6.0, y: 147.0, w: 80.0, h: 16.0, radius: 8.0 }, Hole { x: 250.0, y: 10.0, w: 50.0, h: 40.0, radius: 0.0 }]
    );
}

#[test]
fn overlapping_holes_become_disjoint_and_cover_the_same_area() {
    // A popover over the name chip: an even-odd mask would draw the picture
    // back over where they overlap.
    let chip = Hole { x: 6.0, y: 140.0, w: 80.0, h: 16.0, radius: 8.0 };
    let popover = Hole { x: 50.0, y: 100.0, w: 100.0, h: 60.0, radius: 10.0 };
    let out = disjoint(&[chip, popover]);
    assert_eq!(out[0], chip, "the first stays whole, its radius kept");
    for (i, a) in out.iter().enumerate() {
        for b in &out[i + 1..] {
            assert!(!overlaps(a, b), "{a:?} overlaps {b:?}");
        }
    }
    let union = chip.w * chip.h + popover.w * popover.h - 36.0 * 16.0;
    assert!((area(&out) - union).abs() < 1e-9, "{} vs {union}", area(&out));
    assert!(out[1..].iter().all(|h| h.radius == 0.0), "the split one's pieces are square");
    // Holes that don't touch both stay whole.
    let far = Hole { x: 200.0, y: 10.0, w: 20.0, h: 20.0, radius: 4.0 };
    assert_eq!(disjoint(&[chip, far]), vec![chip, far]);
}

#[test]
fn a_hole_inside_another_disappears_and_a_rect_minus_itself_is_nothing() {
    let big = Hole { x: 0.0, y: 0.0, w: 100.0, h: 100.0, radius: 0.0 };
    let small = Hole { x: 10.0, y: 10.0, w: 10.0, h: 10.0, radius: 2.0 };
    assert_eq!(disjoint(&[big, small]), vec![big]);
    assert!(subtract(&big.rect(), &big.rect()).is_empty());
    assert_eq!(subtract(&big.rect(), &Rect { x: 200.0, y: 0.0, w: 5.0, h: 5.0 }), vec![big.rect()]);
}

#[test]
fn too_many_holes_are_dropped() {
    let mut f = frame(0.0, 0.0, 1000.0, 1000.0);
    f.holes = (0..MAX_HOLES + 10).map(|i| Hole { x: (i * 20) as f64 % 900.0, y: (i / 45 * 30) as f64, w: 10.0, h: 10.0, radius: 0.0 }).collect();
    assert_eq!(placement(&f, (1000.0, 1000.0)).expect("placed").holes.len(), MAX_HOLES);
}

#[test]
fn a_rect_from_the_top_left_flips_into_layer_space() {
    assert_eq!(to_layer(&Rect { x: 6.0, y: 147.0, w: 80.0, h: 16.0 }, 169.0), Rect { x: 6.0, y: 6.0, w: 80.0, h: 16.0 });
}

#[test]
fn the_view_moves_only_when_it_is_not_just_above_the_webview() {
    assert!(!needs_restack(Some(2), Some(3)));
    assert!(needs_restack(Some(2), Some(5)), "something came between");
    assert!(needs_restack(Some(3), Some(2)), "below it");
    assert!(needs_restack(Some(0), None), "not there yet");
    assert!(needs_restack(None, Some(1)));
}

#[test]
fn the_mailbox_keeps_each_windows_newest_and_asks_for_one_closure_at_a_time() {
    let m: Latest<u32> = Latest::new();
    assert!(m.put("main", 1), "the first put posts");
    assert!(!m.put("main", 2), "one is already on its way");
    // The call's own window, a moment later: main's newest stays.
    assert!(!m.put("call", 10));
    assert!(!m.put("main", 3));
    assert_eq!(m.take_all(), vec![("main".to_string(), 3), ("call".to_string(), 10)]);
    assert!(m.take_all().is_empty());
    assert!(m.put("call", 11), "after a take, a put posts again");
}

#[test]
fn the_scale_stays_in_a_sane_range() {
    let mut f = frame(0.0, 0.0, 10.0, 10.0);
    f.scale = 0.01;
    assert_eq!(placement(&f, (100.0, 100.0)).expect("placed").scale, 0.5);
    f.scale = 100.0;
    assert_eq!(placement(&f, (100.0, 100.0)).expect("placed").scale, 8.0);
    f.scale = f64::NAN;
    assert_eq!(placement(&f, (100.0, 100.0)).expect("placed").scale, 1.0);
}

#[test]
fn the_page_sends_numbers_only() {
    let ok: TileFrame = serde_json::from_value(serde_json::json!({
        "visible": true, "x": 1, "y": 2, "w": 3, "h": 4, "radius": 5, "scale": 2,
        "holes": [{ "x": 1, "y": 1, "w": 1, "h": 1, "radius": 1 }]
    }))
    .expect("a frame");
    assert_eq!(ok.holes.len(), 1);
    let hidden: TileFrame = serde_json::from_value(serde_json::json!({ "visible": false })).expect("hidden");
    assert!(!hidden.visible);
    assert!(serde_json::from_value::<TileFrame>(serde_json::json!({ "visible": true, "label": "x" })).is_err());
    assert!(serde_json::from_value::<TileFrame>(serde_json::json!({ "visible": true, "holes": [{ "x": 1, "y": 1, "w": 1, "h": 1, "kind": "menu" }] })).is_err());
}
