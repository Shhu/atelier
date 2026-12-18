//! Offset Path, Outline Stroke, Transform Each, the repeats and blends
//! driven through the app: their shortcuts and menus, the dialogs'
//! preview (undone on Cancel), one history step each.

use super::vector_ops::{Command, Dialog};
use super::*;
use crate::vector::copies::Each;
use crate::vector::{Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};
use egui_kittest::Harness;

/// A 240 × 160 white document with two shape layers (a red square, a
/// blue one), both selected.
fn app() -> Harness<'static, AtelierApp> {
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            let mut doc = Document::new(
                image::RgbaImage::from_pixel(240, 160, image::Rgba([255; 4])),
                None,
            );
            for (x, color) in [(20.0, [220, 0, 0]), (150.0, [0, 0, 220])] {
                let live = Live::new(
                    ShapeKind::Rectangle,
                    Bounds::of(pt(x, 40.0), pt(x + 40.0, 80.0)),
                );
                let stroke = ShapeStroke {
                    paint: Paint::Color([0, 0, 0]),
                    width: 4.0,
                    ..Default::default()
                };
                doc.add_shape_layer(
                    "Rect".into(),
                    "Rect",
                    Shape::live(live, Paint::Color(color), stroke),
                );
            }
            app.layer_set = doc.layers[1..].iter().map(|l| l.id).collect();
            app.doc = Some(doc);
            app
        });
    let app = h.state_mut();
    (app.zoom, app.pan, app.fit_pending) = (1.0, Vec2::ZERO, None);
    h.run_steps(3);
    h
}

fn doc<'a>(h: &'a Harness<'static, AtelierApp>) -> &'a Document {
    h.state().doc.as_ref().expect("a document")
}

fn shape_box(h: &Harness<'static, AtelierApp>, i: usize) -> Bounds {
    doc(h)
        .shape_in_canvas(i)
        .expect("a shape")
        .path
        .bounds()
        .expect("a path")
}

/// Steps of the history.
fn steps_of(h: &Harness<'static, AtelierApp>) -> usize {
    doc(h).history().1
}

fn press(h: &mut Harness<'static, AtelierApp>, m: Modifiers, key: Key) {
    h.key_press_modifiers(m, key);
    h.run_steps(3);
    settle(h);
}

