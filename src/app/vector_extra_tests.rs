//! The figure tools (Star, Spiral, Arc, grids), the path commands (Join,
//! Average, Reverse, corners), Scissors and Knife driven through the app.

use super::vector_edit::Command;
use super::vector_tools::{PenTool, ShapeTool};
use super::*;
use crate::document::PathRef;
use crate::vector::path_edit::CornerKind;
use crate::vector::{Anchor, Paint, Path as VPath, PathOp, ShapeKind, SubPath, pt};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

/// A 200 × 100 white document at 100 %, with `tool`.
fn app(tool: Tool) -> Harness<'static, AtelierApp> {
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            app.doc = Some(Document::new(
                image::RgbaImage::from_pixel(200, 100, image::Rgba([255; 4])),
                None,
            ));
            app
        });
    let app = h.state_mut();
    (app.zoom, app.pan, app.fit_pending) = (1.0, Vec2::ZERO, None);
    app.set_tool(tool);
    h.run_steps(3);
    h
}

fn doc<'a>(h: &'a Harness<'static, AtelierApp>) -> &'a Document {
    h.state().doc.as_ref().expect("a document")
}

fn screen(h: &Harness<'static, AtelierApp>, x: f32, y: f32) -> Pos2 {
    h.state()
        .last_view
        .expect("canvas shown")
        .to_screen(pos2(x, y))
}

/// Press at `from` (with `m`), move to `mid`, press `keys`, move to `to`,
/// release (a click when all three are the same).
fn drag_keys(
    h: &mut Harness<'static, AtelierApp>,
    from: (f32, f32),
    mid: (f32, f32),
    keys: &[Key],
    to: (f32, f32),
    m: Modifiers,
) {
    h.event(egui::Event::ModifiersChanged(m));
    let start = screen(h, from.0, from.1);
    h.hover_at(start);
    h.run_steps(1);
    h.drag_at(start);
    h.run_steps(1);
    let mut at = start;
    for (k, point) in [mid, to].into_iter().enumerate() {
        let next = screen(h, point.0, point.1);
        for i in 1..=4 {
            h.hover_at(at.lerp(next, i as f32 / 4.0));
            h.run_steps(1);
        }
        at = next;
        if k == 0 {
            for &key in keys {
                h.event(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: m,
                });
                h.run_steps(1);
                h.event(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: false,
                    repeat: false,
                    modifiers: m,
                });
                h.run_steps(1);
            }
        }
    }
    h.event(egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: m,
    });
    h.run_steps(1);
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(2);
}

fn drag(h: &mut Harness<'static, AtelierApp>, from: (f32, f32), to: (f32, f32), m: Modifiers) {
    let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
    drag_keys(h, from, mid, &[], to, m);
}

fn click(h: &mut Harness<'static, AtelierApp>, at: (f32, f32)) {
    drag_keys(h, at, at, &[], at, Modifiers::NONE);
}

fn shape(h: &Harness<'static, AtelierApp>) -> crate::vector::Shape {
    doc(h)
        .active_layer()
        .shape
        .as_deref()
        .cloned()
        .expect("a shape layer")
}

/// The active shape layer's path, in canvas coordinates.
fn canvas_path(h: &Harness<'static, AtelierApp>) -> VPath {
    let d = doc(h);
    d.path(PathRef::Layer(d.active_layer().id))
        .expect("a shape layer")
}

fn open_line(points: &[(f32, f32)]) -> SubPath {
    SubPath::new(
        points
            .iter()
            .map(|&(x, y)| Anchor::corner(pt(x, y)))
            .collect(),
        false,
    )
}

/// `path` as the Work Path, selected, with `tool`.
fn with_work_path(tool: Tool, path: VPath) -> Harness<'static, AtelierApp> {
    let mut h = app(tool);
    let app = h.state_mut();
    app.doc.as_mut().unwrap().work_path = Some(path);
    app.vector.selected = Some(PathRef::Work);
    h.run_steps(2);
    h
}

fn work(h: &Harness<'static, AtelierApp>) -> VPath {
    doc(h).work_path.clone().expect("a work path")
}

