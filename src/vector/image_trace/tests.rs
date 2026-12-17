use std::time::Instant;

use image::Rgba;

use super::*;

fn job() -> Job {
    Job::default()
}

/// Share (0..1) of the pixels whose traced color differs from the source's
/// by more than `tolerance` (on any channel, or in opacity).
fn differing(src: &RgbaImage, traced: &Traced, tolerance: u8) -> f64 {
    let out = traced.render(1.0);
    assert_eq!(out.dimensions(), src.dimensions());
    let wrong = src
        .pixels()
        .zip(out.pixels())
        .filter(|(a, b)| {
            let (oa, ob) = (a.0[3] >= 128, b.0[3] >= 128);
            if oa != ob {
                return true;
            }
            oa && (0..3).any(|i| a.0[i].abs_diff(b.0[i]) > tolerance)
        })
        .count();
    wrong as f64 / (src.width() * src.height()) as f64
}

/// Mean difference (0..1) of the channels, over the pixels.
fn mean_error(src: &RgbaImage, traced: &Traced) -> f64 {
    let out = traced.render(1.0);
    let total: u64 = src
        .as_raw()
        .iter()
        .zip(out.as_raw())
        .map(|(a, b)| a.abs_diff(*b) as u64)
        .sum();
    total as f64 / 255.0 / src.as_raw().len() as f64
}

/// A square with a hole and a disc, black on white.
fn shapes() -> RgbaImage {
    RgbaImage::from_fn(120, 80, |x, y| {
        let square = (10..50).contains(&x) && (10..50).contains(&y);
        let hole = (24..36).contains(&x) && (24..36).contains(&y);
        let disc = (x as f32 - 88.5).hypot(y as f32 - 40.5) < 20.0;
        if (square && !hole) || disc {
            Rgba([0, 0, 0, 255])
        } else {
            Rgba([255; 4])
        }
    })
}

#[test]
fn black_and_white_shapes_are_traced_closely_with_few_anchors() {
    let src = shapes();
    let t = trace_image(&src, &Settings::default(), &job()).unwrap();
    // Black and white: two colors, black on top of the white.
    assert_eq!(t.colors.len(), 2);
    let black = t.colors.iter().find(|c| c.color == [0, 0, 0]).unwrap();
    // The square, its hole, the disc.
    assert_eq!(black.path.subpaths.len(), 3, "{:?}", black.path.subpaths);
    let holes = black
        .path
        .subpaths
        .iter()
        .filter(|s| s.op == PathOp::Subtract)
        .count();
    assert_eq!(holes, 1);
    // Off by much only along the edges (anti-aliased there).
    let diff = differing(&src, &t, 100);
    assert!(diff < 0.01, "{diff}");
    assert!(mean_error(&src, &t) < 0.02);
    // The square's sides are straight: its corners only.
    let square = black
        .path
        .subpaths
        .iter()
        .find(|s| s.bounds().unwrap().max.x < 60.0 && s.op == PathOp::Combine)
        .unwrap();
    assert!(square.anchors.len() <= 8, "{}", square.anchors.len());
    let disc = black
        .path
        .subpaths
        .iter()
        .find(|s| s.bounds().unwrap().min.x > 60.0)
        .unwrap();
    assert!(disc.anchors.len() <= 12, "{}", disc.anchors.len());
    assert!(disc.anchors.iter().all(|a| a.smooth || a.before == a.p));
    // Ignore White: only the black.
    let s = Settings {
        ignore_white: true,
        ..Settings::default()
    };
    let t = trace_image(&src, &s, &job()).unwrap();
    assert_eq!(t.colors.len(), 1);
    assert_eq!(t.colors[0].color, [0, 0, 0]);
}

