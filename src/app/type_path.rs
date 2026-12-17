//! Type on a Path with the Type tool, like Illustrator's: over the shown
//! path (the Work Path, a saved path, the active shape's outline) the
//! pointer shows a path under its I-beam, a click starts a text on that
//! path where it was clicked. The text stays editable; its start, end and
//! middle brackets are dragged along the path (the middle one across it
//! flips the text). Layer › Type on a Path: the effects (Rainbow, Skew,
//! 3D Ribbon, Stair Step, Gravity), Flip, and the options window.

use super::dialogs::{DialogSpec, block, floating_dialog};
use super::type_tool::{canvas_to_text, text_to_canvas};
use super::*;
use crate::text::on_path::{PathAlign, PathEffect, Placer, TextPath};
use crate::text::{Layout, TextData};
use crate::vector::{Pt, pt};

/// Commands of Layer › Type on a Path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Effect(PathEffect),
    Flip,
    Options,
}

/// Screen distance (points) at which a path or a bracket is grabbed.
const GRAB: f32 = 6.0;

/// The active text on a path: its text, layer offset, layout and placer.
type PathText = (TextData, (i64, i64), Arc<Layout>, Placer);

#[derive(Default)]
pub(super) struct TypePath {
    /// The pointer (canvas) over a path a click would put a text on.
    hover: Option<Pos2>,
    /// A bracket being dragged.
    drag: Option<BracketDrag>,
    pub(super) options: Option<OptionsWindow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bracket {
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy)]
struct BracketDrag {
    which: Bracket,
    /// Middle: the span's start and length (along the way the text goes)
    /// when grabbed, and where along it the pointer was.
    lo: f32,
    span: f32,
    grab: f32,
}

/// Type on a Path Options: its settings, and the path as it was (Cancel).
pub(super) struct OptionsWindow {
    layer: u64,
    original: TextPath,
    pub(super) effect: PathEffect,
    pub(super) align: PathAlign,
    pub(super) flip: bool,
}

/// Byte index of the text nearest the text point `q`.
pub(super) fn hit(t: &TextData, layout: &Layout, q: (f32, f32)) -> usize {
    match Placer::of(t, layout) {
        Some(p) => {
            let (x, y) = p.unwarp(pt(q.0, q.1));
            layout.hit(x, y)
        }
        None => layout.hit(q.0, q.1),
    }
}

/// For a text on a path: whether the text point `q` is on its line (within
/// `margin`). `None` for other texts.
pub(super) fn on_line(t: &TextData, layout: &Layout, q: (f32, f32), margin: f32) -> Option<bool> {
    let p = Placer::of(t, layout)?;
    let (x, y) = p.unwarp(pt(q.0, q.1));
    let [x0, y0, x1, y1] = layout.extent;
    Some(x >= x0 - margin && x <= x1 + margin && y >= y0 - margin && y <= y1 + margin)
}

pub(super) fn effect_name(e: PathEffect) -> String {
    match e {
        PathEffect::Rainbow => t!("trc-path-rainbow"),
        PathEffect::Skew => t!("trc-path-skew"),
        PathEffect::Ribbon => t!("trc-path-ribbon"),
        PathEffect::StairStep => t!("trc-path-stair-step"),
        PathEffect::Gravity => t!("trc-path-gravity"),
    }
}

fn align_name(a: PathAlign) -> String {
    match a {
        PathAlign::Baseline => t!("trc-path-align-baseline"),
        PathAlign::Ascender => t!("trc-path-align-ascender"),
        PathAlign::Descender => t!("trc-path-align-descender"),
        PathAlign::Center => t!("trc-path-align-center"),
    }
}

impl AtelierApp {
    /// The active layer's text if it lies on a path, its layer's offset,
    /// its layout and placer.
    fn path_text(&mut self) -> Option<PathText> {
        let layer = self.doc.as_ref()?.active_layer();
        let t = layer.text.clone().filter(|t| t.path.is_some())?;
        let offset = layer.offset;
        let layout = self.text_engine().layout(&t);
        let placer = Placer::of(&t, &layout)?;
        Some((t, offset, layout, placer))
    }

    /// The active text on a path, for Layer › Type on a Path.
    pub(super) fn active_path_text(&self) -> Option<&TextPath> {
        self.doc
            .as_ref()?
            .active_layer()
            .text
            .as_ref()?
            .path
            .as_ref()
    }

