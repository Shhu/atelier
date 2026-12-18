//! Dialogs and fields: typing replaces a field reached (or opened on),
//! Cancel forgets what was typed, the window's close during a save, a
//! layer's name being typed when a file command comes, Tab orders.

use crate::app::*;
use crate::vector::{Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use std::time::Duration;

type H = Harness<'static, AtelierApp>;

fn app() -> H {
    i18n::set_lang(Lang::En);
    let mut h = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_step_dt(0.02)
        .build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            app.recent = crate::recent::Recent::with_paths(Vec::new());
            let mut doc = Document::new(
                image::RgbaImage::from_pixel(240, 160, image::Rgba([200, 30, 30, 255])),
                None,
            );
            let live = Live::new(ShapeKind::Rectangle, Bounds::of(pt(20.0, 40.0), pt(60.0, 80.0)));
            let stroke = ShapeStroke { paint: Paint::Color([0, 0, 0]), width: 4.0, ..Default::default() };
            doc.add_shape_layer("Rect".into(), "Rect", Shape::live(live, Paint::Color([0, 0, 220]), stroke));
            doc.add_layer("Px".into(), image::RgbaImage::from_pixel(30, 30, image::Rgba([0, 255, 0, 255])), (100, 60));
            app.add_tab(doc);
            app.tool = Tool::Canvas;
            app
        });
    h.run_steps(6);
    h
}

fn press(h: &mut H, m: Modifiers, key: Key) {
    h.event(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: m });
    h.run_steps(1);
    h.event(egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers: m });
    h.run_steps(3);
}

fn typed(h: &mut H, text: &str) {
    h.event(egui::Event::Text(text.into()));
    h.run_steps(3);
}

fn doc(h: &H) -> &Document {
    h.state().doc.as_ref().unwrap()
}

/// What holds the keyboard: "Role name".
fn focused(h: &H) -> String {
    h.query_all(egui_kittest::kittest::by().predicate(|n| n.is_focused()))
        .map(|n| format!("{:?} {}", n.accesskit_node().role(), n.accesskit_node().label().unwrap_or_default()))
        .next()
        .unwrap_or_else(|| "none".into())
}

/// The text of the field that holds the keyboard.
fn focused_value(h: &H) -> String {
    h.query_all(egui_kittest::kittest::by().predicate(|n| n.is_focused()))
        .filter_map(|n| n.accesskit_node().value())
        .next()
        .unwrap_or_default()
}

fn tab_to(h: &mut H, name: &str) {
    for _ in 0..30 {
        if focused(h) == name {
            return;
        }
        press(h, Modifiers::NONE, Key::Tab);
    }
    panic!("{name} never reached: at {}", focused(h));
}

/// The Tab stops of the open dialog, from the one that has the keyboard
/// round to it.
fn cycle(h: &mut H) -> Vec<String> {
    if focused(h) == "none" {
        press(h, Modifiers::NONE, Key::Tab);
    }
    let start = focused(h);
    let mut seen = vec![start.clone()];
    for _ in 0..60 {
        press(h, Modifiers::NONE, Key::Tab);
        let at = focused(h);
        if at == start {
            return seen;
        }
        seen.push(at);
    }
    panic!("no cycle from {start}: {seen:?}");
}

fn first_name(h: &mut H) -> Pos2 {
    h.run_steps(20);
    let list: Rect = h.ctx.data(|d| d.get_temp(egui::Id::new("layers-list-shown"))).expect("drawn");
    pos2(list.left() + 72.0, list.top() + 12.0)
}

fn double_click(h: &mut H, at: Pos2) {
    h.hover_at(at);
    h.run_steps(1);
    for _ in 0..2 {
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        }
        h.step();
    }
    h.run_steps(3);
}

fn number_dialogs() -> Vec<(&'static str, Action)> {
    vec![
        ("Image Size", Action::ImageSize),
        ("Canvas Size", Action::CanvasSize),
        ("New Document", Action::NewDocument),
        ("Offset Path", Action::VectorOps(vector_ops::Command::OffsetPath)),
        ("Transform Each", Action::VectorOps(vector_ops::Command::TransformEach)),
        ("Radial", Action::VectorOps(vector_ops::Command::Radial)),
        ("Grid", Action::VectorOps(vector_ops::Command::Grid)),
        ("Stroke", Action::Stroke),
        ("Fill", Action::FillDialog),
        ("Levels", Action::Adjust(AdjustKind::Levels)),
    ]
}

