//! Painting a layer cut to its content on a large canvas: it grows where
//! the brush goes (not to the canvas), the display neither scans nor
//! reduces it whole every frame, and it shrinks back after Clear.

use super::*;
use crate::document::TEST_CONTENT_SCANNED;
use egui_kittest::Harness;
use image::{Rgba, RgbaImage};

type H = Harness<'static, AtelierApp>;

/// A `w` × `h` white document with an empty layer on top, at 100 %.
fn app(w: u32, h: u32) -> H {
    i18n::set_lang(Lang::En);
    let mut harness = Harness::builder()
        .with_size([1400.0, 900.0])
        .build_eframe(move |cc| {
            let mut app = AtelierApp::new(cc, None);
            let mut doc = Document::new(RgbaImage::from_pixel(w, h, Rgba([255; 4])), None);
            doc.add_layer("paint".into(), RgbaImage::new(0, 0), (0, 0));
            app.doc = Some(doc);
            app
        });
    let app = harness.state_mut();
    (app.zoom, app.pan, app.fit_pending) = (1.0, Vec2::ZERO, None);
    app.set_tool(Tool::Brush);
    app.brush_size = 20.0;
    harness.run_steps(3);
    harness
}

fn doc(h: &H) -> &Document {
    h.state().doc.as_ref().unwrap()
}

fn screen(h: &H, x: f32, y: f32) -> Pos2 {
    h.state().last_view.unwrap().to_screen(pos2(x, y))
}

