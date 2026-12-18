//! Documents of many shapes of one color (a trace's) open within about
//! what they keep: each shape decoded straight into its cover, not as an
//! image first (.atelier and .psd), and only as many decoding at once as
//! memory allows.

use image::{Rgba, RgbaImage};

use super::*;
use crate::compose::cover::made;
use crate::vector::{Bounds, Live, Paint, ShapeKind, ShapeStroke, pt};

/// The canvas, a size of these tests' own (see [`made::count`]).
const W: u32 = 2999;
const H: u32 = 2001;
const SHAPES: usize = 12;

/// A photo-like background and [`SHAPES`] ellipses of one color each,
/// most of the canvas wide.
fn traced() -> Document {
    let photo = RgbaImage::from_fn(W, H, |x, y| {
        let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503).rotate_left(7);
        Rgba([(v >> 3) as u8, (v >> 11) as u8, (v >> 19) as u8, 255])
    });
    let mut doc = Document::new(photo, None);
    for i in 0..SHAPES {
        let d = 40.0 * i as f32;
        let rect = Bounds::of(pt(d - 50.0, d * 0.5 - 30.0), pt(W as f32 - d + 20.0, H as f32 - d * 0.7));
        let shape = Shape::live(
            Live::new(ShapeKind::Ellipse, rect),
            Paint::Color([(20 * i) as u8, 200 - (10 * i) as u8, 90]),
            ShapeStroke::default(),
        );
        doc.add_shape_layer(format!("T{i}"), "Trace", shape);
    }
    assert_eq!(doc.layers.iter().filter(|l| l.cover().is_some()).count(), SHAPES);
    doc
}

/// Before, opening asked 4 bytes a pixel for each shape (and a .psd its
/// planes for as many layers as there are cores) and held them all at
/// once: with what is free here, the file just saved was refused. Now
/// the shapes keep their covers, the composite is the same, and none
/// was made into an image on the way.
#[test]
fn traces_reopen_within_what_they_keep() {
    let mut doc = traced();
    let flat = doc.flatten();
    let dir = crate::testing::test_dir("open20-traces");
    let px = u64::from(W) * u64::from(H);
    for name in ["trace.atelier", "trace.psd"] {
        let path = dir.join(name);
        doc.save(&path).unwrap();
        // The images alone would take more than the budget (3/5 of it).
        let free = px * 4 * (SHAPES as u64 + 1) * 5 / 6;
        crate::document::set_test_free_memory(Some(free));
        let made_before = made::count((W, H));
        let opened = Document::open(&path);
        crate::document::set_test_free_memory(None);
        let back = opened.unwrap_or_else(|e| panic!("{name}: {e:?}")).doc;
        assert_eq!(made::count((W, H)), made_before, "{name}: an image made of a cover");
        let covers = back.layers.iter().filter(|l| l.cover().is_some()).count();
        assert_eq!(covers, SHAPES, "{name}");
        assert!(back.flatten() == flat, "{name}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A shape layer whose stored pixels aren't of its color (written by
/// hand, or by another program) opens as they are, as an image.
#[test]
fn shapes_whose_pixels_differ_open_as_they_are() {
    let mut doc = Document::new(RgbaImage::from_pixel(40, 30, Rgba([255; 4])), None);
    let rect = Bounds::of(pt(3.0, 4.0), pt(30.0, 25.0));
    let shape = Shape::live(Live::new(ShapeKind::Ellipse, rect), Paint::Color([200, 0, 0]), ShapeStroke::default());
    doc.add_shape_layer("S".into(), "S", shape.clone());
    let dir = crate::testing::test_dir("open20-differ");
    let path = dir.join("doc.atelier");
    doc.save(&path).unwrap();
    // The same file, its shape said to be blue.
    let mut other = doc.duplicate();
    other.layers[1].shape.as_mut().unwrap().fill = Paint::Color([0, 0, 200]);
    let blue = dir.join("blue.atelier");
    other.save(&blue).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&blue).unwrap()).unwrap();
    let mut manifest = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("document.json").unwrap(), &mut manifest).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mixed = dir.join("mixed.atelier");
    let mut out = zip::ZipWriter::new(std::fs::File::create(&mixed).unwrap());
    for i in 0..zip.len() {
        let mut e = zip.by_index(i).unwrap();
        let name = e.name().to_string();
        out.start_file(&name, zip::write::SimpleFileOptions::default()).unwrap();
        if name == "document.json" {
            std::io::Write::write_all(&mut out, manifest.as_bytes()).unwrap();
        } else {
            std::io::copy(&mut e, &mut out).unwrap();
        }
    }
    out.finish().unwrap();
    let back = Document::open(&mixed).unwrap().doc;
    assert!(back.layers[1].cover().is_none());
    assert!(*back.layers[1].flat_image() == *doc.layers[1].flat_image());
    // Untouched, a cover.
    let same = Document::open(&path).unwrap().doc;
    assert!(same.layers[1].cover().is_some());
    let _ = std::fs::remove_dir_all(dir);
}

