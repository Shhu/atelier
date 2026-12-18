//! Shapes of one color keep only their coverage (see `compose::Cover`):
//! the memory follows what they cover, and nothing shows, saves or
//! undoes differently from the image they render to.

use std::sync::atomic::AtomicBool;

use image::{Rgba, RgbaImage};

use super::*;
use crate::compose::{FullSize, LevelCache, Options, Sampled};
use crate::vector::image_trace::{self, Job, Mode, Settings};
use crate::vector::{Bounds, Live, Paint, ShapeKind, ShapeStroke, pt};

/// Texture everywhere: each traced color is scattered over the canvas.
fn photo(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let v = x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503).rotate_left(7);
        let n = ((v >> 13) % 60) as f32 - 30.0;
        let c = |a: f32| (128.0 + 90.0 * a + n).clamp(0.0, 255.0) as u8;
        Rgba([c((fx * 9.0).sin()), c((fy * 7.0).cos()), c(((fx + fy) * 5.0).sin()), 255])
    })
}

fn traced(doc: &mut Document, colors: u32) -> (u64, u64) {
    let settings = Settings {
        mode: Mode::Color,
        colors,
        ..Settings::default()
    };
    let t = image_trace::trace_image(doc.active_layer().image(), &settings, &Job::default())
        .unwrap();
    let shapes: Vec<Shape> = (t.colors.iter())
        .map(|c| Shape {
            path: c.path.clone(),
            fill: Paint::Color(c.color),
            stroke: ShapeStroke::default(),
            live: None,
        })
        .collect();
    let limit = doc.traced_limit();
    let estimate = traced_bytes(&shapes, limit);
    let layers = traced_layers(shapes, limit, &AtomicBool::new(false), &|_| {}).unwrap();
    let named = (layers.into_iter().enumerate())
        .map(|(i, l)| (format!("Color {i}"), l))
        .collect();
    doc.add_traced_layers("Image Trace".into(), Some("Trace".into()), named);
    let shapes = doc.layers.iter().filter(|l| l.shape.is_some());
    let boxes = shapes.map(|l| l.size().0 as u64 * l.size().1 as u64 * 4).sum();
    (estimate, boxes)
}

fn shape_bytes(doc: &Document) -> u64 {
    let shapes = doc.layers.iter().filter(|l| l.shape.is_some());
    shapes.map(|l| l.pixel_bytes() as u64).sum()
}

/// The same document, its shapes' pixels as images.
fn as_images(doc: &Document) -> Vec<Layer> {
    let mut layers = doc.layers.clone();
    for l in &mut layers {
        if l.cover().is_some() {
            l.pixels = Pixels::Image(l.shared_image());
        }
    }
    layers
}

/// Image Trace in Color mode of a textured picture: each color's layer
/// spans the canvas, but keeps a small part of what its image would take;
/// the memory estimated before making them holds what they take.
#[test]
fn traced_layers_keep_only_what_their_shapes_cover() {
    let mut doc = Document::new(photo(1200, 900), None);
    let (estimate, boxes) = traced(&mut doc, 16);
    let kept = shape_bytes(&doc);
    assert!(doc.layers.iter().filter(|l| l.cover().is_some()).count() >= 12);
    assert!(kept * 6 <= boxes, "{kept} bytes kept for {boxes} of images");
    assert!(estimate >= kept, "estimated {estimate}, took {kept}");
    assert!(estimate * 3 <= boxes, "estimated {estimate} for {boxes} of images");
    // Shown, moved, its thumbnail and history: no image kept.
    let full = doc.full_rect();
    let _ = doc.composite(full, None);
    let top = doc.layers.len() - 2;
    doc.active = top;
    doc.checkpoint("Move".into());
    doc.move_path(PathRef::Layer(doc.layers[top].id), pt(7.0, -3.0));
    let _ = doc.layers[top].content_bounds();
    let _ = doc.pick_layer(600, 450);
    assert!(doc.undo());
    assert!(doc.redo());
    assert!(shape_bytes(&doc) <= kept + kept / 10);
    // What needs a whole image gets one until the next step.
    let made = doc.layers[top].image().as_raw().len() as u64;
    assert!(shape_bytes(&doc) >= made);
    doc.checkpoint("Next".into());
    assert!(shape_bytes(&doc) <= kept + kept / 10);
}

