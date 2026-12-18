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

/// With 40 layers at 1280 × 720, the Layers list shows at least 11 rows,
/// the Properties keeping a section or two above.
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
    // (The Properties end below a section: their transform fields whole.)
    assert!(list >= 11.0 * 25.0 - 1.0, "{list}");
    assert!(
        layers.top() - properties.top() >= 85.0,
        "{properties:?} {layers:?}"
    );
}

/// Every panel but Properties and Layers docked as tabs of the Layers'
/// group (more tabs than its strip holds).
fn all_tabs(h: &mut Harness<'static, AtelierApp>) {
    let d = &mut h.state_mut().workspace.layout.dock;
    let group = d.column[1].id;
    for p in Panel::ALL {
        if p != Panel::Properties && p != Panel::Layers {
            d.open(p);
            d.move_tab(p, super::dock::Target::Tab { group, index: 9 });
        }
    }
    h.run_steps(4);
}

fn add_layers(h: &mut Harness<'static, AtelierApp>, n: usize) {
    let doc = h.state_mut().doc.as_mut().unwrap();
    for _ in 0..n {
        doc.add_empty_layer();
    }
    h.run_steps(4);
}

/// Groups of their own under the Layers: History, Navigator, Histogram,
/// Info.
fn six_groups(h: &mut Harness<'static, AtelierApp>) {
    let d = &mut h.state_mut().workspace.layout.dock;
    for p in [Panel::History, Panel::Navigator, Panel::Histogram, Panel::Info] {
        d.open(p);
        let n = d.column.len();
        d.move_tab(p, super::dock::Target::Column { index: n });
    }
    h.run_steps(6);
}

/// The column's group rects, from their tabs: each from its strip's top to
/// the next strip (less the gap), the last to the column's bottom.
fn group_heights(h: &Harness<'static, AtelierApp>) -> Vec<f32> {
    let tops: Vec<f32> = dock(h)
        .column
        .iter()
        .map(|g| tab(h, g.tabs[g.active]).top() - 3.0)
        .collect();
    let bottom = h.ctx.content_rect().bottom() - ui_kit::chrome::STATUS_BAR - ui_kit::chrome::GAP;
    (0..tops.len())
        .map(|i| match tops.get(i + 1) {
            Some(next) => next - ui_kit::chrome::GAP - tops[i],
            None => bottom - tops[i],
        })
        .collect()
}

/// More tabs than the strip holds: none squeezed below a readable width,
/// the front one whole, the others in the strip's menu.
#[test]
fn tabs_that_dont_fit_go_in_a_menu() {
    let mut h = app([1280.0, 720.0]);
    all_tabs(&mut h);
    h.state_mut().workspace.layout.dock.open(Panel::History);
    h.run_steps(3);
    let group = dock(&h).column[1].clone();
    let strip_right = tab(&h, Panel::Properties).left() + 252.0;
    let shown: Vec<Panel> = group
        .tabs
        .iter()
        .copied()
        .filter(|&p| h.query_by_label(&p.title()).is_some())
        .collect();
    assert!(shown.len() < group.tabs.len(), "{shown:?}");
    assert!(shown.contains(&Panel::History), "the front one shows");
    for &p in &shown {
        let r = tab(&h, p);
        // Narrower only when whole.
        let font = ui_kit::medium(ui_kit::TEXT_SIZE);
        let whole = h.ctx.fonts_mut(|f| f.layout_no_wrap(p.title(), font, Color32::WHITE).size().x) + 16.0;
        assert!(r.width() >= 56.0_f32.min(whole) - 0.5, "{p:?} {r:?}");
        assert!(r.right() <= strip_right, "{p:?} {r:?}");
    }
    // The front one whole: as wide as its name wants.
    let font = ui_kit::medium(ui_kit::TEXT_SIZE);
    let wanted = h.ctx.fonts_mut(|f| {
        f.layout_no_wrap(Panel::History.title(), font, Color32::WHITE)
            .size()
            .x
    }) + 16.0;
    assert!((tab(&h, Panel::History).width() - wanted).abs() < 0.5);
    // The others from the menu, behind a button as large as the others.
    let more = h.get_by_label(&t!("dock-more-tabs")).rect();
    assert!(more.width() >= 24.0 - 0.01 && more.height() >= 24.0 - 0.01, "{more:?}");
    h.get_by_label(&t!("dock-more-tabs")).click();
    h.run_steps(2);
    let hidden = group
        .tabs
        .iter()
        .copied()
        .find(|p| !shown.contains(p))
        .unwrap();
    h.query_all_by_label(&hidden.title()).last().unwrap().click();
    h.run_steps(3);
    assert!(dock(&h).in_front(hidden));
    assert!(h.query_by_label(&hidden.title()).is_some());
}

