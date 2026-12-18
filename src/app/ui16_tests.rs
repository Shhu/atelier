//! Widgets, dialogs and texts: keyboard focus, hit targets, clipped
//! previews, status messages, tool groups.

use crate::app::*;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _, by};
use crate::vector::{Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};

type H = Harness<'static, AtelierApp>;

fn shapes_doc() -> Document {
    let mut doc = Document::new(
        image::RgbaImage::from_pixel(420, 560, image::Rgba([244, 241, 234, 255])),
        None,
    );
    let image = image::RgbaImage::from_pixel(90, 30, image::Rgba([255, 120, 40, 255]));
    doc.add_layer("Cloud".into(), image, (40, 60));
    for (x, color) in [(20.0, [220, 0, 0]), (150.0, [0, 0, 220])] {
        let live = Live::new(ShapeKind::Rectangle, Bounds::of(pt(x, 40.0), pt(x + 40.0, 80.0)));
        let stroke = ShapeStroke { paint: Paint::Color([0, 0, 0]), width: 4.0, ..Default::default() };
        doc.add_shape_layer("Rect".into(), "Rect", Shape::live(live, Paint::Color(color), stroke));
    }
    doc
}

fn builder(w: f32, h: f32) -> egui_kittest::HarnessBuilder<AtelierApp> {
    Harness::builder().with_size([w, h])
}

fn start(b: egui_kittest::HarnessBuilder<AtelierApp>, lang: Lang) -> H {
    i18n::set_lang(lang);
    let mut h = b.build_eframe(|cc| {
        let mut app = AtelierApp::new(cc, None);
        app.doc = Some(shapes_doc());
        app
    });
    h.run_steps(4);
    h
}

fn app(w: f32, h: f32) -> H {
    start(builder(w, h), Lang::En)
}

/// The pixel layer active ("Cloud").
fn on_pixels(h: &mut H) {
    let app = h.state_mut();
    let doc = app.doc.as_mut().unwrap();
    doc.active = 1;
    app.layer_set = vec![doc.layers[1].id];
    h.run_steps(2);
}

/// Both shape layers selected.
fn on_shapes(h: &mut H) {
    let app = h.state_mut();
    let doc = app.doc.as_mut().unwrap();
    doc.active = 3;
    app.layer_set = doc.layers[2..].iter().map(|l| l.id).collect();
    h.run_steps(2);
}

// ---- Captures (FR, offscreen) --------------------------------------------

