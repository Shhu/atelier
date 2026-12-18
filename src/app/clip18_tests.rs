//! Copy, Cut and Paste of the layers themselves (no selection), through
//! the keys, within a document and from one tab to another.

use super::*;
use crate::compose::BlendMode;
use crate::document::NewMask;
use crate::vector::{Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};
use egui_kittest::Harness;

type H = Harness<'static, AtelierApp>;

const RED: [u8; 4] = [255, 0, 0, 255];

/// Tab 0: 200 × 150, white, then a rectangle shape, a text, a smart
/// object and a group (a red layer half opaque in Multiply with a mask, a
/// blue one clipped to it). Tab 1: 80 × 60, gray. Tab 0 active.
fn app() -> H {
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(0.05)
        .build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            let mut a = Document::new(image::RgbaImage::from_pixel(200, 150, image::Rgba([255; 4])), None);
            let live = Live::new(ShapeKind::Rectangle, Bounds::of(pt(20.0, 20.0), pt(80.0, 60.0)));
            a.add_shape_layer("Rect".into(), "Rect", Shape::live(live, Paint::Color([0, 255, 0]), ShapeStroke::default()));
            a.add_text_layer(
                crate::text::TextData::plain("Hi", Default::default()),
                crate::text::Rendered {
                    image: image::RgbaImage::from_pixel(12, 8, image::Rgba([9, 8, 7, 255])),
                    anchor: (0.0, 0.0),
                },
                (150.0, 20.0),
            );
            a.add_layer("S".into(), image::RgbaImage::from_pixel(16, 16, image::Rgba([1, 2, 3, 255])), (10, 100));
            let s = a.active;
            assert!(a.convert_to_smart(&[s]));
            a.add_layer("Px".into(), image::RgbaImage::from_pixel(30, 30, image::Rgba(RED)), (100, 60));
            a.add_mask(NewMask::RevealAll, None);
            a.active_layer_mut().opacity = 0.5;
            a.active_layer_mut().blend = BlendMode::Multiply;
            a.add_layer("Clip".into(), image::RgbaImage::from_pixel(10, 10, image::Rgba([0, 0, 255, 255])), (105, 65));
            a.toggle_clipping();
            let n = a.layers.len();
            assert!(a.group_layers(&[n - 2, n - 1]));
            app.doc = Some(a);
            app.add_tab(Document::new(image::RgbaImage::from_pixel(80, 60, image::Rgba([128, 128, 128, 255])), None));
            app.switch_tab(0);
            app.tool = Tool::Canvas;
            app
        });
    h.run_steps(3);
    h
}

fn doc(h: &H) -> &Document {
    h.state().doc.as_ref().expect("a document")
}

fn modifiers(h: &mut H, m: Modifiers) {
    h.event(egui::Event::ModifiersChanged(m));
    h.run_steps(1);
}

/// Ctrl+C or Ctrl+X: egui-winit reports a copy or a cut, Ctrl held.
fn clip_key(h: &mut H, event: egui::Event) {
    modifiers(h, Modifiers::COMMAND);
    h.event(event);
    h.run_steps(1);
    modifiers(h, Modifiers::NONE);
}

/// Ctrl+V (`shift`: Ctrl+Shift+V): a text paste, then V let go.
fn paste_key(h: &mut H, shift: bool) {
    let m = if shift { Modifiers::COMMAND.plus(Modifiers::SHIFT) } else { Modifiers::COMMAND };
    modifiers(h, m);
    h.event(egui::Event::Paste(String::new()));
    h.run_steps(1);
    h.event(egui::Event::Key {
        key: Key::V,
        physical_key: Some(Key::V),
        pressed: false,
        repeat: false,
        modifiers: m,
    });
    h.run_steps(1);
    modifiers(h, Modifiers::NONE);
    h.run_steps(2);
}

