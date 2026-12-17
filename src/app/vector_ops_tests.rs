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
    h.run_steps(3);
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
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!((shape_box(&h, 1), shape_box(&h, 2)), before);
}

#[test]
fn make_blend_with_its_shortcut_groups_the_steps() {
    let mut h = app();
    h.state_mut().vop.dialog = None;
    // Specified Steps (5) set in Blend Options, without shapes changed.
    h.state_mut().run(Action::VectorOps(Command::BlendOptions));
    h.run_steps(2);
    let Some(Dialog::Blend(mut b)) = h.state().vop.dialog else {
        panic!("Blend Options is open");
    };
    b.spacing = super::vector_ops::SpacingKind::Steps;
    b.steps = 5;
    h.state_mut().vop.dialog = Some(Dialog::Blend(b));
    h.run_steps(3);
    // Previewed: the steps are there.
    assert_eq!(doc(&h).layers.len(), 9);
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(doc(&h).layers.len(), 3);
    h.state_mut().run(Action::VectorOps(Command::BlendOptions));
    h.run_steps(2);
    h.state_mut().vop.dialog = Some(Dialog::Blend(b));
    h.run_steps(2);
    press(&mut h, Modifiers::NONE, Key::Enter);
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(doc(&h).layers.len(), 3);
    // Alt+Ctrl+B: made with the options (the two squares selected again).
    let both = doc(&h).layers[1..].iter().map(|l| l.id).collect();
    h.state_mut().layer_set = both;
    let steps = steps_of(&h);
    press(&mut h, Modifiers::COMMAND.plus(Modifiers::ALT), Key::B);
    let d = doc(&h);
    assert_eq!(d.layers.len(), 9);
    assert!(d.layers[8].is_group() && d.active == 8);
    assert_eq!(steps_of(&h), steps + 1);
    let mid = d.shape_in_canvas(4).unwrap();
    assert_eq!(mid.fill, Paint::Color([110, 0, 110]));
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
    h.run_steps(3);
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
    h.run_steps(2);
    let d = doc(&h);
    assert_eq!(d.layers.len(), 6);
    assert!(d.layers[4].is_group());
    assert!(h.state().status.contains('1'));
    // Mirror: the blue square reflected beside it, both grouped.
    let blue = doc(&h).layers[5].id;
    h.state_mut().layer_set = vec![blue];
    h.state_mut().doc.as_mut().unwrap().active = 5;
    h.state_mut().run(Action::VectorOps(Command::Mirror));
    h.run_steps(2);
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
    save(&mut h, "outline-stroke");
}
