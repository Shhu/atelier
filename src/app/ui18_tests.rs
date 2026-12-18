//! Keyboard in dialogs (Tab through every control, Space, Enter, arrows,
//! the focus ring), greyed menu items, the Layer menu's height, hints.

use crate::app::*;
use crate::vector::{Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

type H = Harness<'static, AtelierApp>;

fn app_with(w: f32, h: f32, lang: Lang) -> H {
    i18n::set_lang(lang);
    let mut h = Harness::builder().with_size([w, h]).build_eframe(|cc| {
        let mut app = AtelierApp::new(cc, None);
        let mut doc = Document::new(
            image::RgbaImage::from_pixel(240, 160, image::Rgba([200, 30, 30, 255])),
            None,
        );
        for (x, color) in [(20.0, [220, 0, 0]), (150.0, [0, 0, 220])] {
            let live = Live::new(ShapeKind::Rectangle, Bounds::of(pt(x, 40.0), pt(x + 40.0, 80.0)));
            let stroke = ShapeStroke { paint: Paint::Color([0, 0, 0]), width: 4.0, ..Default::default() };
            doc.add_shape_layer("Rect".into(), "Rect", Shape::live(live, Paint::Color(color), stroke));
        }
        app.layer_set = doc.layers[1..].iter().map(|l| l.id).collect();
        app.doc = Some(doc);
        app
    });
    h.run_steps(4);
    h
}

fn app() -> H {
    app_with(1280.0, 800.0, Lang::En)
}

fn press(h: &mut H, m: Modifiers, key: Key) {
    h.event(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: m });
    h.run_steps(1);
    h.event(egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers: m });
    h.run_steps(3);
}

fn click(h: &mut H, at: Pos2) {
    h.hover_at(at);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
}

/// What holds the keyboard: "Role name".
fn focused(h: &H) -> String {
    h.query_all(egui_kittest::kittest::by().predicate(|n| n.is_focused()))
        .map(|n| format!("{:?} {}", n.accesskit_node().role(), n.accesskit_node().label().unwrap_or_default()))
        .next()
        .unwrap_or_else(|| "none".into())
}

fn walk(h: &mut H, n: usize, back: bool) -> Vec<String> {
    let m = if back { Modifiers::SHIFT } else { Modifiers::NONE };
    (0..n)
        .map(|_| {
            press(h, m, Key::Tab);
            focused(h)
        })
        .collect()
}

fn dialogs() -> Vec<(&'static str, Action)> {
    use crate::filters::FilterKind;
    vec![
        ("Image Size", Action::ImageSize),
        ("Canvas Size", Action::CanvasSize),
        ("Image Trace", Action::ImageTrace),
        ("Offset Path", Action::VectorOps(vector_ops::Command::OffsetPath)),
        ("Transform Each", Action::VectorOps(vector_ops::Command::TransformEach)),
        ("Radial", Action::VectorOps(vector_ops::Command::Radial)),
        ("Grid", Action::VectorOps(vector_ops::Command::Grid)),
        ("Blend Options", Action::VectorOps(vector_ops::Command::BlendOptions)),
        ("Fill", Action::FillDialog),
        ("Gaussian Blur", Action::Filter(FilterKind::GaussianBlur)),
        ("Levels", Action::Adjust(AdjustKind::Levels)),
        ("Hue/Saturation", Action::Adjust(AdjustKind::HueSaturation)),
        ("New Document", Action::NewDocument),
        ("Layer Style", Action::LayerStyle(None)),
    ]
}

/// Tab until `name` holds the keyboard (at most 20 presses).
fn tab_to(h: &mut H, name: &str) {
    for _ in 0..20 {
        if focused(h) == name {
            return;
        }
        press(h, Modifiers::NONE, Key::Tab);
    }
    panic!("{name} never reached: at {}", focused(h));
}

/// Whether the accent focus ring is painted.
fn ring(h: &H) -> bool {
    h.output().shapes.iter().any(|c| match &c.shape {
        egui::Shape::Rect(r) => r.stroke.color == ui_kit::color::ACCENT && r.stroke.width == 1.5,
        _ => false,
    })
}

