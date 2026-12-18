//! Commands on the selected anchors and paths, like the vector apps':
//! Reverse Path Direction, Join (Ctrl+J), Average (Ctrl+Alt+J), corners
//! rounded with their widgets (Direct Selection) or the Corners dialog;
//! the Scissors and the Knife.

use super::dialogs::{DialogSpec, floating_dialog};
use super::*;
use crate::document::PathRef;
use crate::vector::cut;
use crate::vector::geom::constrain_45;
use crate::vector::path_edit::{self, Axis, CornerKind};
use crate::vector::{Path as VPath, Pt};

/// Join, with anchors or paths selected by Path or Direct Selection (else
/// Ctrl+J is Layer via Copy, and so is Ctrl+Alt+J).
pub(super) const SHORTCUT_JOIN: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::J);
pub(super) const SHORTCUT_AVERAGE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::ALT), Key::J);
/// Distance (screen px) of a corner's widget from its anchor.
const WIDGET_GAP: f32 = 16.0;
/// Radius (screen px) of a corner's widget.
const WIDGET_SIZE: f32 = 4.0;

/// The commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Reverse,
    Join,
    /// Its dialog first.
    Average,
    /// Its dialog first.
    Corners,
}

/// A command's dialog, its settings being edited.
#[derive(Clone, Copy, Debug)]
pub(super) enum EditDialog {
    Average(Axis),
    Corners(CornerKind, f32),
}

/// A gesture of this module.
enum EditDrag {
    /// A corner widget dragged: the corners selected round together.
    Corner {
        path: PathRef,
        base: VPath,
        corners: Vec<(usize, usize)>,
        /// The widget grabbed: its corner, bisector, half angle.
        at: Pt,
        bisector: Pt,
        half: f32,
        stepped: bool,
    },
    /// The Knife's trace (Alt: a straight line from its start).
    Knife { points: Vec<Pt> },
}

/// The commands' last settings, their dialog, the gesture in progress.
pub(super) struct PathEdit {
    pub dialog: Option<EditDialog>,
    /// Which commands can run (Reverse, Join, Average, Corners), for a
    /// path and a selection (their hash).
    enabled: std::cell::Cell<Option<(u64, [bool; 4])>>,
    axis: Axis,
    kind: CornerKind,
    radius: f32,
    drag: Option<EditDrag>,
}

impl Default for PathEdit {
    fn default() -> Self {
        Self {
            dialog: None,
            enabled: std::cell::Cell::new(None),
            axis: Axis::Both,
            kind: CornerKind::Round,
            radius: 10.0,
            drag: None,
        }
    }
}

/// Where the widget of a corner whose cut has `radius` stands: beyond the
/// middle of its arc.
fn widget_distance(radius: f32, half: f32, gap: f32) -> f32 {
    radius * (1.0 / half.sin() - 1.0) + gap
}

impl AtelierApp {
    /// The view's zoom (screen px per image px).
    fn edit_zoom(&self) -> f32 {
        self.last_view.map_or(self.zoom, |v| v.zoom).max(1e-3)
    }

    /// The anchors the commands work on: those selected, else all of the
    /// selected components'.
    fn edited_anchors(&self, path: &VPath) -> Vec<(usize, usize)> {
        let mut out = self.vector.anchors.clone();
        for &k in &self.vector.components {
            if let Some(s) = path.subpaths.get(k) {
                out.extend((0..s.anchors.len()).map(|i| (k, i)));
            }
        }
        out.sort_unstable();
        out.dedup();
        out.retain(|&(s, i)| path.subpaths.get(s).is_some_and(|c| i < c.anchors.len()));
        out
    }

    /// The selected anchors that are corners to round.
    fn selected_corners(&self, path: &VPath) -> Vec<(usize, usize)> {
        self.edited_anchors(path)
            .into_iter()
            .filter(|&(s, i)| path_edit::corner_widget(&path.subpaths[s], i, 0.0).is_some())
            .collect()
    }

