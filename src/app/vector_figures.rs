//! Star, Spiral, Arc, Rectangular Grid and Polar Grid tools (with the
//! shape tools, U), like the vector apps': a drag draws the figure (the
//! arrow keys and a few letters change it while it is drawn), a click asks
//! for its exact values.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use super::dialogs::{DialogSpec, block, floating_dialog, gap_between_blocks};
use super::keys;
use super::vector_tools::{ShapeTool, shape_box};
use super::*;
use crate::document::PathRef;
use crate::vector::figures::{self, ArcSpec, GridSpec};
use crate::vector::{Align, Bounds, Live, Paint, Pt, Shape, ShapeKind, ShapeStroke, SubPath, pt};

/// Skew step of the grids' letter keys (%).
const SKEW_STEP: f32 = 10.0;
/// Slope step of the Arc's arrow keys.
const SLOPE_STEP: f32 = 5.0;

impl ShapeTool {
    /// One of the figures drawn here.
    pub(super) fn is_figure(self) -> bool {
        matches!(
            self,
            ShapeTool::Star
                | ShapeTool::Spiral
                | ShapeTool::Arc
                | ShapeTool::RectGrid
                | ShapeTool::PolarGrid
        )
    }
}

/// The figures' settings: the values of their dialogs, which the last
/// figure drawn also sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FigureSettings {
    pub star_r1: f32,
    pub star_r2: f32,
    pub star_points: u32,
    pub spiral_radius: f32,
    /// Percent.
    pub spiral_decay: f32,
    pub spiral_segments: u32,
    pub spiral_clockwise: bool,
    /// Length along X and Y.
    pub arc_size: [f32; 2],
    pub arc: ArcSpec,
    pub arc_fill: bool,
    pub grid_size: [f32; 2],
    pub grid: GridSpec,
    pub grid_fill: bool,
    pub polar_size: [f32; 2],
    pub polar: GridSpec,
    pub polar_fill: bool,
}

impl Default for FigureSettings {
    /// The vector apps' defaults.
    fn default() -> Self {
        Self {
            star_r1: 50.0,
            star_r2: 25.0,
            star_points: 5,
            spiral_radius: 50.0,
            spiral_decay: 80.0,
            spiral_segments: 10,
            spiral_clockwise: false,
            arc_size: [100.0, 100.0],
            arc: ArcSpec {
                closed: false,
                base_y: false,
                slope: 50.0,
            },
            arc_fill: false,
            grid_size: [100.0, 100.0],
            grid: GridSpec {
                first: 5,
                second: 5,
                first_skew: 0.0,
                second_skew: 0.0,
                frame: true,
            },
            grid_fill: false,
            polar_size: [100.0, 100.0],
            polar: GridSpec {
                first: 5,
                second: 5,
                first_skew: 0.0,
                second_skew: 0.0,
                frame: false,
            },
            polar_fill: false,
        }
    }
}

impl FigureSettings {
    /// Whether the figure `tool` draws is filled (the star always, the
    /// others when asked).
    fn filled(&self, tool: ShapeTool) -> bool {
        match tool {
            ShapeTool::Arc => self.arc_fill && self.arc.closed,
            ShapeTool::RectGrid => self.grid_fill,
            ShapeTool::PolarGrid => self.polar_fill,
            ShapeTool::Spiral => false,
            _ => true,
        }
    }

