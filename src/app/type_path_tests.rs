//! Type on a path through the app: the Type tool over the shown path, a
//! click starting a text there, its brackets dragged along and across the
//! path, the effects and the options window, saving.

use egui_kittest::Harness;
use image::{Rgba, RgbaImage};

use super::*;
use crate::document::PathRef;
use crate::text::on_path::{PathAlign, PathEffect};
use crate::vector::{Anchor, Path as VPath, SubPath, pt};

/// A 400 × 300 white document at 100 %, with the Type tool and a Work
/// Path: an arch from (50, 200) up to (200, 80) and down to (350, 200).
fn app(gpu: bool) -> Harness<'static, AtelierApp> {
    let b = Harness::builder().with_size([1400.0, 900.0]);
    let b = if gpu { b.wgpu() } else { b };
    let mut h = b.build_eframe(|cc| {
        let mut app = AtelierApp::new(cc, None);
        let white = RgbaImage::from_pixel(400, 300, Rgba([255; 4]));
        let mut doc = Document::new(white, None);
        let arch = SubPath::new(
            vec![
                Anchor::smooth(pt(50.0, 200.0), pt(50.0, 120.0)),
                Anchor::smooth(pt(200.0, 80.0), pt(290.0, 80.0)),
                Anchor::smooth(pt(350.0, 200.0), pt(350.0, 280.0)),
            ],
            false,
        );
        doc.work_path = Some(VPath {
            subpaths: vec![arch],
        });
        app.doc = Some(doc);
        app.vector.selected = Some(PathRef::Work);
        app
    });
    let app = h.state_mut();
    (app.zoom, app.pan, app.fit_pending) = (1.0, Vec2::ZERO, None);
    app.set_tool(Tool::Text);
    app.type_tool.style.size = 24.0;
    h.run_steps(3);
    h
}

fn has_fonts(h: &mut Harness<'static, AtelierApp>) -> bool {
    !h.state_mut().text_engine().families().is_empty()
}

fn doc<'a>(h: &'a Harness<'static, AtelierApp>) -> &'a Document {
    h.state().doc.as_ref().unwrap()
}

fn screen(h: &Harness<'static, AtelierApp>, x: f32, y: f32) -> Pos2 {
    h.state().last_view.unwrap().to_screen(pos2(x, y))
}