#[test]
fn colors_are_found_and_traced() {
    // A blue background, a red square, a green disc.
    let src = RgbaImage::from_fn(100, 100, |x, y| {
        if (x as f32 - 65.0).hypot(y as f32 - 65.0) < 25.0 {
            Rgba([20, 200, 40, 255])
        } else if (10..50).contains(&x) && (10..50).contains(&y) {
            Rgba([230, 30, 30, 255])
        } else {
            Rgba([30, 40, 220, 255])
        }
    });
    let s = Settings {
        mode: Mode::Color,
        colors: 3,
        ..Settings::default()
    };
    let t = trace_image(&src, &s, &job()).unwrap();
    assert_eq!(t.colors.len(), 3);
    // The background is the largest: at the bottom.
    assert_eq!(t.colors[0].color, [30, 40, 220]);
    let mut colors: Vec<[u8; 3]> = t.colors.iter().map(|c| c.color).collect();
    colors.sort();
    assert_eq!(colors, vec![[20, 200, 40], [30, 40, 220], [230, 30, 30]]);
    // Off only along the edges (anti-aliased there).
    let diff = differing(&src, &t, 100);
    assert!(diff < 0.01, "{diff}");
    // Stacked: the background covers everything, no gap.
    let stacked = Settings {
        method: Method::Overlapping,
        ..s
    };
    let t = trace_image(&src, &stacked, &job()).unwrap();
    let bottom = &t.colors[0].path;
    assert_eq!(bottom.subpaths.len(), 1);
    let b = bottom.bounds().unwrap();
    assert!(b.width() >= 99.0 && b.height() >= 99.0);
    assert!(differing(&src, &t, 100) < 0.01);
    // The same settings, the same result.
    assert_eq!(trace_image(&src, &stacked, &job()).unwrap(), t);
}

#[test]
fn a_gradient_becomes_bands_of_gray() {
    let src = RgbaImage::from_fn(128, 40, |x, _| {
        let v = (x * 2) as u8;
        Rgba([v, v, v, 255])
    });
    let s = Settings {
        mode: Mode::Grayscale,
        colors: 4,
        noise: 1,
        ..Settings::default()
    };
    let t = trace_image(&src, &s, &job()).unwrap();
    assert_eq!(t.colors.len(), 4);
    // Each band a rectangle of a gray.
    for c in &t.colors {
        assert!(c.color[0] == c.color[1] && c.color[1] == c.color[2]);
        assert_eq!(c.path.subpaths.len(), 1);
        assert!(c.path.subpaths[0].anchors.len() <= 6);
    }
    // Within a band, the gray is at most a quarter of the range off.
    let diff = differing(&src, &t, 40);
    assert!(diff < 0.01, "{diff}");
}