    /// Type tool over the canvas: a bracket of the active text on a path
    /// grabbed or dragged, a new text on the path under the pointer. `None`
    /// when it is none of those.
    pub(super) fn type_path_input(
        &mut self,
        view: View,
        ip: Pos2,
        start: bool,
        down: bool,
        shift: bool,
    ) -> Option<CursorIcon> {
        self.type_path.hover = None;
        if let Some(drag) = self.type_path.drag.take() {
            return Some(self.drag_bracket(drag, ip, down));
        }
        if let Some(cursor) = self.grab_bracket(view, ip, start) {
            return Some(cursor);
        }
        // Not over a text (which the tool edits), nor Shift (a new text).
        let over_text = self.doc.as_ref().is_some_and(|d| {
            d.layers
                .iter()
                .any(|l| l.visible && l.text.is_some() && to_rect(l.rect()).contains(ip))
        });
        if over_text || shift || self.type_tool.edit.is_some() {
            return None;
        }
        let (_, path) = self.target_path()?;
        let max = GRAB / view.zoom.max(1e-3);
        let hit = path.nearest(pt(ip.x, ip.y), max)?;
        self.type_path.hover = Some(ip);
        if start && !self.refuse_new_layer_locked() {
            let sub = path.subpaths[hit.sub].clone();
            self.create_path_text(sub, pt(ip.x, ip.y));
        }
        Some(CursorIcon::Text)
    }

    /// A new text on `sub` (canvas), starting where it was clicked.
    fn create_path_text(&mut self, sub: crate::vector::SubPath, at: Pt) {
        let Some(first) = sub.anchors.first().map(|a| a.p) else {
            return;
        };
        let mut local = sub;
        local.map(&|p| p - first);
        let mut tp = TextPath::new(local);
        if let Some(p) = Placer::new(&tp, crate::text::TextAlign::Left, 1.0, 0.0) {
            let (s, _) = p.nearest(at - first);
            tp.start = (s / p.length()).clamp(0.0, 1.0);
            // At its very end: the whole path.
            if tp.start > 0.98 {
                tp.start = 0.0;
            }
        }
        self.create_text(pos2(first.x, first.y), None);
        let Some(doc) = &self.doc else { return };
        let Some(mut data) = doc.active_layer().text.clone() else {
            return;
        };
        data.path = Some(tp);
        let rendered = self.text_engine().render(&data);
        if let Some(doc) = &mut self.doc {
            doc.set_active_text(data, rendered);
        }
        self.status.set(t!("trc-path-status-typing"));
    }

    /// The bracket of the active text on a path under the pointer: grabbed
    /// on a press.
    fn grab_bracket(&mut self, view: View, ip: Pos2, start: bool) -> Option<CursorIcon> {
        let (t, offset, _, placer) = self.path_text()?;
        let screen = |q: Pt| view.to_screen(text_to_canvas(offset, &t, (q.x, q.y)));
        let at = view.to_screen(ip);
        let brackets = placer.brackets();
        let which = [Bracket::Start, Bracket::Middle, Bracket::End]
            .into_iter()
            .zip(brackets)
            .find(|(_, (p, _))| screen(*p).distance(at) <= GRAB + 2.0)
            .map(|(b, _)| b)?;
        if start {
            // Each drag its own step.
            self.prop_session = None;
            let q = canvas_to_text(offset, &t, ip);
            let (s, _) = placer.nearest(pt(q.0, q.1));
            let (lo, hi) = placer.span();
            self.type_path.drag = Some(BracketDrag {
                which,
                lo,
                span: hi - lo,
                grab: s,
            });
        }
        Some(CursorIcon::ResizeHorizontal)
    }