    /// The arrow keys and letters pressed while `tool` draws.
    fn keys(&mut self, tool: ShapeTool, k: &FigureKeys) {
        let step = |v: u32, up: bool, down: bool, min: u32| {
            (v as i64 + up as i64 - down as i64).clamp(min as i64, 1000) as u32
        };
        let skew = |v: f32, minus: bool, plus: bool| {
            (v + SKEW_STEP * (plus as i32 - minus as i32) as f32).clamp(-100.0, 100.0)
        };
        match tool {
            ShapeTool::Star => self.star_points = step(self.star_points, k.up, k.down, 3),
            ShapeTool::Spiral => {
                self.spiral_segments = step(self.spiral_segments, k.up, k.down, 1);
            }
            ShapeTool::Arc => {
                let a = &mut self.arc;
                a.slope = (a.slope + SLOPE_STEP * (k.up as i32 - k.down as i32) as f32)
                    .clamp(-100.0, 100.0);
                a.base_y ^= k.f;
                a.closed ^= k.c;
                if k.x {
                    a.slope = -a.slope;
                }
            }
            ShapeTool::RectGrid => {
                let g = &mut self.grid;
                g.first = step(g.first, k.up, k.down, 0);
                g.second = step(g.second, k.right, k.left, 0);
                // F / V: the horizontal dividers towards the bottom / top;
                // X / C: the vertical ones towards the left / right.
                g.first_skew = skew(g.first_skew, k.f, k.v);
                g.second_skew = skew(g.second_skew, k.x, k.c);
            }
            ShapeTool::PolarGrid => {
                let g = &mut self.polar;
                g.first = step(g.first, k.up, k.down, 0);
                g.second = step(g.second, k.right, k.left, 0);
                // X / C: the concentric dividers towards the center / the
                // edge; F / V: the radial ones.
                g.first_skew = skew(g.first_skew, k.x, k.c);
                g.second_skew = skew(g.second_skew, k.f, k.v);
            }
            _ => {}
        }
    }
}

/// Keys pressed this frame while a figure is drawn.
#[derive(Default)]
struct FigureKeys {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    f: bool,
    x: bool,
    c: bool,
    v: bool,
}

/// A figure being drawn.
struct FigureDrag {
    tool: ShapeTool,
    from: Pt,
    last: Pt,
    /// Where it went: path, first component, number of components.
    made: Option<(PathRef, usize, usize)>,
    /// Ctrl held: the star's inner radius, or the spiral's decay and
    /// radius, kept from when it was pressed.
    ctrl: Option<(f32, f32)>,
    /// Esc: dropped, until the pointer is released.
    cancelled: bool,
}

/// A figure's dialog (a click on the canvas): its settings being edited,
/// where it goes.
pub(super) struct FigureDialog {
    tool: ShapeTool,
    at: Pt,
    settings: FigureSettings,
}

/// The figure tools' settings, the figure being drawn, the dialog.
#[derive(Default)]
pub(super) struct Figures {
    pub settings: FigureSettings,
    drag: Option<FigureDrag>,
    pub dialog: Option<FigureDialog>,
}

impl Figures {
    /// A figure is being drawn.
    pub(super) fn drawing(&self) -> bool {
        self.drag.is_some()
    }

    /// A figure left unfinished is dropped.
    pub(super) fn cancel(&mut self) {
        self.drag = None;
    }
}

/// The figure of `tool` from `from` to `to` (canvas coordinates): its
/// components, and the live shape it is (an upright star).
fn figure(
    tool: ShapeTool,
    s: &mut FigureSettings,
    from: Pt,
    to: Pt,
    m: Modifiers,
    ctrl: Option<(f32, f32)>,
) -> (Vec<SubPath>, Option<Live>) {
    let d = to - from;
    let dist = d.len();
    let angle = if dist > 0.0 {
        d.y.atan2(d.x)
    } else {
        -FRAC_PI_2
    };
    match tool {
        ShapeTool::Star => {
            let angle = if m.shift { -FRAC_PI_2 } else { angle };
            let ratio = if s.star_r1 > 0.0 {
                s.star_r2 / s.star_r1
            } else {
                0.5
            };
            let r2 = if m.alt {
                dist * figures::aligned_shoulders(s.star_points)
            } else if let Some((inner, _)) = ctrl {
                inner
            } else {
                dist * ratio
            };
            if dist > 0.0 {
                (s.star_r1, s.star_r2) = (dist, r2);
            }
            star(from, dist, r2, s.star_points, angle)
        }
        ShapeTool::Spiral => {
            let angle = if m.shift {
                (angle / FRAC_PI_4).round() * FRAC_PI_4
            } else {
                angle
            };
            // Ctrl: the radius stays, the drag changes the decay.
            let radius = match ctrl {
                Some((decay, at)) => {
                    s.spiral_decay = (decay + (dist - at) / 2.0).clamp(5.0, 150.0);
                    at
                }
                None => dist,
            };
            s.spiral_radius = radius;
            let sub = figures::spiral(
                from,
                radius,
                s.spiral_decay / 100.0,
                s.spiral_segments,
                s.spiral_clockwise,
                angle,
            );
            (vec![sub], None)
        }
        ShapeTool::Arc => {
            let mut d = d;
            if m.shift {
                let k = d.x.abs().max(d.y.abs());
                d = pt(k.copysign(d.x), k.copysign(d.y));
            }
            let (a, b) = if m.alt {
                (from - d, from + d)
            } else {
                (from, from + d)
            };
            s.arc_size = [(b.x - a.x).abs(), (b.y - a.y).abs()];
            (vec![figures::arc(a, b, s.arc)], None)
        }
        ShapeTool::RectGrid => {
            let b = shape_box(from, to, m.shift, m.alt, false);
            s.grid_size = [b.width(), b.height()];
            (figures::rect_grid(b, s.grid), None)
        }
        _ => {
            let b = shape_box(from, to, m.shift, m.alt, false);
            s.polar_size = [b.width(), b.height()];
            (figures::polar_grid(b, s.polar), None)
        }
    }
}

