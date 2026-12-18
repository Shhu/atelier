//! Image Trace through the app: the window on a pixel layer, its preview
//! on the canvas, Trace into shape layers in a group (one undo step),
//! Cancel, layers that can't be traced.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use image::{Rgba, RgbaImage};

use super::*;

/// A black disc and a red square on white.
fn picture() -> RgbaImage {
    RgbaImage::from_fn(160, 100, |x, y| {
        if (x as f32 - 110.0).hypot(y as f32 - 50.0) < 30.0 {
            Rgba([0, 0, 0, 255])
        } else if (15..65).contains(&x) && (20..70).contains(&y) {
            Rgba([220, 20, 20, 255])
        } else {
            Rgba([255; 4])
        }
    })
}

fn app(image: RgbaImage, gpu: bool) -> Harness<'static, AtelierApp> {
    let b = Harness::builder().with_size([1400.0, 900.0]);
    let b = if gpu { b.wgpu() } else { b };
    let mut h = b.build_eframe(move |cc| {
        let mut app = AtelierApp::new(cc, None);
        app.doc = Some(Document::new(image.clone(), None));
        app
    });
    h.run_steps(3);
    h
}

fn settle(h: &mut Harness<'static, AtelierApp>, done: impl Fn(&AtelierApp) -> bool) {
    for _ in crate::testing::patience() {
        h.run_steps(1);
        if done(h.state()) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("not done: {}", h.state().status);
}

fn traced_shown(app: &AtelierApp) -> bool {
    app.preview_shown.is_some()
        && app
            .image_trace
            .window
            .as_ref()
            .is_some_and(|w| w.pending.is_none() && w.done.is_some())
}

fn doc<'a>(h: &'a Harness<'static, AtelierApp>) -> &'a Document {
    h.state().doc.as_ref().unwrap()
}

#[test]
fn image_trace_previews_then_makes_shape_layers_in_a_group() {
    let mut h = app(picture(), false);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(2);
    assert!(h.state().image_trace.window.is_some());
    // The preview: the Default preset, black and white.
    settle(&mut h, traced_shown);
    assert!(doc(&h).layers.len() == 1, "nothing added yet");
    // Six colors, chosen from the menu of presets.
    let six = t!("trc-preset-colors", count = 6);
    h.get_all_by_label(&t!("trc-preset"))
        .last()
        .unwrap()
        .click();
    h.run_steps(2);
    h.get_by_label(&six).click();
    h.run_steps(2);
    let w = h.state().image_trace.window.as_ref().unwrap();
    assert_eq!(w.settings.mode, crate::vector::image_trace::Mode::Color);
    settle(&mut h, traced_shown);
    // Trace: the colors as shape layers, in a group, one step.
    let steps = doc(&h).history_step();
    h.key_press(egui::Key::Enter);
    settle(&mut h, |a| !a.image_trace.busy());
    let d = doc(&h);
    assert_eq!(d.history_step(), steps + 1);
    let shapes: Vec<&Layer> = d.layers.iter().filter(|l| l.shape.is_some()).collect();
    assert_eq!(shapes.len(), 3, "white, red and black");
    assert!(shapes.iter().all(|l| l.depth == 1));
    let group = d.active_layer();
    assert!(group.is_group());
    assert_eq!(group.name, t!("trc-group-name"));
    assert!(h.state().preview_shown.is_none());
    // The layers show what the picture did.
    let composite = d.composite(d.full_rect(), None);
    assert_eq!(composite.get_pixel(110, 50).0, [0, 0, 0, 255]);
    assert_eq!(composite.get_pixel(40, 45).0[0..3], [220, 20, 20]);
    // Undone at once.
    h.state_mut().run(Action::Undo);
    h.run_steps(2);
    assert_eq!(doc(&h).layers.len(), 1);
}

#[test]
fn image_trace_cancel_leaves_the_document_alone() {
    let mut h = app(picture(), false);
    h.state_mut().run(Action::ImageTrace);
    settle(&mut h, traced_shown);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().image_trace.busy());
    assert!(h.state().preview_shown.is_none());
    assert_eq!(doc(&h).layers.len(), 1);
    assert!(!doc(&h).can_undo());
}