/// A dialog opens with its first field taking the keyboard, its value
/// selected: typing replaces it ("7", not "4207"), as Tab does. It opened
/// with the caret after the value, the text not selected.
#[test]
fn typing_in_a_dialog_just_opened_replaces_its_first_value() {
    for (name, action) in number_dialogs() {
        let mut h = app();
        // Stroke and Fill want pixels: the pixel layer.
        h.state_mut().doc.as_mut().unwrap().active = 2;
        h.state_mut().layer_set = doc(&h).layers[1..].iter().map(|l| l.id).collect();
        if matches!(action, Action::Stroke | Action::FillDialog | Action::Adjust(_)) {
            h.state_mut().layer_set.clear();
        }
        h.state_mut().run(action);
        h.run_steps(6);
        assert!(h.state().modal_open(), "{name}: open");
        let before = focused_value(&h);
        assert!(!before.is_empty(), "{name}: a field has the keyboard ({})", focused(&h));
        typed(&mut h, "7");
        assert_eq!(focused_value(&h), "7", "{name}: was {before}");
    }
}

/// Image Size: "800" then Enter sets the width to 800 (the audit's case).
#[test]
fn image_size_takes_a_width_typed_at_once() {
    let mut h = app();
    h.state_mut().run(Action::ImageSize);
    h.run_steps(6);
    typed(&mut h, "800");
    press(&mut h, Modifiers::NONE, Key::Enter);
    h.run_steps(4);
    assert!(!h.state().modal_open());
    assert_eq!(doc(&h).width(), 800);
}

/// A text field reached with Tab, or that a dialog opens on, has its text
/// selected: the name typed replaces "Artboard 1", "Pattern 1".
#[test]
fn typing_in_a_text_field_reached_replaces_its_text() {
    // Reached with Tab.
    let mut h = app();
    h.state_mut().doc.as_mut().unwrap().active = 2;
    h.state_mut().run(Action::Artboard(artboard_tool::Command::FromLayers));
    h.run_steps(6);
    press(&mut h, Modifiers::NONE, Key::Tab);
    tab_to(&mut h, "TextInput Name");
    typed(&mut h, "Zed");
    press(&mut h, Modifiers::NONE, Key::Enter);
    h.run_steps(4);
    assert!(doc(&h).layers.iter().any(|l| l.name == "Zed"), "artboard named Zed");
    // Opened on it.
    let mut h = app();
    h.state_mut().run(Action::DefinePattern);
    h.run_steps(6);
    assert_eq!(focused(&h), "TextInput Name");
    typed(&mut h, "Pat");
    assert_eq!(focused_value(&h), "Pat");
    // Left and reached again.
    press(&mut h, Modifiers::NONE, Key::Tab);
    tab_to(&mut h, "TextInput Name");
    typed(&mut h, "Q");
    assert_eq!(focused_value(&h), "Q");
}