/// A star; upright and with fewer than 100 points, a live polygon (its
/// points and ratio editable in the Properties panel).
fn star(c: Pt, r1: f32, r2: f32, points: u32, angle: f32) -> (Vec<SubPath>, Option<Live>) {
    let upright = (angle + FRAC_PI_2).abs() < 1e-4;
    if upright && points <= 100 && r1 > 0.0 && r2 > 0.0 && r2 < r1 * 0.999 {
        let live = Live {
            sides: points,
            star: r2 / r1,
            ..Live::new(
                ShapeKind::Polygon,
                Bounds::of(c - pt(r1, r1), c + pt(r1, r1)),
            )
        };
        return (live.path().subpaths, Some(live));
    }
    (vec![figures::star(c, r1, r2, points, angle)], None)
}

impl AtelierApp {
    /// Fill and stroke of a new figure: the star's like the other shapes;
    /// the others stroked on their outline, unfilled unless asked (with the
    /// foreground color when no stroke is set).
    fn figure_paints(&self, tool: ShapeTool) -> (Paint, ShapeStroke) {
        let (fill, stroke) = self.new_paints();
        if tool == ShapeTool::Star {
            return (fill, stroke);
        }
        let stroke = if stroke.drawn() {
            ShapeStroke {
                align: Align::Center,
                ..stroke
            }
        } else {
            let c = self.primary;
            ShapeStroke {
                paint: Paint::Color([c.r(), c.g(), c.b()]),
                width: 1.0,
                align: Align::Center,
                ..stroke
            }
        };
        let filled = self.vector.figures.settings.filled(tool);
        (if filled { fill } else { Paint::None }, stroke)
    }

    /// Adds a figure as the tool puts it (see `add_components`), with its
    /// paints when it makes a new shape layer. Where it went.
    fn add_figure(
        &mut self,
        tool: ShapeTool,
        subs: Vec<SubPath>,
        live: Option<Live>,
    ) -> Option<(PathRef, usize, usize)> {
        let count = subs.len();
        let layers = self.doc.as_ref().map_or(0, |d| d.layers.len());
        let (fill, stroke) = self.figure_paints(tool);
        let (r, first) = self.add_components(subs, live, tool.name(), &tool.layer_kind())?;
        let doc = self.doc.as_mut()?;
        if doc.layers.len() > layers
            && let PathRef::Layer(id) = r
            && let Some(i) = doc.layer_index(id)
            && let Some(shape) = doc.layers[i].shape.as_deref().cloned()
        {
            // In the step that made the layer.
            doc.set_shape(
                i,
                Shape {
                    fill,
                    stroke,
                    ..shape
                },
            );
        }
        Some((r, first, count))
    }