/// Tab and Shift+Tab go through every control of a dialog (fields,
/// checkboxes, drop-downs, segments, buttons) in reading order, wrapping
/// round, as in desktop systems' dialogs: they went through the text
/// fields only (and Blend Options, without one, through its buttons).
#[test]
fn tab_goes_through_every_control_of_a_dialog() {
    let expected: Vec<(&str, Vec<&str>)> = vec![
        ("Image Size", vec!["SpinButton W", "SpinButton H", "CheckBox Constrain Proportions", "ComboBox Resample", "Button Cancel", "Button OK"]),
        ("Canvas Size", vec!["SpinButton W", "SpinButton H", "CheckBox Relative", "ComboBox Canvas Extension Color", "Button Cancel", "Button OK"]),
        ("Image Trace", vec!["ComboBox Preset", "ComboBox Mode", "SpinButton Threshold", "Button \u{e13a} Advanced", "CheckBox Group the Layers", "CheckBox Preview", "Button Cancel", "Button Trace"]),
        ("Offset Path", vec!["SpinButton Offset", "ComboBox Joins", "SpinButton Miter Limit", "CheckBox Preview", "Button Cancel", "Button OK"]),
        ("Radial", vec!["SpinButton Number of Instances", "SpinButton Radius", "CheckBox Reverse Overlap", "CheckBox Preview", "Button Cancel", "Button OK"]),
        ("Grid", vec!["SpinButton Columns", "SpinButton Rows", "SpinButton Horizontal Spacing", "SpinButton Vertical Spacing", "CheckBox Preview", "Button Cancel", "Button OK"]),
        ("Blend Options", vec!["ComboBox Spacing", "Button Cancel", "Button OK"]),
        ("Fill", vec!["ComboBox Contents", "SpinButton Opacity", "CheckBox Preserve Transparency", "Button Cancel", "Button OK"]),
        ("Gaussian Blur", vec!["Button Zoom Out", "Button Zoom In", "SpinButton Radius", "CheckBox Preview", "Button Cancel", "Button OK"]),
        ("Hue/Saturation", vec!["ComboBox Colors", "SpinButton Hue", "SpinButton Saturation", "SpinButton Lightness", "CheckBox Colorize", "CheckBox Preview", "Button Cancel", "Button OK"]),
        ("Layer Style", vec!["ComboBox Blend Mode", "SpinButton Opacity", "SpinButton Fill", "Button Cancel", "Button OK"]),
    ];
    let all = dialogs();
    assert!(expected.len() >= 10);
    for (name, cycle) in expected {
        let action = all.iter().find(|d| d.0 == name).unwrap().1;
        let mut h = app();
        h.state_mut().run(action);
        h.run_steps(5);
        let n = cycle.len();
        let fwd = walk(&mut h, 2 * n, false);
        // Where the walk is in the cycle, then the cycle twice over.
        let at = cycle.iter().position(|c| *c == fwd[0]).unwrap_or_else(|| panic!("{name}: {fwd:?}"));
        let wanted: Vec<&str> = (0..2 * n).map(|k| cycle[(at + k) % n]).collect();
        assert_eq!(fwd, wanted, "{name}: Tab");
        let back = walk(&mut h, n, true);
        let last = (at + 2 * n - 1) % n;
        let wanted: Vec<&str> = (1..=n).map(|k| cycle[(last + n - k) % n]).collect();
        assert_eq!(back, wanted, "{name}: Shift+Tab");
        assert!(h.state().modal_open(), "{name}: still open");
        assert!(!h.state().workspace.hide_all, "{name}: panels kept");
    }
}