fn button(h: &mut H, at: Pos2, pressed: bool) {
    h.event(egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
}

/// Presses at the first point and moves through the others, a frame each,
/// running `each` after every frame; not released.
fn press_through(h: &mut H, path: &[(f32, f32)], mut each: impl FnMut(&mut H)) {
    let start = screen(h, path[0].0, path[0].1);
    h.hover_at(start);
    h.run_steps(1);
    button(h, start, true);
    h.run_steps(1);
    each(h);
    for &(x, y) in &path[1..] {
        h.hover_at(screen(h, x, y));
        h.run_steps(1);
        each(h);
    }
}

fn release(h: &mut H, (x, y): (f32, f32)) {
    let at = screen(h, x, y);
    button(h, at, false);
    h.run_steps(2);
}

/// A dab on an empty layer of a 24 MP canvas: the layer and the stroke's
/// copy of it take the dab's surroundings, not the canvas twice.
#[test]
fn a_dab_on_an_empty_layer_grows_it_around_the_dab() {
    let mut h = app(6000, 4000);
    let mut most = 0u64;
    press_through(&mut h, &[(3000.0, 2000.0), (3020.0, 2015.0)], |h| {
        let a = h.state();
        let (w, hh) = doc(h).active_layer().size();
        let base = a.stroke.as_ref().map_or((0, 0), |s| s.base().dimensions());
        assert_eq!(base, (w, hh), "the stroke follows the layer");
        most = most.max(u64::from(w) * u64::from(hh));
    });
    assert!(most > 0 && most <= 700 * 700, "{most} pixels while painting");
    release(&mut h, (3020.0, 2015.0));
    let r = doc(&h).active_layer().rect();
    assert!(r.w <= 60 && r.h <= 60, "cut to the dab: {r:?}");
    assert_eq!(doc(&h).active_layer().pixel_at(3010, 2007).unwrap()[3], 255);
}

/// A stroke going left, up and far right of where the layer was: it grows
/// each way, and paints the same pixels as on a layer the canvas's size.
#[test]
fn a_stroke_paints_the_same_as_on_a_layer_the_canvas_size() {
    let path = [
        (900.0, 700.0),
        (600.0, 500.0),
        (300.0, 100.0),
        (5.0, 3.0),
        (700.0, 300.0),
        (1500.0, 900.0),
        (1795.0, 1195.0),
    ];
    let stroke = |h: &mut H| {
        press_through(h, &path, |_| {});
        release(h, (1795.0, 1195.0));
    };
    let fitted = || {
        let mut h = app(1800, 1200);
        h.state_mut().run(Action::Fit);
        h.run_steps(3);
        h
    };
    let mut grown = fitted();
    stroke(&mut grown);
    // The same over a layer as large as the canvas (a pixel in a corner).
    let mut whole = fitted();
    {
        let d = whole.state_mut().doc.as_mut().unwrap();
        let mut image = RgbaImage::new(1800, 1200);
        image.put_pixel(1799, 0, Rgba([0, 0, 255, 255]));
        d.active_layer_mut().replace_pixels(image);
    }
    stroke(&mut whole);
    let (a, b) = (doc(&grown).active_layer(), doc(&whole).active_layer());
    let mut painted = 0;
    for y in 0..1200 {
        for x in 0..1799 {
            let (p, q) = (a.pixel_at(x, y), b.pixel_at(x, y));
            let (p, q) = (p.unwrap_or([0; 4]), q.unwrap_or([0; 4]));
            // Dab centers in the layer's own coordinates: a rounding apart.
            let near = (0..4).all(|c| p[c].abs_diff(q[c]) <= 2);
            assert!(near, "({x}, {y}): {p:?} {q:?}");
            painted += usize::from(p[3] > 0);
        }
    }
    assert!(painted > 20_000, "{painted} pixels painted");
}

/// While a stroke goes on, no frame reads the whole layer to find its
/// content (none has a Gradient Overlay), and at its end what is read is
/// about the layer, not the canvas.
#[test]
fn stroke_frames_do_not_scan_the_layer() {
    let mut h = app(6000, 4000);
    let path: Vec<(f32, f32)> = (0..20).map(|i| (2850.0 + 15.0 * i as f32, 2000.0)).collect();
    TEST_CONTENT_SCANNED.set(0);
    press_through(&mut h, &path, |_| {});
    assert_eq!(TEST_CONTENT_SCANNED.get(), 0, "pixels read during the stroke");
    assert!(doc(&h).active_layer().size().0 > 0, "painted");
    release(&mut h, *path.last().unwrap());
    let scanned = TEST_CONTENT_SCANNED.get();
    assert!(scanned <= 1_000_000, "{scanned} pixels read at its end");
}

/// Select All and Clear on a full layer: it keeps nothing, not an empty
/// frame of the canvas.
#[test]
fn clear_cuts_the_layer_to_what_is_left() {
    let mut h = app(2000, 1500);
    {
        let d = h.state_mut().doc.as_mut().unwrap();
        d.active_layer_mut()
            .replace_pixels(RgbaImage::from_pixel(2000, 1500, Rgba([9, 9, 9, 255])));
    }
    h.state_mut().run(Action::SelectAll);
    h.run_steps(1);
    h.state_mut().run(Action::ClearSelection);
    h.run_steps(2);
    assert_eq!(doc(&h).active_layer().size(), (0, 0));
    // Undone: whole again.
    h.state_mut().run(Action::Undo);
    h.run_steps(2);
    assert_eq!(doc(&h).active_layer().size(), (2000, 1500));
}

/// The reductions a plan makes count in the frame's budget: after a whole
/// large layer changed, when they took it all, the frame composites a
/// batch, not a budget more.
#[test]
fn the_frame_budget_counts_the_reductions() {
    let mut h = app(6000, 4000);
    h.state_mut().run(Action::Fit);
    for _ in 0..30 {
        h.run_steps(1);
    }
    super::render::TEST_TILE_BUDGET.set(Some(std::time::Duration::from_millis(10)));
    super::render::TEST_THREADS.set(Some(1));
    super::render::TEST_PLAN_TIME.set(std::time::Duration::from_millis(15));
    // The background changes whole: no hint, its reduction made again.
    h.state_mut().doc.as_mut().unwrap().layers[0]
        .pixels_mut()
        .put_pixel(10, 10, Rgba([0, 0, 0, 255]));
    h.run_steps(1);
    let batches = super::render::TEST_BATCHES.get();
    super::render::TEST_TILE_BUDGET.set(None);
    super::render::TEST_THREADS.set(None);
    super::render::TEST_PLAN_TIME.set(std::time::Duration::ZERO);
    assert_eq!(batches, 1, "batches after the plan took the budget");
}