/// What was typed in a dialog then given up (Esc, Cancel) is forgotten:
/// the dialog opens again with what it had.
#[test]
fn cancel_forgets_what_was_typed() {
    let dialogs = [
        ("Offset Path", Action::VectorOps(vector_ops::Command::OffsetPath)),
        ("Transform Each", Action::VectorOps(vector_ops::Command::TransformEach)),
        ("Radial", Action::VectorOps(vector_ops::Command::Radial)),
        ("Grid", Action::VectorOps(vector_ops::Command::Grid)),
        ("Stroke", Action::Stroke),
    ];
    // Stroke on the pixel layer, the others on the shape.
    let aim = |h: &mut H, action: Action| {
        let shape = doc(h).layers.iter().position(|l| l.shape.is_some()).unwrap();
        let at = if matches!(action, Action::Stroke) { 2 } else { shape };
        h.state_mut().doc.as_mut().unwrap().active = at;
        h.state_mut().layer_set.clear();
    };
    // What the dialogs open with the next time.
    let settings = |h: &H| {
        let a = h.state();
        (a.vop.offset, a.vop.each, a.vop.repeat, a.filters.stroke_options)
    };
    for (name, action) in dialogs {
        let mut h = app();
        let kept = settings(&h);
        aim(&mut h, action);
        h.state_mut().run(action);
        h.run_steps(6);
        let field = focused(&h);
        let before = focused_value(&h);
        assert!(!before.is_empty(), "{name}: {field} open={}", h.state().modal_open());
        typed(&mut h, "7");
        assert_eq!(focused_value(&h), "7", "{name}");
        press(&mut h, Modifiers::NONE, Key::Escape);
        h.run_steps(2);
        assert!(!h.state().modal_open(), "{name}: closed");
        aim(&mut h, action);
        h.state_mut().run(action);
        h.run_steps(6);
        assert_eq!(focused(&h), field, "{name}");
        assert_eq!(focused_value(&h), before, "{name}: as before");
        assert!(settings(&h) == kept, "{name}: the settings as they were");
        // OK keeps what was typed (taken at once: the command itself may
        // wait for the background pool, busy with other tests).
        typed(&mut h, "5");
        press(&mut h, Modifiers::NONE, Key::Enter);
        assert!(h.state().vop.dialog.is_none() && !h.state().filters.stroke_open, "{name}: closed by Enter");
        assert!(settings(&h) != kept, "{name}: kept on OK");
    }
}

fn commands(h: &H) -> Vec<egui::ViewportCommand> {
    h.output().viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default()
}

fn close_request(h: &mut H) -> Vec<egui::ViewportCommand> {
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    h.step();
    commands(h)
}

/// The next saves wait on the lock returned.
fn held() -> Arc<std::sync::Mutex<()>> {
    vector_import::TEST_MOMENT.set(Some(Duration::ZERO));
    let hold = Arc::new(std::sync::Mutex::new(()));
    vector_import::TEST_HOLD.set(Some(Arc::clone(&hold)));
    hold
}

fn released() {
    vector_import::TEST_MOMENT.set(None);
    vector_import::TEST_HOLD.set(None);
}

/// A document saved to a file, then changed.
fn saved_doc(h: &mut H, name: &str) -> PathBuf {
    let dir = crate::testing::test_dir(name);
    let path = dir.join("doc.atelier");
    {
        let d = h.state_mut().doc.as_mut().unwrap();
        d.save(&path).unwrap();
        d.add_empty_layer();
    }
    h.run_steps(2);
    path
}