#[test]
fn the_star_tool_draws_a_live_star_and_arrows_add_points() {
    let mut h = app(Tool::Shape(ShapeTool::Star));
    h.state_mut().primary = Color32::from_rgb(200, 0, 0);
    // Shift: upright, a live polygon (a star of ratio 25 / 50).
    drag_keys(
        &mut h,
        (100.0, 50.0),
        (100.0, 30.0),
        &[Key::ArrowUp],
        (100.0, 10.0),
        Modifiers::SHIFT,
    );
    let d = doc(&h);
    assert_eq!(d.layers.len(), 2);
    assert!(d.active_layer().name.starts_with(&t!("shp-kind-star")));
    let s = shape(&h);
    let live = s.live.expect("a live star");
    assert_eq!(live.kind, ShapeKind::Polygon);
    assert_eq!(live.sides, 6);
    assert!((live.star - 0.5).abs() < 1e-3, "{}", live.star);
    let (x, y) = d.active_layer().offset;
    let o = pt(x as f32, y as f32);
    assert!((live.rect.min + o).dist(pt(60.0, 10.0)) < 0.6);
    assert!((live.rect.max + o).dist(pt(140.0, 90.0)) < 0.6);
    assert_eq!(s.fill, Paint::Color([200, 0, 0]));
    assert_eq!(h.state().vector.figures.settings.star_points, 6);
    // Turned: a plain path; Alt: the shoulders aligned.
    drag(&mut h, (50.0, 50.0), (80.0, 60.0), Modifiers::ALT);
    let s = shape(&h);
    assert!(s.live.is_none());
    let path = canvas_path(&h);
    let a = &path.subpaths[0].anchors;
    assert_eq!(a.len(), 12);
    let c = pt(50.0, 50.0);
    let k = a[1].p.dist(c) / a[0].p.dist(c);
    assert!(
        (k - crate::vector::figures::aligned_shoulders(6)).abs() < 0.01,
        "{k}"
    );
    // One step each.
    assert_eq!(doc(&h).layers.len(), 3);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(2);
    assert_eq!(doc(&h).layers.len(), 2);
}

#[test]
fn a_click_asks_for_the_exact_values() {
    let mut h = app(Tool::Shape(ShapeTool::Spiral));
    click(&mut h, (100.0, 50.0));
    let (tool, at) = h.state().vector.figures.dialog_at().expect("the dialog");
    assert_eq!(tool, ShapeTool::Spiral);
    assert!(at.dist(pt(100.0, 50.0)) < 0.6);
    assert!(h.state().modal_open());
    // In the dialog and the options bar.
    assert_eq!(h.query_all_by_label(&t!("shp-decay")).count(), 2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().vector.figures.dialog.is_none());
    let s = shape(&h);
    // Stroked with the foreground color, not filled; 10 quarter turns.
    assert_eq!(s.fill, Paint::None);
    assert_eq!(s.stroke.paint, Paint::Color([0, 0, 0]));
    assert_eq!(s.path.subpaths[0].anchors.len(), 11);
    assert!(!s.path.subpaths[0].closed);
    assert!(
        canvas_path(&h).subpaths[0].anchors[0]
            .p
            .dist(pt(100.0, 0.0))
            < 0.6
    );
    // Esc cancels: nothing more.
    let layers = doc(&h).layers.len();
    h.state_mut().set_tool(Tool::Shape(ShapeTool::RectGrid));
    click(&mut h, (10.0, 10.0));
    assert!(h.state().vector.figures.dialog.is_some());
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().vector.figures.dialog.is_none());
    assert_eq!(doc(&h).layers.len(), layers);
}