    /// The figure being drawn takes its new components.
    fn update_figure(
        &mut self,
        (r, first, count): (PathRef, usize, usize),
        mut subs: Vec<SubPath>,
        live: Option<Live>,
    ) -> Option<(PathRef, usize, usize)> {
        let doc = self.doc.as_mut()?;
        let mut path = doc.path(r)?;
        let whole = first == 0 && path.subpaths.len() == count;
        if let (PathRef::Layer(id), Some(live), true) = (r, live, whole)
            && let Some(i) = doc.layer_index(id)
            && let Some(old) = doc.layers[i].shape.as_deref()
        {
            let (x, y) = doc.layers[i].offset;
            let d = pt(-x as f32, -y as f32);
            let local = Live {
                rect: Bounds {
                    min: live.rect.min + d,
                    max: live.rect.max + d,
                },
                ..live
            };
            let shape = Shape::live(local, old.fill.clone(), old.stroke.clone());
            doc.set_shape(i, shape);
            return Some((r, first, count));
        }
        let end = (first + count).min(path.subpaths.len());
        if let (Some(old), Some(new)) = (path.subpaths.get(first), subs.first_mut()) {
            new.op = old.op;
        }
        let n = subs.len();
        path.subpaths.splice(first..end, subs);
        doc.set_path(r, path);
        Some((r, first, n))
    }

    /// Press with a figure tool: the drawing starts (a click will ask for
    /// the exact values).
    pub(super) fn figure_press(&mut self, p: Pt) {
        let Tool::Shape(tool) = self.tool else { return };
        self.vector.edit.cancel();
        self.vector.figures.drag = Some(FigureDrag {
            tool,
            from: p,
            last: p,
            made: None,
            ctrl: None,
            cancelled: false,
        });
    }

    pub(super) fn figure_drag(&mut self, p: Pt, m: Modifiers, small: f32) {
        let Some(mut drag) = self.vector.figures.drag.take() else {
            return;
        };
        // Esc gives the figure up, as if never drawn.
        let escape = self
            .ctx
            .input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if escape && !drag.cancelled {
            drag.cancelled = true;
            if drag.made.take().is_some()
                && let Some(doc) = &mut self.doc
            {
                doc.discard_step();
            }
        }
        if drag.cancelled {
            self.vector.figures.drag = Some(drag);
            return;
        }
        let (space, keys) = self.ctx.input(|i| {
            let k = |key| i.key_pressed(key);
            (
                i.key_down(Key::Space),
                FigureKeys {
                    up: k(Key::ArrowUp),
                    down: k(Key::ArrowDown),
                    left: k(Key::ArrowLeft),
                    right: k(Key::ArrowRight),
                    f: k(Key::F),
                    x: k(Key::X),
                    c: k(Key::C),
                    v: k(Key::V),
                },
            )
        });
        // Space held: the figure moves with the pointer.
        if space {
            drag.from = drag.from + (p - drag.last);
        }
        drag.last = p;
        let settings = &mut self.vector.figures.settings;
        settings.keys(drag.tool, &keys);
        let dist = drag.from.dist(p);
        drag.ctrl = match (m.command, drag.ctrl) {
            (false, _) => None,
            (true, Some(c)) => Some(c),
            (true, None) => match drag.tool {
                ShapeTool::Star => Some((settings.star_r2, dist)),
                ShapeTool::Spiral => Some((settings.spiral_decay, dist)),
                _ => None,
            },
        };
        if drag.made.is_none() && dist <= small {
            self.vector.figures.drag = Some(drag);
            return;
        }
        let (subs, live) = figure(drag.tool, settings, drag.from, p, m, drag.ctrl);
        drag.made = match drag.made {
            None => self.add_figure(drag.tool, subs, live),
            Some(made) => self.update_figure(made, subs, live),
        };
        self.vector.figures.drag = Some(drag);
    }