/// Ctrl+Tab: the next document.
fn next_tab(h: &mut H) {
    modifiers(h, Modifiers::CTRL);
    for pressed in [true, false] {
        h.event(egui::Event::Key {
            key: Key::Tab,
            physical_key: Some(Key::Tab),
            pressed,
            repeat: false,
            modifiers: Modifiers::CTRL,
        });
        h.run_steps(1);
    }
    modifiers(h, Modifiers::NONE);
    h.run_steps(2);
}

fn index(h: &H, name: &str) -> usize {
    doc(h).layers.iter().position(|l| l.name == name).expect(name)
}

/// What a layer is, apart from its id and position.
fn kinds(layers: &[crate::document::Layer]) -> Vec<String> {
    layers
        .iter()
        .map(|l| {
            format!(
                "{} d{} g{} shape{} text{} smart{} clip{} mask{} op{} {:?}",
                l.name,
                l.depth,
                l.is_group(),
                l.shape.is_some(),
                l.text.is_some(),
                l.smart.is_some(),
                l.clipped,
                l.mask.is_some(),
                l.opacity,
                l.blend
            )
        })
        .collect()
}

#[test]
fn layers_copied_go_to_another_tab_as_they_are() {
    let mut h = app();
    let picked = ["Rect 1", "S"].map(|n| index(&h, n));
    let group = doc(&h).layers.iter().position(|l| l.is_group()).unwrap();
    let text = doc(&h).layers.iter().position(|l| l.text.is_some()).unwrap();
    let ids: Vec<u64> = [picked[0], group, text, picked[1]].iter().map(|&i| doc(&h).layers[i].id).collect();
    h.state_mut().layer_set = ids;
    h.state_mut().doc.as_mut().unwrap().active = picked[1];
    let source = kinds(&doc(&h).layers[1..]);
    clip_key(&mut h, egui::Event::Copy);
    // Other programs get what they show, as one image.
    let image = clipboard::FAKE.with_borrow(|f| f.image.clone()).expect("an image copied");
    assert!(image.width() >= 150 && image.height() >= 90, "all of them: {:?}", image.dimensions());
    assert_eq!(h.state().status, t!("fix18-clip-status-copied-layers", count = 4));
    next_tab(&mut h);
    assert_eq!((doc(&h).full_rect().w, doc(&h).full_rect().h), (80, 60));
    paste_key(&mut h, false);
    let d = doc(&h);
    assert_eq!(kinds(&d.layers[1..]), source, "shape, group, text, smart kept");
    assert_eq!(d.history().0.last().copied(), Some(t!("menu-edit-paste").as_str()));
    assert_eq!(d.active, d.layers.len() - 1);
    assert_eq!(h.state().status, t!("fix18-clip-status-pasted-layers", count = 4));
    // The pasted layers stay selected.
    assert_eq!(h.state().selected_indices().len(), 4);
    // Centered: their box on the middle of the canvas in view.
    let b = d.layers[1..].iter().filter_map(|l| l.content_bounds()).reduce(PixelRect::union).unwrap();
    let (cx, cy) = (b.x * 2 + b.w as i64, b.y * 2 + b.h as i64);
    assert!((cx - 80).abs() <= 2 && (cy - 60).abs() <= 2, "centered: {b:?}");
    // The shape still renders, the red layer still red under its mask.
    let shape = d.layers.iter().find(|l| l.name == "Rect 1").unwrap();
    assert!(shape.content_bounds().is_some());
    // One step, undone and redone exactly.
    let after: Vec<u64> = d.layers.iter().map(|l| l.id).collect();
    h.state_mut().run(Action::Undo);
    assert_eq!(doc(&h).layers.len(), 1);
    h.state_mut().run(Action::Redo);
    assert_eq!(doc(&h).layers.iter().map(|l| l.id).collect::<Vec<_>>(), after);
    // The source tab is untouched.
    next_tab(&mut h);
    assert_eq!(kinds(&doc(&h).layers[1..]), source);
}