#[test]
fn grids_and_arcs_follow_their_keys() {
    let mut h = app(Tool::Shape(ShapeTool::RectGrid));
    // Two more rows, one column fewer.
    drag_keys(
        &mut h,
        (10.0, 10.0),
        (40.0, 40.0),
        &[Key::ArrowUp, Key::ArrowUp, Key::ArrowLeft],
        (110.0, 90.0),
        Modifiers::NONE,
    );
    let s = shape(&h);
    assert_eq!(s.path.subpaths.len(), 1 + 7 + 4);
    assert!(canvas_path(&h).bounds().unwrap().max.dist(pt(110.0, 90.0)) < 0.6);
    assert_eq!(s.fill, Paint::None);
    // Polar: Right adds a radial line.
    h.state_mut().set_tool(Tool::Shape(ShapeTool::PolarGrid));
    drag_keys(
        &mut h,
        (100.0, 50.0),
        (120.0, 60.0),
        &[Key::ArrowRight],
        (140.0, 90.0),
        Modifiers::ALT,
    );
    let s = shape(&h);
    assert_eq!(s.path.subpaths.len(), 1 + 5 + 6);
    let b = canvas_path(&h).bounds().unwrap();
    assert!(b.min.dist(pt(60.0, 10.0)) < 0.6, "{b:?}");
    // Arc: C closes it, X makes it concave.
    h.state_mut().set_tool(Tool::Shape(ShapeTool::Arc));
    drag_keys(
        &mut h,
        (20.0, 20.0),
        (40.0, 40.0),
        &[Key::C, Key::X],
        (80.0, 70.0),
        Modifiers::NONE,
    );
    let path = canvas_path(&h);
    let arc = &path.subpaths[0];
    assert!(arc.closed && arc.anchors.len() == 3);
    assert_eq!(arc.anchors[2].p, pt(80.0, 20.0));
    // The letters didn't switch tools.
    assert!(h.state().tool == Tool::Shape(ShapeTool::Arc));
    assert_eq!(h.state().vector.figures.settings.arc.slope, -50.0);
}

#[test]
fn figures_go_into_the_work_path_in_path_mode() {
    let mut h = app(Tool::Shape(ShapeTool::RectGrid));
    h.state_mut().vector.shape_mode = vector_tools::ToolMode::Path;
    drag(&mut h, (10.0, 10.0), (60.0, 60.0), Modifiers::NONE);
    assert_eq!(doc(&h).layers.len(), 1);
    assert_eq!(work(&h).subpaths.len(), 11);
    assert_eq!(h.state().vector.components.len(), 11);
}

#[test]
fn ctrl_j_joins_anchors_and_stays_layer_via_copy_otherwise() {
    let path = VPath {
        subpaths: vec![
            open_line(&[(10.0, 10.0), (50.0, 10.0)]),
            open_line(&[(90.0, 10.0), (60.0, 40.0)]),
        ],
    };
    let mut h = with_work_path(Tool::DirectSelect, path);
    h.state_mut().vector.anchors = vec![(0, 1), (1, 0)];
    h.key_press_modifiers(Modifiers::COMMAND, Key::J);
    h.run_steps(2);
    let p = work(&h);
    assert_eq!(p.subpaths.len(), 1);
    assert_eq!(p.subpaths[0].anchors.len(), 4);
    assert_eq!(doc(&h).layers.len(), 1, "no layer copied");
    // Again on the whole path: closed.
    h.state_mut().vector.anchors = vec![(0, 0), (0, 3)];
    h.key_press_modifiers(Modifiers::COMMAND, Key::J);
    h.run_steps(2);
    assert!(work(&h).subpaths[0].closed);
    // Nothing to join: Layer via Copy, as always.
    h.state_mut().vector.anchors.clear();
    h.key_press_modifiers(Modifiers::COMMAND, Key::J);
    h.run_steps(2);
    assert_eq!(doc(&h).layers.len(), 2);
    // Undo: one step each.
    for _ in 0..2 {
        h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        h.run_steps(2);
    }
    assert!(!work(&h).subpaths[0].closed);
}

#[test]
fn ctrl_alt_j_averages_and_reverse_keeps_the_selection() {
    let path = VPath {
        subpaths: vec![open_line(&[(10.0, 10.0), (50.0, 30.0), (90.0, 50.0)])],
    };
    let mut h = with_work_path(Tool::DirectSelect, path);
    h.state_mut().vector.anchors = vec![(0, 0), (0, 2)];
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::J);
    h.run_steps(2);
    assert!(h.state().vector.edit.dialog.is_some());
    assert!(h.query_by_label(&t!("shp-both-axes")).is_some());
    h.get_by_label(&t!("shp-horizontal-axis")).click();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    let a = &work(&h).subpaths[0].anchors;
    assert_eq!((a[0].p, a[2].p), (pt(10.0, 30.0), pt(90.0, 30.0)));
    assert_eq!(a[1].p, pt(50.0, 30.0));
    // Reverse: the same points stay selected.
    h.state_mut().vector.anchors = vec![(0, 0)];
    h.state_mut().run(Action::PathEdit(Command::Reverse));
    h.run_steps(2);
    let p = work(&h);
    assert_eq!(p.subpaths[0].anchors[0].p, pt(90.0, 30.0));
    assert_eq!(h.state().vector.anchors, [(0, 2)]);
}

