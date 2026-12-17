//! Panel docking, through the pointer: tabs reordered, moved to another
//! group, floated out and docked back; groups collapsed, closed and
//! reopened from the Window menu; the workspace reset and kept.

use super::dock::{Dock, Loc, Panel, Place};
use super::workspace::{Command, Layout};
use super::*;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

fn app(size: [f32; 2]) -> Harness<'static, AtelierApp> {
    i18n::set_lang(Lang::En);
    // (Steps short enough for a double click.)
    let mut h = Harness::builder()
        .with_step_dt(0.02)
        .with_size(size)
        .build_eframe(move |cc| {
            let mut app = AtelierApp::new(cc, None);
            let img = image::RgbaImage::from_pixel(512, 512, image::Rgba([90, 120, 200, 255]));
            app.doc = Some(Document::new(img, None));
            app
        });
    h.run_steps(3);
    h
}

fn dock<'a>(h: &'a Harness<'static, AtelierApp>) -> &'a Dock {
    &h.state().workspace.layout.dock
}

/// The column's tabs, group by group.
fn column(h: &Harness<'static, AtelierApp>) -> Vec<Vec<Panel>> {
    dock(h).column.iter().map(|g| g.tabs.clone()).collect()
}

fn tab(h: &Harness<'static, AtelierApp>, panel: Panel) -> Rect {
    h.get_by_label(&panel.title()).rect()
}

/// A press at `from`, a move to `to` (in two steps), a release there.
fn drag(h: &mut Harness<'static, AtelierApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    h.hover_at(from + (to - from) / 2.0);
    h.run_steps(1);
    h.hover_at(to);
    h.run_steps(1);
    h.drop_at(to);
    h.run_steps(3);
}

fn double_click(h: &mut Harness<'static, AtelierApp>, at: Pos2) {
    h.hover_at(at);
    h.run_steps(1);
    for _ in 0..2 {
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        h.step();
    }
    h.run_steps(3);
}

/// Where the group holding `panel` floats, if it does.
fn float_rect(h: &Harness<'static, AtelierApp>, panel: Panel) -> Option<Rect> {
    let d = dock(h);
    let (Loc::Float(i), _) = d.find(panel)? else {
        return None;
    };
    h.ctx
        .memory(|m| m.area_rect(egui::Id::new(d.floats[i].key.key())))
}

#[test]
fn a_tab_is_dragged_to_reorder_its_group() {
    let mut h = app([1280.0, 800.0]);
    let paths = tab(&h, Panel::Paths);
    let layers = tab(&h, Panel::Layers);
    drag(
        &mut h,
        paths.center(),
        pos2(layers.left() + 4.0, layers.center().y),
    );
    assert_eq!(
        column(&h)[1],
        vec![Panel::Paths, Panel::Layers, Panel::Channels]
    );
    // In front, where it was dropped.
    assert!(dock(&h).in_front(Panel::Paths));
    assert!(tab(&h, Panel::Paths).left() < tab(&h, Panel::Layers).left());
}

#[test]
fn a_tab_is_dragged_into_another_group() {
    let mut h = app([1280.0, 800.0]);
    let channels = tab(&h, Panel::Channels);
    let properties = tab(&h, Panel::Properties);
    // Onto the Properties' strip, right of their tab.
    let to = pos2(properties.right() + 30.0, properties.center().y);
    drag(&mut h, channels.center(), to);
    assert_eq!(
        column(&h),
        vec![
            vec![Panel::Properties, Panel::Channels],
            vec![Panel::Layers, Panel::Paths]
        ]
    );
    // Onto a group's body: its last tab.
    let paths = tab(&h, Panel::Paths);
    let body = pos2(properties.center().x, properties.bottom() + 120.0);
    drag(&mut h, paths.center(), body);
    assert_eq!(
        column(&h)[0],
        vec![Panel::Properties, Panel::Channels, Panel::Paths]
    );
}

#[test]
fn a_tab_floats_out_and_its_group_docks_back() {
    let mut h = app([1280.0, 800.0]);
    let channels = tab(&h, Panel::Channels);
    let canvas = pos2(500.0, 300.0);
    drag(&mut h, channels.center(), canvas);
    assert_eq!(column(&h)[1], vec![Panel::Layers, Panel::Paths]);
    let r = float_rect(&h, Panel::Channels).expect("floating");
    // Its tab where it was let go.
    let floated = tab(&h, Panel::Channels);
    assert!(
        floated.contains(canvas) || floated.center().distance(canvas) < 40.0,
        "{floated:?}"
    );
    assert!(r.contains_rect(floated));
    // Its strip dragged between the Properties and the Layers: docked
    // there, a group of its own.
    let empty_strip = pos2(floated.right() + 40.0, floated.center().y);
    let layers = tab(&h, Panel::Layers);
    let gap = pos2(
        layers.center().x,
        layers.top() - 3.0 - ui_kit::chrome::GAP / 2.0,
    );
    drag(&mut h, empty_strip, gap);
    assert!(dock(&h).floats.is_empty());
    assert_eq!(
        column(&h),
        vec![
            vec![Panel::Properties],
            vec![Panel::Channels],
            vec![Panel::Layers, Panel::Paths]
        ]
    );
}