    /// A bracket dragged along the path (the middle one across it flips the
    /// text).
    fn drag_bracket(&mut self, drag: BracketDrag, ip: Pos2, down: bool) -> CursorIcon {
        let Some((t, offset, _, placer)) = self.path_text() else {
            return CursorIcon::Default;
        };
        let Some(tp) = t.path.clone() else {
            return CursorIcon::Default;
        };
        let q = canvas_to_text(offset, &t, ip);
        let (s, side) = placer.nearest(pt(q.0, q.1));
        let len = placer.length();
        let size = t.style_at(0).size;
        let mut new = tp.clone();
        // Span along the way the text goes, as fractions.
        let (mut lo, mut hi) = if tp.flip {
            (1.0 - tp.end, 1.0 - tp.start)
        } else {
            (tp.start, tp.end)
        };
        let f = |s: f32| (s / len).clamp(0.0, 1.0);
        match drag.which {
            Bracket::Start => lo = f(s).min(hi),
            Bracket::End => hi = f(s).max(lo),
            Bracket::Middle => {
                // Across the path, beyond the text's size: flipped.
                if side > size * 0.5 {
                    new = tp.flipped();
                } else {
                    let moved = (drag.lo + s - drag.grab).clamp(0.0, len - drag.span);
                    (lo, hi) = (f(moved), f(moved + drag.span));
                }
            }
        }
        if new.flip == tp.flip {
            (new.start, new.end) = if tp.flip {
                (1.0 - hi, 1.0 - lo)
            } else {
                (lo, hi)
            };
        }
        if new != tp {
            self.change_text(|data, _| data.path = Some(new.clone()));
        }
        // After a flip, the middle is grabbed again from where it is now.
        let flipped = new.flip != tp.flip;
        if down && !flipped {
            self.type_path.drag = Some(drag);
        }
        CursorIcon::ResizeHorizontal
    }