#[test]
fn corner_widgets_round_the_selected_corners() {
    let square = SubPath::polygon([
        pt(20.0, 20.0),
        pt(80.0, 20.0),
        pt(80.0, 80.0),
        pt(20.0, 80.0),
    ]);
    let mut h = with_work_path(
        Tool::DirectSelect,
        VPath {
            subpaths: vec![square],
        },
    );
    h.state_mut().vector.anchors = vec![(0, 0), (0, 1), (0, 2), (0, 3)];
    h.run_steps(2);
    // The widget of the top left corner, 16 px along its bisector.
    let k = std::f32::consts::FRAC_1_SQRT_2;
    let w = 20.0 + 16.0 * k;
    let to = 20.0 + 26.0 * k;
    drag(&mut h, (w, w), (to, to), Modifiers::NONE);
    let p = work(&h);
    assert_eq!(p.subpaths[0].anchors.len(), 8);
    // A radius of 10 / (√2 − 1).
    let r = 10.0 / (std::f32::consts::SQRT_2 - 1.0);
    assert!(
        (p.subpaths[0].anchors[0].p.y - (20.0 + r)).abs() < 0.5,
        "{:?}",
        p.subpaths[0].anchors[0]
    );
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(2);
    assert_eq!(work(&h).subpaths[0].anchors.len(), 4);
    // The Corners dialog: a chamfer of 10.
    h.state_mut().vector.anchors = vec![(0, 1)];
    h.state_mut().vector.edit.corner(CornerKind::Chamfer, 10.0);
    h.state_mut().run(Action::PathEdit(Command::Corners));
    h.run_steps(2);
    assert!(h.query_by_label(&t!("shp-corner-inverted")).is_some());
    h.key_press(Key::Enter);
    h.run_steps(2);
    let a = &work(&h).subpaths[0].anchors;
    assert_eq!(a.len(), 5);
    assert!(a[1].p.dist(pt(70.0, 20.0)) < 1e-3 && a[2].p.dist(pt(80.0, 30.0)) < 1e-3);
    assert_eq!(a[1].after, a[1].p);
}

#[test]
fn scissors_and_knife_cut_paths() {
    let square = || {
        SubPath::polygon([
            pt(20.0, 20.0),
            pt(80.0, 20.0),
            pt(80.0, 80.0),
            pt(20.0, 80.0),
        ])
    };
    let mut h = with_work_path(
        Tool::Pen(PenTool::Scissors),
        VPath {
            subpaths: vec![square()],
        },
    );
    click(&mut h, (50.0, 20.0));
    let p = work(&h);
    assert!(!p.subpaths[0].closed);
    assert_eq!(p.subpaths[0].anchors.len(), 6);
    assert_eq!(h.state().vector.anchors, [(0, 0), (0, 5)]);
    // Again on a corner: in two.
    click(&mut h, (80.0, 80.0));
    assert_eq!(work(&h).subpaths.len(), 2);
    // Away from the path: nothing, and said so.
    click(&mut h, (150.0, 50.0));
    assert_eq!(work(&h).subpaths.len(), 2);

    // The Knife through a shape layer: two closed halves.
    let mut h = app(Tool::Shape(ShapeTool::Rectangle));
    drag(&mut h, (20.0, 20.0), (80.0, 80.0), Modifiers::NONE);
    h.state_mut().set_tool(Tool::Pen(PenTool::Knife));
    h.run_steps(1);
    drag_keys(
        &mut h,
        (50.0, 5.0),
        (55.0, 50.0),
        &[],
        (50.0, 95.0),
        Modifiers::NONE,
    );
    let s = shape(&h);
    assert_eq!(s.path.subpaths.len(), 2);
    assert!(
        s.path
            .subpaths
            .iter()
            .all(|c| c.closed && c.op == PathOp::Combine)
    );
    // Alt: a straight cut.
    drag(&mut h, (10.0, 50.0), (90.0, 50.0), Modifiers::ALT);
    assert_eq!(shape(&h).path.subpaths.len(), 4);
    // The image of the layer is the same square.
    let px = doc(&h).flatten();
    assert_eq!(px.get_pixel(30, 30).0, [0, 0, 0, 255]);
    assert_eq!(px.get_pixel(10, 10).0, [255; 4]);
}