/// Steps until the save under way ends, whether the window's close was
/// asked meanwhile.
fn save_ends(h: &mut H) -> bool {
    let mut closed = false;
    for () in crate::testing::patience() {
        h.step();
        closed |= commands(h).contains(&egui::ViewportCommand::Close);
        if h.state().saving.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    h.run_steps(4);
    closed | commands(h).contains(&egui::ViewportCommand::Close)
}

fn click_label(h: &mut H, label: &str) {
    let at = h.query_all_by_label(label).last().map(|n| n.rect().center()).expect(label);
    h.hover_at(at);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.event(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
}

/// The window closed while Ctrl+S writes the document: the close waits for
/// the save, asks nothing (the changes are being saved), then goes on. It
/// asked "Save changes?", and "Don't Save" quit while the file was written.
#[test]
fn closing_the_window_during_a_save_waits_for_it() {
    let mut h = app();
    let path = saved_doc(&mut h, "ui20-close-during-save");
    let layers = doc(&h).layers.len();
    files::WRITES.with(|w| w.set(0));
    let hold = held();
    let guard = hold.lock().unwrap();
    h.state_mut().run(Action::Save);
    h.run_steps(3);
    assert!(h.state().saving.is_some(), "being saved");
    let cmds = close_request(&mut h);
    h.run_steps(3);
    assert!(cmds.contains(&egui::ViewportCommand::CancelClose));
    assert!(h.state().confirm.is_none(), "no question");
    assert!(!commands(&h).contains(&egui::ViewportCommand::Close));
    drop(guard);
    let closed = save_ends(&mut h);
    released();
    assert!(closed, "the close goes on once saved");
    assert_eq!(files::WRITES.with(|w| w.get()), 1);
    assert_eq!(Document::open(&path).unwrap().doc.layers.len(), layers);
}

/// The close confirm answered while the document is being written: the
/// file isn't written a second time alongside (Save), and the window
/// doesn't go before the write ends (Don't Save).
#[test]
fn the_close_confirm_waits_for_a_save_under_way() {
    for save in [true, false] {
        let mut h = app();
        let path = saved_doc(&mut h, &format!("ui20-confirm-during-save-{save}"));
        let layers = doc(&h).layers.len();
        files::WRITES.with(|w| w.set(0));
        let hold = held();
        let guard = hold.lock().unwrap();
        h.state_mut().run(Action::Save);
        h.run_steps(3);
        assert!(h.state().saving.is_some(), "being saved");
        // As if the confirm had opened before the save.
        h.state_mut().confirm = Some(Confirm::Close);
        h.run_steps(3);
        let label = if save { t!("dialog-confirm-save") } else { t!("dialog-confirm-dont-save") };
        click_label(&mut h, &label);
        h.run_steps(4);
        assert!(!commands(&h).contains(&egui::ViewportCommand::Close), "save={save}: not while written");
        assert!(h.state().saving.is_some());
        drop(guard);
        let closed = save_ends(&mut h);
        released();
        assert!(closed, "save={save}: closed once written");
        assert_eq!(files::WRITES.with(|w| w.get()), 1, "save={save}: one write");
        assert_eq!(Document::open(&path).unwrap().doc.layers.len(), layers);
    }
}

/// Ctrl+S while a layer's name is being typed saves the name typed (it
/// saved the old one, the document then modified again).
#[test]
fn a_name_being_typed_is_saved() {
    let mut h = app();
    let dir = crate::testing::test_dir("ui20-rename-save");
    let path = dir.join("r.atelier");
    h.state_mut().doc.as_mut().unwrap().save(&path).unwrap();
    let at = first_name(&mut h);
    double_click(&mut h, at);
    assert!(h.state().layer_rename.is_some(), "renaming");
    typed(&mut h, "NewName");
    press(&mut h, Modifiers::COMMAND, Key::S);
    save_ends(&mut h);
    assert!(h.state().layer_rename.is_none(), "the name is kept");
    let names: Vec<String> = Document::open(&path).unwrap().doc.layers.iter().map(|l| l.name.clone()).collect();
    assert!(names.contains(&"NewName".to_owned()), "{names:?}");
    assert!(!doc(&h).modified);
}

/// A layer's name emptied keeps the old name (it became "", and the row
/// could no longer be renamed with a double click).
#[test]
fn an_emptied_layer_name_keeps_the_old_one() {
    let mut h = app();
    let steps = doc(&h).history().0.len();
    let at = first_name(&mut h);
    double_click(&mut h, at);
    let id = h.state().layer_rename.as_ref().map(|r| r.id).expect("renaming");
    let old = doc(&h).layers.iter().find(|l| l.id == id).unwrap().name.clone();
    press(&mut h, Modifiers::NONE, Key::Backspace);
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert!(h.state().layer_rename.is_none());
    assert_eq!(doc(&h).layers.iter().find(|l| l.id == id).unwrap().name, old);
    assert_eq!(doc(&h).history().0.len(), steps, "no step");
}

/// Tab in a layer's name being typed keeps it and edits the name of the
/// layer below (Shift+Tab: above), like Photoshop; the panels stay.
#[test]
fn tab_in_a_layer_name_goes_to_the_next_one() {
    let mut h = app();
    let at = first_name(&mut h);
    double_click(&mut h, at);
    let top = h.state().layer_rename.as_ref().map(|r| r.id).expect("renaming");
    typed(&mut h, "Top");
    press(&mut h, Modifiers::NONE, Key::Tab);
    h.run_steps(2);
    let named = |h: &H, id: u64| doc(h).layers.iter().find(|l| l.id == id).unwrap().name.clone();
    assert_eq!(named(&h, top), "Top");
    let next = h.state().layer_rename.as_ref().map(|r| r.id).expect("the next one renamed");
    assert_ne!(next, top);
    assert!(!h.state().workspace.hide_all && !h.state().workspace.hide_side, "panels kept");
    assert!(h.ctx.text_edit_focused());
    // Its name selected: typing replaces it.
    typed(&mut h, "Below");
    press(&mut h, Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    assert_eq!(named(&h, next), "Below");
    assert_eq!(h.state().layer_rename.as_ref().map(|r| r.id), Some(top), "back up");
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(named(&h, top), "Top");
}

/// The preview's zoom buttons come after the settings and the footer in
/// Tab order (they came in the middle, wherever their row fell).
#[test]
fn a_filters_zoom_buttons_come_last_in_tab_order() {
    use crate::filters::FilterKind;
    for kind in [FilterKind::Wave, FilterKind::PolarCoordinates, FilterKind::SmartSharpen] {
        let mut h = app();
        h.state_mut().doc.as_mut().unwrap().active = 0;
        h.state_mut().run(Action::Filter(kind));
        h.run_steps(8);
        let stops = cycle(&mut h);
        let zoom: Vec<usize> = stops.iter().enumerate().filter(|(_, s)| s.contains("Zoom")).map(|(i, _)| i).collect();
        assert!(!zoom.is_empty(), "{kind:?}: {stops:?}");
        let n = stops.len();
        assert_eq!(zoom, (n - zoom.len()..n).collect::<Vec<_>>(), "{kind:?}: {stops:?}");
    }
}

/// Gradient Map: the gradient's bar is a Tab stop (its editor opens from
/// the keyboard).
#[test]
fn the_gradient_map_bar_is_a_tab_stop() {
    let mut h = app();
    h.state_mut().doc.as_mut().unwrap().active = 0;
    h.state_mut().run(Action::Adjust(AdjustKind::GradientMap));
    h.run_steps(6);
    let tip = t!("xchg-gradient-edit-tip");
    let stops = cycle(&mut h);
    assert!(stops.iter().any(|s| s.ends_with(tip.as_str())), "{stops:?}");
}

/// Export As: its drop-downs are named for screen readers.
#[test]
fn export_as_drop_downs_have_names() {
    let mut h = app();
    h.state_mut().run(Action::ExportAs);
    h.run_steps(6);
    let unnamed: Vec<String> = h
        .query_all(egui_kittest::kittest::by().predicate(|n| n.role() == egui::accesskit::Role::ComboBox))
        .filter(|n| n.accesskit_node().label().unwrap_or_default().trim().is_empty())
        .map(|n| format!("{:?}", n.accesskit_node().value()))
        .collect();
    assert!(unnamed.is_empty(), "{unnamed:?}");
    assert!(h.query_by_label(&t!("file-export-format")).is_some());
}

/// Free Transform under way: Copy and Cut are greyed and do nothing, like
/// Photoshop's (Copy took the layer as it was before the transform).
#[test]
fn copy_and_cut_wait_for_free_transform() {
    let mut h = app();
    h.state_mut().doc.as_mut().unwrap().active = 2;
    h.state_mut().layer_set.clear();
    press(&mut h, Modifiers::COMMAND, Key::T);
    assert!(h.state().transform_pending());
    let n = doc(&h).layers.len();
    for action in [Action::Copy, Action::Cut] {
        h.state_mut().run(action);
        h.run_steps(2);
        assert!(h.state().layer_clip.is_none(), "{action:?}: nothing copied");
        assert!(h.state().transform_pending(), "{action:?}: still transforming");
        assert_eq!(doc(&h).layers.len(), n);
    }
    let menus = h.state().menus();
    let mut greyed = Vec::new();
    for entry in menus.iter().flat_map(|(_, entries)| entries) {
        if let MenuEntry::Item(_, enabled, _, action) = entry
            && matches!(action, Action::Copy | Action::Cut)
        {
            greyed.push(!enabled);
        }
    }
    assert_eq!(greyed, [true, true]);
}

/// File › New after copying proposes the size of what was copied
/// (Photoshop's Clipboard preset).
#[test]
fn new_document_proposes_the_size_copied() {
    let mut h = app();
    let ids: Vec<u64> = doc(&h).layers[1..].iter().map(|l| l.id).collect();
    h.state_mut().layer_set = ids;
    h.state_mut().run(Action::Copy);
    h.run_steps(2);
    let copied = clipboard::FAKE.with_borrow(|f| f.image.as_ref().map(image::RgbaImage::dimensions)).expect("copied");
    h.state_mut().run(Action::NewDocument);
    h.run_steps(4);
    press(&mut h, Modifiers::NONE, Key::Enter);
    h.run_steps(4);
    assert_eq!(h.state().tab_count(), 2);
    assert_eq!((doc(&h).width(), doc(&h).height()), copied);
}

/// At 1280 px in French, pointer over a large canvas, the status bar
/// shows every tool's keys that end or cancel what is under way and Fit on
/// Screen: the others leave first. (The Pen's Enter and Backspace, the
/// Crop's Esc, the Hand's Ctrl+0 were left out.)
#[test]
fn the_status_bar_keeps_each_tools_key_hints() {
    for lang in [Lang::Fr, Lang::En] {
        i18n::set_lang(lang);
        let mut h = Harness::builder().with_size([1280.0, 720.0]).build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            let doc = Document::new(
                image::RgbaImage::from_pixel(2400, 1600, image::Rgba([200, 30, 30, 255])),
                Some("affiche-printemps-definitive.png".into()),
            );
            app.doc = Some(doc);
            app
        });
        h.run_steps(4);
        let mut missing = Vec::new();
        for tool in Tool::ALL {
            h.state_mut().set_tool(tool);
            h.run_steps(2);
            h.hover_at(pos2(500.0, 400.0));
            h.run_steps(3);
            for (key, what) in h.state().key_hints(&h.ctx) {
                if status_bar::hint_rank(&h.ctx, &key) == 0 && h.query_all_by_label(&what).next().is_none() {
                    missing.push(format!("{tool:?}: {key} {what}"));
                }
            }
        }
        assert!(missing.is_empty(), "{lang:?}: {missing:#?}");
    }
    i18n::set_lang(Lang::En);
}

/// Curves at 1280 × 720 in French: its hint shows whole (its last line was
/// under the edge of the dialog's body, which scrolled). The graph gives up
/// a little height for it, only in a low window.
#[test]
fn the_curves_hint_shows_whole_in_a_low_window() {
    for (lang, height) in [(Lang::Fr, 720.0), (Lang::En, 720.0), (Lang::Fr, 1080.0)] {
        i18n::set_lang(lang);
        let mut h = Harness::builder().with_size([1280.0, height]).build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            app.doc = Some(Document::new(image::RgbaImage::from_pixel(240, 160, image::Rgba([200, 30, 30, 255])), None));
            app
        });
        h.run_steps(4);
        h.state_mut().run(Action::Adjust(AdjustKind::Curves));
        h.run_steps(8);
        let hidden = dialogs::hidden_body(&h.ctx, "adjustment");
        assert!(hidden <= 0.5, "{lang:?} {height}: {hidden} px out of sight");
        let shrink: f32 = h.ctx.data(|d| d.get_temp(egui::Id::new("curves-graph-shrink"))).unwrap_or(0.0);
        if height > 1000.0 {
            assert_eq!(shrink, 0.0, "a square graph when there is room");
        }
    }
    i18n::set_lang(Lang::En);
}