    /// The pointer's path under the I-beam; for the active text on a path,
    /// its path, brackets, selection and caret (instead of a box). `true`
    /// if it drew the active text.
    pub(super) fn draw_type_path_overlay(&mut self, painter: &Painter, view: View) -> bool {
        let accent = ui_kit::color::ACCENT;
        if let Some(ip) = self.type_path.hover {
            // A wavy line under the I-beam: type on a path.
            let c = view.to_screen(ip) + vec2(0.0, 11.0);
            let points: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let x = i as f32 - 6.0;
                    c + vec2(x, (x * 0.8).sin() * 2.0)
                })
                .collect();
            painter.add(egui::Shape::line(
                points.clone(),
                UiStroke::new(3.0, Color32::WHITE),
            ));
            painter.add(egui::Shape::line(
                points,
                UiStroke::new(1.2, Color32::BLACK),
            ));
        }
        let Some((t, offset, layout, placer)) = self.path_text() else {
            return false;
        };
        let screen = |q: Pt| view.to_screen(text_to_canvas(offset, &t, (q.x, q.y)));
        // The path.
        let points: Vec<Pos2> = placer.points().iter().map(|&p| screen(p)).collect();
        painter.add(egui::Shape::line(points, UiStroke::new(1.0, accent)));
        // Brackets: start and end across the path, the middle a tick.
        let size = t.style_at(0).size;
        for (k, (p, d)) in placer.brackets().into_iter().enumerate() {
            let n = pt(-d.y, d.x);
            let reach = if k == 1 { size * 0.3 } else { size * 0.6 };
            let (a, b) = (screen(p - n * reach), screen(p + n * reach * 0.3));
            painter.line_segment([a, b], UiStroke::new(3.0, Color32::WHITE));
            painter.line_segment([a, b], UiStroke::new(1.5, accent));
            painter.circle(screen(p), 2.5, Color32::WHITE, UiStroke::new(1.0, accent));
        }
        let Some(edit) = &self.type_tool.edit else {
            return true;
        };
        // The selection: each line's highlight bent along the path.
        let warp = |x: f32, y: f32| screen(placer.warp(x, y));
        for [x0, y0, x1, y1] in layout.selection(edit.range()) {
            let n = (((x1 - x0) / 3.0).ceil() as usize).clamp(1, 2000);
            for i in 0..n {
                let (a, b) = (
                    x0 + (x1 - x0) * i as f32 / n as f32,
                    x0 + (x1 - x0) * (i + 1) as f32 / n as f32,
                );
                painter.add(egui::Shape::convex_polygon(
                    vec![warp(a, y0), warp(b, y0), warp(b, y1), warp(a, y1)],
                    Color32::from_rgba_premultiplied(30, 70, 150, 110),
                    UiStroke::NONE,
                ));
            }
        }
        if edit.range().is_empty() {
            let (x, top, bottom) = layout.caret(edit.caret);
            let (a, b) = (warp(x, top), warp(x, bottom));
            painter.line_segment([a, b], UiStroke::new(3.0, Color32::WHITE));
            painter.line_segment([a, b], UiStroke::new(1.0, Color32::BLACK));
        }
        true
    }

    // ------------------------------------------------------------ commands

    pub(super) fn type_path_command(&mut self, command: Command) {
        let Some(tp) = self.active_path_text().cloned() else {
            self.status_cannot(t!("trc-path-status-none"));
            return;
        };
        // Each command its own step.
        self.prop_session = None;
        match command {
            Command::Effect(effect) => {
                self.change_text(|data, _| {
                    if let Some(p) = &mut data.path {
                        p.effect = effect;
                    }
                });
            }
            Command::Flip => self.change_text(|data, _| data.path = Some(tp.flipped())),
            Command::Options => {
                let Some(doc) = &self.doc else { return };
                self.type_path.options = Some(OptionsWindow {
                    layer: doc.active_layer().id,
                    effect: tp.effect,
                    align: tp.align,
                    flip: tp.flip,
                    original: tp,
                });
            }
        }
    }

    /// Type on a Path Options: the text follows the settings as they
    /// change; OK keeps them (one step), Cancel puts the text back.
    pub(super) fn type_path_window(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.type_path.options.take() else {
            return;
        };
        let same = self
            .doc
            .as_ref()
            .is_some_and(|d| d.active_layer().id == w.layer && d.active_layer().text.is_some());
        if !same {
            return;
        }
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 300.0,
                first_field: false,
                ..DialogSpec::new(
                    "type_path_options",
                    t!("trc-path-options-title"),
                    ctx.content_rect().center(),
                )
            },
            |ui| {
                block(ui, |ui| {
                    let width = ui.available_width();
                    ui_kit::field_label(ui, &t!("trc-path-effect"));
                    ui_kit::combo(
                        ui,
                        "trc_path_effect",
                        None,
                        &effect_name(w.effect),
                        width,
                        |ui| {
                            for e in PathEffect::ALL {
                                ui.selectable_value(&mut w.effect, e, effect_name(e));
                            }
                        },
                    );
                    ui_kit::checkbox(ui, &mut w.flip, &t!("trc-path-flip"));
                    ui_kit::field_label(ui, &t!("trc-path-align"));
                    ui_kit::combo(
                        ui,
                        "trc_path_align",
                        None,
                        &align_name(w.align),
                        width,
                        |ui| {
                            for a in PathAlign::ALL {
                                ui.selectable_value(&mut w.align, a, align_name(a));
                            }
                        },
                    );
                });
            },
        );
        let wanted = TextPath {
            effect: w.effect,
            align: w.align,
            ..if w.flip == w.original.flip {
                w.original.clone()
            } else {
                w.original.flipped()
            }
        };
        if out.cancel {
            self.show_path_text(w.original);
            return;
        }
        if out.ok {
            // The text as it was, then as wanted: one step.
            self.show_path_text(w.original.clone());
            self.prop_session = None;
            if wanted != w.original {
                self.change_text(|data, _| data.path = Some(wanted));
            }
            return;
        }
        // Previewed, not recorded.
        self.show_path_text(wanted);
        self.type_path.options = Some(w);
    }

    /// The active text shown on `tp`, without a step.
    fn show_path_text(&mut self, tp: TextPath) {
        let Some(doc) = &self.doc else { return };
        let Some(mut data) = doc.active_layer().text.clone() else {
            return;
        };
        if data.path.as_ref() == Some(&tp) {
            return;
        }
        data.path = Some(tp);
        let rendered = self.text_engine().render(&data);
        if let Some(doc) = &mut self.doc {
            doc.set_active_text(data, rendered);
        }
    }

    /// Layer › Type on a Path.
    pub(super) fn type_path_menu(&self) -> Vec<MenuEntry> {
        use MenuEntry::{Check, Item, Separator};
        let tp = self.active_path_text();
        let on = tp.is_some();
        let mut entries: Vec<MenuEntry> = PathEffect::ALL
            .into_iter()
            .map(|e| {
                Check(
                    effect_name(e),
                    on,
                    tp.is_some_and(|p| p.effect == e),
                    None,
                    Action::TypePath(Command::Effect(e)),
                )
            })
            .collect();
        entries.push(Separator);
        entries.push(Check(
            t!("trc-path-flip"),
            on,
            tp.is_some_and(|p| p.flip),
            None,
            Action::TypePath(Command::Flip),
        ));
        entries.push(Item(
            t!("trc-path-options-menu"),
            on,
            None,
            Action::TypePath(Command::Options),
        ));
        entries
    }
}

#[cfg(test)]
#[path = "type_path_tests.rs"]
mod tests;