#[test]
fn the_cutting_tools_share_the_erasers_slot_and_keep_e() {
    let mut h = app(Tool::Brush);
    let eraser = Tool::Eraser.group();
    assert_eq!(Tool::Pen(PenTool::Scissors).group(), eraser);
    assert_eq!(Tool::Pen(PenTool::Knife).group(), eraser);
    // The figures have a slot of their own (Shift+U keeps the shapes).
    assert_ne!(
        Tool::Shape(ShapeTool::Star).group(),
        Tool::Shape(ShapeTool::Rectangle).group()
    );
    // E gives the slot's last tool, Shift+E the next one, round.
    h.state_mut().set_tool(Tool::Pen(PenTool::Knife));
    h.key_press(Key::E);
    h.run_steps(2);
    assert!(h.state().tool == Tool::Pen(PenTool::Knife));
    h.key_press_modifiers(Modifiers::SHIFT, Key::E);
    h.run_steps(2);
    assert!(h.state().tool == Tool::Eraser);
    // C stays the Crop tool.
    h.key_press(Key::C);
    h.run_steps(2);
    assert!(h.state().tool == Tool::Canvas);
}

/// Captures of the figures' dialogs and results (offscreen render):
/// `ATELIER_CAPTURE=out.png ATELIER_LANG=fr ATELIER_FIGURE=star cargo test
/// figure_capture -- --ignored` (star, spiral, arc, grid, polar, average,
/// corners, result).
#[test]
#[ignore = "needs a graphics renderer"]
fn figure_capture() {
    let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "figure.png".into());
    if std::env::var("ATELIER_LANG").is_ok_and(|v| v == "fr") {
        i18n::set_lang(i18n::Lang::Fr);
    }
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .wgpu()
        .build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            app.doc = Some(Document::new(
                image::RgbaImage::from_pixel(400, 300, image::Rgba([235, 235, 240, 255])),
                None,
            ));
            app
        });
    let app = h.state_mut();
    (app.zoom, app.pan, app.fit_pending) = (1.5, Vec2::ZERO, None);
    app.primary = Color32::from_rgb(40, 40, 60);
    h.run_steps(3);
    let which = std::env::var("ATELIER_FIGURE").unwrap_or_else(|_| "result".into());
    let tool = |t| Tool::Shape(t);
    match which.as_str() {
        "star" | "spiral" | "arc" | "grid" | "polar" => {
            let t = match which.as_str() {
                "star" => ShapeTool::Star,
                "spiral" => ShapeTool::Spiral,
                "arc" => ShapeTool::Arc,
                "grid" => ShapeTool::RectGrid,
                _ => ShapeTool::PolarGrid,
            };
            h.state_mut().set_tool(tool(t));
            h.run_steps(2);
            click(&mut h, (200.0, 150.0));
        }
        "average" | "corners" => {
            let square = SubPath::polygon([
                pt(60.0, 60.0),
                pt(200.0, 60.0),
                pt(200.0, 200.0),
                pt(60.0, 200.0),
            ]);
            let app = h.state_mut();
            app.doc.as_mut().unwrap().work_path = Some(VPath {
                subpaths: vec![square],
            });
            app.vector.selected = Some(PathRef::Work);
            app.set_tool(Tool::DirectSelect);
            app.vector.anchors = vec![(0, 0), (0, 1), (0, 2), (0, 3)];
            let command = if which == "average" {
                Command::Average
            } else {
                Command::Corners
            };
            app.run(Action::PathEdit(command));
        }
        _ => {
            h.state_mut().set_tool(tool(ShapeTool::Star));
            h.run_steps(1);
            drag(&mut h, (60.0, 70.0), (60.0, 15.0), Modifiers::SHIFT);
            h.state_mut().set_tool(tool(ShapeTool::Spiral));
            h.run_steps(1);
            drag(&mut h, (170.0, 70.0), (220.0, 70.0), Modifiers::NONE);
            h.state_mut().set_tool(tool(ShapeTool::Arc));
            h.run_steps(1);
            drag(&mut h, (260.0, 20.0), (360.0, 120.0), Modifiers::NONE);
            h.state_mut().set_tool(tool(ShapeTool::RectGrid));
            h.run_steps(1);
            drag(&mut h, (20.0, 160.0), (160.0, 280.0), Modifiers::NONE);
            h.state_mut().set_tool(tool(ShapeTool::PolarGrid));
            h.run_steps(1);
            drag(&mut h, (200.0, 160.0), (320.0, 280.0), Modifiers::NONE);
            // The square's corners rounded, then cut by the Knife.
            let square = SubPath::polygon([
                pt(330.0, 160.0),
                pt(390.0, 160.0),
                pt(390.0, 220.0),
                pt(330.0, 220.0),
            ]);
            let app = h.state_mut();
            app.doc.as_mut().unwrap().work_path = Some(VPath {
                subpaths: vec![square],
            });
            app.vector.selected = Some(PathRef::Work);
            app.set_tool(Tool::DirectSelect);
            app.vector.anchors = vec![(0, 0), (0, 1), (0, 2), (0, 3)];
        }
    }
    h.run_steps(6);
    let image = h.render().expect("render");
    image.save(&out).expect("writing the capture");
}