fn pointer(h: &mut Harness<'static, AtelierApp>, at: Pos2, pressed: bool) {
    h.event(egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(1);
}

fn drag(h: &mut Harness<'static, AtelierApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(1);
    pointer(h, from, true);
    for i in 1..=6 {
        h.hover_at(from + (to - from) * (i as f32 / 6.0));
        h.run_steps(1);
    }
    pointer(h, to, false);
}

fn click(h: &mut Harness<'static, AtelierApp>, at: Pos2) {
    h.hover_at(at);
    h.run_steps(1);
    pointer(h, at, true);
    pointer(h, at, false);
}

fn path_of(h: &Harness<'static, AtelierApp>) -> crate::text::on_path::TextPath {
    doc(h)
        .active_layer()
        .text
        .as_ref()
        .and_then(|t| t.path.clone())
        .expect("a text on a path")
}

/// Bounding box (canvas) of the layer's opaque pixels.
fn ink(h: &Harness<'static, AtelierApp>) -> Rect {
    let l = doc(h).active_layer();
    let mut r = Rect::NOTHING;
    for (x, y, p) in l.image().enumerate_pixels() {
        if p.0[3] > 128 {
            r.extend_with(pos2(
                (x as i64 + l.offset.0) as f32,
                (y as i64 + l.offset.1) as f32,
            ));
        }
    }
    r
}

/// Starts a text on the arch at its left foot, types `s`, commits it.
fn type_on_arch(h: &mut Harness<'static, AtelierApp>, s: &str) {
    let at = screen(h, 51.0, 195.0);
    h.hover_at(at);
    h.run_steps(1);
    assert!(
        h.state().type_path.hover.is_some(),
        "the path under the pointer"
    );
    click(h, at);
    assert!(h.state().type_tool.edit.is_some());
    h.state_mut().type_text(s);
    h.run_steps(1);
}

#[test]
fn a_click_on_a_path_types_along_it() {
    let mut h = app(false);
    if !has_fonts(&mut h) {
        return;
    }
    let layers = doc(&h).layers.len();
    type_on_arch(&mut h, "Hello along the arch");
    h.key_press_modifiers(Modifiers::COMMAND, egui::Key::Enter);
    h.run_steps(2);
    assert!(h.state().type_tool.edit.is_none());
    assert_eq!(doc(&h).layers.len(), layers + 1);
    let tp = path_of(&h);
    assert!(tp.start < 0.05, "{}", tp.start);
    assert_eq!(tp.effect, PathEffect::Rainbow);
    // The text climbs the arch: from its left foot up toward the top.
    let r = ink(&h);
    assert!(r.min.x > 20.0 && r.min.x < 70.0, "{r:?}");
    assert!(r.max.y > 180.0 && r.min.y < 140.0, "{r:?}");
    // Not a box of text: nothing far below the path.
    assert!(r.max.y < 215.0, "{r:?}");
    // One step for the new text.
    h.state_mut().run(Action::Undo);
    h.run_steps(2);
    assert_eq!(doc(&h).layers.len(), layers);
}

#[test]
fn brackets_move_the_text_and_the_middle_one_flips_it() {
    let mut h = app(false);
    if !has_fonts(&mut h) {
        return;
    }
    type_on_arch(&mut h, "Hi");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    let before = ink(&h);
    let steps = doc(&h).history_step();
    // The start bracket, from the left foot to near the top.
    let from = screen(&h, 50.0, 200.0);
    let to = screen(&h, 160.0, 86.0);
    drag(&mut h, from, to);
    let tp = path_of(&h);
    assert!(tp.start > 0.25 && tp.start < 0.5, "{}", tp.start);
    assert_eq!(doc(&h).history_step(), steps + 1);
    let moved = ink(&h);
    assert!(moved.min.x > before.min.x + 60.0, "{moved:?}");
    // The end bracket, back from the right foot.
    let from = screen(&h, 350.0, 200.0);
    let to = screen(&h, 330.0, 140.0);
    drag(&mut h, from, to);
    assert!(path_of(&h).end < 0.95, "{}", path_of(&h).end);
    // The middle one, across the path: flipped.
    let mid = {
        let tp = path_of(&h);
        let app = h.state_mut();
        let t = app
            .doc
            .as_ref()
            .unwrap()
            .active_layer()
            .text
            .clone()
            .unwrap();
        let offset = app.doc.as_ref().unwrap().active_layer().offset;
        let layout = app.text_engine().layout(&t);
        let p = crate::text::on_path::Placer::of(&t, &layout).unwrap();
        let (m, d) = p.brackets()[1];
        assert!(!tp.flip);
        let below = m + pt(-d.y, d.x) * 40.0;
        (
            super::type_tool::text_to_canvas(offset, &t, (m.x, m.y)),
            super::type_tool::text_to_canvas(offset, &t, (below.x, below.y)),
        )
    };
    let (a, b) = (screen(&h, mid.0.x, mid.0.y), screen(&h, mid.1.x, mid.1.y));
    drag(&mut h, a, b);
    assert!(path_of(&h).flip);
}

#[test]
fn effects_and_options_change_the_text_on_its_path() {
    let mut h = app(false);
    if !has_fonts(&mut h) {
        return;
    }
    type_on_arch(&mut h, "Effects");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    let rainbow = doc(&h).active_layer().image().clone();
    h.state_mut()
        .run(Action::TypePath(type_path::Command::Effect(
            PathEffect::Skew,
        )));
    h.run_steps(2);
    assert_eq!(path_of(&h).effect, PathEffect::Skew);
    assert!(*doc(&h).active_layer().image() != rainbow);
    // The options: Gravity, aligned on the ascender, flipped; OK.
    let steps = doc(&h).history_step();
    h.state_mut()
        .run(Action::TypePath(type_path::Command::Options));
    h.run_steps(2);
    {
        let w = h.state_mut().type_path.options.as_mut().unwrap();
        (w.effect, w.align, w.flip) = (PathEffect::Gravity, PathAlign::Ascender, true);
    }
    h.run_steps(2);
    // Previewed, not recorded yet.
    assert_eq!(path_of(&h).effect, PathEffect::Gravity);
    assert_eq!(doc(&h).history_step(), steps);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!(h.state().type_path.options.is_none());
    let tp = path_of(&h);
    assert_eq!(
        (tp.effect, tp.align, tp.flip),
        (PathEffect::Gravity, PathAlign::Ascender, true)
    );
    assert_eq!(doc(&h).history_step(), steps + 1);
    // Cancel puts it back.
    h.state_mut()
        .run(Action::TypePath(type_path::Command::Options));
    h.run_steps(1);
    h.state_mut().type_path.options.as_mut().unwrap().effect = PathEffect::StairStep;
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert_eq!(path_of(&h).effect, PathEffect::Gravity);
    // Not on a path: refused.
    h.state_mut().run(Action::Undo);
    h.state_mut().run(Action::Undo);
    h.state_mut().run(Action::Undo);
    h.run_steps(1);
    h.state_mut()
        .run(Action::TypePath(type_path::Command::Flip));
    assert_eq!(h.state().status.to_string(), t!("trc-path-status-none"));
}

#[test]
fn a_text_on_a_path_is_edited_again_and_saved() {
    let mut h = app(false);
    if !has_fonts(&mut h) {
        return;
    }
    type_on_arch(&mut h, "Saved");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    // A click on its letters edits it, the caret among them.
    let r = ink(&h);
    let at = screen(&h, r.max.x - 2.0, r.center().y);
    click(&mut h, at);
    let edit = h.state().type_tool.edit.as_ref().expect("editing");
    assert!(edit.caret >= 3, "{}", edit.caret);
    h.key_press(egui::Key::Escape);
    h.run_steps(1);
    let dir = crate::testing::test_dir("type-on-path");
    let file = dir.join("path.atelier");
    h.state_mut().doc.as_mut().unwrap().save(&file).unwrap();
    let back = Document::open(&file).unwrap().doc;
    let (a, b) = (doc(&h).active_layer(), back.active_layer());
    assert_eq!(a.text, b.text);
}

/// Capture of a text on the arch and its brackets, then the options
/// window (`ATELIER_TYPE_PATH_OPTIONS`).
#[test]
#[ignore = "needs a graphics renderer"]
fn capture_type_on_path() {
    if std::env::var("ATELIER_LANG").as_deref() == Ok("fr") {
        crate::i18n::set_lang(crate::i18n::Lang::Fr);
    }
    let mut h = app(true);
    h.state_mut().zoom = 2.0;
    h.run_steps(2);
    type_on_arch(&mut h, "Texte curviligne sur l'arche");
    if let Ok(effect) = std::env::var("ATELIER_TYPE_PATH_EFFECT") {
        let e = PathEffect::ALL[effect.parse::<usize>().unwrap()];
        h.state_mut()
            .run(Action::TypePath(type_path::Command::Effect(e)));
    }
    if std::env::var("ATELIER_TYPE_PATH_OPTIONS").is_ok() {
        h.key_press(egui::Key::Escape);
        h.run_steps(1);
        h.state_mut()
            .run(Action::TypePath(type_path::Command::Options));
    }
    h.run_steps(5);
    let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "type-path.png".into());
    h.render().expect("a renderer").save(out).expect("written");
}