#[test]
fn a_group_is_dragged_by_its_strip() {
    let mut h = app([1280.0, 800.0]);
    let properties = tab(&h, Panel::Properties);
    let strip = pos2(properties.right() + 40.0, properties.center().y);
    // Onto the Layers' strip: one group of all their tabs.
    let paths = tab(&h, Panel::Paths);
    drag(&mut h, strip, pos2(paths.right() + 20.0, paths.center().y));
    assert_eq!(
        column(&h),
        vec![vec![
            Panel::Layers,
            Panel::Channels,
            Panel::Paths,
            Panel::Properties
        ]]
    );
    assert!(dock(&h).in_front(Panel::Properties));
}

#[test]
fn a_double_click_on_the_strip_collapses_the_group() {
    let mut h = app([1280.0, 800.0]);
    let paths = tab(&h, Panel::Paths);
    let before = tab(&h, Panel::Properties);
    let strip = pos2(paths.right() + 30.0, paths.center().y);
    double_click(&mut h, strip);
    assert!(dock(&h).column[1].collapsed);
    // Only its strip: at the bottom, the Properties above taking the room.
    let after = tab(&h, Panel::Layers);
    let bottom = h.ctx.content_rect().bottom() - ui_kit::chrome::STATUS_BAR;
    assert!(after.bottom() > bottom - 40.0, "{after:?}");
    assert!(
        h.query_by_label(&t!("layers8-lock-position")).is_none(),
        "body hidden"
    );
    assert_eq!(tab(&h, Panel::Properties), before);
    // A click on a tab expands it again.
    h.get_by_label(&Panel::Channels.title()).click();
    h.run_steps(3);
    assert!(!dock(&h).column[1].collapsed);
    assert!(dock(&h).in_front(Panel::Channels));
}

#[test]
fn a_closed_tab_comes_back_from_the_window_menu() {
    let mut h = app([1280.0, 800.0]);
    h.get_by_label(&Panel::Channels.title()).click_secondary();
    h.run_steps(2);
    // (The menu's, in front of the other "Close" buttons.)
    h.query_all_by_label(&t!("dock-close-tab"))
        .last()
        .expect("in the menu")
        .click();
    h.run_steps(3);
    assert_eq!(column(&h)[1], vec![Panel::Layers, Panel::Paths]);
    assert!(!h.state().channels.open);
    let checked = |h: &Harness<'static, AtelierApp>| {
        h.state().window_menu().iter().any(|e| {
            matches!(e, MenuEntry::Check(label, _, true, ..) if *label == t!("xchg-menu-channels"))
        })
    };
    assert!(!checked(&h));
    // Window › Channels: back in its group, where it was, in front.
    h.state_mut().run(Action::Channels);
    h.run_steps(3);
    assert_eq!(
        column(&h)[1],
        vec![Panel::Layers, Panel::Channels, Panel::Paths]
    );
    assert!(dock(&h).in_front(Panel::Channels));
    assert!(h.state().channels.open && checked(&h));
    // Window › Channels again, it being in sight: closed.
    h.state_mut().run(Action::Channels);
    h.run_steps(2);
    assert!(!dock(&h).is_open(Panel::Channels));
    // Behind another tab, Window › Paths brings it to the front.
    h.get_by_label(&Panel::Layers.title()).click();
    h.run_steps(2);
    assert!(!dock(&h).in_front(Panel::Paths));
    h.state_mut().run(Action::Paths);
    h.run_steps(2);
    assert!(dock(&h).in_front(Panel::Paths));
}

#[test]
fn a_floating_group_closes_and_comes_back_where_it_was() {
    let mut h = app([1280.0, 800.0]);
    let channels = tab(&h, Panel::Channels);
    drag(&mut h, channels.center(), pos2(600.0, 260.0));
    let r = float_rect(&h, Panel::Channels).expect("floating");
    let close = h.get_by_label(&t!("dock-close-group")).rect();
    assert!(r.contains_rect(close));
    h.get_by_label(&t!("dock-close-group")).click();
    h.run_steps(3);
    assert!(!dock(&h).is_open(Panel::Channels));
    h.state_mut().run(Action::Channels);
    h.run_steps(4);
    let back = float_rect(&h, Panel::Channels).expect("floating again");
    assert!(back.min.distance(r.min) < 2.0, "{back:?} {r:?}");
}