/// The Layers' list, squeezed by groups below them, stays above their
/// buttons.
#[test]
fn layer_rows_never_cover_the_layers_buttons() {
    let mut h = app([1280.0, 720.0]);
    add_layers(&mut h, 39);
    six_groups(&mut h);
    let list: Rect = h
        .ctx
        .data(|d| d.get_temp(egui::Id::new("layers-list-shown")))
        .expect("drawn");
    let link = h.get_by_label(&t!("core-link-layers-tip")).rect();
    assert!(list.bottom() <= link.top(), "{list:?} {link:?}");
}

/// Above a long list, the Properties end at the end of a section: no field
/// cut through.
#[test]
fn the_properties_end_between_two_sections() {
    for size in [[1280.0, 720.0], [1024.0, 640.0], [1920.0, 1080.0]] {
        let mut h = app(size);
        add_layers(&mut h, 39);
        h.run_steps(3);
        let bottom = tab(&h, Panel::Layers).top() - 3.0 - ui_kit::chrome::GAP;
        let top = tab(&h, Panel::Properties).bottom();
        let fields: Vec<Rect> = h
            .query_all_by_role(egui::accesskit::Role::SpinButton)
            .chain(h.query_all_by_role(egui::accesskit::Role::TextInput))
            .map(|n| n.rect())
            .filter(|r| r.top() > top && r.top() < bottom)
            .collect();
        assert!(!fields.is_empty(), "{size:?} {fields:?}");
        for r in fields {
            let ends: Option<Vec<f32>> = h.ctx.data(|d| d.get_temp(egui::Id::new("side-properties-ends")));
            assert!(r.bottom() <= bottom + 0.5, "{size:?}: cut {r:?} at {bottom}, top {top}, ends {ends:?}");
        }
    }
}

/// The Properties of a shape layer end at the end of a section whatever is
/// in front below them (Channels, Paths: they were cut through a row of
/// fields), and no heading shows without its section.
#[test]
fn the_properties_end_between_two_sections_whatever_is_in_front() {
    use crate::vector::{Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};
    for size in [[1280.0, 720.0], [1024.0, 640.0], [1920.0, 1080.0]] {
        for front in [Panel::Channels, Panel::Paths, Panel::Layers] {
            let mut h = app(size);
            let doc = h.state_mut().doc.as_mut().unwrap();
            let live = Live::new(ShapeKind::Rectangle, Bounds::of(pt(20.0, 40.0), pt(260.0, 300.0)));
            doc.add_shape_layer("Rect".into(), "Rect", Shape::live(live, Paint::Color([0, 0, 220]), ShapeStroke::default()));
            all_tabs(&mut h);
            h.state_mut().workspace.layout.dock.open(front);
            h.run_steps(6);
            // Their body: under their strip, to the next group.
            let top = tab(&h, Panel::Properties).top() - 3.0 + 28.0;
            let bottom = tab(&h, front).top() - 3.0 - ui_kit::chrome::GAP;
            let ends: Vec<f32> = h.ctx.data(|d| d.get_temp(egui::Id::new("side-properties-ends"))).unwrap_or_default();
            let natural: f32 = h.ctx.data(|d| d.get_temp(egui::Id::new("side-properties-natural"))).unwrap();
            let shown = bottom - top;
            let whole = shown >= natural - 0.5;
            let at_end = ends.iter().any(|&e| (e - shown).abs() <= 1.0) || shown <= 1.0;
            assert!(whole || at_end, "{size:?} {front:?}: {shown} not a section end of {ends:?} (natural {natural})");
            // The fields shown aren't cut.
            for n in h.query_all_by_role(egui::accesskit::Role::SpinButton) {
                let r = n.rect();
                if r.top() > top && r.top() < bottom {
                    assert!(r.bottom() <= bottom + 0.5, "{size:?} {front:?}: cut {r:?} at {bottom}");
                }
            }
        }
    }
}