#[test]
fn ctrl_alt_j_says_why_or_copies_the_layer() {
    // ux M2: with nothing to average, Ctrl+Alt+J did nothing, silently.
    let path = VPath {
        subpaths: vec![open_line(&[(10.0, 10.0), (50.0, 30.0), (90.0, 50.0)])],
    };
    let mut h = with_work_path(Tool::DirectSelect, path);
    h.state_mut().vector.anchors = vec![(0, 1)];
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::J);
    h.run_steps(2);
    assert!(h.state().vector.edit.dialog.is_none());
    assert_eq!(h.state().status, t!("shp-status-average-nothing"));
    assert_eq!(doc(&h).layers.len(), 1);
    // Another tool: Layer via Copy, the image editors' Ctrl+Alt+J.
    h.state_mut().set_tool(Tool::Brush);
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::J);
    h.run_steps(2);
    assert_eq!(doc(&h).layers.len(), 2);
}

#[test]
fn a_large_path_all_selected_stays_cheap_to_show() {
    // geom C3, react #6: 50k anchors all selected took 650 ms a frame
    // (the menus' Join check, a search of the selection per anchor, one
    // shape per anchor).
    let n = 40_000;
    let ring = |r: f32| {
        SubPath::polygon((0..n).map(move |i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            pt(100.0 + r * a.cos(), 50.0 + r * a.sin())
        }))
    };
    let mut h = with_work_path(Tool::DirectSelect, VPath { subpaths: vec![ring(40.0)] });
    let frame = |h: &mut Harness<'static, AtelierApp>| {
        let t = std::time::Instant::now();
        for _ in 0..3 {
            h.step();
        }
        let shapes = h.output().shapes.len();
        (t.elapsed().as_secs_f64() / 3.0, shapes)
    };
    frame(&mut h);
    let (none, few) = frame(&mut h);
    h.state_mut().vector.anchors = (0..n).map(|i| (0, i)).collect();
    frame(&mut h);
    let (all, shapes) = frame(&mut h);
    assert!(shapes < few + 50, "{shapes} shapes, {few} without a selection");
    assert!(all < none * 15.0 + 0.05, "{all} s a frame, {none} s without a selection");
    // The commands' states: known (Join of a closed path: no).
    assert!(!h.state().path_edit_enabled(Command::Join));
    assert!(h.state().path_edit_enabled(Command::Average));
}

/// Esc during a figure's drag gives it up: no layer, no step, no dialog
/// on release; the next drag draws again.
#[test]
fn esc_gives_up_a_figure_being_drawn() {
    let mut h = app(Tool::Shape(ShapeTool::Star));
    let layers = doc(&h).layers.len();
    let steps = doc(&h).history().0.len();
    drag_keys(&mut h, (20.0, 20.0), (60.0, 60.0), &[Key::Escape], (80.0, 80.0), Modifiers::NONE);
    assert_eq!(doc(&h).layers.len(), layers);
    assert_eq!(doc(&h).history().0.len(), steps);
    assert!(h.state().vector.figures.dialog.is_none());
    drag(&mut h, (20.0, 20.0), (80.0, 80.0), Modifiers::NONE);
    assert_eq!(doc(&h).layers.len(), layers + 1);
}