#[test]
fn noise_merges_specks_into_their_surroundings() {
    let mut src = RgbaImage::from_pixel(60, 60, Rgba([255; 4]));
    // Specks of 2 × 2 px, and a block of 10 × 10.
    for (x, y) in [(5, 5), (20, 40), (50, 10)] {
        for d in 0..4 {
            src.put_pixel(x + d % 2, y + d / 2, Rgba([0, 0, 0, 255]));
        }
    }
    for y in 30..40 {
        for x in 30..40 {
            src.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    let s = Settings {
        noise: 10,
        ignore_white: true,
        ..Settings::default()
    };
    let t = trace_image(&src, &s, &job()).unwrap();
    assert_eq!(t.colors.len(), 1);
    assert_eq!(t.colors[0].path.subpaths.len(), 1);
    let s = Settings { noise: 1, ..s };
    let t = trace_image(&src, &s, &job()).unwrap();
    assert_eq!(t.colors[0].path.subpaths.len(), 4);
}

#[test]
fn fidelity_and_corners_change_the_anchors() {
    let src = shapes();
    let traced = |paths: f32, corners: f32| {
        let s = Settings {
            paths,
            corners,
            ignore_white: true,
            ..Settings::default()
        };
        trace_image(&src, &s, &job()).unwrap()
    };
    let (loose, tight) = (traced(0.0, 75.0), traced(100.0, 75.0));
    assert!(
        loose.anchor_count() <= tight.anchor_count(),
        "{} {}",
        loose.anchor_count(),
        tight.anchor_count()
    );
    // Without corners, the square's are rounded: further from the pixels.
    let (round, sharp) = (traced(50.0, 0.0), traced(50.0, 100.0));
    let (a, b) = (differing(&src, &round, 8), differing(&src, &sharp, 8));
    assert!(a > b, "{a} {b}");
}

#[test]
fn degenerate_images_trace_to_nothing_or_little() {
    let s = Settings {
        mode: Mode::Color,
        ..Settings::default()
    };
    for (w, h) in [(0, 0), (1, 1), (1, 50), (3, 3)] {
        let src = RgbaImage::from_pixel(w, h, Rgba([10, 20, 30, 255]));
        let t = trace_image(&src, &s, &job()).unwrap();
        assert!(t.colors.len() <= 1);
        for c in &t.colors {
            for sub in &c.path.subpaths {
                for a in &sub.anchors {
                    assert!(a.p.x.is_finite() && a.after.y.is_finite());
                }
            }
        }
    }
    // Transparent: nothing.
    let clear = RgbaImage::new(40, 40);
    assert!(trace_image(&clear, &s, &job()).unwrap().colors.is_empty());
    // A single color: one path, the whole image.
    let flat = RgbaImage::from_pixel(40, 30, Rgba([200, 100, 0, 255]));
    let t = trace_image(&flat, &s, &job()).unwrap();
    assert_eq!(t.colors.len(), 1);
    assert_eq!(t.colors[0].color, [200, 100, 0]);
    assert!(differing(&flat, &t, 2) < 0.001);
    // Out of range settings.
    let odd = Settings {
        colors: 1000,
        paths: f32::NAN,
        corners: -5.0,
        noise: 0,
        ..s
    };
    assert!(trace_image(&shapes(), &odd, &job()).is_some());
    // Large images are reduced.
    assert_eq!(reduced_size((2000, 2000)), None);
    let (w, h) = reduced_size((8000, 4000)).unwrap();
    assert!(w as u64 * h as u64 <= MAX_PIXELS && w == 2 * h);
}

#[test]
fn a_cancelled_tracing_gives_nothing() {
    let j = job();
    j.cancel.store(true, Ordering::Relaxed);
    assert!(trace_image(&shapes(), &Settings::default(), &j).is_none());
    // Done: the progress is full.
    let j = job();
    trace_image(&shapes(), &Settings::default(), &j).unwrap();
    assert_eq!(j.progress.load(Ordering::Relaxed), 1000);
}

/// A photo-like picture: color fields, edges and grain everywhere.
fn photo(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let n = ((x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)).wrapping_mul(2_654_435_761) >> 27)
            as f32;
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let r = 128.0 + 90.0 * (fx * 13.0).sin() + n;
        let g = 128.0 + 90.0 * (fy * 11.0).cos() - n;
        let b = 128.0 + 80.0 * ((fx + fy) * 17.0).sin() + n;
        Rgba([r as u8, g as u8, b as u8, 255])
    })
}

/// Traces `src` with `s`, cancelled as soon as the progress reaches
/// `at` (thousandths): how long it took to give up, and the progress then.
fn cancelled_at(src: &RgbaImage, s: &Settings, at: u32) -> (std::time::Duration, u32) {
    let j = job();
    let (lag, progress) = std::thread::scope(|scope| {
        let watch = scope.spawn(|| {
            while j.progress.load(Ordering::Relaxed) < at {
                std::hint::spin_loop();
            }
            j.cancel.store(true, Ordering::Relaxed);
            Instant::now()
        });
        let out = trace_image(src, s, &j);
        let end = Instant::now();
        assert!(out.is_none(), "cancelled");
        let from = watch.join().unwrap();
        (end - from, j.progress.load(Ordering::Relaxed))
    });
    (lag, progress)
}

/// A tracing cancelled while it clusters the colors, removes the specks
/// or outlines gives up within that phase, at a fraction of its time.
#[test]
fn a_tracing_gives_up_within_the_phase_it_is_cancelled_in() {
    let src = photo(2000, 2000);
    let s = Preset::SixteenColors.settings();
    let t0 = Instant::now();
    trace_image(&src, &s, &job()).unwrap();
    let whole = t0.elapsed();
    for (at, ends) in [
        (phase::SAMPLED, phase::CLUSTERED),
        (phase::QUANTIZED, phase::DESPECKLED),
        (phase::DESPECKLED + 0.05, 1.0),
    ] {
        let (lag, progress) = cancelled_at(&src, &s, (at * 1000.0) as u32);
        assert!((progress as f32) < ends * 1000.0, "{at}: went on to {progress}");
        assert!(lag < whole / 2, "{at}: {lag:?} of {whole:?}");
    }
}

