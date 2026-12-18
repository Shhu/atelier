//! Shapes of one color in the app: the Split preview and Image Rotation
//! never make their covers into images (see `compose::cover::made`).

use super::*;
use crate::compose::cover::made;
use crate::vector::{Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};
use egui_kittest::Harness;
use image::{Rgba, RgbaImage};

/// The canvas, a size of these tests' own.
const W: u32 = 1031;
const H: u32 = 777;

fn app() -> Harness<'static, AtelierApp> {
    let mut doc = Document::new(RgbaImage::from_pixel(W, H, Rgba([250, 250, 250, 255])), None);
    let wide = Live::new(ShapeKind::Ellipse, Bounds::of(pt(-15.0, -12.0), pt(1050.0, 790.0)));
    doc.add_shape_layer("Shape".into(), "Shape", Shape::live(wide, Paint::Color([30, 120, 60]), ShapeStroke::default()));
    assert!(doc.active_layer().cover().is_some());
    let mut doc = Some(doc);
    let mut h = Harness::builder()
        .with_size([1400.0, 1000.0])
        .build_eframe(move |cc| {
            let mut app = AtelierApp::new(cc, None);
            app.doc = doc.take();
            app
        });
    h.run_steps(3);
    h
}

/// Images made from covers of the size of the shape's, turned or not.
fn made(h: &Harness<'static, AtelierApp>) -> usize {
    let (w, ht) = (h.state().doc.as_ref().unwrap().layers.iter())
        .find_map(|l| l.cover().map(|_| l.size()))
        .unwrap();
    made::count((w, ht)) + made::count((ht, w))
}

fn kept_nothing(h: &Harness<'static, AtelierApp>) -> bool {
    let doc = h.state().doc.as_ref().unwrap();
    let mut covers = doc.layers.iter().filter(|l| l.cover().is_some());
    covers.clone().count() == 1 && covers.all(|l| l.pixel_bytes() == l.cover().unwrap().bytes())
}

#[test]
fn the_split_preview_and_image_rotation_make_no_image_of_a_cover() {
    let mut h = app();
    assert_eq!(made(&h), 0);
    h.state_mut().run(Action::Split);
    h.run_steps(3);
    assert!(h.state().split_open);
    assert_eq!(h.state_mut().split_boxes().map(<[egui::Rect]>::len), Some(1));
    assert_eq!(made(&h), 0, "Split preview");
    assert!(kept_nothing(&h));
    h.state_mut().split_open = false;
    h.run_steps(1);

    h.state_mut().run(Action::RotateCanvas(90));
    for _ in 0..400 {
        h.run_steps(1);
        if h.state().doc.as_ref().unwrap().width() == H {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(h.state().doc.as_ref().unwrap().width(), H, "rotated");
    h.run_steps(2);
    assert_eq!(made(&h), 0, "Image Rotation");
    assert!(kept_nothing(&h));
}