/// The text caret drawn in `h`'s last frame, and the right edge of the
/// text drawn just left of it, at the same height.
fn caret_and_text(h: &H) -> Option<(f32, f32)> {
    let stroke = h.ctx.style_of(egui::Theme::Dark).visuals.text_cursor.stroke;
    let shapes = &h.output().shapes;
    let caret = shapes.iter().find_map(|c| match &c.shape {
        egui::Shape::LineSegment { points, stroke: s } if *s == stroke => Some(points[0].lerp(points[1], 0.5)),
        _ => None,
    })?;
    let text = shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => {
                let r = t.visual_bounding_rect();
                (r.y_range().contains(caret.y) && r.right() <= caret.x + 2.0 && r.right() > caret.x - 40.0)
                    .then_some(r.right())
            }
            _ => None,
        })
        .reduce(f32::max)?;
    Some((caret.x, text))
}

/// The caret of a value being typed in stands apart from its last digit
/// (it touched it): number fields, the sliders' value fields, Levels'.
#[test]
fn the_caret_stands_apart_from_the_last_digit() {
    for (name, action) in [
        ("Image Size", Action::ImageSize),
        ("Gaussian Blur", Action::Filter(crate::filters::FilterKind::GaussianBlur)),
        ("Levels", Action::Adjust(AdjustKind::Levels)),
    ] {
        let mut h = app();
        h.state_mut().doc.as_mut().unwrap().active = 0;
        h.state_mut().run(action);
        h.run_steps(6);
        typed(&mut h, "42");
        let (caret, text) = caret_and_text(&h).unwrap_or_else(|| panic!("{name}: a caret after a value ({})", focused(&h)));
        // (The caret's line is 2 px wide, centered on its x.)
        let gap = caret - 1.0 - text;
        assert!(gap >= ui_kit::CARET_ROOM - 1.5, "{name}: {gap} px between the digit and the caret");
    }
}

