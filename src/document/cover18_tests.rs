//! Shapes of one color are never made into images by what only reads them
//! whole: saving (.atelier, recovery, .psd), sizing and running the
//! changes of the whole document, Copy, the Split preview. What needs an
//! image (a filter) does not keep it. A .psd of them opens as covers.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use image::{Rgba, RgbaImage};

use super::*;
use crate::compose::cover::made;
use crate::vector::{Align, Bounds, Live, Paint, ShapeKind, ShapeStroke, pt};

/// The canvas, a size of these tests' own (see [`made::count`]).
const W: u32 = 1237;
const H: u32 = 911;

/// A background and two shapes of one color spanning the canvas: a fill
/// and an outside stroke.
fn shapes() -> Document {
    let mut doc = Document::new(RgbaImage::from_pixel(W, H, Rgba([240, 230, 200, 255])), None);
    let wide = |x0, y0, x1, y1| Live::new(ShapeKind::Ellipse, Bounds::of(pt(x0, y0), pt(x1, y1)));
    let stroke = ShapeStroke {
        paint: Paint::Color([20, 90, 200]),
        width: 7.5,
        align: Align::Outside,
        ..ShapeStroke::default()
    };
    let fill = Paint::Color([200, 30, 60]);
    doc.add_shape_layer("Shape".into(), "Shape", Shape::live(wide(-20.0, -30.0, 1250.0, 940.0), fill, ShapeStroke::default()));
    doc.add_shape_layer("Shape".into(), "Shape", Shape::live(wide(-9.0, -6.0, 1246.5, 917.25), Paint::None, stroke));
    assert!(doc.layers[1..].iter().all(|l| l.cover().is_some()));
    doc
}

/// Images made from covers of the sizes of `doc`'s, turned or not.
fn made_of(doc: &Document) -> impl Fn() -> usize + use<> {
    let sizes: Vec<(u32, u32)> = doc.layers.iter().filter(|l| l.cover().is_some()).map(Layer::size).collect();
    move || sizes.iter().map(|&(w, h)| made::count((w, h)) + made::count((h, w))).sum()
}

fn kept_nothing(doc: &Document) -> bool {
    let mut covers = doc.layers.iter().filter(|l| l.cover().is_some());
    covers.clone().count() == 2 && covers.all(|l| l.pixel_bytes() == l.cover().unwrap().bytes())
}

#[test]
fn reading_covers_whole_makes_no_image() {
    let mut doc = shapes();
    let full = doc.full_rect();
    let flat = doc.composite(full, None);
    let made = made_of(&doc);
    assert_eq!(made(), 0);

    // Saved: each row encoded from the coverage.
    let dir = crate::testing::test_dir("cover18");
    let (native, psd) = (dir.join("shapes.atelier"), dir.join("shapes.psd"));
    doc.save(&native).unwrap();
    doc.save(&psd).unwrap();
    assert_eq!(made(), 0, "saving");

    // The changes of the whole document: sized on the UI thread, then run.
    let crop = CropOrder {
        rect: PixelRect { x: 30, y: 20, w: 900, h: 700 },
        angle: 12.0,
        delete: false,
        size: None,
        resolution: 72.0,
        filter: image::imageops::FilterType::Triangle,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    for change in [WholeChange::Rotate(90.0), WholeChange::Flip(true), WholeChange::Crop(crop)] {
        let job = doc.whole_job(change, Arc::clone(&cancel));
        assert!(job.size() > 0);
        assert_eq!(made(), 0, "{change:?} sized");
        if !matches!(change, WholeChange::Crop(_)) {
            let mut turned = doc.duplicate();
            assert!(turned.put_whole(job.run().unwrap(), "Whole".into()));
            assert!(turned.layers[1..].iter().all(|l| l.cover().is_some()));
            assert_eq!(made(), 0, "{change:?} run");
        }
    }

    // Copy, with or without a selection; the Split preview's elements.
    doc.active = 1;
    let copied = doc.copied_pixels(None).unwrap();
    let mut selection = Selection::from(PixelRect { x: 100, y: 50, w: 300, h: 200 });
    selection.inverted = true;
    let outside = doc.copied_pixels(Some(&selection)).unwrap();
    let shown = doc.layers[2].shown();
    assert_eq!(made(), 0, "Copy, Split");
    assert!(kept_nothing(&doc));

    // A filter's pixels: made, not kept.
    let inverted = doc
        .processed_active(None, |i| i.pixels_mut().for_each(|p| p.0[0] = 255 - p.0[0]))
        .unwrap();
    assert!(kept_nothing(&doc));

    // Opened again: the same pixels, kept as covers (.psd included).
    for path in [&native, &psd] {
        let opened = Document::open(path).unwrap().doc;
        assert!(opened.composite(full, None) == flat, "{}", path.display());
        assert!(opened.layers[1..].iter().all(|l| l.cover().is_some()), "{}", path.display());
    }
    let _ = std::fs::remove_dir_all(dir);

    // What was read is what the images give.
    let image = doc.layers[1].flat_image().into_owned();
    let b = doc.layers[1].content_bounds().unwrap();
    let (ox, oy) = doc.layers[1].offset;
    let crop = |i: &RgbaImage, r: PixelRect| {
        image::imageops::crop_imm(i, (r.x - ox) as u32, (r.y - oy) as u32, r.w, r.h).to_image()
    };
    assert!(copied == crop(&image, b));
    let mut want = image.clone();
    for (x, y, p) in want.enumerate_pixels_mut() {
        let (cx, cy) = (x as i64 + ox, y as i64 + oy);
        if (100..400).contains(&cx) && (50..250).contains(&cy) {
            p.0[3] = 0;
        }
    }
    assert!(outside == crop(&want, selection.bounds(full).unwrap()));
    let mut want = image.clone();
    want.pixels_mut().for_each(|p| p.0[0] = 255 - p.0[0]);
    assert!(inverted == want);
    let stroke = doc.layers[2].flat_image();
    assert!(shown.iter().zip(stroke.pixels()).all(|(&s, p)| s == (p.0[3] > 0)));
    assert!(shown.iter().any(|&s| s) && shown.iter().any(|&s| !s));
}