#[test]
fn reset_workspace_brings_the_default_back() {
    let mut h = app([1280.0, 800.0]);
    let channels = tab(&h, Panel::Channels);
    drag(&mut h, channels.center(), pos2(500.0, 300.0));
    h.state_mut().run(Action::History);
    h.run_steps(2);
    h.state_mut().workspace.layout.dock.toggle_collapsed(1);
    h.state_mut()
        .run(Action::Workspace(Command::ResetWorkspace));
    h.run_steps(3);
    assert_eq!(*dock(&h), Dock::default());
    assert!(!h.state().history.open && h.state().channels.open);
    assert!(h.query_by_label(&Panel::History.title()).is_none());
}

/// The arrangement is written with the workspace and read back as it was;
/// a workspace file of before (the Layers' share) still reads.
#[test]
fn the_arrangement_is_kept() {
    let mut h = app([1280.0, 800.0]);
    let channels = tab(&h, Panel::Channels);
    drag(&mut h, channels.center(), pos2(500.0, 300.0));
    h.state_mut().run(Action::History);
    h.run_steps(3);
    let paths = tab(&h, Panel::Paths);
    let properties = tab(&h, Panel::Properties);
    drag(
        &mut h,
        paths.center(),
        pos2(properties.right() + 30.0, properties.center().y),
    );
    h.state_mut().run(Action::Swatches);
    h.run_steps(2);
    h.state_mut().run(Action::Swatches);
    h.run_steps(2);
    let layout = h.state().workspace.layout.clone();
    assert!(
        dock(&h).floats.iter().any(|f| f.at.is_some()),
        "a place kept"
    );
    assert!(
        dock(&h)
            .closed
            .iter()
            .any(|&(p, place)| p == Panel::Swatches && matches!(place, Place::Float { .. }))
    );
    let json = serde_json::to_string(&layout).expect("writes");
    let mut back: Layout = serde_json::from_str(&json).expect("reads");
    back.dock.mend();
    assert_eq!(back, layout);
    let old: Layout =
        serde_json::from_str(r#"{"side_width":300.0,"layers_share":0.4}"#).expect("reads");
    assert_eq!(old.dock, Dock::default());
    assert_eq!(old.side_width, 300.0);
}

/// In a low window, with four groups in the column and one floating,
/// every tab strip shows, none over another, the floating group within
/// the window.
#[test]
fn every_strip_shows_in_a_low_window() {
    let mut h = app([1000.0, 420.0]);
    for p in [Panel::History, Panel::Navigator] {
        h.state_mut().workspace.layout.dock.open(p);
        let id = dock(&h).floats.last().unwrap().group.id;
        h.state_mut()
            .workspace
            .layout
            .dock
            .move_group(id, super::dock::Target::Column { index: 1 });
    }
    h.state_mut().run(Action::Workspace(Command::Histogram));
    h.run_steps(4);
    assert_eq!(dock(&h).column.len(), 4);
    let screen = h.ctx.content_rect();
    let strips: Vec<Rect> = dock(&h)
        .column
        .iter()
        .map(|g| tab(&h, g.tabs[g.active]))
        .collect();
    for (i, r) in strips.iter().enumerate() {
        assert!(screen.contains_rect(*r), "{r:?}");
        for o in &strips[i + 1..] {
            assert!(!r.intersects(*o), "{r:?} {o:?}");
        }
    }
    let float = float_rect(&h, Panel::Histogram).expect("floating");
    assert!(screen.contains_rect(float), "{float:?}");
    // Lower still, then taller again: still all there.
    h.set_size(vec2(1000.0, 300.0));
    h.run_steps(4);
    let screen = h.ctx.content_rect();
    for g in dock(&h).column.clone() {
        let r = tab(&h, g.tabs[g.active]);
        assert!(screen.contains_rect(r), "{r:?}");
    }
    h.set_size(vec2(1000.0, 800.0));
    h.run_steps(4);
    assert!(h.query_by_label(&t!("layers8-lock-position")).is_some());
}

/// Tab hides the floating groups with the column; dragging a tab shows
/// where it would go, and Esc gives the drag up.
#[test]
fn esc_gives_a_drag_up() {
    let mut h = app([1280.0, 800.0]);
    let channels = tab(&h, Panel::Channels);
    h.hover_at(channels.center());
    h.run_steps(1);
    h.drag_at(channels.center());
    h.run_steps(1);
    h.hover_at(pos2(500.0, 300.0));
    h.run_steps(2);
    assert!(h.state().workspace.dock_ui.drag.is_some());
    h.key_press(Key::Escape);
    h.run_steps(1);
    h.drop_at(pos2(500.0, 300.0));
    h.run_steps(2);
    assert!(h.state().workspace.dock_ui.drag.is_none());
    assert_eq!(
        column(&h)[1],
        vec![Panel::Layers, Panel::Channels, Panel::Paths]
    );
}

/// Captures (French): the default layout, a tab dragged with its drop
/// zone, a floating group, a layout of three groups; at 1280 × 720, in
/// `ATELIER_CAPTURE_DIR`: `cargo test dock_capture -- --ignored`.
#[test]
#[ignore = "needs a graphics renderer"]
fn dock_capture() {
    let dir = std::env::var("ATELIER_CAPTURE_DIR").unwrap_or_else(|_| ".".into());
    i18n::set_lang(Lang::Fr);
    let build = || {
        let mut h = Harness::builder()
            .with_size([1280.0, 720.0])
            .wgpu()
            .build_eframe(|cc| {
                let mut app = AtelierApp::new(cc, None);
                let mut doc = Document::new(
                    image::RgbaImage::from_pixel(900, 600, image::Rgba([214, 220, 232, 255])),
                    None,
                );
                for name in ["Ciel", "Montagnes", "Texte"] {
                    let img =
                        image::RgbaImage::from_pixel(300, 200, image::Rgba([60, 110, 190, 200]));
                    doc.add_layer(name.into(), img, (100, 100));
                }
                app.doc = Some(doc);
                app
            });
        h.run_steps(4);
        h
    };
    let save = |h: &mut Harness<'static, AtelierApp>, name: &str| {
        h.run_steps(3);
        let image = h.render().expect("render");
        image
            .save(format!("{dir}/{name}.png"))
            .expect("writing the capture");
    };
    let mut h = build();
    save(&mut h, "1-default");
    // A tab dragged over the Properties' strip.
    let channels = tab(&h, Panel::Channels);
    let properties = tab(&h, Panel::Properties);
    h.hover_at(channels.center());
    h.run_steps(1);
    h.drag_at(channels.center());
    h.run_steps(1);
    h.hover_at(pos2(properties.right() + 20.0, properties.center().y));
    h.run_steps(2);
    save(&mut h, "2-drag-onto-a-strip");
    h.hover_at(pos2(
        properties.center().x,
        tab(&h, Panel::Layers).top() - 5.0,
    ));
    h.run_steps(2);
    save(&mut h, "3-drag-between-groups");
    h.key_press(Key::Escape);
    h.drop_at(pos2(500.0, 300.0));
    h.run_steps(2);
    // A floating group: Channels and History.
    let channels = tab(&h, Panel::Channels);
    drag(&mut h, channels.center(), pos2(520.0, 140.0));
    h.state_mut().run(Action::History);
    h.run_steps(3);
    let history = tab(&h, Panel::History);
    let channels = tab(&h, Panel::Channels);
    drag(
        &mut h,
        history.center(),
        pos2(channels.right() + 10.0, channels.center().y),
    );
    save(&mut h, "4-floating-group");
    // Three groups in the column.
    let mut h = build();
    h.state_mut().run(Action::Workspace(Command::Navigator));
    h.run_steps(3);
    let navigator = tab(&h, Panel::Navigator);
    let layers = tab(&h, Panel::Layers);
    drag(
        &mut h,
        navigator.center(),
        pos2(layers.center().x, layers.top() - 5.0),
    );
    save(&mut h, "5-three-groups");
    i18n::set_lang(Lang::En);
}

/// With 40 layers at 1280 × 720, the Layers list shows at least 15 rows,
/// the Properties keeping a few lines above.
#[test]
fn a_long_list_gets_the_larger_share() {
    let mut h = app([1280.0, 720.0]);
    let doc = h.state_mut().doc.as_mut().unwrap();
    for _ in 0..39 {
        doc.add_empty_layer();
    }
    h.run_steps(4);
    let layers = tab(&h, Panel::Layers);
    let properties = tab(&h, Panel::Properties);
    let bottom = h.ctx.content_rect().bottom() - ui_kit::chrome::STATUS_BAR - ui_kit::chrome::GAP;
    // The group, less its strip, blend and lock rows, footer.
    let list = bottom - (layers.top() - 3.0) - (28.0 + 30.0 + 26.0 + 4.0 + 28.0);
    assert!(list >= 15.0 * 25.0 - 1.0, "{list}");
    assert!(
        layers.top() - properties.top() >= 85.0,
        "{properties:?} {layers:?}"
    );
}