/// Panels with a height of their own docked under a long list keep it
/// (or, short of room, show only their strip, the lowest first); the list
/// scrolls first.
#[test]
fn small_panels_keep_their_height_under_a_long_list() {
    let mut h = app([1920.0, 1080.0]);
    add_layers(&mut h, 39);
    six_groups(&mut h);
    let heights = group_heights(&h);
    // Properties, Layers, History, Navigator, Histogram, Info.
    for (i, &height) in heights.iter().enumerate().skip(3) {
        assert!(height >= 150.0 || (i == 5 && (height - 28.0).abs() < 1.0), "{i}: {heights:?}");
    }
    // The Layers still show a few rows.
    assert!(heights[1] >= 28.0 + 30.0 + 26.0 + 4.0 + 28.0 + 3.0 * 25.0, "{heights:?}");
}

/// Six groups in a low window: a panel of a fixed height (Navigator,
/// Histogram, Info) shows whole or only its strip, never cut through.
#[test]
fn panels_of_a_fixed_height_are_never_cut_through() {
    for size in [[1280.0, 720.0], [1920.0, 1080.0]] {
        let mut h = app(size);
        add_layers(&mut h, 39);
        six_groups(&mut h);
        let heights = group_heights(&h);
        // (Never drawn: not known, and shown as a strip.)
        let wanted: Vec<f32> = [Panel::Navigator, Panel::Histogram, Panel::Info]
            .iter()
            .map(|&p| {
                let body: Option<f32> = h.ctx.data(|d| d.get_temp(egui::Id::new(("dock-wanted", p.key()))));
                body.map_or(f32::INFINITY, |b| 28.0 + b + 12.0)
            })
            .collect();
        for (k, &height) in heights.iter().skip(3).enumerate() {
            let strip = (height - 28.0).abs() < 1.0;
            assert!(strip || height >= wanted[k] - 1.0, "{size:?} {k}: {heights:?} {wanted:?}");
        }
        // The lowest give way first.
        if size[1] > 1000.0 {
            assert!(heights[3] >= wanted[0] - 1.0, "{size:?}: {heights:?}");
        }
    }
}

/// With no image, the panels say so, and floating ones are no taller than
/// that.
#[test]
fn panels_say_there_is_no_image() {
    let mut h = app([1280.0, 720.0]);
    h.state_mut().doc = None;
    h.state_mut().parked.clear();
    for p in [Panel::History, Panel::Navigator, Panel::Info, Panel::Histogram] {
        h.state_mut().workspace.layout.dock.open(p);
    }
    h.run_steps(6);
    // Properties and Layers docked, the four floating.
    let says = h.query_all_by_label(&t!("panel-no-image")).count();
    assert!(says >= 4, "{says}");
    for p in [Panel::History, Panel::Navigator, Panel::Info, Panel::Histogram] {
        let r = float_rect(&h, p).expect("floating");
        assert!(r.height() < 110.0, "{p:?} {r:?}");
    }
}