/// One focus style: the Levels' values, Curves' and a layer's name edited
/// in its row get the accent border of the kit's fields (they had a white
/// one, or none); a drop-down given the keyboard isn't ringed twice.
#[test]
fn fields_have_one_focus_style() {
    let accent_border = |h: &H| {
        h.output().shapes.iter().any(|c| {
            matches!(&c.shape, egui::Shape::Rect(r) if r.stroke.color == ui_kit::color::ACCENT && r.stroke.width == 1.0)
        })
    };
    let white_border = |h: &H| {
        h.output().shapes.iter().any(|c| {
            matches!(&c.shape, egui::Shape::Rect(r) if r.stroke.color == ui_kit::color::TEXT && r.stroke.width >= 1.0)
        })
    };
    // Levels.
    let mut h = app();
    h.state_mut().doc.as_mut().unwrap().active = 0;
    h.state_mut().run(Action::Adjust(AdjustKind::Levels));
    h.run_steps(6);
    assert!(focused(&h).contains("Input black"), "{}", focused(&h));
    assert!(accent_border(&h) && !white_border(&h), "Levels");
    // A layer's name.
    let mut h = app();
    let at = first_name(&mut h);
    double_click(&mut h, at);
    assert!(h.state().layer_rename.is_some());
    assert!(accent_border(&h) && !white_border(&h), "rename");
    // A drop-down reached with Tab: its own accent frame, no ring.
    let rings = |h: &H| {
        h.output()
            .shapes
            .iter()
            .filter(|c| matches!(&c.shape, egui::Shape::Rect(r) if r.stroke.color == ui_kit::color::ACCENT && r.stroke.width == 1.5))
            .count()
    };
    let mut h = app();
    h.state_mut().run(Action::ImageSize);
    h.run_steps(6);
    // (A field has the keyboard: no ring, its border.)
    let none = rings(&h);
    for _ in 0..20 {
        press(&mut h, Modifiers::NONE, Key::Tab);
        if focused(&h).starts_with("ComboBox") {
            break;
        }
    }
    assert!(focused(&h).starts_with("ComboBox"), "{}", focused(&h));
    assert_eq!(rings(&h), none, "no ring around its accent frame");
}

/// About's links have room around their text for their focus ring.
#[test]
fn links_have_room_for_their_ring() {
    let mut h = app();
    h.state_mut().run(Action::Workspace(workspace::Command::About));
    h.run_steps(4);
    let label = t!("ui3-menu-website");
    let r = h.get_by_label(&label).rect();
    let font = egui::FontId::proportional(ui_kit::TEXT_SIZE);
    let text = h.ctx.fonts_mut(|f| f.layout_no_wrap(label.clone(), font, Color32::WHITE).size().x);
    assert!(r.width() >= text + 8.0 - 0.5, "{r:?} for {text}");
}