/// Frames until the computation under way is done and shown.
pub(super) fn settle(h: &mut Harness<'static, AtelierApp>) {
    for _ in 0..5000 {
        h.step();
        if h.state().vop_settled() {
            h.run_steps(2);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the vector operation never ended");
}

fn ctrl_alt_shift() -> Modifiers {
    Modifiers::COMMAND
        .plus(Modifiers::ALT)
        .plus(Modifiers::SHIFT)
}

#[test]
fn transform_each_previews_cancels_and_applies_in_one_step() {
    let mut h = app();
    let before = (shape_box(&h, 1), shape_box(&h, 2));
    let steps = steps_of(&h);
    // Alt+Shift+Ctrl+D: the dialog.
    press(&mut h, ctrl_alt_shift(), Key::D);
    let Some(Dialog::Each(_, seed)) = h.state().vop.dialog else {
        panic!("Transform Each is open");
    };
    // A half turn about each center, a move: previewed in the document.
    let e = Each {
        scale: [50.0, 50.0],
        moved: [0.0, 10.0],
        ..Default::default()
    };
    h.state_mut().vop.dialog = Some(Dialog::Each(e, seed));
    settle(&mut h);
    let b = shape_box(&h, 1);
    assert!(
        (b.width() - 20.0).abs() < 0.01 && (b.center().y - 70.0).abs() < 0.01,
        "{b:?}"
    );
    assert!((shape_box(&h, 2).center().x - 170.0).abs() < 0.01);
    // Esc: as it was, no step.
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert!(h.state().vop.dialog.is_none());
    assert_eq!((shape_box(&h, 1), shape_box(&h, 2)), before);
    assert_eq!(steps_of(&h), steps);
    // Again, Enter: one step, undone at once.
    press(&mut h, ctrl_alt_shift(), Key::D);
    let Some(Dialog::Each(..)) = h.state().vop.dialog else {
        panic!("Transform Each is open again");
    };
    // The last settings come back.
    h.state_mut().vop.dialog = Some(Dialog::Each(e, seed));
    h.run_steps(2);
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert!(h.state().vop.dialog.is_none());
    assert_eq!(steps_of(&h), steps + 1);
    assert!((shape_box(&h, 1).width() - 20.0).abs() < 0.01);
    // Without Copy: the shapes are transformed, no copy is made (it said
    // "2 copies made").
    let what = t!("vop-each-title");
    assert_eq!(h.state().status, t!("vop-status-transformed", what = what.as_str(), count = 2));
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!((shape_box(&h, 1), shape_box(&h, 2)), before);
}

#[test]
fn make_blend_with_its_shortcut_groups_the_steps() {
    let mut h = app();
    h.state_mut().vop.dialog = None;
    let steps = steps_of(&h);
    // Specified Steps (5) set in Blend Options: only the options, as in
    // the vector apps (ux M6: Enter made a blend of 220 steps).
    h.state_mut().run(Action::VectorOps(Command::BlendOptions));
    h.run_steps(2);
    let Some(Dialog::Blend(mut b)) = h.state().vop.dialog else {
        panic!("Blend Options is open");
    };
    b.spacing = super::vector_ops::SpacingKind::Steps;
    b.steps = 5;
    h.state_mut().vop.dialog = Some(Dialog::Blend(b));
    h.run_steps(3);
    // Nothing previewed, nothing made.
    assert_eq!(doc(&h).layers.len(), 3);
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert!(h.state().vop.dialog.is_none());
    assert_eq!(doc(&h).layers.len(), 3);
    assert_eq!(steps_of(&h), steps);
    // Alt+Ctrl+B: made with the options.
    press(&mut h, Modifiers::COMMAND.plus(Modifiers::ALT), Key::B);
    let d = doc(&h);
    assert_eq!(d.layers.len(), 9);
    assert!(d.layers[8].is_group() && d.active == 8);
    assert_eq!(steps_of(&h), steps + 1);
    let mid = d.shape_in_canvas(4).unwrap();
    assert_eq!(mid.fill, Paint::Color([110, 0, 110]));
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(doc(&h).layers.len(), 3);
}

#[test]
fn the_menus_run_offset_path_outline_stroke_and_repeats() {
    let mut h = app();
    // Only the red square selected.
    let red = doc(&h).layers[1].id;
    h.state_mut().layer_set = vec![red];
    h.state_mut().doc.as_mut().unwrap().active = 1;
    h.run_steps(2);
    let menus = h.state().menus();
    let layer = &menus
        .iter()
        .find(|(name, _)| *name == t!("menu-layer"))
        .unwrap()
        .1;
    let has = |label: String| {
        layer
            .iter()
            .any(|e| matches!(e, MenuEntry::Submenu(name, _) if *name == label))
    };
    assert!(has(t!("shp-menu-path")) && has(t!("vop-menu-repeat")) && has(t!("vop-menu-blend")));
    // Offset Path… with its defaults (10 px): below the square.
    h.state_mut().run(Action::VectorOps(Command::OffsetPath));
    settle(&mut h);
    assert_eq!(doc(&h).layers.len(), 4, "previewed");
    press(&mut h, Modifiers::NONE, Key::Enter);
    let b = shape_box(&h, 1);
    assert!(
        (b.min.x - 10.0).abs() < 0.01 && (b.max.y - 90.0).abs() < 0.01,
        "{b:?}"
    );
    assert_eq!(doc(&h).layers[2].id, red);
    // Outline Stroke: the square's fill and stroke in a group.
    h.state_mut().layer_set = vec![red];
    h.state_mut().doc.as_mut().unwrap().active = 2;
    h.state_mut().run(Action::VectorOps(Command::OutlineStroke));
    settle(&mut h);
    let d = doc(&h);
    assert_eq!(d.layers.len(), 6);
    assert!(d.layers[4].is_group());
    assert!(h.state().status.contains('1'));
    // Mirror: the blue square reflected beside it, both grouped.
    let blue = doc(&h).layers[5].id;
    h.state_mut().layer_set = vec![blue];
    h.state_mut().doc.as_mut().unwrap().active = 5;
    h.state_mut().run(Action::VectorOps(Command::Mirror));
    settle(&mut h);
    press(&mut h, Modifiers::NONE, Key::Enter);
    let d = doc(&h);
    assert_eq!(d.layers.len(), 8);
    assert!(d.layers[7].is_group());
    let b = shape_box(&h, 6);
    assert!((b.min.x - 190.0).abs() < 0.01, "{b:?}");
    // Nothing selected that is a shape: refused.
    h.state_mut().layer_set.clear();
    h.state_mut().doc.as_mut().unwrap().active = 0;
    h.state_mut().run(Action::VectorOps(Command::Radial));
    h.run_steps(2);
    assert!(h.state().vop.dialog.is_none());
    assert_eq!(h.state().status, t!("vop-status-no-shape"));
}

/// Captures of the dialogs and their results (offscreen render), in
/// `ATELIER_CAPTURE_DIR` (one PNG each), in the language given by
/// `ATELIER_LANG`: `cargo test vop_capture -- --ignored`.
#[test]
#[ignore = "needs a graphics renderer"]
fn vop_capture() {
    let dir = std::env::var("ATELIER_CAPTURE_DIR").unwrap_or_else(|_| ".".into());
    if std::env::var("ATELIER_LANG").is_ok_and(|v| v == "fr") {
        i18n::set_lang(i18n::Lang::Fr);
    }
    let build = || {
        let mut h = Harness::builder()
            .with_size([1200.0, 800.0])
            .wgpu()
            .build_eframe(|cc| {
                let mut app = AtelierApp::new(cc, None);
                let mut doc = Document::new(
                    image::RgbaImage::from_pixel(400, 260, image::Rgba([240, 240, 244, 255])),
                    None,
                );
                let star = {
                    let mut l = Live::new(
                        ShapeKind::Polygon,
                        Bounds::of(pt(40.0, 60.0), pt(140.0, 160.0)),
                    );
                    (l.sides, l.star) = (5, 0.5);
                    l
                };
                let ring = Live::new(
                    ShapeKind::Ellipse,
                    Bounds::of(pt(250.0, 70.0), pt(330.0, 150.0)),
                );
                for (live, color) in [(star, [230, 120, 30]), (ring, [40, 110, 210])] {
                    let stroke = ShapeStroke {
                        paint: Paint::Color([30, 30, 40]),
                        width: 6.0,
                        align: crate::vector::Align::Center,
                        ..Default::default()
                    };
                    doc.add_shape_layer(
                        "Shape".into(),
                        "Shape",
                        Shape::live(live, Paint::Color(color), stroke),
                    );
                }
                app.layer_set = doc.layers[1..].iter().map(|l| l.id).collect();
                app.doc = Some(doc);
                app
            });
        let app = h.state_mut();
        (app.zoom, app.pan, app.fit_pending) = (1.5, Vec2::ZERO, None);
        h.run_steps(3);
        h
    };
    let save = |h: &mut Harness<'static, AtelierApp>, name: &str| {
        h.run_steps(4);
        let image = h.render().expect("render");
        image
            .save(format!("{dir}/{name}.png"))
            .expect("writing the capture");
    };
    for (name, command, tweak) in [
        ("offset", Command::OffsetPath, None),
        (
            "transform-each",
            Command::TransformEach,
            Some(Dialog::Each(
                Each {
                    scale: [80.0, 80.0],
                    angle: 30.0,
                    ..Default::default()
                },
                1,
            )),
        ),
        ("radial", Command::Radial, None),
        ("grid", Command::Grid, None),
        ("mirror", Command::Mirror, None),
        ("blend", Command::BlendOptions, None),
    ] {
        let mut h = build();
        if name == "radial" || name == "grid" || name == "mirror" {
            // The star alone.
            let star = doc(&h).layers[1].id;
            h.state_mut().layer_set = vec![star];
            h.state_mut().doc.as_mut().unwrap().active = 1;
            h.state_mut().zoom = if name == "grid" { 0.7 } else { 1.0 };
        }
        h.state_mut().run(Action::VectorOps(command));
        h.run_steps(2);
        if let Some(d) = tweak {
            h.state_mut().vop.dialog = Some(d);
        }
        settle(&mut h);
        if name == "blend"
            && let Some(Dialog::Blend(mut b)) = h.state().vop.dialog
        {
            b.spacing = super::vector_ops::SpacingKind::Steps;
            b.steps = 4;
            h.state_mut().vop.dialog = Some(Dialog::Blend(b));
        }
        save(&mut h, name);
    }
    // Outline Stroke's result, its layers shown.
    let mut h = build();
    h.state_mut().run(Action::VectorOps(Command::OutlineStroke));
    settle(&mut h);
    save(&mut h, "outline-stroke");
}

/// The layers' ids, bottom up.
fn ids_of(h: &Harness<'static, AtelierApp>) -> Vec<u64> {
    doc(h).layers.iter().map(|l| l.id).collect()
}

#[test]
fn the_dialogs_keep_the_keyboard_and_cancel_only_their_preview() {
    // data C1 / M1, ux C1: with the focus out of the number field, keys
    // reached the document under the preview, and Cancel then discarded
    // the user's own last step.
    let mut h = app();
    let (start, steps) = (ids_of(&h), steps_of(&h));
    let tool = h.state().tool;
    h.state_mut().run(Action::VectorOps(Command::OffsetPath));
    settle(&mut h);
    assert_eq!(doc(&h).layers.len(), 5, "previewed");
    assert!(h.state().modal_open());
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    for (m, key) in [
        (Modifiers::COMMAND, Key::Z),
        (Modifiers::COMMAND, Key::J),
        (Modifiers::NONE, Key::Delete),
        (Modifiers::NONE, Key::B),
        (Modifiers::COMMAND, Key::S),
    ] {
        press(&mut h, m, key);
        assert_eq!(doc(&h).layers.len(), 5, "{m:?} {key:?}");
        assert_eq!(steps_of(&h), steps + 1, "{m:?} {key:?}");
    }
    assert_eq!(h.state().tool, tool);
    assert!(doc(&h).modified, "not saved with the preview");
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!((ids_of(&h), steps_of(&h)), (start.clone(), steps));
    // A step recorded under the preview (by whatever means): Cancel keeps
    // it, the preview only forgotten.
    h.state_mut().run(Action::VectorOps(Command::OffsetPath));
    settle(&mut h);
    let d = h.state_mut().doc.as_mut().unwrap();
    d.checkpoint("Other".into());
    d.layers[1].name = "Renamed".into();
    press(&mut h, Modifiers::NONE, Key::Escape);
    let (names, n) = doc(&h).history();
    assert_eq!((n, names[n - 1]), (steps + 2, "Other"));
    assert_eq!(doc(&h).layers[1].name, "Renamed");
}

#[test]
fn a_preview_left_in_another_tab_is_undone_there() {
    // data C1 (Ctrl+Tab variant): Cancel in the other document deleted
    // its last step, the preview staying in the first.
    let mut h = app();
    let (start, steps) = (ids_of(&h), steps_of(&h));
    h.state_mut().run(Action::VectorOps(Command::OffsetPath));
    settle(&mut h);
    assert_eq!(doc(&h).layers.len(), 5);
    let other = Document::new(image::RgbaImage::from_pixel(50, 40, image::Rgba([255; 4])), None);
    h.state_mut().add_tab(other);
    h.run_steps(3);
    let second = (ids_of(&h), steps_of(&h));
    assert!(h.state().vop.dialog.is_none(), "the dialog went with its document");
    h.state_mut().switch_tab(0);
    h.run_steps(2);
    assert_eq!((ids_of(&h), steps_of(&h)), (start, steps));
    h.state_mut().switch_tab(1);
    h.run_steps(2);
    assert_eq!((ids_of(&h), steps_of(&h)), second);
}

#[test]
fn previews_are_computed_aside_the_latest_settings_winning() {
    // react #1, heavy #2 #6, code C1: each change of a field re-ran the
    // command on the UI thread. Typing "1", "15", "150" in a row: at most
    // one computation under way, the preview of the last only.
    let mut h = app();
    h.state_mut().run(Action::VectorOps(Command::OffsetPath));
    settle(&mut h);
    let steps = steps_of(&h);
    let mut started = 0;
    for v in [1.0, 15.0, 150.0] {
        let Some(Dialog::Offset(mut s)) = h.state().vop.dialog else {
            panic!("open");
        };
        s.offset = v;
        h.state_mut().vop.dialog = Some(Dialog::Offset(s));
        h.step();
        started += usize::from(h.state().vop_running());
    }
    assert_eq!(started, 0, "nothing computed before the settings stay");
    settle(&mut h);
    assert_eq!(steps_of(&h), steps, "one preview step, replaced");
    let b = shape_box(&h, 1);
    assert!((b.min.x - -130.0).abs() < 0.5, "{b:?}");
    // OK: applied as it is previewed.
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(steps_of(&h), steps);
    assert!(!h.state().modal_open());
}

#[test]
fn a_blend_too_large_is_refused_with_its_reason() {
    // geom M1, code C1: Make Blend had no total cap (1000 steps per pair,
    // rasterized each).
    let mut h = app();
    let mut b = h.state().vop.blend_settings();
    b.spacing = super::vector_ops::SpacingKind::Steps;
    b.steps = 1000;
    h.state_mut().vop.set_blend_settings(b);
    // Four squares: three pairs of 1000 steps.
    let third = {
        let d = h.state_mut().doc.as_mut().unwrap();
        for _ in 0..2 {
            let s = d.shape_in_canvas(1).unwrap();
            d.add_shape_layer("Rect".into(), "Rect", s);
        }
        d.layers.iter().skip(1).map(|l| l.id).collect()
    };
    h.state_mut().layer_set = third;
    h.run_steps(2);
    let steps = steps_of(&h);
    press(&mut h, Modifiers::COMMAND.plus(Modifiers::ALT), Key::B);
    assert_eq!(steps_of(&h), steps);
    assert_eq!(doc(&h).layers.len(), 5);
    let what = t!("vop-hist-blend");
    // Grouped thousands ("3,000"; "3 000" in French).
    let why = t!("vop-status-too-many", what = what.as_str(), count = "3,000", max = "2,000");
    assert_eq!(h.state().status, why);
}

#[test]
fn ok_with_other_settings_waits_for_the_preview_under_way() {
    // geom N6: OK while a preview of other settings ran started a second
    // computation alongside it (twice the memory).
    let mut h = app();
    let red = doc(&h).layers[1].id;
    h.state_mut().layer_set = vec![red];
    // Many parts: a preview that takes a while.
    let subpaths = (0..20_000)
        .map(|k| {
            let (x, y) = ((k % 80) as f32 * 3.0, (k / 80) as f32 * 2.0);
            crate::vector::SubPath::polygon([pt(x, y), pt(x + 1.0, y), pt(x + 1.0, y + 1.0), pt(x, y + 1.0)])
        })
        .collect();
    let d = h.state_mut().doc.as_mut().unwrap();
    let mut s = (**d.layers[1].shape.as_ref().unwrap()).clone();
    (s.path, s.live) = (crate::vector::Path { subpaths }, None);
    d.set_shape(1, s);
    d.active = 1;
    h.state_mut().run(Action::VectorOps(Command::OffsetPath));
    h.run_steps(1);
    let first = h.state().vop_job().expect("a preview under way");
    let Some(Dialog::Offset(mut o)) = h.state().vop.dialog else {
        panic!("the dialog")
    };
    o.offset = 3.0;
    h.state_mut().vop.dialog = Some(Dialog::Offset(o));
    h.key_press(Key::Enter);
    h.run_steps(1);
    assert!(h.state().vop.applying());
    // Started once the preview has ended.
    let mut second = None;
    for _ in 0..5000 {
        second = h.state().vop_job();
        if second.is_some() {
            break;
        }
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let second = second.expect("applying");
    settle(&mut h);
    assert!(!second().1, "computed alongside the preview");
    assert!(first().0 && second().0);
}

#[test]
fn ok_during_a_many_layer_preview_lands() {
    // code M1 (qa19): OK while the preview of other settings ran on many
    // layers hung until Cancel: the new computation waited on the pool,
    // inside the parallel loop of the one it waited for.
    for _ in 0..3 {
        let mut h = app();
        let subpaths: Vec<_> = (0..3000)
            .map(|k| {
                let (x, y) = ((k % 60) as f32 * 3.0, (k / 60) as f32 * 2.0);
                crate::vector::SubPath::polygon([pt(x, y), pt(x + 1.0, y), pt(x + 1.0, y + 1.0), pt(x, y + 1.0)])
            })
            .collect();
        let d = h.state_mut().doc.as_mut().unwrap();
        let mut s = (**d.layers[1].shape.as_ref().unwrap()).clone();
        (s.path, s.live) = (crate::vector::Path { subpaths }, None);
        d.set_shape(1, s.clone());
        d.layers.truncate(2);
        for _ in 0..30 {
            d.add_shape_layer("Many".into(), "Many", s.clone());
        }
        let ids: Vec<u64> = d.layers.iter().filter(|l| l.shape.is_some()).map(|l| l.id).collect();
        assert_eq!(ids.len(), 31);
        h.state_mut().layer_set = ids;
        h.run_steps(2);
        h.state_mut().run(Action::VectorOps(Command::OffsetPath));
        h.run_steps(1);
        let first = h.state().vop_job().expect("a preview under way");
        // OK once the preview is within its parallel loops.
        std::thread::sleep(std::time::Duration::from_millis(30));
        let Some(Dialog::Offset(mut o)) = h.state().vop.dialog else {
            panic!("the dialog")
        };
        o.offset = 3.0;
        h.state_mut().vop.dialog = Some(Dialog::Offset(o));
        h.key_press(Key::Enter);
        h.run_steps(1);
        assert!(h.state().vop.applying(), "applying");
        // A hang is for good: a minute is far beyond the normal time.
        let start = std::time::Instant::now();
        while !h.state().vop_settled() && start.elapsed().as_secs() < 60 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(h.state().vop_settled(), "OK never landed");
        h.run_steps(2);
        assert!(first().0);
        // A grown copy below each of the 31 layers.
        assert_eq!(doc(&h).layers.len(), 1 + 2 * 31);
    }
}