/// Panels opened together float side by side, none over another while
/// there is room, else cascaded with their strip and first rows in sight.
#[test]
fn floating_panels_opened_together_leave_each_strip_in_sight() {
    for size in [[1920.0, 1080.0], [1280.0, 720.0]] {
        let mut h = app(size);
        for p in Panel::ALL {
            h.state_mut().workspace.layout.dock.open(p);
        }
        h.run_steps(8);
        let floats: Vec<(Panel, Rect)> = dock(&h)
            .floats
            .iter()
            .map(|f| (f.key, float_rect(&h, f.key).expect("shown")))
            .collect();
        assert_eq!(floats.len(), 6, "{floats:?}");
        // Back to front: none over the strip and first rows of one behind
        // it; with room for them all, none over another.
        let room = size[1] > 1000.0;
        for (i, (p, r)) in floats.iter().enumerate() {
            let head = Rect::from_min_size(r.min, vec2(r.width(), 28.0 + 60.0));
            let seen = if room { *r } else { head };
            for (q, o) in &floats[i + 1..] {
                assert!(!o.shrink(0.5).intersects(seen), "{size:?}: {q:?} {o:?} over {p:?} {r:?}");
            }
        }
    }
}

/// Floating, the Layers show their count as docked, their blend row as
/// close under their strip.
#[test]
fn floating_layers_look_as_docked() {
    let mut h = app([1280.0, 720.0]);
    let tip = t!("side-layer-count", count = 1);
    let docked = h.get_by_label(&tip).rect();
    // The blend mode's drop-down, under the Layers' strip.
    let combo = |h: &Harness<'static, AtelierApp>| {
        let t = tab(h, Panel::Layers);
        h.query_all_by_role(egui::accesskit::Role::ComboBox)
            .map(|n| n.rect())
            .filter(|r| r.top() > t.bottom() && r.top() < t.bottom() + 60.0 && r.left() > t.left() - 20.0)
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("blend mode")
    };
    let docked_gap = combo(&h).top() - tab(&h, Panel::Layers).bottom();
    assert!(docked.top() < tab(&h, Panel::Layers).bottom());
    h.state_mut()
        .workspace
        .layout
        .dock
        .move_tab(Panel::Layers, super::dock::Target::Float { at: [900.0, 140.0] });
    h.run_steps(5);
    let r = float_rect(&h, Panel::Layers).expect("floating");
    let pill = h.get_by_label(&tip).rect();
    assert!(r.contains_rect(pill), "{pill:?} {r:?}");
    let floating_gap = combo(&h).top() - tab(&h, Panel::Layers).bottom();
    assert!((floating_gap - docked_gap).abs() <= 2.0, "{docked_gap} {floating_gap}");
}

/// The row of the first layer's name, in the Layers list.
/// (After a pause: never the third click of a double click before.)
fn first_name(h: &mut Harness<'static, AtelierApp>) -> Pos2 {
    h.run_steps(20);
    let list: Rect = h
        .ctx
        .data(|d| d.get_temp(egui::Id::new("layers-list-shown")))
        .expect("drawn");
    // (On the name's first letters, however short.)
    pos2(list.left() + 72.0, list.top() + 12.0)
}

fn typed(h: &mut Harness<'static, AtelierApp>, text: &str, end: Key) {
    h.event(egui::Event::Text(text.into()));
    h.run_steps(1);
    h.key_press(end);
    h.run_steps(3);
}