#[test]
fn image_trace_without_preview_traces_on_trace() {
    let mut h = app(picture(), false);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(1);
    h.state_mut().image_trace.window.as_mut().unwrap().preview = false;
    h.run_steps(2);
    h.state_mut().image_trace.window.as_mut().unwrap().group = false;
    h.key_press(egui::Key::Enter);
    settle(&mut h, |a| !a.image_trace.busy());
    let d = doc(&h);
    // Black and white: two layers, not grouped.
    assert_eq!(d.layers.len(), 3);
    assert!(d.layers.iter().all(|l| l.depth == 0 && !l.is_group()));
}

#[test]
fn image_trace_refuses_layers_without_pixels() {
    let mut h = app(picture(), false);
    h.state_mut().run(Action::NewGroup);
    h.run_steps(1);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(1);
    assert!(h.state().image_trace.window.is_none());
    assert_eq!(h.state().status.to_string(), t!("trc-status-no-pixels"));
}

/// A noisy picture, slow enough to trace that a tracing is under way for
/// a few frames.
fn noisy(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let n = (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)).wrapping_mul(2_654_435_761) >> 24;
        let v = ((x / 7 + y / 5) % 3 * 90) as u8;
        Rgba([v.wrapping_add(n as u8 / 4), 255 - v, (n as u8) / 2 + 60, 255])
    })
}

fn window<'a>(h: &'a Harness<'static, AtelierApp>) -> &'a super::image_trace_ui::TraceWindow {
    h.state().image_trace.window.as_deref().unwrap()
}