#[test]
fn a_group_cut_then_pasted_in_place_comes_back_whole() {
    let mut h = app();
    let group = doc(&h).layers.iter().position(|l| l.is_group()).unwrap();
    h.state_mut().doc.as_mut().unwrap().active = group;
    let before = kinds(&doc(&h).layers);
    let red = doc(&h).layers[index(&h, "Px")].offset;
    clip_key(&mut h, egui::Event::Cut);
    let d = doc(&h);
    assert_eq!(d.layers.len(), before.len() - 3, "the group and its two layers");
    assert_eq!(d.history().0.last().copied(), Some(t!("menu-edit-cut").as_str()));
    // Undo gives it back exactly.
    h.state_mut().run(Action::Undo);
    assert_eq!(kinds(&doc(&h).layers), before);
    h.state_mut().run(Action::Redo);
    // Ctrl+Shift+V: where it was, its layers in it.
    paste_key(&mut h, true);
    let d = doc(&h);
    assert_eq!(d.history().0.last().copied(), Some(t!("files3-menu-paste-in-place").as_str()));
    assert_eq!(d.layers[index(&h, "Px")].offset, red);
    let mut names = kinds(&d.layers);
    let mut was = before.clone();
    names.sort();
    was.sort();
    assert_eq!(names, was);
    let px = &d.layers[index(&h, "Px")];
    assert_eq!(px.pixel_at(110, 70), Some(RED));
}

#[test]
fn cut_refuses_to_leave_no_layer() {
    let mut h = app();
    let all: Vec<u64> = doc(&h).layers.iter().map(|l| l.id).collect();
    h.state_mut().layer_set = all;
    let n = doc(&h).layers.len();
    clip_key(&mut h, egui::Event::Cut);
    assert_eq!(doc(&h).layers.len(), n);
    assert_eq!(h.state().status, t!("fix18-clip-status-cut-last-layer"));
}

#[test]
fn with_a_selection_copy_takes_pixels_and_another_image_wins() {
    let mut h = app();
    h.state_mut().doc.as_mut().unwrap().active = index(&h, "Rect 1");
    clip_key(&mut h, egui::Event::Copy);
    assert!(h.state().layer_clip.is_some());
    // Another program's image since: pasted as pixels.
    clipboard::FAKE.with_borrow_mut(|f| f.image = Some(image::RgbaImage::from_pixel(5, 5, image::Rgba(RED))));
    paste_key(&mut h, false);
    let l = doc(&h).active_layer();
    assert!(l.shape.is_none() && l.size() == (5, 5));
    // A selection: pixels, as before; the layers copied forgotten.
    h.state_mut().doc.as_mut().unwrap().active = index(&h, "Rect 1");
    h.state_mut().selection = Some(PixelRect { x: 30, y: 30, w: 10, h: 10 }.into());
    h.state_mut().sync_selection();
    h.run_steps(1);
    clip_key(&mut h, egui::Event::Copy);
    assert!(h.state().layer_clip.is_none());
    let image = clipboard::FAKE.with_borrow(|f| f.image.clone()).unwrap();
    assert_eq!(image.dimensions(), (10, 10));
}

/// The layers copied hold their pixels on their own once their document
/// is closed: counted in the memory the history gets (QA19 mem m3), not
/// while the document shares them.
#[test]
fn layers_copied_count_in_the_history_budget_once_held_alone() {
    let mut h = app();
    let px = index(&h, "Px");
    h.state_mut().doc.as_mut().unwrap().active = px;
    h.state_mut().copy_layers();
    assert_eq!(h.state().clip_held_bytes(), 0, "shared with the document");
    assert_eq!(h.state().history_allowance(), crate::document::history_budget());
    h.state_mut().close_document();
    h.run_steps(2);
    let held = h.state().clip_held_bytes();
    assert_eq!(held, 30 * 30 * 4, "the layer's pixels");
    assert_eq!(h.state().history_allowance(), crate::document::history_budget() - held);
}