/// A double click on a layer's name edits it in its row, the Properties
/// shown or not: Enter keeps it (one step), Esc gives it up; nothing waits
/// for a later frame.
#[test]
fn a_layer_is_renamed_in_its_row() {
    for properties in [true, false] {
        let mut h = app([1280.0, 800.0]);
        if !properties {
            h.state_mut()
                .run(Action::Workspace(Command::PropertiesPanel));
            h.run_steps(3);
            assert!(!dock(&h).is_open(Panel::Properties));
        }
        let name = |h: &Harness<'static, AtelierApp>| {
            h.state().doc.as_ref().unwrap().active_layer().name.clone()
        };
        let steps = |h: &Harness<'static, AtelierApp>| h.state().doc.as_ref().unwrap().history().0.len();
        let before = (name(&h), steps(&h));
        let at = first_name(&mut h);
        double_click(&mut h, at);
        assert!(h.ctx.text_edit_focused(), "editing");
        assert!(h.state().layer_rename.is_some());
        typed(&mut h, "Sky", Key::Enter);
        assert_eq!(name(&h), "Sky");
        assert_eq!(steps(&h), before.1 + 1);
        assert!(!h.ctx.text_edit_focused() && h.state().layer_rename.is_none());
        // Esc: as it was.
        let at = first_name(&mut h);
        double_click(&mut h, at);
        assert!(h.state().layer_rename.is_some(), "editing again");
        typed(&mut h, "Sea", Key::Escape);
        assert_eq!(name(&h), "Sky");
        assert_eq!(steps(&h), before.1 + 1);
        assert!(h.state().layer_rename.is_none());
        // The Layers closed while it is edited: kept, and over.
        let at = first_name(&mut h);
        double_click(&mut h, at);
        assert!(h.state().layer_rename.is_some() && h.ctx.text_edit_focused());
        h.event(egui::Event::Text("Land".into()));
        h.run_steps(1);
        h.state_mut().run(Action::Workspace(Command::LayersPanel));
        h.run_steps(3);
        assert_eq!(name(&h), "Land");
        assert!(h.state().layer_rename.is_none() && !h.ctx.text_edit_focused());
        // Then the tool keys are tools again.
        h.state_mut().run(Action::Workspace(Command::LayersPanel));
        h.run_steps(2);
        h.key_press(Key::E);
        h.run_steps(2);
        assert_eq!(name(&h), "Land");
        assert_eq!(h.state().tool, Tool::Eraser);
    }
}

/// Shift+Tab hides the floating panels with the column, and is in the
/// Window menu (so in Keyboard Shortcuts).
#[test]
fn shift_tab_hides_every_panel() {
    let mut h = app([1280.0, 800.0]);
    h.state_mut().run(Action::History);
    h.run_steps(3);
    assert!(float_rect(&h, Panel::History).is_some());
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(3);
    assert!(h.state().workspace.hide_side);
    assert!(h.query_by_label(&Panel::History.title()).is_none());
    assert!(h.query_by_label(&Panel::Layers.title()).is_none());
    let listed = h.state().window_menu().iter().any(|e| {
        matches!(e, MenuEntry::Check(label, _, true, Some(s), _)
            if *label == t!("dock-menu-hide-side") && **s == super::workspace::SHORTCUT_SIDE_PANEL)
    });
    assert!(listed);
    // Window › History brings them back, it in front.
    h.state_mut().run(Action::History);
    h.run_steps(3);
    assert!(!h.state().workspace.hide_side);
    assert!(float_rect(&h, Panel::History).is_some());
    assert!(h.query_by_label(&Panel::History.title()).is_some());
    assert!(h.query_by_label(&Panel::Layers.title()).is_some());
}

/// With every docked panel closed, the canvas takes the column's room; a
/// floating group dropped along the right docks there again.
#[test]
fn an_empty_column_gives_its_room_to_the_canvas() {
    let mut h = app([1280.0, 800.0]);
    let area = |h: &Harness<'static, AtelierApp>| -> Rect {
        h.ctx
            .data(|d| d.get_temp(egui::Id::new("work-area")))
            .unwrap()
    };
    let before = area(&h);
    let channels = tab(&h, Panel::Channels);
    drag(&mut h, channels.center(), pos2(500.0, 300.0));
    for id in dock(&h).column.iter().map(|g| g.id).collect::<Vec<_>>() {
        h.state_mut().workspace.layout.dock.close_group(id);
    }
    h.run_steps(3);
    assert!(dock(&h).column.is_empty());
    let after = area(&h);
    assert!(after.right() > before.right() + 200.0, "{before:?} {after:?}");
    // Its strip dragged to the right edge: a column again.
    let floated = tab(&h, Panel::Channels);
    let strip = pos2(floated.right() + 40.0, floated.center().y);
    drag(&mut h, strip, pos2(after.right() - 10.0, 400.0));
    assert_eq!(column(&h), vec![vec![Panel::Channels]]);
    assert!(area(&h).right() < after.right() - 200.0);
}