/// A slider dragged traces nothing while it moves, then once where it
/// rests, on the window's one thread (not a thread per frame).
#[test]
fn a_slider_drag_traces_once_it_rests_on_one_thread() {
    let mut h = app(noisy(900, 600), false);
    h.state_mut().run(Action::ImageTrace);
    settle(&mut h, traced_shown);
    assert_eq!(window(&h).made.0, 1);
    let orders = window(&h).made.1;
    // The Threshold slider's track, under its field.
    let field = h.get_by_label(&t!("trc-threshold")).rect();
    let from = egui::pos2(field.right() - 200.0, field.bottom() + 17.0);
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    let before = window(&h).settings;
    for i in 1..=12 {
        h.hover_at(from + egui::vec2(i as f32 * 6.0, 0.0));
        h.run_steps(1);
    }
    let w = window(&h);
    assert_ne!(w.settings, before, "the threshold moved");
    assert_eq!(w.made.1, orders, "nothing traced while it moves");
    // At rest, the button still down: traced, once.
    h.run_steps(2);
    assert_eq!(window(&h).made.1, orders + 1);
    h.event(egui::Event::PointerButton {
        pos: from + egui::vec2(72.0, 0.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    settle(&mut h, traced_shown);
    let w = window(&h);
    assert_eq!(w.made, (1, orders + 1, false), "one thread, one more tracing");
    assert_eq!(w.done.as_ref().unwrap().0, w.settings);
}

/// Settings changed at every frame (typed, or set by a script) keep one
/// thread and one tracing at a time: each change cancels the one before.
#[test]
fn settings_changed_at_every_frame_cancel_the_tracing_before() {
    let mut h = app(noisy(1200, 800), false);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(1);
    let mut jobs = Vec::new();
    for i in 0..15u8 {
        h.state_mut().image_trace.window.as_mut().unwrap().settings.threshold = 60 + i * 8;
        h.run_steps(1);
        jobs.push(Arc::clone(&window(&h).pending.as_ref().unwrap().job));
    }
    assert_eq!(window(&h).made.0, 1, "one thread");
    let (last, older) = jobs.split_last().unwrap();
    assert!(older.iter().all(|j| j.cancelled()));
    assert!(!last.cancelled());
    settle(&mut h, traced_shown);
}

/// The window going away (its layer no longer active) cancels its tracing
/// and ends its thread.
#[test]
fn a_window_closed_implicitly_stops_its_tracing_and_thread() {
    let mut h = app(noisy(2400, 1600), false);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(1);
    let job = Arc::clone(&window(&h).pending.as_ref().unwrap().job);
    let hold = window(&h).thread_hold().unwrap();
    h.state_mut().run(Action::NewLayer);
    h.run_steps(2);
    assert!(h.state().image_trace.window.is_none());
    assert!(job.cancelled());
    for _ in crate::testing::patience() {
        if hold.upgrade().is_none() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the window's thread is still there");
}

/// A tracing that fails isn't tried again at every frame; other settings
/// are, on the same thread.
#[test]
fn a_failed_tracing_is_not_retried_at_every_frame() {
    let mut h = app(picture(), false);
    h.state_mut().run(Action::ImageTrace);
    h.state_mut().image_trace.window.as_mut().unwrap().made.2 = true;
    h.run_steps(1);
    settle(&mut h, |a| {
        a.image_trace.window.as_ref().unwrap().pending.is_none()
    });
    h.run_steps(10);
    let w = window(&h);
    assert_eq!(w.made, (1, 1, false));
    assert!(h.state().preview_shown.is_none());
    let failed = t!("trc-failed");
    assert!(h.query_by_label_contains(&failed).is_some());
    // Other settings: traced.
    h.state_mut().image_trace.window.as_mut().unwrap().settings.threshold = 90;
    settle(&mut h, traced_shown);
    assert_eq!(window(&h).made.0, 1, "the thread lived on");
}

/// Trace makes the layers on the window's thread: the frame of the click
/// adds nothing yet, a later one adds them all.
#[test]
fn trace_makes_the_layers_off_the_ui_thread() {
    let mut h = app(picture(), false);
    h.state_mut().run(Action::ImageTrace);
    settle(&mut h, traced_shown);
    h.key_press(egui::Key::Enter);
    assert!(h.state().image_trace.busy());
    assert_eq!(doc(&h).layers.len(), 1, "not on the frame of the click");
    settle(&mut h, |a| !a.image_trace.busy());
    let d = doc(&h);
    assert_eq!(d.layers.len(), 4, "the group and its two layers");
    // The shapes are where the picture was.
    let composite = d.composite(d.full_rect(), None);
    assert_eq!(composite.get_pixel(110, 50).0, [0, 0, 0, 255]);
}

/// Traced in colors, a picture makes layers spanning the canvas, each
/// keeping only the coverage of what its color covers: shown, in the
/// Layers panel too, no image is kept for them.
#[test]
fn traced_layers_keep_only_what_their_colors_cover() {
    let waves = RgbaImage::from_fn(1200, 900, |x, y| {
        let (fx, fy) = (x as f32 / 1200.0, y as f32 / 900.0);
        let c = |a: f32| (128.0 + 120.0 * a) as u8;
        Rgba([c((fx * 9.0).sin()), c((fy * 7.0).cos()), c(((fx + fy) * 5.0).sin()), 255])
    });
    let mut h = app(waves, false);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(1);
    {
        let w = h.state_mut().image_trace.window.as_mut().unwrap();
        w.settings.mode = crate::vector::image_trace::Mode::Color;
        w.settings.colors = 16;
        w.preset = None;
    }
    settle(&mut h, traced_shown);
    h.key_press(egui::Key::Enter);
    settle(&mut h, |a| !a.image_trace.busy() && a.image_trace.window.is_none());
    h.run_steps(5);
    let shapes: Vec<&Layer> = doc(&h).layers.iter().filter(|l| l.shape.is_some()).collect();
    assert!(shapes.len() >= 10, "{} layers", shapes.len());
    let images: usize = shapes.iter().map(|l| l.size().0 as usize * l.size().1 as usize * 4).sum();
    let kept: usize = shapes.iter().map(|l| l.pixel_bytes()).sum();
    assert!(kept * 6 <= images, "{kept} bytes for {images} of images");
}

/// Layers that would need more memory than is free aren't made: the
/// window comes back, for other settings.
#[test]
fn layers_needing_more_memory_than_is_free_are_not_made() {
    let mut h = app(picture(), false);
    h.state_mut().run(Action::ImageTrace);
    settle(&mut h, traced_shown);
    crate::document::set_test_free_memory(Some(10_000));
    h.key_press(egui::Key::Enter);
    settle(&mut h, |a| a.image_trace.window.is_some());
    crate::document::set_test_free_memory(None);
    assert_eq!(doc(&h).layers.len(), 1);
    // A few hundred kilobytes: in megabytes (not "about 0 GB").
    let said = t!("trc-status-low-memory", memory = i18n::memory(1));
    assert!(said.contains("1\u{a0}MB"), "{said}");
    assert_eq!(h.state().status.to_string(), said);
    assert!(!doc(&h).can_undo());
    // With the memory: made.
    h.key_press(egui::Key::Enter);
    settle(&mut h, |a| !a.image_trace.busy());
    assert_eq!(doc(&h).layers.len(), 4);
}

/// The layer's pixels are shared with the window, not copied.
#[test]
fn the_window_shares_the_layers_pixels() {
    let mut h = app(picture(), false);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(1);
    let layer = doc(&h).active_layer().shared_image();
    assert!(Arc::ptr_eq(&layer, window(&h).source()));
}

/// A large layer is previewed at the size traced (4 MP at most), then
/// brought to its size.
#[test]
fn a_large_layer_is_previewed_at_the_size_traced() {
    let mut h = app(noisy(3000, 2000), false);
    h.state_mut().run(Action::ImageTrace);
    settle(&mut h, traced_shown);
    let w = window(&h);
    let t = &w.done.as_ref().unwrap().1;
    let scale = super::image_trace_ui::preview_scale(t);
    let (pw, ph) = (3000.0 * scale, 2000.0 * scale);
    assert!((pw * ph) as u64 <= crate::vector::image_trace::MAX_PIXELS);
    let shown = h.state().preview_shown.as_ref().unwrap();
    assert_eq!(shown.image.dimensions(), (3000, 2000));
}

/// Capture of the window over a picture (`ATELIER_TRACE_IMAGE`: an image
/// file, else a generated one; `ATELIER_TRACE_PRESET`: a preset's index;
/// `ATELIER_TRACE_ADVANCED`: open the advanced settings;
/// `ATELIER_TRACE_APPLY`: trace, the Layers panel showing the result).
#[test]
#[ignore = "needs a graphics renderer"]
fn capture_image_trace() {
    if std::env::var("ATELIER_LANG").as_deref() == Ok("fr") {
        crate::i18n::set_lang(crate::i18n::Lang::Fr);
    }
    let image = match std::env::var("ATELIER_TRACE_IMAGE") {
        Ok(path) => {
            let src = image::open(path).unwrap().to_rgba8();
            // On white, like a placed picture.
            let mut out = RgbaImage::from_pixel(src.width(), src.height(), Rgba([255; 4]));
            image::imageops::overlay(&mut out, &src, 0, 0);
            out
        }
        Err(_) => picture(),
    };
    let mut h = app(image, true);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(2);
    if let Some(i) = std::env::var("ATELIER_TRACE_PRESET")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        let p = crate::vector::image_trace::Preset::ALL[i];
        let w = h.state_mut().image_trace.window.as_mut().unwrap();
        (w.preset, w.settings) = (Some(p), p.settings());
    }
    if std::env::var("ATELIER_TRACE_ADVANCED").is_ok() {
        h.state_mut().image_trace.window.as_mut().unwrap().advanced = true;
    }
    settle(&mut h, traced_shown);
    if std::env::var("ATELIER_TRACE_APPLY").is_ok() {
        h.key_press(egui::Key::Enter);
        settle(&mut h, |a| !a.image_trace.busy());
    }
    h.run_steps(5);
    let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "trace.png".into());
    h.render().expect("a renderer").save(out).expect("written");
}

/// Trace being applied: the window's close waits for its layers, and its
/// Cancel names the command, as the other jobs do (not the layer).
#[test]
fn trace_applying_holds_the_close_and_says_its_command() {
    let mut h = app(noisy(2000, 1500), false);
    h.state_mut().run(Action::ImageTrace);
    h.run_steps(1);
    h.state_mut().image_trace.window.as_mut().unwrap().preview = false;
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(1);
    assert!(h.state().image_trace.applying(), "{}", h.state().status);
    assert!(h.state().work_under_way(), "the close waits for the layers");
    h.key_press(egui::Key::Escape);
    h.run_steps(1);
    assert!(!h.state().image_trace.busy());
    let name = t!("trc-title");
    assert_eq!(h.state().status, t!("retouch-status-cancelled", name = name.as_str()));
    assert_eq!(doc(&h).layers.len(), 1);
}

/// Traces reach millions of anchor points: the window and the status say
/// them with their thousands grouped ("12,345").
#[test]
fn anchor_counts_have_their_thousands_grouped() {
    let mut h = app(noisy(300, 200), false);
    h.state_mut().run(Action::ImageTrace);
    settle(&mut h, traced_shown);
    let anchors = window(&h).done.as_ref().unwrap().1.anchor_count();
    assert!(anchors >= 1000, "{anchors} anchors");
    let grouped = i18n::grouped(anchors as u64);
    assert!(grouped.contains(','));
    // The window's line ends with the count, grouped.
    h.get_by_label_contains(&format!("Anchors: {grouped}"));
    h.key_press(egui::Key::Enter);
    settle(&mut h, |a| !a.image_trace.busy());
    let status = h.state().status.to_string();
    assert!(status.contains(&format!("{grouped} anchor points")), "{status}");
}