/// Black and white too reports its progress in many steps, not 20 % then
/// done.
#[test]
fn black_and_white_progress_moves_in_many_steps() {
    let src = photo(2000, 2000);
    let s = Settings {
        noise: 2,
        ..Settings::default()
    };
    let j = job();
    let done = std::sync::atomic::AtomicBool::new(false);
    let seen = std::thread::scope(|scope| {
        let watch = scope.spawn(|| {
            let mut seen = Vec::new();
            while !done.load(Ordering::Relaxed) {
                let p = j.progress.load(Ordering::Relaxed);
                if seen.last() != Some(&p) {
                    seen.push(p);
                }
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
            seen
        });
        trace_image(&src, &s, &j).unwrap();
        done.store(true, Ordering::Relaxed);
        watch.join().unwrap()
    });
    let outlining = seen
        .iter()
        .filter(|&&p| p > (phase::DESPECKLED * 1000.0) as u32 && p < 1000)
        .count();
    assert!(outlining >= 5, "{seen:?}");
    assert_eq!(j.progress.load(Ordering::Relaxed), 1000);
}

/// The rendering of a tracing can be cancelled, and reports what follows
/// the tracing's share.
#[test]
fn a_rendering_reports_its_progress_and_can_be_cancelled() {
    let t = trace_image(&shapes(), &Preset::SixColors.settings(), &job()).unwrap();
    let j = Job::with_share(0.7);
    let image = t.render_unless(1.0, &j).unwrap();
    assert_eq!(image, t.render(1.0));
    assert_eq!(j.progress.load(Ordering::Relaxed), 1000);
    let j = Job::with_share(0.7);
    j.cancel.store(true, Ordering::Relaxed);
    assert!(t.render_unless(1.0, &j).is_none());
}

#[test]
fn presets_are_valid() {
    for p in Preset::ALL {
        let s = p.settings();
        assert_eq!(s, s.sanitized(), "{p:?}");
    }
}

#[test]
fn a_reduced_image_is_traced_at_its_size() {
    // 3000 × 1500 > 4 MP: traced reduced, the paths at full size.
    let src = RgbaImage::from_fn(3000, 1500, |x, _| {
        if x < 1500 {
            Rgba([0, 0, 0, 255])
        } else {
            Rgba([255; 4])
        }
    });
    let t = trace_image(&src, &Settings::default(), &job()).unwrap();
    assert!(t.reduced.is_some());
    let black = t.colors.iter().find(|c| c.color == [0, 0, 0]).unwrap();
    let b = black.path.bounds().unwrap();
    assert!((b.max.x - 1500.0).abs() < 4.0, "{b:?}");
    assert!((b.max.y - 1500.0).abs() < 2.0, "{b:?}");
}

/// The user's sample logo (an Illustrator file, read only), rendered by
/// the PDF import then traced with each preset: pixel difference, anchors
/// and time. `ATELIER_TRACE_SAMPLE`: the file; `ATELIER_TRACE_OUT`: a
/// folder for the renderings.
#[test]
#[ignore]
fn trace_sample_logo() {
    use crate::pdf::{CropTo, Look, PdfFile};
    let path = std::env::var("ATELIER_TRACE_SAMPLE").expect("ATELIER_TRACE_SAMPLE");
    let out = std::env::var("ATELIER_TRACE_OUT").ok();
    let data = std::fs::read(&path).unwrap();
    let file = PdfFile::from_bytes(std::sync::Arc::new(data), path.ends_with(".ai")).unwrap();
    let source = file.source(0, CropTo::BoundingBox).unwrap();
    let size = source.pixels_at(150.0);
    let look = Look {
        white: false,
        anti_aliased: true,
    };
    let src = source.render(size, look, None, None).unwrap();
    if let Some(o) = &out {
        src.save(format!("{o}/source.png")).unwrap();
    }
    for p in Preset::ALL {
        let start = Instant::now();
        let t = trace_image(&src, &p.settings(), &job()).unwrap();
        let time = start.elapsed();
        let diff = differing(&src, &t, 24);
        println!(
            "{p:?}: {}x{} px, {} colors, {} paths, {} anchors, {:.2} % pixels off, {:.0} ms",
            size.0,
            size.1,
            t.colors.len(),
            t.path_count(),
            t.anchor_count(),
            diff * 100.0,
            time.as_secs_f64() * 1000.0
        );
        if let Some(o) = &out {
            t.render(1.0).save(format!("{o}/{p:?}.png")).unwrap();
        }
    }
}