/// A document of shapes of one color (masked, styled, blended, one a
/// stroke): composited at every scale, saved, opened, undone and
/// rasterized, it gives the pixels their images would.
#[test]
fn covers_show_save_and_undo_as_their_images() {
    let mut doc = Document::new(RgbaImage::from_pixel(300, 200, Rgba([240, 230, 200, 255])), None);
    let live = |kind, x0, y0, x1, y1| Live::new(kind, Bounds::of(pt(x0, y0), pt(x1, y1)));
    let mut star = live(ShapeKind::Polygon, 20.0, 10.0, 180.0, 170.0);
    (star.sides, star.star) = (9, 0.4);
    let stroke = ShapeStroke {
        paint: Paint::Color([20, 90, 200]),
        width: 6.0,
        ..ShapeStroke::default()
    };
    let shapes = [
        Shape::live(star, Paint::Color([200, 30, 60]), ShapeStroke::default()),
        Shape::live(live(ShapeKind::Ellipse, 120.0, 40.0, 290.0, 190.0), Paint::None, stroke),
        Shape::live(live(ShapeKind::Rectangle, -50.5, 60.3, 160.2, 140.7), Paint::Color([10, 160, 40]), ShapeStroke::default()),
    ];
    for s in shapes {
        doc.add_shape_layer("Shape".into(), "Shape", s);
    }
    assert!(doc.layers[1..].iter().all(|l| l.cover().is_some()));
    doc.layers[1].effects.shadow.enabled = true;
    doc.layers[2].blend = BlendMode::Multiply;
    doc.layers[2].opacity = 0.6;
    doc.active = 3;
    assert!(doc.add_mask(NewMask::RevealAll, None));
    let l = &mut doc.layers[3];
    let (offset, m) = (l.offset, l.mask.as_mut().unwrap());
    let (origin, (w, h)) = (m.origin(offset), m.image().dimensions());
    let ramp = image::GrayImage::from_fn(w, h, |x, _| image::Luma([(x * 3) as u8]));
    m.replace(ramp, origin, offset);
    let full = doc.full_rect();
    let shown = |layers: &[Layer], level: u32| {
        let opts = Options::default();
        let b = 1i64 << level;
        let r = PixelRect {
            w: (full.w as i64 / b) as u32,
            h: (full.h as i64 / b) as u32,
            ..full
        };
        let exact = match level {
            0 => compose::plan(layers, full, &mut FullSize, &opts).render(r),
            _ => compose::plan(layers, full, &mut LevelCache::new(level), &opts).render(r),
        };
        let coarse = compose::plan(layers, full, &mut Sampled(level), &opts).render(r);
        (exact, coarse)
    };
    let images = as_images(&doc);
    for level in 0..4 {
        assert!(shown(&doc.layers, level) == shown(&images, level), "level {level}");
    }
    let flat = doc.composite(full, None);
    let pixels: Vec<RgbaImage> = images.iter().map(|l| l.image().clone()).collect();
    let same_pixels = |d: &Document| {
        d.layers.iter().zip(&pixels).all(|(l, p)| *l.flat_image() == *p)
    };

    // Saved and opened again: the same pixels, kept as covers again.
    let dir = std::env::temp_dir().join(format!("atelier-cover16-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["shapes.atelier", "shapes.psd"] {
        let path = dir.join(name);
        doc.save(&path).unwrap();
        let opened = Document::open(&path).unwrap().doc;
        assert!(opened.composite(full, None) == flat, "{name}");
        if name.ends_with(".atelier") {
            assert!(same_pixels(&opened));
            assert!(opened.layers[1..].iter().all(|l| l.cover().is_some()));
        }
    }
    let _ = std::fs::remove_dir_all(dir);

    // Undone and redone: the same pixels, the covers shared with the history.
    doc.active = 1;
    doc.checkpoint("Move".into());
    doc.move_path(PathRef::Layer(doc.layers[1].id), pt(10.5, 3.25));
    let moved = doc.composite(full, None);
    assert!(moved != flat);
    assert!(doc.undo());
    assert!(same_pixels(&doc) && doc.composite(full, None) == flat);
    assert!(doc.redo());
    assert!(doc.composite(full, None) == moved);
    assert!(doc.undo());
    let covers: usize = doc.layers.iter().filter_map(|l| l.cover()).map(|c| c.bytes()).sum();
    assert!(doc.history_bytes() <= covers + 4096, "{}", doc.history_bytes());

    // Rasterized then painted: plain pixels, the same ones.
    doc.active = 2;
    assert!(doc.rasterize_active());
    doc.layers[2].pixels_mut();
    assert!(doc.layers[2].cover().is_none());
    assert!(same_pixels(&doc) && doc.composite(full, None) == flat);
}