    /// Whether the command can run now (menus, built each frame: known
    /// again only when the path or the selection changed).
    pub(super) fn path_edit_enabled(&self, command: Command) -> bool {
        let Some((path, _)) = self.target_path_ref() else {
            return false;
        };
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            let doc = self.doc.as_ref().map(|d| (d.uid(), d.state_id()));
            let target = match self.path_target() {
                Some(PathRef::Work) => (0, 0),
                Some(PathRef::Saved(i)) => (1, i as u64),
                Some(PathRef::Layer(id)) => (2, id),
                None => (3, 0),
            };
            (doc, target, &self.vector.anchors, &self.vector.components).hash(&mut h);
            h.finish()
        };
        let states = match self.vector.edit.enabled.get() {
            Some((k, states)) if k == key => states,
            _ => {
                let edited = self.edited_anchors(path);
                let states = [
                    !path.is_empty(),
                    path_edit::can_join(path, &self.vector.anchors, &self.vector.components),
                    edited.len() >= 2,
                    edited
                        .iter()
                        .any(|&(s, i)| path_edit::corner_widget(&path.subpaths[s], i, 0.0).is_some()),
                ];
                self.vector.edit.enabled.set(Some((key, states)));
                states
            }
        };
        states[match command {
            Command::Reverse => 0,
            Command::Join => 1,
            Command::Average => 2,
            Command::Corners => 3,
        }]
    }

    pub(super) fn path_edit_command(&mut self, command: Command) {
        let Some((r, mut path)) = self.target_path() else {
            self.status_cannot(t!("vector-status-no-path"));
            return;
        };
        match command {
            Command::Reverse => {
                let mut which: Vec<usize> = self.vector.components.clone();
                which.extend(self.vector.anchors.iter().map(|&(s, _)| s));
                if which.is_empty() {
                    which = (0..path.subpaths.len()).collect();
                }
                which.sort_unstable();
                which.dedup();
                if self.path_locked(r) {
                    return;
                }
                for &k in &which {
                    if let Some(s) = path.subpaths.get_mut(k) {
                        path_edit::reverse(s);
                    }
                }
                // The same anchors stay selected.
                for (s, i) in &mut self.vector.anchors {
                    if which.contains(s) {
                        let c = &path.subpaths[*s];
                        let n = c.anchors.len();
                        *i = if c.closed { (n - *i) % n } else { n - 1 - *i };
                    }
                }
                self.apply_path_edit(r, path, t!("shp-cmd-reverse"));
            }
            Command::Join => {
                if self.path_locked(r) {
                    return;
                }
                let joined =
                    path_edit::join(&mut path, &self.vector.anchors, &self.vector.components);
                let Some(k) = joined else {
                    self.status_cannot(t!("shp-status-join-nothing"));
                    return;
                };
                self.apply_path_edit(r, path, t!("shp-cmd-join"));
                self.vector.anchors.clear();
                self.vector.components = vec![k];
            }
            Command::Average => {
                if self.edited_anchors(&path).len() < 2 {
                    self.status_cannot(t!("shp-status-average-nothing"));
                    return;
                }
                self.vector.edit.dialog = Some(EditDialog::Average(self.vector.edit.axis));
            }
            Command::Corners => {
                if self.selected_corners(&path).is_empty() {
                    self.status_cannot(t!("shp-status-corners-nothing"));
                    return;
                }
                let e = &self.vector.edit;
                self.vector.edit.dialog = Some(EditDialog::Corners(e.kind, e.radius));
            }
        }
    }

    /// The edited path takes `path`, as step `name`.
    fn apply_path_edit(&mut self, r: PathRef, path: VPath, name: String) {
        let Some(doc) = &mut self.doc else { return };
        doc.checkpoint(name);
        doc.set_path(r, path);
    }

    fn average(&mut self, axis: Axis) {
        let Some((r, mut path)) = self.target_path() else {
            return;
        };
        if self.path_locked(r) {
            return;
        }
        let which = self.edited_anchors(&path);
        if path_edit::average(&mut path, &which, axis) {
            self.apply_path_edit(r, path, t!("shp-cmd-average"));
        }
    }

    fn round_selected(&mut self, kind: CornerKind, radius: f32) {
        let Some((r, path)) = self.target_path() else {
            return;
        };
        let corners = self.selected_corners(&path);
        if corners.is_empty() || self.path_locked(r) {
            return;
        }
        let rounded = path_edit::round_corners(&path, &corners, radius, kind);
        if rounded != path {
            self.apply_path_edit(r, rounded, t!("shp-hist-corners"));
            self.vector.anchors.clear();
        }
    }

    /// Average and Corners.
    pub(super) fn path_edit_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.vector.edit.dialog else {
            return;
        };
        let title = match d {
            EditDialog::Average(_) => t!("shp-cmd-average-dialog"),
            EditDialog::Corners(..) => t!("shp-corners-title"),
        };
        let center = ctx.content_rect().center();
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 300.0,
                ..DialogSpec::new("path_edit_dialog", title, center)
            },
            |ui| {
                let width = ui.available_width();
                match &mut d {
                    EditDialog::Average(axis) => {
                        ui_kit::field_label(ui, &t!("shp-axis"));
                        for (a, label) in [
                            (Axis::Horizontal, t!("shp-horizontal-axis")),
                            (Axis::Vertical, t!("shp-vertical-axis")),
                            (Axis::Both, t!("shp-both-axes")),
                        ] {
                            let radio = ui.radio_value(axis, a, label);
                            ui_kit::tab_control(ui, &radio);
                        }
                    }
                    EditDialog::Corners(kind, radius) => {
                        ui_kit::field_label(ui, &t!("shp-corner"));
                        for (k, label) in [
                            (CornerKind::Round, t!("shp-corner-round")),
                            (CornerKind::Inverted, t!("shp-corner-inverted")),
                            (CornerKind::Chamfer, t!("shp-corner-chamfer")),
                        ] {
                            let radio = ui.radio_value(kind, k, label);
                            ui_kit::tab_control(ui, &radio);
                        }
                        let label = t!("shp-radius");
                        ui_kit::number_field(ui, &label, radius, 0.0..=10_000.0, " px", width);
                    }
                }
            },
        );
        self.vector.edit.dialog = (!out.ok && !out.cancel).then_some(d);
        if !out.ok {
            return;
        }
        match d {
            EditDialog::Average(axis) => {
                self.vector.edit.axis = axis;
                self.average(axis);
            }
            EditDialog::Corners(kind, radius) => {
                (self.vector.edit.kind, self.vector.edit.radius) = (kind, radius);
                self.round_selected(kind, radius);
            }
        }
    }

    /// Ctrl+J and Ctrl+Alt+J with Path or Direct Selection, when they have
    /// something to join or average (else Ctrl+J stays Layer via Copy).
    /// Whether they took the key.
    pub(super) fn path_edit_keys(&mut self, ctx: &egui::Context) -> bool {
        if !matches!(self.tool, Tool::PathSelect | Tool::DirectSelect) {
            return false;
        }
        for (shortcut, command) in [
            (SHORTCUT_AVERAGE, Command::Average),
            (SHORTCUT_JOIN, Command::Join),
        ] {
            let pressed = ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. }
                        if *key == shortcut.logical_key && modifiers.matches_exact(shortcut.modifiers))
                })
            });
            if pressed && self.path_edit_enabled(command) {
                ctx.input_mut(|i| i.consume_shortcut(&shortcut));
                self.run(Action::PathEdit(command));
                return true;
            }
            // Nothing to average: why, rather than silence (elsewhere,
            // Ctrl+Alt+J is Layer via Copy, as in the image editors).
            if pressed && command == Command::Average && self.target_path_ref().is_some() {
                ctx.input_mut(|i| i.consume_shortcut(&shortcut));
                self.status_cannot(t!("shp-status-average-nothing"));
                return true;
            }
        }
        false
    }

    /// The path commands (Layer › Path, the canvas's context menu).
    pub(super) fn path_edit_menu(&self) -> Vec<MenuEntry> {
        let item = |label: String, shortcut, command| {
            let enabled = self.path_edit_enabled(command);
            MenuEntry::Item(label, enabled, shortcut, Action::PathEdit(command))
        };
        vec![
            item(t!("shp-cmd-join"), Some(&SHORTCUT_JOIN), Command::Join),
            item(
                t!("shp-cmd-average-menu"),
                Some(&SHORTCUT_AVERAGE),
                Command::Average,
            ),
            item(t!("shp-cmd-corners-menu"), None, Command::Corners),
            item(t!("shp-cmd-reverse"), None, Command::Reverse),
        ]
    }

    /// The path commands at the top of the canvas's context menu, with
    /// Path or Direct Selection.
    pub(super) fn path_edit_context_menu(&self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        if !matches!(self.tool, Tool::PathSelect | Tool::DirectSelect)
            || self.target_path_ref().is_none()
        {
            return;
        }
        super::menus::menu_entries(ui, &self.path_edit_menu(), action);
        ui.separator();
    }

    /// Direct Selection: a press on a corner's widget starts rounding the
    /// selected corners; a double click opens the Corners dialog.
    pub(super) fn corner_press(&mut self, p: Pt, tol: f32) -> bool {
        let Some((r, path)) = self.target_path() else {
            return false;
        };
        let gap = WIDGET_GAP / self.edit_zoom();
        let corners = self.selected_corners(&path);
        let hit = corners.iter().find_map(|&(s, i)| {
            let (w, bisector, half) = path_edit::corner_widget(&path.subpaths[s], i, gap)?;
            (w.dist(p) <= tol).then_some((path.subpaths[s].anchors[i].p, bisector, half))
        });
        let Some((at, bisector, half)) = hit else {
            return false;
        };
        if self
            .ctx
            .input(|i| i.pointer.button_double_clicked(PointerButton::Primary))
        {
            let e = &self.vector.edit;
            self.vector.edit.dialog = Some(EditDialog::Corners(e.kind, e.radius));
            return true;
        }
        self.vector.figures.cancel();
        self.vector.edit.drag = Some(EditDrag::Corner {
            path: r,
            base: path,
            corners,
            at,
            bisector,
            half,
            stepped: false,
        });
        true
    }

    /// Knife: the trace starts.
    pub(super) fn knife_press(&mut self, p: Pt) -> bool {
        self.vector.figures.cancel();
        self.vector.edit.drag = Some(EditDrag::Knife { points: vec![p] });
        true
    }

    /// Scissors: the edited path (or the shape layer clicked) is cut at
    /// the anchor or on the segment clicked; both new ends are selected.
    pub(super) fn scissors_press(&mut self, p: Pt, tol: f32) {
        let on_target = self.target_path().is_some_and(|(_, path)| {
            path.nearest(p, tol).is_some() || path.anchor_at(p, tol).is_some()
        });
        if !on_target && let Some(i) = self.shape_layer_at(p, tol) {
            self.pick_shape_layer(i);
        }
        let Some((r, mut path)) = self.target_path() else {
            self.status_cannot(t!("shp-status-scissors-miss"));
            return;
        };
        let ends = match path.anchor_at(p, tol) {
            Some((s, a)) => cut::cut_at_anchor(&mut path, s, a),
            None => match path.nearest(p, tol) {
                Some(h) => cut::cut_at(&mut path, h.sub, h.seg, h.t),
                None => {
                    self.status_cannot(t!("shp-status-scissors-miss"));
                    return;
                }
            },
        };
        let Some(ends) = ends else {
            self.status_cannot(t!("shp-status-scissors-end"));
            return;
        };
        if self.path_locked(r) {
            return;
        }
        self.apply_path_edit(r, path, t!("shp-tool-scissors"));
        self.vector.components.clear();
        self.vector.anchors = ends.to_vec();
    }

    pub(super) fn edit_drag(&mut self, p: Pt, m: Modifiers, small: f32) {
        let Some(mut drag) = self.vector.edit.drag.take() else {
            return;
        };
        match &mut drag {
            EditDrag::Corner {
                path: r,
                base,
                corners,
                at,
                bisector,
                half,
                stepped,
            } => {
                let gap = WIDGET_GAP / self.edit_zoom();
                let along = (p - *at).dot(*bisector);
                let radius = (along - gap).max(0.0) / (1.0 / half.sin() - 1.0).max(1e-3);
                let moved = (along - widget_distance(0.0, *half, gap)).abs() > small;
                if (*stepped || moved) && self.step_once(stepped, *r, t!("shp-hist-corners")) {
                    let kind = self.vector.edit.kind;
                    let rounded = path_edit::round_corners(base, corners, radius, kind);
                    self.vector.edit.radius = radius;
                    if let Some(doc) = &mut self.doc {
                        doc.set_path(*r, rounded);
                    }
                }
            }
            EditDrag::Knife { points } => {
                if m.alt {
                    let start = points[0];
                    let end = if m.shift { constrain_45(start, p) } else { p };
                    *points = vec![start, end];
                } else if points.last().is_none_or(|l| l.dist(p) > small) {
                    points.push(p);
                }
            }
        }
        self.vector.edit.drag = Some(drag);
    }

    pub(super) fn edit_end(&mut self, _p: Option<Pt>, view: View) {
        let Some(drag) = self.vector.edit.drag.take() else {
            return;
        };
        match drag {
            EditDrag::Corner { stepped, .. } => {
                if stepped {
                    // The corners are now two anchors each.
                    self.vector.anchors.clear();
                }
            }
            EditDrag::Knife { points } => {
                if points.len() < 2 {
                    return;
                }
                let Some((r, path)) = self.target_path() else {
                    self.status_cannot(t!("vector-status-no-path"));
                    return;
                };
                let Some(cut) = cut::knife(&path, &points, 0.25 / view.zoom.max(1e-3)) else {
                    self.status_cannot(t!("shp-status-knife-nothing"));
                    return;
                };
                if self.path_locked(r) {
                    return;
                }
                self.apply_path_edit(r, cut, t!("shp-tool-knife"));
                self.vector.clear_selection();
            }
        }
    }

    /// The Knife's trace, the widgets of the selected corners.
    pub(super) fn draw_edit_overlay(&self, painter: &Painter, view: View) {
        let line = UiStroke::new(1.0, ui_kit::color::ACCENT_HOVER);
        if let Some(EditDrag::Knife { points }) = &self.vector.edit.drag {
            let pts: Vec<Pos2> = points
                .iter()
                .map(|q| view.to_screen(pos2(q.x, q.y)))
                .collect();
            painter.add(egui::Shape::line(pts, line));
        }
        if self.tool != Tool::DirectSelect || self.vector.edit.drag.is_some() {
            return;
        }
        let Some((path, off)) = self.target_path_ref() else {
            return;
        };
        let gap = WIDGET_GAP / view.zoom.max(1e-3);
        let clip = painter.clip_rect().expand(WIDGET_GAP * 2.0);
        // Those in view only, in one mesh.
        let mut mesh = egui::Mesh::default();
        let accent = ui_kit::color::ACCENT_HOVER;
        for (s, i) in self.edited_anchors(path) {
            let a = path.subpaths[s].anchors[i].p + off;
            if !clip.contains(view.to_screen(pos2(a.x, a.y))) {
                continue;
            }
            if let Some((w, _, _)) = path_edit::corner_widget(&path.subpaths[s], i, gap) {
                let w = w + off;
                let c = view.to_screen(pos2(w.x, w.y));
                super::vector_tools::mesh_dot(&mut mesh, c, WIDGET_SIZE + 0.5, accent);
                super::vector_tools::mesh_dot(&mut mesh, c, WIDGET_SIZE - 0.5, Color32::WHITE);
                super::vector_tools::mesh_dot(&mut mesh, c, 1.5, accent);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

impl PathEdit {
    /// A gesture left unfinished is dropped.
    pub(super) fn cancel(&mut self) {
        self.drag = None;
    }
}

#[cfg(test)]
impl PathEdit {
    /// The kind and radius of the next corners.
    pub(super) fn corner(&mut self, kind: CornerKind, radius: f32) {
        (self.kind, self.radius) = (kind, radius);
    }
}