/// Resident memory, in kilobytes (`key` of /proc/self/status).
#[cfg(target_os = "linux")]
fn status_kb(key: &str) -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// The peak of reopening a High Fidelity trace of a photo of `OPEN20_MP`
/// megapixels (default 24) saved as .atelier and .psd, printed: run alone,
/// under a memory cap (`prlimit --as`):
/// `cargo test --release open20_tests::trace_reopen_peak -- --ignored --nocapture`.
#[test]
#[ignore = "heavy: gigabytes, seconds"]
#[cfg(target_os = "linux")]
fn trace_reopen_peak() {
    use crate::vector::image_trace::{Job, Preset, trace_image};
    let mp: f64 = std::env::var("OPEN20_MP").ok().and_then(|v| v.parse().ok()).unwrap_or(24.0);
    let h = (mp * 1e6 / 1.5).sqrt();
    let (w, h) = ((h * 1.5) as u32, h as u32);
    let photo = RgbaImage::from_fn(w, h, |x, y| {
        let mut v = x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B) ^ 1;
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        let n = ((v ^ (v >> 12)) % 41) as f32 - 20.0;
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let blob = ((fx * 9.0).sin() * (fy * 7.0).cos() * 3.0).floor();
        let c = |v: f32| v.clamp(0.0, 255.0) as u8;
        Rgba([
            c(128.0 + 90.0 * (fx * 6.0 + blob).sin() + n),
            c(128.0 + 90.0 * (fy * 5.0 - blob).cos() + n),
            c(128.0 + 80.0 * ((fx + fy) * 8.0).sin() + n),
            255,
        ])
    });
    let traced = trace_image(&photo, &Preset::HighFidelityPhoto.settings(), &Job::default()).unwrap();
    let mut doc = Document::new(photo, None);
    let shapes: Vec<Shape> = traced
        .colors
        .iter()
        .map(|c| Shape {
            path: c.path.clone(),
            fill: Paint::Color(c.color),
            stroke: ShapeStroke::default(),
            live: None,
        })
        .collect();
    drop(traced);
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let layers = crate::document::traced_layers(shapes, doc.traced_limit(), &cancel, &|_| {}).unwrap();
    let names = (0..layers.len()).map(|i| format!("T{i}"));
    doc.add_traced_layers("Trace".into(), None, names.zip(layers).collect());
    let kept: usize = doc.layers.iter().map(Layer::pixel_bytes).sum();
    let dir = crate::testing::test_dir("open20-peak");
    for name in ["t.atelier", "t.psd"] {
        let path = dir.join(name);
        doc.save(&path).unwrap();
        crate::memory::release_later();
        // SAFETY: trims the C heap.
        unsafe { libc::malloc_trim(0) };
        let _ = std::fs::write("/proc/self/clear_refs", "5");
        let rss = status_kb("VmRSS:");
        let started = std::time::Instant::now();
        let back = Document::open(&path).map(|o| o.doc);
        let peak = status_kb("VmHWM:").saturating_sub(rss);
        let covers = back.as_ref().map_or(0, |d| d.layers.iter().filter(|l| l.cover().is_some()).count());
        println!(
            "OPEN20 {w}x{h} reopen {name} ({} MB): {:.2} s, peak +{} MB, layers keep {} MB, {covers} covers, {:?}",
            std::fs::metadata(&path).map_or(0, |m| m.len() >> 20),
            started.elapsed().as_secs_f64(),
            peak >> 10,
            kept >> 20,
            back.as_ref().err()
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The peak of saving a noisy layer of `OPEN20_MP` megapixels (default
/// 100) as .psd, printed: run alone, under a memory cap:
/// `cargo test --release open20_tests::psd_save_peak -- --ignored --nocapture`.
#[test]
#[ignore = "heavy: gigabytes, seconds"]
#[cfg(target_os = "linux")]
fn psd_save_peak() {
    let mp: f64 = std::env::var("OPEN20_MP").ok().and_then(|v| v.parse().ok()).unwrap_or(100.0);
    let h = (mp * 1e6 / 1.5).sqrt();
    let (w, h) = ((h * 1.5) as u32, h as u32);
    let noise = RgbaImage::from_fn(w, h, |x, y| {
        let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503).rotate_left(7);
        Rgba([(v >> 3) as u8, (v >> 11) as u8, (v >> 19) as u8, 255])
    });
    let mut doc = Document::new(noise, None);
    let dir = crate::testing::test_dir("open20-psd-save");
    let path = dir.join("one.psd");
    crate::memory::release_later();
    // SAFETY: trims the C heap.
    unsafe { libc::malloc_trim(0) };
    let _ = std::fs::write("/proc/self/clear_refs", "5");
    let rss = status_kb("VmRSS:");
    let started = std::time::Instant::now();
    doc.save(&path).unwrap();
    let peak = status_kb("VmHWM:").saturating_sub(rss);
    println!(
        "OPEN20 {w}x{h} save .psd: {:.2} s, peak +{} MB, layer {} MB, file {} MB",
        started.elapsed().as_secs_f64(),
        peak >> 10,
        (u64::from(w) * u64::from(h) * 4) >> 20,
        std::fs::metadata(&path).map_or(0, |m| m.len() >> 20)
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Opens the file `OPEN20_FILE` (a crafted one) and prints what came of
/// it, with the peak: run alone, under a memory cap.
#[test]
#[ignore = "manual: a file from outside"]
#[cfg(target_os = "linux")]
fn open_a_file() {
    let Ok(path) = std::env::var("OPEN20_FILE") else { return };
    let _ = std::fs::write("/proc/self/clear_refs", "5");
    let rss = status_kb("VmRSS:");
    let started = std::time::Instant::now();
    let opened = Document::open(std::path::Path::new(&path));
    let peak = status_kb("VmHWM:").saturating_sub(rss);
    println!(
        "OPEN20 {path}: {:.2} s, peak +{} MB, {:?}",
        started.elapsed().as_secs_f64(),
        peak >> 10,
        opened.map(|o| o.doc.layers.len())
    );
}