    /// Released: the figure drawn is selected; a click opens its dialog.
    pub(super) fn figure_end(&mut self, _p: Option<Pt>) {
        let Some(drag) = self.vector.figures.drag.take() else {
            return;
        };
        if drag.cancelled {
            return;
        }
        match drag.made {
            None => {
                self.vector.figures.dialog = Some(FigureDialog {
                    tool: drag.tool,
                    at: drag.from,
                    settings: self.vector.figures.settings,
                });
            }
            Some((r, first, count)) => {
                if !matches!(r, PathRef::Layer(_)) {
                    self.vector.components = (first..first + count).collect();
                    self.vector.anchors.clear();
                }
            }
        }
    }

    /// The figure of the dialog's values, at the point clicked.
    fn figure_at(&mut self, tool: ShapeTool, at: Pt) {
        let s = self.vector.figures.settings;
        let (subs, live) = match tool {
            ShapeTool::Star => star(at, s.star_r1, s.star_r2, s.star_points, -FRAC_PI_2),
            ShapeTool::Spiral => {
                let sub = figures::spiral(
                    at,
                    s.spiral_radius,
                    s.spiral_decay / 100.0,
                    s.spiral_segments,
                    s.spiral_clockwise,
                    -FRAC_PI_2,
                );
                (vec![sub], None)
            }
            ShapeTool::Arc => {
                let b = at + pt(s.arc_size[0], s.arc_size[1]);
                (vec![figures::arc(at, b, s.arc)], None)
            }
            ShapeTool::RectGrid => {
                let b = Bounds::of(at, at + pt(s.grid_size[0], s.grid_size[1]));
                (figures::rect_grid(b, s.grid), None)
            }
            _ => {
                let b = Bounds::of(at, at + pt(s.polar_size[0], s.polar_size[1]));
                (figures::polar_grid(b, s.polar), None)
            }
        };
        if self.vector.shape_mode == super::vector_tools::ToolMode::Shape
            && self.vector.op.is_none()
            && self.refuse_new_layer_locked()
        {
            return;
        }
        if let Some((r, first, count)) = self.add_figure(tool, subs, live)
            && !matches!(r, PathRef::Layer(_))
        {
            self.vector.components = (first..first + count).collect();
            self.vector.anchors.clear();
        }
    }