/// Space works the checkbox that has the keyboard; Enter on it is the
/// dialog's OK and leaves it as it was.
#[test]
fn space_toggles_a_checkbox_and_enter_stays_the_dialogs_ok() {
    let mut h = app();
    h.state_mut().run(Action::VectorOps(vector_ops::Command::TransformEach));
    h.run_steps(5);
    tab_to(&mut h, "CheckBox Random");
    assert!(ring(&h), "a ring on the checkbox");
    let open = |h: &H| h.state().vop.dialog.is_some();
    let random = |h: &H| match h.state().vop.dialog {
        Some(vector_ops::Dialog::Each(e, _)) => e.random,
        _ => h.state().vop.each.random,
    };
    press(&mut h, Modifiers::NONE, Key::Space);
    assert!(random(&h) && open(&h), "Space checks it");
    press(&mut h, Modifiers::NONE, Key::Space);
    assert!(!random(&h) && open(&h), "and unchecks it");
    press(&mut h, Modifiers::NONE, Key::Enter);
    h.run_steps(4);
    assert!(!open(&h), "Enter: OK");
    assert!(!h.state().vop.each.random, "not checked by Enter");
}

/// Enter or Space on a button that has the keyboard presses that button,
/// not OK: Cancel cancels.
#[test]
fn enter_presses_the_focused_button() {
    let steps = |h: &H| h.state().doc.as_ref().unwrap().history().1;
    for key in [Key::Enter, Key::Space] {
        let mut h = app();
        let layers = h.state().doc.as_ref().unwrap().layers.len();
        let before = steps(&h);
        h.state_mut().run(Action::VectorOps(vector_ops::Command::OffsetPath));
        h.run_steps(5);
        tab_to(&mut h, "Button Cancel");
        assert!(ring(&h), "{key:?}: a ring on Cancel");
        press(&mut h, Modifiers::NONE, key);
        h.run_steps(6);
        assert!(h.state().vop.dialog.is_none(), "{key:?}: closed");
        let doc = h.state().doc.as_ref().unwrap();
        assert_eq!(doc.layers.len(), layers, "{key:?}: cancelled, no offset path made");
        assert_eq!(steps(&h), before, "{key:?}: no step: {:?}", doc.history());
    }
    // On OK: made.
    let mut h = app();
    let layers = h.state().doc.as_ref().unwrap().layers.len();
    h.state_mut().run(Action::VectorOps(vector_ops::Command::OffsetPath));
    h.run_steps(5);
    tab_to(&mut h, "Button OK");
    press(&mut h, Modifiers::NONE, Key::Enter);
    for _ in 0..100 {
        h.run_steps(2);
        if h.state().doc.as_ref().unwrap().layers.len() > layers {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(h.state().doc.as_ref().unwrap().layers.len() > layers, "OK: made");
}

/// The arrows choose in a drop-down or a group of segments that has the
/// keyboard, without opening it.
#[test]
fn arrows_choose_in_a_focused_drop_down_or_segments() {
    let mut h = app();
    h.state_mut().run(Action::ImageSize);
    h.run_steps(5);
    tab_to(&mut h, "ComboBox Resample");
    let filter = |h: &H| h.state().image_size.unwrap().filter;
    // Lanczos, the last one: ↓ stays, ↑ goes up, ↓ comes back.
    assert_eq!(filter(&h), ResizeFilter::Lanczos);
    press(&mut h, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(filter(&h), ResizeFilter::Lanczos, "↓: no further");
    press(&mut h, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(filter(&h), ResizeFilter::Bicubic, "↑: the one above");
    assert!(!egui::Popup::is_any_open(&h.ctx), "not opened");
    assert_eq!(focused(&h), "ComboBox Resample", "keeps the keyboard");
    press(&mut h, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(filter(&h), ResizeFilter::Bilinear, "↑ again");
    press(&mut h, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(filter(&h), ResizeFilter::Bicubic, "↓: back");
    // Space opens it.
    press(&mut h, Modifiers::NONE, Key::Space);
    assert!(egui::Popup::is_any_open(&h.ctx), "Space opens it");
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert!(h.state().modal_open(), "Esc closes the list only");
    // Levels' channels.
    let mut h = app();
    h.state_mut().run(Action::Adjust(AdjustKind::Levels));
    h.run_steps(5);
    tab_to(&mut h, "RadioButton RGB");
    press(&mut h, Modifiers::NONE, Key::ArrowRight);
    assert_eq!(h.state().adjust.as_ref().unwrap().range, 1, "→: Red");
    assert!(focused(&h).starts_with("RadioButton "), "{}", focused(&h));
    press(&mut h, Modifiers::NONE, Key::ArrowRight);
    assert_eq!(h.state().adjust.as_ref().unwrap().range, 2, "→: Green");
    press(&mut h, Modifiers::NONE, Key::ArrowLeft);
    assert_eq!(h.state().adjust.as_ref().unwrap().range, 1, "←: Red");
}

/// A control clicked with the mouse doesn't keep the keyboard (Space and
/// the shortcuts stay the app's) and shows no ring; a field reached with
/// Tab has its text selected, so typing replaces it.
#[test]
fn a_click_leaves_no_focus_and_tab_selects_a_fields_text() {
    let mut h = app();
    h.state_mut().run(Action::ImageSize);
    h.run_steps(5);
    // The dialog's (not the options bar's link button).
    let rect = h
        .query_all_by_label("Constrain Proportions")
        .map(|n| n.rect())
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .unwrap();
    let keep = h.state().image_size.unwrap().keep_ratio;
    click(&mut h, rect.center());
    h.run_steps(2);
    assert_eq!(h.state().image_size.unwrap().keep_ratio, !keep, "clicked");
    assert_eq!(focused(&h), "none", "no keyboard left on it");
    assert!(!ring(&h), "no ring after a click");
    press(&mut h, Modifiers::NONE, Key::Space);
    assert_eq!(h.state().image_size.unwrap().keep_ratio, !keep, "Space doesn't click it again");
    // Tab from nothing in a dialog: its first control; then the H field,
    // its text selected.
    tab_to(&mut h, "SpinButton H");
    assert!(h.ctx.text_edit_focused());
    h.event(egui::Event::Text("77".into()));
    h.run_steps(2);
    press(&mut h, Modifiers::NONE, Key::Tab);
    assert_eq!(h.state().image_size.unwrap().height, 77, "typed over");
}

/// Greyed menu items are painted in the disabled color, not faded: they
/// were nearly as bright as the others (1.8:1 between them).
#[test]
fn greyed_menu_items_look_greyed() {
    let mut h = app();
    h.get_by_label(&t!("menu-layer")).click();
    h.run_steps(4);
    let greyed = t!("core-menu-ungroup-layers");
    let colors: Vec<Color32> = h
        .output()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text().contains(&greyed) => {
                t.galley.job.sections.iter().map(|s| s.format.color).find(|c| *c != Color32::TRANSPARENT)
                    .map(|c| if c == Color32::PLACEHOLDER { t.fallback_color } else { c })
                    .map(|c| c.gamma_multiply(t.opacity_factor))
            }
            _ => None,
        })
        .collect();
    assert!(!colors.is_empty(), "Ungroup Layers shown");
    assert!(colors.iter().all(|c| *c == ui_kit::color::DISABLED), "{colors:?}");
}

/// The Layer menu fits in a 1280 × 720 window without scrolling, in
/// French and English (it scrolled, its last rows below the window).
#[test]
fn the_layer_menu_fits_at_720() {
    for lang in [Lang::Fr, Lang::En] {
        let mut h = app_with(1280.0, 720.0, lang);
        let layer = h
            .get_all_by_label(&t!("menu-layer"))
            .map(|n| n.rect())
            .find(|r| r.top() < ui_kit::chrome::TITLE_BAR)
            .unwrap();
        click(&mut h, layer.center());
        h.run_steps(4);
        let last = h.get_by_label_contains(&t!("menu-layer-split")).rect();
        // With the menu's margin below it.
        assert!(last.bottom() + 6.0 <= 720.0, "{lang:?}: {last:?}");
        let more = h.output().shapes.iter().any(|c| {
            matches!(&c.shape, egui::Shape::Text(t) if t.galley.text() == ui_kit::icon::CARET_DOWN)
        });
        assert!(!more, "{lang:?}: no scroll strip");
    }
    i18n::set_lang(Lang::En);
}

/// The About window's links are 24 px high targets (15 px, their text
/// only) and Tab stops on them.
#[test]
fn about_links_are_big_enough_and_reached_with_tab() {
    let mut h = app();
    h.state_mut().run(Action::Workspace(workspace::Command::About));
    h.run_steps(5);
    for key in ["ui3-menu-website", "ui3-about-source"] {
        let r = h.get_by_label(&i18n::tr(key, None)).rect();
        assert!(r.height() >= 22.0, "{key}: {r:?}");
    }
    let website = format!("Link {}", t!("ui3-menu-website"));
    tab_to(&mut h, &website);
    assert!(ring(&h), "a ring on the link");
}

/// Counts have their thousands grouped ("3,000", "3 000"); memory is in
/// MB under a gigabyte ("about 0 GB" was shown for 350 MB), one decimal
/// unit everywhere.
#[test]
fn counts_and_memory_read_well() {
    i18n::set_lang(Lang::En);
    assert_eq!(i18n::grouped(3000), "3,000");
    assert_eq!(i18n::grouped(1234567), "1,234,567");
    assert_eq!(i18n::grouped(999), "999");
    assert_eq!(i18n::memory(350_000_000), "350\u{a0}MB");
    assert_eq!(i18n::memory(1), "1\u{a0}MB");
    assert_eq!(i18n::memory(1_300_000_000), "1.3\u{a0}GB");
    i18n::set_lang(Lang::Fr);
    assert_eq!(i18n::grouped(3000), "3\u{202f}000");
    assert_eq!(i18n::memory(350_000_000), "350\u{a0}Mo");
    assert_eq!(i18n::memory(1_300_000_000), "1,3\u{a0}Go");
    i18n::set_lang(Lang::En);
}

/// A failed task says the file like every other file message (« … » in
/// French), and a command's name without them; both say nothing changed.
#[test]
fn failed_tasks_name_files_like_file_messages() {
    let mut h = app_with(1280.0, 800.0, Lang::Fr);
    h.state_mut().file_task_failed("logo.svg");
    let file = h.state().status.to_string();
    h.state_mut().task_failed(&t!("trc-title"));
    let command = h.state().status.to_string();
    i18n::set_lang(Lang::En);
    assert_eq!(file, "«\u{a0}logo.svg\u{a0}»\u{a0}: échec inattendu, rien n'a été modifié.");
    assert!(command.ends_with("\u{a0}: échec inattendu, rien n'a été modifié."), "{command}");
    assert!(!command.contains('«'), "{command}");
}

/// Layer › New doesn't repeat "New" in its items: Layer, Group, Artboard…;
/// the commands keep their full names elsewhere (Diagnostics).
#[test]
fn the_new_submenu_does_not_repeat_new() {
    for lang in [Lang::En, Lang::Fr] {
        let h = app_with(1280.0, 800.0, lang);
        let menus = h.state().menus();
        let (_, layer) = menus.iter().find(|(title, _)| *title == t!("menu-layer")).unwrap();
        let new = layer
            .iter()
            .find_map(|e| match e {
                MenuEntry::Submenu(label, sub) if *label == t!("menu-layer-new-submenu") => Some(sub),
                _ => None,
            })
            .expect("Layer › New");
        let first = t!("menu-layer-new-submenu");
        for e in new {
            if let MenuEntry::Item(label, ..) = e {
                assert!(!label.starts_with(&first), "{label}");
            }
        }
        let names = h.state().command_names(&h.ctx);
        let named = |new_layer: bool| {
            names
                .iter()
                .find(|(a, _)| matches!((a, new_layer), (Action::NewLayer, true) | (Action::NewGroup, false)))
                .map(|(_, n)| n.clone())
        };
        assert_eq!(named(true), Some(t!("menu-layer-new")));
        assert_eq!(named(false), Some(t!("core-menu-new-group")));
    }
    i18n::set_lang(Lang::En);
}
