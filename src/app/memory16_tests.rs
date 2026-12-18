//! Memory of painting through the app: brush strokes keep only the tiles
//! they change in the history, new layers only what they hold, and undo
//! and redo give back each pixel tool's work exactly.

use super::*;
use egui_kittest::Harness;
use image::{Rgba, RgbaImage};

type H = Harness<'static, AtelierApp>;

fn noise(w: u32, h: u32, seed: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let v = x
            .wrapping_mul(2654435761)
            .wrapping_add(y.wrapping_mul(40503))
            .wrapping_add(seed.wrapping_mul(7919));
        Rgba([(v >> 3) as u8, (v >> 11) as u8, (v >> 19) as u8, 255])
    })
}

/// `image` as a document, at 100 % (`actual`) or fitted.
fn app_with(image: RgbaImage, actual: bool) -> H {
    i18n::set_lang(Lang::En);
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .build_eframe(move |cc| {
            let mut app = AtelierApp::new(cc, None);
            app.doc = Some(Document::new(image.clone(), None));
            app
        });
    if actual {
        let app = h.state_mut();
        (app.zoom, app.pan, app.fit_pending) = (1.0, Vec2::ZERO, None);
    }
    h.run_steps(3);
    h
}

fn doc(h: &H) -> &Document {
    h.state().doc.as_ref().unwrap()
}

fn screen(h: &H, x: f32, y: f32) -> Pos2 {
    h.state().last_view.unwrap().to_screen(pos2(x, y))
}

fn button(h: &mut H, at: Pos2, pressed: bool, m: Modifiers) {
    h.event(egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: m,
    });
    h.run_steps(1);
}

/// A drag through `path` (canvas coordinates).
fn drag(h: &mut H, path: &[(f32, f32)]) {
    let start = screen(h, path[0].0, path[0].1);
    h.hover_at(start);
    h.run_steps(1);
    button(h, start, true, Modifiers::NONE);
    let mut end = start;
    for &(x, y) in &path[1..] {
        end = screen(h, x, y);
        h.hover_at(end);
        h.run_steps(1);
    }
    button(h, end, false, Modifiers::NONE);
    h.run_steps(1);
}

/// A click at canvas point (x, y), with `m` held.
fn click(h: &mut H, (x, y): (f32, f32), m: Modifiers) {
    let at = screen(h, x, y);
    h.event(egui::Event::ModifiersChanged(m));
    h.hover_at(at);
    h.run_steps(1);
    button(h, at, true, m);
    button(h, at, false, m);
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(1);
}