    /// The dialog of a figure tool, after a click on the canvas.
    pub(super) fn figure_dialog_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.vector.figures.dialog.take() else {
            return;
        };
        let title = match d.tool {
            ShapeTool::Star => t!("shp-tool-star"),
            ShapeTool::Spiral => t!("shp-tool-spiral"),
            ShapeTool::Arc => t!("shp-arc-title"),
            ShapeTool::RectGrid => t!("shp-grid-title"),
            _ => t!("shp-polar-title"),
        };
        let center = ctx.content_rect().center();
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 340.0,
                ..DialogSpec::new("figure_dialog", title, center)
            },
            |ui| figure_fields(ui, d.tool, &mut d.settings, true),
        );
        if out.ok {
            self.vector.figures.settings = d.settings;
            self.figure_at(d.tool, d.at);
        } else if !out.cancel {
            self.vector.figures.dialog = Some(d);
        }
    }

    /// Keys of the figure tools, Scissors and Knife (status bar).
    pub(super) fn extra_hints(&self, ctx: &egui::Context) -> Option<Vec<(String, String)>> {
        let shift = keys::modifiers(ctx, Modifiers::SHIFT);
        let alt = keys::modifiers(ctx, Modifiers::ALT);
        let ctrl = keys::modifiers(ctx, Modifiers::COMMAND);
        let click = t!("hint-key-click");
        let drag = t!("hint-key-drag");
        let up_down = format!("{} {}", keys::key(Key::ArrowUp), keys::key(Key::ArrowDown));
        let left_right = format!(
            "{} {}",
            keys::key(Key::ArrowLeft),
            keys::key(Key::ArrowRight)
        );
        let pair = |a: Key, b: Key| format!("{} {}", keys::key(a), keys::key(b));
        let draw = (drag.clone(), t!("vector-hint-draw-shape"));
        let exact = (click.clone(), t!("shp-hint-exact"));
        // The keys first, drag and click (which go without saying) last:
        // the status bar leaves out the hints that don't fit.
        Some(match self.tool {
            Tool::Shape(ShapeTool::Star) => vec![
                (up_down, t!("shp-hint-points")),
                (shift, t!("shp-hint-upright")),
                (ctrl, t!("shp-hint-inner-radius")),
                (alt, t!("shp-hint-shoulders")),
                draw,
                exact,
            ],
            Tool::Shape(ShapeTool::Spiral) => vec![
                (up_down, t!("shp-hint-segments")),
                (ctrl, t!("shp-hint-decay")),
                (shift, t!("paint-hint-45")),
                draw,
                exact,
            ],
            Tool::Shape(ShapeTool::Arc) => vec![
                (shift, t!("shp-hint-equal")),
                (alt, t!("hint-from-center")),
                (up_down, t!("shp-hint-slope")),
                (keys::key(Key::X), t!("shp-hint-concave")),
                (keys::key(Key::C), t!("shp-hint-closed")),
                (keys::key(Key::F), t!("shp-hint-flip")),
                draw,
                exact,
            ],
            Tool::Shape(ShapeTool::RectGrid | ShapeTool::PolarGrid) => {
                let polar = self.tool == Tool::Shape(ShapeTool::PolarGrid);
                let (first, second) = if polar {
                    (t!("shp-hint-concentric"), t!("shp-hint-radial"))
                } else {
                    (t!("shp-hint-rows"), t!("shp-hint-columns"))
                };
                let (skew1, skew2) = if polar {
                    (
                        (pair(Key::X, Key::C), t!("shp-hint-skew-circles")),
                        (pair(Key::F, Key::V), t!("shp-hint-skew-radial-lines")),
                    )
                } else {
                    (
                        (pair(Key::F, Key::V), t!("shp-hint-skew-rows")),
                        (pair(Key::X, Key::C), t!("shp-hint-skew-columns")),
                    )
                };
                vec![
                    (shift, t!("vector-hint-square")),
                    (alt, t!("hint-from-center")),
                    (up_down, first),
                    (left_right, second),
                    skew1,
                    skew2,
                    draw,
                    exact,
                ]
            }
            Tool::Pen(super::vector_tools::PenTool::Scissors) => {
                vec![(click, t!("shp-hint-scissors"))]
            }
            Tool::Pen(super::vector_tools::PenTool::Knife) => vec![
                (drag, t!("shp-hint-knife")),
                (
                    keys::combo(ctx, Modifiers::ALT, &t!("hint-key-drag")),
                    t!("shp-hint-knife-straight"),
                ),
            ],
            _ => return None,
        })
    }
}