fn wait_until(h: &mut H, done: impl Fn(&AtelierApp) -> bool) {
    for _ in 0..400 {
        h.step();
        if done(h.state()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    h.run_steps(6);
}

/// `UI16_SHOTS=dir cargo test ui16_shots -- --ignored`
#[test]
#[ignore = "needs a graphics renderer"]
fn ui16_shots() {
    let dir = std::env::var("UI16_SHOTS").unwrap_or_else(|_| ".".into());
    let only = std::env::var("UI16_ONLY").ok();
    type Setup = Box<dyn Fn(&mut H)>;
    let act = |a: fn() -> Action| -> Setup { Box::new(move |h: &mut H| h.state_mut().run(a())) };
    let tabs = |a: fn() -> Action, n: usize| -> Setup {
        Box::new(move |h: &mut H| {
            h.state_mut().run(a());
            h.run_steps(4);
            for _ in 0..n {
                h.key_press(egui::Key::Tab);
                h.run_steps(3);
            }
        })
    };
    let pixels = |a: fn() -> Action, ready: fn(&AtelierApp) -> bool| -> Setup {
        Box::new(move |h: &mut H| {
            on_pixels(h);
            h.state_mut().run(a());
            wait_until(h, ready);
        })
    };
    let shapes = |a: fn() -> Action| -> Setup {
        Box::new(move |h: &mut H| {
            on_shapes(h);
            h.state_mut().run(a());
        })
    };
    let tool = |t: fn() -> Tool| -> Setup {
        Box::new(move |h: &mut H| {
            h.state_mut().set_tool(t());
            h.run_steps(2);
            h.hover_at(pos2(500.0, 400.0));
        })
    };
    use vector_tools::ShapeTool;
    let list: Vec<(&str, f32, f32, Setup)> = vec![
        ("workspace", 1280.0, 720.0, Box::new(|_: &mut H| {})),
        ("focus-image-size-tab2", 1280.0, 720.0, tabs(|| Action::ImageSize, 2)),
        ("focus-layer-style-tab3", 1280.0, 720.0, tabs(|| Action::LayerStyle(None), 3)),
        ("focus-canvas-size-tab5", 1280.0, 720.0, tabs(|| Action::CanvasSize, 5)),
        ("focus-new-document-tab3", 1280.0, 720.0, tabs(|| Action::NewDocument, 3)),
        ("focus-offset-path-tab2", 1280.0, 720.0, Box::new(|h: &mut H| {
            on_shapes(h);
            h.state_mut().run(Action::VectorOps(vector_ops::Command::OffsetPath));
            h.run_steps(4);
            for _ in 0..2 {
                h.key_press(egui::Key::Tab);
                h.run_steps(3);
            }
        })),
        ("wave-focus", 1280.0, 720.0, pixels(|| Action::Filter(FilterKind::Wave), |_| true)),
        ("layer-style-opacity", 1280.0, 720.0, act(|| Action::LayerStyle(None))),
        ("liquify-1280x720", 1280.0, 720.0, pixels(|| Action::Liquify, |_| true)),
        ("liquify-1024x560", 1024.0, 560.0, pixels(|| Action::Liquify, |_| true)),
        ("camera-raw-1280x720", 1280.0, 720.0, pixels(|| Action::CameraRawFilter, |a| a.camera_raw.open())),
        ("camera-raw-1024x560", 1024.0, 560.0, pixels(|| Action::CameraRawFilter, |a| a.camera_raw.open())),
        ("status-long-1024", 1024.0, 640.0, Box::new(|h: &mut H| {
            h.state_mut().status.set(
                "Impossible d'enregistrer « affiche-printemps-version-finale-définitive-2.png » : le disque est plein ou le dossier est protégé en écriture ; essayez un autre emplacement",
            );
        })),
        ("export-as", 1280.0, 720.0, Box::new(|h: &mut H| {
            h.state_mut().capture_automate("export-as");
            for _ in 0..100 {
                h.step();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        })),
        ("image-trace", 1280.0, 720.0, pixels(|| Action::ImageTrace, |_| true)),
        ("vop-grid", 1280.0, 720.0, shapes(|| Action::VectorOps(vector_ops::Command::Grid))),
        ("vop-mirror", 1280.0, 720.0, shapes(|| Action::VectorOps(vector_ops::Command::Mirror))),
        ("tool-star", 1280.0, 720.0, tool(|| Tool::Shape(ShapeTool::Star))),
        ("tool-arc", 1280.0, 720.0, tool(|| Tool::Shape(ShapeTool::Arc))),
        ("tool-rectgrid", 1280.0, 720.0, tool(|| Tool::Shape(ShapeTool::RectGrid))),
        ("tool-polargrid", 1280.0, 720.0, tool(|| Tool::Shape(ShapeTool::PolarGrid))),
    ];
    for (name, w, hgt, setup) in list {
        if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            continue;
        }
        let mut h = start(builder(w, hgt).wgpu(), Lang::Fr);
        setup(&mut h);
        h.run_steps(6);
        h.render().expect("a renderer").save(format!("{dir}/{name}.png")).expect("written");
        eprintln!("captured {name}");
    }
    i18n::set_lang(Lang::En);
}

// ---- Dialog slider fields --------------------------------------------------

fn nodes_with_role(h: &H, role: Role) -> Vec<egui::Rect> {
    h.query_all(by().predicate(move |n| n.role() == role))
        .map(|n| n.rect())
        .collect()
}

/// Clicks at `pos` (press and release, real pointer events).
fn click_at(h: &mut H, pos: egui::Pos2) {
    h.drag_at(pos);
    h.run_steps(1);
    h.drop_at(pos);
    h.run_steps(2);
}

fn focused_rect(h: &H) -> Option<egui::Rect> {
    let id = h.ctx.memory(|m| m.focused())?;
    h.ctx.read_response(id).map(|r| r.rect)
}

/// The value field of a dialog's slider takes the clicks over its whole
/// frame, not only over its digits ("5" was a 6.6 px target).
#[test]
fn slider_value_fields_take_clicks_over_their_frame() {
    let wave = || {
        let mut h = app(1280.0, 720.0);
        on_pixels(&mut h);
        h.state_mut().run(Action::Filter(FilterKind::Wave));
        h.run_steps(4);
        h
    };
    let h = wave();
    let fields = nodes_with_role(&h, Role::SpinButton);
    assert!(fields.len() >= 4, "the Wave fields: {fields:?}");
    for r in &fields {
        assert!(r.width() >= 28.0 && r.height() >= 22.0, "a field's target: {r:?}");
    }
    // A click on the left of the last field, far from its digits, edits
    // it; so does one on its unit.
    let r = *fields.last().unwrap();
    for at in [egui::pos2(r.left() + 3.0, r.center().y), egui::pos2(r.right() + 10.0, r.center().y)] {
        let mut h = wave();
        click_at(&mut h, at);
        let focused = focused_rect(&h).expect("the field took the keyboard");
        assert_eq!(focused.center().y, r.center().y, "{focused:?} for {at:?}");
    }
}

// ---- Workspaces in a dialog --------------------------------------------------

fn wheel_down(h: &mut H, at: egui::Pos2) {
    h.hover_at(at);
    h.run_steps(1);
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -400.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(30);
}

/// Liquify opens with its whole preview in sight (the body was sized on
/// the window rather than on the room dialogs have, and scrolled), and its
/// last tool can be scrolled to on a low window.
#[test]
fn liquify_fits_its_dialog() {
    for (w, hgt) in [(1280.0, 720.0), (1024.0, 560.0)] {
        let mut h = app(w, hgt);
        on_pixels(&mut h);
        h.state_mut().run(Action::Liquify);
        h.run_steps(6);
        let hidden = dialogs::hidden_body(&h.ctx, "liquify");
        assert!(hidden < 0.5, "{w}×{hgt}: {hidden} px of the body out of sight");
        let body = dialogs::dialog_bounds(&h.ctx);
        let zoom = |h: &H| {
            h.query_all(by().label(&t!("tool-zoom")))
                .map(|n| n.rect())
                .find(|r| r.left() > 38.0)
                .expect("Liquify's Zoom tool")
        };
        let first = zoom(&h);
        if first.bottom() > body.bottom() - 64.0 {
            wheel_down(&mut h, first.center() - vec2(0.0, 200.0));
            let scrolled = zoom(&h);
            assert!(scrolled.bottom() < body.bottom() - 64.0, "{w}×{hgt}: Zoom at {scrolled:?}");
        }
    }
}

/// Camera Raw: no second scroll bar beside its settings' own.
#[test]
fn camera_raw_fits_its_dialog() {
    for (w, hgt) in [(1280.0, 720.0), (1024.0, 560.0)] {
        let mut h = app(w, hgt);
        on_pixels(&mut h);
        h.state_mut().run(Action::CameraRawFilter);
        for _ in 0..400 {
            h.step();
            if h.state().camera_raw.open() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        h.run_steps(6);
        let hidden = dialogs::hidden_body(&h.ctx, "camera_raw");
        assert!(hidden < 0.5, "{w}×{hgt}: {hidden} px of the body out of sight");
    }
}

// ---- Status bar --------------------------------------------------------------

/// A message too long for the status bar ends within the window (cut with
/// "…", whole on hover) rather than running past its edge.
#[test]
fn a_long_status_message_ends_in_the_window() {
    let long = "Could not save \u{201c}spring-poster-final-final-version-2.png\u{201d}: the disk is full or the folder is write-protected; try another place, or free some room on the disk, close the other applications writing to it and save the document again";
    for doc in [true, false] {
        let mut h = app(1024.0, 640.0);
        if !doc {
            h.state_mut().doc = None;
        }
        h.state_mut().status.set(long);
        h.run_steps(3);
        let r = h.get_by_label(long).rect();
        assert!(r.right() <= 1024.0, "with a document: {doc}, ends at {}", r.right());
    }
}

// ---- Palette -------------------------------------------------------------------

/// WCAG contrast ratio of two opaque colors.
fn contrast(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| {
        let lin = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.039_28 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    };
    let (a, b) = (lum(a), lum(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `top` (premultiplied, maybe translucent) laid over opaque `under`.
fn over(top: Color32, under: Color32) -> Color32 {
    let k = 1.0 - top.a() as f32 / 255.0;
    let mix = |t: u8, u: u8| (t as f32 + u as f32 * k).round() as u8;
    Color32::from_rgb(mix(top.r(), under.r()), mix(top.g(), under.g()), mix(top.b(), under.b()))
}

/// Text of the palette is at least 4.5:1 on what it is drawn over: labels
/// on hovered buttons and selected rows ("fx"), secondary text on the
/// selection, disabled text on the panels and on a disabled button, the
/// label of a disabled control (faded by egui); wells show on windows.
#[test]
fn palette_text_contrast() {
    use ui_kit::color::*;
    let disabled_button = ui_kit::button_colors(ui_kit::Kind::Normal, false, false).0;
    let ctx = egui::Context::default();
    ui_kit::install(&ctx);
    let alpha = ctx.style_of(egui::Theme::Dark).visuals.disabled_alpha;
    let faded_label = over(MUTED.gamma_multiply(alpha), BG2);
    for (what, fg, bg) in [
        ("label on a hovered button", LABEL, BUTTON_HOVER),
        ("label on a selected row", LABEL, ACCENT_SOFT),
        ("label on a button", LABEL, BG3),
        ("muted on the selection", MUTED, SELECTION),
        ("text on the selection", TEXT, SELECTION),
        ("disabled on the rail", DISABLED, BG1),
        ("disabled on a disabled button", DISABLED, over(disabled_button, BG2)),
        ("a disabled control's label", faded_label, BG2),
    ] {
        let ratio = contrast(fg, bg);
        assert!(ratio >= 4.5, "{what}: {ratio:.2}");
    }
    assert!(contrast(BG0, BG2) > 1.04, "a well shows on a window");
}

// ---- Keyboard focus ------------------------------------------------------------

/// The widget holding the keyboard: its accessible name (or role).
fn focused_name(h: &H) -> Option<String> {
    let r = focused_rect(h)?;
    let node = h
        .query_all(by().predicate(move |n| {
            n.bounding_box().is_some_and(|b| {
                let near = |a: f64, b: f32| (a as f32 - b).abs() < 0.6;
                near(b.x0, r.min.x) && near(b.y0, r.min.y) && near(b.x1, r.max.x) && near(b.y1, r.max.y)
            })
        }))
        .find(|n| n.accesskit_node().label().is_some() || n.accesskit_node().role() != Role::Unknown);
    Some(node.map_or_else(|| "?".into(), |n| {
        let a = n.accesskit_node();
        format!("{:?} {}", a.role(), a.label().unwrap_or_default())
    }))
}

/// The names Tab walks through (at most `n` presses).
fn tab_walk(h: &mut H, n: usize) -> Vec<String> {
    let mut seen = vec![focused_name(h).unwrap_or_else(|| "none".into())];
    for _ in 0..n {
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        seen.push(focused_name(h).unwrap_or_else(|| "none".into()));
    }
    seen
}

/// Tab and Shift+Tab go from text field to text field of a dialog and
/// round, never resting on a button, the title bar or nothing (Image Size
/// went W, H, Cancel; Offset Path and Layer Style lost the keyboard).
#[test]
fn tab_stays_on_the_fields_of_a_dialog() {
    let spin = |key: &str| format!("SpinButton {}", i18n::tr(key, None));
    let cases: Vec<(Action, [String; 2])> = vec![
        (Action::ImageSize, ["SpinButton W".into(), "SpinButton H".into()]),
        (Action::LayerStyle(None), [spin("panel-opacity"), spin("core-fill-opacity")]),
        (Action::CanvasSize, ["SpinButton W".into(), "SpinButton H".into()]),
        (
            Action::VectorOps(vector_ops::Command::OffsetPath),
            [spin("vop-offset"), spin("vop-miter-limit")],
        ),
    ];
    for (action, [a, b]) in cases {
        let mut h = app(1280.0, 720.0);
        on_shapes(&mut h);
        h.state_mut().run(action);
        h.run_steps(4);
        let walk = tab_walk(&mut h, 5);
        let (a, b) = (a.as_str(), b.as_str());
        assert_eq!(walk, [a, b, a, b, a, b], "Tab");
        let mut back = vec![];
        for _ in 0..3 {
            h.key_press_modifiers(Modifiers::SHIFT, egui::Key::Tab);
            h.run_steps(3);
            back.push(focused_name(&h).unwrap_or_else(|| "none".into()));
        }
        assert_eq!(back, [a, b, a], "Shift+Tab");
    }
}

/// A kit button, icon button, checkbox or switch holding the keyboard
/// shows it with an accent ring (they all looked unfocused).
#[test]
fn controls_holding_the_keyboard_show_a_ring() {
    for kind in 0..4 {
        let mut on = false;
        let focus = std::rc::Rc::new(std::cell::Cell::new(false));
        let wanted = focus.clone();
        let mut h = Harness::new_ui(move |ui| {
            if ui.ctx().cumulative_pass_nr() == 0 {
                ui_kit::install(ui.ctx());
                return;
            }
            let r = match kind {
                0 => ui_kit::button(ui, "OK", ui_kit::Kind::Normal, None, true),
                1 => ui_kit::icon_button(ui, ui_kit::icon::X, "Close", true),
                2 => ui_kit::checkbox(ui, &mut on, "Resample"),
                _ => ui_kit::switch(ui, &mut on, "Shadow"),
            };
            if wanted.take() {
                r.request_focus();
            }
        });
        let ring = |h: &Harness<'_, ()>| {
            h.output().shapes.iter().any(|c| match &c.shape {
                egui::Shape::Rect(r) => r.stroke.color == ui_kit::color::ACCENT && r.stroke.width == 1.5,
                _ => false,
            })
        };
        h.run_steps(3);
        assert!(!ring(&h), "{kind}: no ring before");
        focus.set(true);
        h.run_steps(3);
        assert!(ring(&h), "{kind}: a ring once focused");
    }
}

// ---- Hit targets ---------------------------------------------------------------

/// Interactive widgets lower or narrower than `min` points.
fn small(h: &H, min: f32) -> Vec<String> {
    let roles = [Role::Button, Role::CheckBox, Role::ComboBox, Role::SpinButton, Role::TextInput, Role::Switch];
    h.query_all(by().predicate(move |n| roles.contains(&n.role())))
        .filter(|n| n.rect().width() < min || n.rect().height() < min)
        .map(|n| format!("{:?} {:?} {:?}", n.accesskit_node().role(), n.accesskit_node().label(), n.rect().size()))
        .collect()
}

/// Swap and Default colors were 10 × 10 targets, text fields took clicks
/// on their 15 px line only, segmented buttons and switches were 20 and
/// 16 px high.
#[test]
fn small_controls_have_big_enough_targets() {
    let h = app(1280.0, 720.0);
    for name in [t!("panel-swap-colors"), t!("panel-default-colors")] {
        let r = h.get_by_label(&name).rect();
        assert!(r.width() >= 16.0 && r.height() >= 16.0, "{name}: {r:?}");
    }
    let mut h = app(1280.0, 720.0);
    h.state_mut().run(Action::NewDocument);
    h.run_steps(4);
    let found = small(&h, 22.0);
    let fields: Vec<_> = found.iter().filter(|s| s.contains("TextInput") || s.contains("CheckBox")).collect();
    assert!(fields.is_empty(), "New Document: {fields:?}");
    let mut h = app(1280.0, 720.0);
    h.state_mut().run(Action::Workspace(workspace::Command::Shortcuts));
    h.run_steps(4);
    let fields: Vec<_> = small(&h, 22.0).into_iter().filter(|s| s.contains("TextInput")).collect();
    assert!(fields.is_empty(), "Shortcuts: {fields:?}");
    // The effect switches of the Properties.
    let mut h = app(1280.0, 720.0);
    on_shapes(&mut h);
    let switches: Vec<_> = small(&h, 22.0).into_iter().filter(|s| s.contains("CheckBox") && s.contains("26.0")).collect();
    assert!(switches.is_empty(), "switches: {switches:?}");
}

/// A number field being typed in keeps its unit in sight ("25 px" became
/// "25|", the caret against the last digit).
#[test]
fn a_number_field_typed_in_keeps_its_unit() {
    let mut h = app(1280.0, 720.0);
    h.state_mut().run(Action::ImageSize);
    h.run_steps(4);
    assert_eq!(focused_name(&h).as_deref(), Some("SpinButton W"));
    let units = h
        .output()
        .shapes
        .iter()
        .filter(|c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text() == "px"))
        .count();
    assert_eq!(units, 1, "the unit of the field typed in");
}

// ---- Texts -----------------------------------------------------------------------

/// At 1280 px in French, the figure tools' status bar keeps the modifier
/// hints (they were the ones dropped), and each grid speaks of its own
/// rows, columns, circles or radial lines.
#[test]
fn figure_hints_keep_their_modifiers_and_speak_of_their_grid() {
    use vector_tools::ShapeTool;
    for (tool, own, other) in [
        (ShapeTool::Arc, None, None),
        (ShapeTool::RectGrid, Some("shp-hint-skew-rows"), Some("shp-hint-skew-circles")),
        (ShapeTool::PolarGrid, Some("shp-hint-skew-circles"), Some("shp-hint-skew-rows")),
    ] {
        let mut h = start(builder(1280.0, 720.0), Lang::Fr);
        h.state_mut().set_tool(Tool::Shape(tool));
        h.run_steps(2);
        h.hover_at(pos2(500.0, 400.0));
        h.run_steps(3);
        assert!(h.query_by_label(&t!("hint-from-center")).is_some(), "{tool:?}: Alt");
        assert!(h.query_by_label(&t!("vector-hint-square")).is_some() || tool == ShapeTool::Arc, "{tool:?}: Shift");
        if let (Some(own), Some(other)) = (own, other) {
            let (own, other) = (i18n::tr(own, None), i18n::tr(other, None));
            assert!(own != other && h.query_by_label(&other).is_none(), "{tool:?}: {other}");
        }
    }
    i18n::set_lang(Lang::En);
}

// ---- Greyed commands ---------------------------------------------------------------

/// A greyed vector command says why, as its status message would (all
/// said "Not available for the active layer or in the current state").
#[test]
fn greyed_vector_commands_say_why() {
    let mut h = app(1280.0, 720.0);
    // The pixel layer active: no shape, no path, no text on a path.
    on_pixels(&mut h);
    let app = h.state();
    let cases = [
        (Action::VectorOps(vector_ops::Command::OffsetPath), "vop-status-no-shape"),
        (Action::VectorOps(vector_ops::Command::MakeBlend), "vop-status-two-shapes"),
        (Action::PathEdit(vector_edit::Command::Join), "vector-status-no-path"),
        (Action::TypePath(type_path::Command::Flip), "trc-path-status-none"),
    ];
    for (action, key) in cases {
        assert_eq!(app.why_unavailable(action), i18n::tr(key, None), "{action:?}");
    }
    // An adjustment layer active: Image Trace wants pixels.
    let mut h = self::app(1280.0, 720.0);
    let doc = h.state_mut().doc.as_mut().unwrap();
    doc.add_adjustment_layer(AdjustKind::Levels.initial(), None);
    h.run_steps(2);
    assert_eq!(h.state().why_unavailable(Action::ImageTrace), t!("trc-status-no-pixels"));
}

// ---- Tool groups ---------------------------------------------------------------------

/// Shift+U cycles the six shapes (the figures are a group of their own,
/// without a key); E gives the Eraser group's last tool, Scissors and
/// Knife included, and Shift+E goes through all three.
#[test]
fn tool_keys_cycle_their_groups() {
    use vector_tools::{PenTool, ShapeTool};
    let mut h = app(1280.0, 720.0);
    h.state_mut().set_tool(Tool::Shape(ShapeTool::Rectangle));
    h.run_steps(2);
    let mut seen = vec![];
    for _ in 0..6 {
        h.key_press_modifiers(Modifiers::SHIFT, Key::U);
        h.run_steps(2);
        seen.push(h.state().tool);
    }
    assert_eq!(seen.last(), Some(&Tool::Shape(ShapeTool::Rectangle)), "{seen:?}");
    assert!(!seen.contains(&Tool::Shape(ShapeTool::Star)), "{seen:?}");
    assert_ne!(Tool::Shape(ShapeTool::Star).group(), Tool::Shape(ShapeTool::Rectangle).group());

    // Knife picked from the flyout, then another tool: E gives it back.
    h.state_mut().set_tool(Tool::Pen(PenTool::Knife));
    h.run_steps(2);
    h.key_press(Key::B);
    h.run_steps(2);
    h.key_press(Key::E);
    h.run_steps(2);
    assert_eq!(h.state().tool, Tool::Pen(PenTool::Knife));
    let mut cycle = vec![];
    for _ in 0..3 {
        h.key_press_modifiers(Modifiers::SHIFT, Key::E);
        h.run_steps(2);
        cycle.push(h.state().tool);
    }
    assert_eq!(cycle, [Tool::Eraser, Tool::Pen(PenTool::Scissors), Tool::Pen(PenTool::Knife)]);
}
