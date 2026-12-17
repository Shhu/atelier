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
            .is_some_and(|w| w.running.is_none() && w.done.is_some())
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