/// The fields of a figure's settings: in its dialog (`dialog`: with its
/// size, one per row) or the options bar.
pub(super) fn figure_fields(
    ui: &mut egui::Ui,
    tool: ShapeTool,
    s: &mut FigureSettings,
    dialog: bool,
) {
    let width = if dialog { ui.available_width() } else { 150.0 };
    let px = " px";
    let percent = i18n::percent("");
    let size = |ui: &mut egui::Ui, size: &mut [f32; 2], x: String, y: String| {
        ui_kit::number_field(ui, &x, &mut size[0], 0.0..=100_000.0, px, width);
        ui_kit::number_field(ui, &y, &mut size[1], 0.0..=100_000.0, px, width);
    };
    match tool {
        ShapeTool::Star => {
            if dialog {
                let (mut r1, mut r2) = (s.star_r1, s.star_r2);
                ui_kit::number_field(ui, &t!("shp-radius-1"), &mut r1, 0.0..=100_000.0, px, width);
                ui_kit::number_field(ui, &t!("shp-radius-2"), &mut r2, 0.0..=100_000.0, px, width);
                (s.star_r1, s.star_r2) = (r1, r2);
            }
            ui_kit::number_field(
                ui,
                &t!("shp-points"),
                &mut s.star_points,
                3..=1000,
                "",
                width,
            );
        }
        ShapeTool::Spiral => {
            if dialog {
                let label = t!("shp-radius");
                ui_kit::number_field(ui, &label, &mut s.spiral_radius, 0.0..=100_000.0, px, width);
            }
            let label = t!("shp-decay");
            ui_kit::number_field(
                ui,
                &label,
                &mut s.spiral_decay,
                5.0..=150.0,
                &percent,
                width,
            );
            let label = t!("shp-segments");
            ui_kit::number_field(ui, &label, &mut s.spiral_segments, 1..=1000, "", width);
            if dialog {
                ui_kit::field_label(ui, &t!("shp-style"));
            }
            ui_kit::segmented(
                ui,
                &mut s.spiral_clockwise,
                &[
                    (
                        false,
                        icon::ARROW_COUNTER_CLOCKWISE,
                        &t!("shp-counterclockwise"),
                    ),
                    (true, icon::ARROW_CLOCKWISE, &t!("shp-clockwise")),
                ],
            );
        }
        ShapeTool::Arc => {
            if dialog {
                size(ui, &mut s.arc_size, t!("shp-length-x"), t!("shp-length-y"));
                ui_kit::field_label(ui, &t!("shp-type"));
            }
            ui_kit::segmented(
                ui,
                &mut s.arc.closed,
                &[(false, &t!("shp-open"), ""), (true, &t!("shp-closed"), "")],
            );
            if dialog {
                ui_kit::field_label(ui, &t!("shp-base-along"));
            }
            ui_kit::segmented(
                ui,
                &mut s.arc.base_y,
                &[
                    (false, &t!("shp-x-axis"), ""),
                    (true, &t!("shp-y-axis"), ""),
                ],
            );
            ui_kit::number_field(
                ui,
                &t!("shp-slope"),
                &mut s.arc.slope,
                -100.0..=100.0,
                "",
                width,
            )
            .on_hover_text(t!("shp-slope-tip"));
            ui_kit::checkbox(ui, &mut s.arc_fill, &t!("shp-fill-arc"));
        }
        ShapeTool::RectGrid | ShapeTool::PolarGrid => {
            let polar = tool == ShapeTool::PolarGrid;
            let (size_value, g, fill) = if polar {
                (&mut s.polar_size, &mut s.polar, &mut s.polar_fill)
            } else {
                (&mut s.grid_size, &mut s.grid, &mut s.grid_fill)
            };
            if dialog {
                block(ui, |ui| {
                    ui_kit::field_label(ui, &t!("shp-default-size"));
                    size(ui, size_value, t!("shp-width"), t!("shp-height"));
                });
                gap_between_blocks(ui);
            }
            let (first, second) = if polar {
                (t!("shp-concentric"), t!("shp-radial"))
            } else {
                (t!("shp-horizontal"), t!("shp-vertical"))
            };
            let (skew1, skew2) = if polar {
                (t!("shp-skew-concentric-tip"), t!("shp-skew-radial-tip"))
            } else {
                (t!("shp-skew-horizontal-tip"), t!("shp-skew-vertical-tip"))
            };
            for (label, n, skew, tip) in [
                (first, &mut g.first, &mut g.first_skew, skew1),
                (second, &mut g.second, &mut g.second_skew, skew2),
            ] {
                if !dialog {
                    ui_kit::number_field(ui, &label, n, 0..=999, "", width);
                    continue;
                }
                block(ui, |ui| {
                    ui_kit::field_label(ui, &label);
                    ui_kit::number_field(ui, &t!("shp-number"), n, 0..=999, "", width);
                    ui_kit::number_field(
                        ui,
                        &t!("shp-skew"),
                        skew,
                        -100.0..=100.0,
                        &percent,
                        width,
                    )
                    .on_hover_text(tip);
                });
                gap_between_blocks(ui);
            }
            let frame = if polar {
                t!("shp-compound")
            } else {
                t!("shp-frame")
            };
            if dialog {
                ui_kit::checkbox(ui, &mut g.frame, &frame);
            }
            ui_kit::checkbox(ui, fill, &t!("shp-fill-grid"));
        }
        _ => {}
    }
}

#[cfg(test)]
impl Figures {
    /// The dialog's tool and where its figure goes.
    pub(super) fn dialog_at(&self) -> Option<(ShapeTool, Pt)> {
        self.dialog.as_ref().map(|d| (d.tool, d.at))
    }
}