/// Runs frames until no work is left in the background.
fn settle(h: &mut H) {
    for _ in crate::testing::patience() {
        h.run_steps(1);
        let a = h.state();
        if !a.retouch.busy()
            && !a.filters.working()
            && !a.liquify.applying()
            && !a.transform_pending()
            && !a.transform_busy()
            && !a.actions.playing()
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("background work not done");
}

/// A 40 px stroke at (x, y).
fn small_stroke(h: &mut H, x: f32, y: f32) {
    drag(h, &[(x, y), (x + 20.0, y + 15.0), (x + 40.0, y + 30.0)]);
    settle(h);
}

/// 50 small brush strokes on a 24 MP picture: all of them can be undone
/// (the history keeps the tiles they change, not the layer each time).
#[test]
fn small_strokes_on_24_mp_keep_their_undo_steps() {
    let mut h = app_with(noise(6000, 4000, 9), false);
    h.state_mut().set_tool(Tool::Brush);
    h.state_mut().brush_size = 20.0;
    h.run_steps(2);
    let layer = 6000 * 4000 * 4;
    let mut last = 0;
    for i in 0..50 {
        small_stroke(
            &mut h,
            300.0 + 250.0 * (i % 20) as f32,
            400.0 + 1000.0 * (i / 20) as f32,
        );
        let bytes = doc(&h).history_bytes();
        // From the third on (the picture is in tiles from the second).
        if i > 1 {
            // A 40 px stroke covers at most 4 tiles of 128 px.
            assert!(
                bytes - last <= 4 * 128 * 128 * 4,
                "stroke {i}: {} bytes",
                bytes - last
            );
        }
        last = bytes;
    }
    assert_eq!(doc(&h).history().0.len(), 50, "every stroke kept");
    // The picture once (in whole tiles), and the strokes' tiles.
    assert!(
        last < layer * 103 / 100 + 50 * 4 * 128 * 128 * 4,
        "{last} bytes of history"
    );
}

/// 20 new layers with a small stroke each: each holds its stroke, not
/// the canvas.
#[test]
fn new_layers_with_a_stroke_keep_to_it() {
    let mut h = app_with(noise(6000, 4000, 3), false);
    h.state_mut().set_tool(Tool::Brush);
    h.state_mut().brush_size = 20.0;
    h.run_steps(2);
    for i in 0..20 {
        h.state_mut().run(Action::NewLayer);
        h.run_steps(2);
        small_stroke(&mut h, 300.0 + 250.0 * i as f32, 1000.0);
        let r = doc(&h).active_layer().rect();
        assert!(r.w > 0 && r.w <= 80 && r.h <= 80, "layer {i}: {r:?}");
    }
    let d = doc(&h);
    assert_eq!(d.layers.len(), 21);
    let pixels: usize = d.layers[1..].iter().map(|l| l.image().as_raw().len()).sum();
    assert!(pixels <= 20 * 80 * 80 * 4, "{pixels} bytes for 20 strokes");
}

/// Every layer: id, and the box of its visible pixels with their bytes
/// (some commands enlarge the layer to the canvas before their step:
/// the frame may differ, never the pixels).
type Snapshot = Vec<(u64, Option<PixelRect>, Vec<u8>)>;

fn snapshot(h: &H) -> Snapshot {
    doc(h)
        .layers
        .iter()
        .map(|l| {
            let b = l.content_bounds();
            let bytes = b.map_or_else(Vec::new, |b| {
                let (x, y) = ((b.x - l.offset.0) as u32, (b.y - l.offset.1) as u32);
                image::imageops::crop_imm(l.image(), x, y, b.w, b.h)
                    .to_image()
                    .into_raw()
            });
            (l.id, b, bytes)
        })
        .collect()
}

/// `act` changes the pixels; Ctrl+Z gives back exactly what was before,
/// Shift+Ctrl+Z exactly what it made.
fn round_trip(h: &mut H, what: &str, act: impl FnOnce(&mut H)) {
    let before = snapshot(h);
    let steps = doc(h).history().1;
    act(h);
    settle(h);
    let after = snapshot(h);
    assert!(after != before, "{what}: changed something");
    assert_eq!(doc(h).history().1, steps + 1, "{what}: one step");
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(2);
    let now = snapshot(h);
    assert!(now == before, "{what}: undone exactly");
    h.key_press_modifiers(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
    h.run_steps(2);
    assert!(snapshot(h) == after, "{what}: redone exactly");
}

fn with_tool(h: &mut H, tool: Tool) {
    h.state_mut().set_tool(tool);
    h.run_steps(1);
}

/// The pixel tools, on the picture and on a new layer, each undone and
/// redone: the states come back exactly.
#[test]
fn undo_and_redo_of_every_pixel_tool_are_exact() {
    let mut h = app_with(noise(800, 600, 5), true);
    h.state_mut().brush_size = 24.0;
    h.state_mut().hardness = 1.0;
    let strokes = |h: &mut H, on: &str| {
        for tool in [Tool::Brush, Tool::Eraser, Tool::Gradient] {
            round_trip(h, &format!("{tool:?} on {on}"), |h| {
                with_tool(h, tool);
                drag(h, &[(100.0, 100.0), (200.0, 160.0), (300.0, 180.0)]);
            });
        }
        round_trip(h, &format!("bucket on {on}"), |h| {
            with_tool(h, Tool::Bucket);
            click(h, (150.0, 140.0), Modifiers::NONE);
        });
        // A filter in a selection.
        let band = PixelRect {
            x: 120,
            y: 80,
            w: 300,
            h: 200,
        };
        h.state_mut().selection = Some(band.into());
        h.run_steps(2);
        round_trip(h, &format!("filter in a selection on {on}"), |h| {
            let f = crate::filters::FilterKind::GaussianBlur.initial();
            h.state_mut()
                .play_step(&crate::actions::Recorded::Filter { filter: f }, false)
                .unwrap();
        });
        h.state_mut().run(Action::Deselect);
        h.run_steps(1);
        round_trip(h, &format!("free transform on {on}"), |h| {
            let (a, b) = (0.1, 0.85);
            let t = crate::actions::Recorded::Transform {
                corners: [[a, a], [b, a], [b, b], [a, b]],
                frame: None,
            };
            h.state_mut().play_step(&t, false).unwrap();
        });
        round_trip(h, &format!("liquify on {on}"), |h| {
            h.state_mut().run(Action::Liquify);
            h.run_steps(3);
            // Across the middle of the workspace.
            let from = pos2(450.0, 450.0);
            h.hover_at(from);
            h.run_steps(1);
            h.drag_at(from);
            h.run_steps(1);
            for i in 1..=20 {
                h.hover_at(from + vec2(25.0 * i as f32, 0.0));
                h.run_steps(1);
            }
            button(h, from + vec2(500.0, 0.0), false, Modifiers::NONE);
            h.run_steps(1);
            h.key_press(Key::Enter);
            h.run_steps(2);
        });
    };
    // On the picture: the retouching tools, then the others.
    for tool in [Tool::Blur, Tool::Smudge, Tool::Dodge, Tool::SpotHealing] {
        round_trip(&mut h, &format!("{tool:?}"), |h| {
            with_tool(h, tool);
            drag(h, &[(400.0, 300.0), (450.0, 320.0), (500.0, 330.0)]);
        });
    }
    for tool in [Tool::CloneStamp, Tool::HealingBrush] {
        with_tool(&mut h, tool);
        click(&mut h, (600.0, 450.0), Modifiers::ALT);
        round_trip(&mut h, &format!("{tool:?}"), |h| {
            drag(h, &[(200.0, 400.0), (240.0, 420.0), (280.0, 430.0)]);
        });
    }
    strokes(&mut h, "the picture");
    // On a new layer: painted, enlarged and cut back.
    h.state_mut().run(Action::NewLayer);
    h.run_steps(2);
    round_trip(&mut h, "brush on a new layer", |h| {
        with_tool(h, Tool::Brush);
        drag(h, &[(500.0, 100.0), (520.0, 110.0)]);
    });
    strokes(&mut h, "a layer");
}
