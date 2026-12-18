//! Commands that make shapes from the selected shape layers, with
//! Illustrator's dialogs and shortcuts: Layer › Path › Offset Path… and
//! Outline Stroke, Edit › Transform › Transform Each… (Alt+Shift+Ctrl+D),
//! Layer › Repeat › Radial / Grid / Mirror, Layer › Blend › Make
//! (Alt+Ctrl+B) and Blend Options…. The dialogs preview their result in
//! the document itself (a history step undone when the settings change or
//! on Cancel).

use super::dialogs::{DialogSpec, block, floating_dialog, gap_between_blocks};
use super::*;
use crate::vector::copies::{
    self, Each, Spacing, blend, blend_steps, each_map, grid_maps, mapped, mirror_map, radial_maps,
};
use crate::vector::outline::{offset_path, outline_stroke};
use crate::vector::{Join, Paint, Shape, ShapeStroke};

/// Transform Each, Illustrator's: Alt+Shift+Ctrl+D.
pub(super) const SHORTCUT_TRANSFORM_EACH: KeyboardShortcut = KeyboardShortcut::new(
    Modifiers::COMMAND
        .plus(Modifiers::SHIFT)
        .plus(Modifiers::ALT),
    Key::D,
);
/// Object › Blend › Make, Illustrator's: Alt+Ctrl+B.
pub(super) const SHORTCUT_MAKE_BLEND: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::ALT), Key::B);

/// Most copies a repeat makes.
const MAX_COPIES: usize = 2000;

/// The commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    OffsetPath,
    OutlineStroke,
    TransformEach,
    Radial,
    Grid,
    Mirror,
    MakeBlend,
    BlendOptions,
}

/// Offset Path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct OffsetSettings {
    pub offset: f32,
    pub join: Join,
    pub miter: f32,
}

/// The kinds of repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RepeatKind {
    Radial,
    Grid,
    Mirror,
}

/// Repeat options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RepeatSettings {
    pub kind: RepeatKind,
    pub instances: u32,
    /// Radial: from the shapes' center to the repeat's.
    pub radius: f32,
    pub reverse: bool,
    pub columns: u32,
    pub rows: u32,
    pub spacing: [f32; 2],
    /// Mirror: across a vertical axis (else a horizontal one).
    pub vertical: bool,
    pub gap: f32,
}

/// How Blend Options counts the steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SpacingKind {
    Smooth,
    Steps,
    Distance,
}

/// Blend Options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BlendSettings {
    pub spacing: SpacingKind,
    pub steps: u32,
    pub distance: f32,
}

impl BlendSettings {
    fn spacing(&self) -> Spacing {
        match self.spacing {
            SpacingKind::Smooth => Spacing::Smooth,
            SpacingKind::Steps => Spacing::Steps(self.steps),
            SpacingKind::Distance => Spacing::Distance(self.distance),
        }
    }
}

/// An open dialog and its settings (Transform Each: with the seed of its
/// random amounts).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Dialog {
    Offset(OffsetSettings),
    Each(Each, u64),
    Repeat(RepeatSettings),
    Blend(BlendSettings),
}

/// The commands' state: the dialog, the last settings of each, what the
/// document previews.
pub(super) struct VectorOps {
    pub dialog: Option<Dialog>,
    offset: OffsetSettings,
    each: Each,
    repeat: RepeatSettings,
    blend: BlendSettings,
    pub preview: bool,
    /// The layers the dialog works on (ids, bottom up).
    targets: Vec<u64>,
    /// Settings the document's last history step was made with, as the
    /// dialog's preview.
    shown: Option<Dialog>,
    seed: u64,
}

impl Default for VectorOps {
    /// Illustrator's defaults (in pixels).
    fn default() -> Self {
        Self {
            dialog: None,
            offset: OffsetSettings {
                offset: 10.0,
                join: Join::Miter,
                miter: 4.0,
            },
            each: Each::default(),
            repeat: RepeatSettings {
                kind: RepeatKind::Radial,
                instances: 8,
                radius: 100.0,
                reverse: false,
                columns: 3,
                rows: 3,
                spacing: [10.0, 10.0],
                vertical: true,
                gap: 0.0,
            },
            blend: BlendSettings {
                spacing: SpacingKind::Smooth,
                steps: 4,
                distance: 10.0,
            },
            preview: true,
            targets: Vec::new(),
            shown: None,
            seed: 1,
        }
    }
}

/// A random amount (0..1) from a seed and two indices (SplitMix64).
fn chance(seed: u64, k: usize, i: usize) -> f32 {
    let mut z = seed
        .wrapping_add((k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add((i as u64 + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

/// The shape layers among `ids`, with their shapes (canvas coordinates).
fn shapes_of(doc: &Document, ids: &[u64]) -> Vec<(u64, Shape)> {
    ids.iter()
        .filter_map(|&id| Some((id, doc.shape_in_canvas(doc.layer_index(id)?)?)))
        .collect()
}

/// Offset Path: a copy of each shape, offset (below it when grown, above
/// it when shrunk). How many were made.
pub(super) fn offset_layers(doc: &mut Document, ids: &[u64], s: &OffsetSettings) -> usize {
    let mut n = 0;
    for (id, shape) in shapes_of(doc, ids) {
        let path = offset_path(&shape.path, s.offset, s.join, s.miter);
        let Some(i) = doc.layer_index(id).filter(|_| !path.is_empty()) else {
            continue;
        };
        let name = doc.copy_name(&doc.layers[i].name);
        let at = if s.offset > 0.0 { i } else { i + 1 };
        let shape = Shape {
            path,
            live: None,
            ..shape
        };
        doc.insert_shape_copy(i, shape, name, at);
        n += 1;
    }
    n
}

/// Outline Stroke: each stroke becomes a filled shape; with a fill, the
/// two in a group named after the layer (the stroke above).
pub(super) fn outline_layers(doc: &mut Document, ids: &[u64]) -> usize {
    let mut n = 0;
    for (id, shape) in shapes_of(doc, ids) {
        let path = outline_stroke(&shape);
        let Some(i) = doc.layer_index(id).filter(|_| !path.is_empty()) else {
            continue;
        };
        let no_stroke = ShapeStroke {
            paint: Paint::None,
            ..shape.stroke.clone()
        };
        let lines = Shape {
            path,
            fill: shape.stroke.paint.clone(),
            stroke: no_stroke.clone(),
            live: None,
        };
        n += 1;
        if shape.fill.is_none() {
            doc.put_shape(i, lines);
            continue;
        }
        let name = doc.layers[i].name.clone();
        doc.put_shape(
            i,
            Shape {
                stroke: no_stroke,
                ..shape
            },
        );
        doc.layers[i].name = t!("vop-fill-layer", name = name.as_str());
        let stroke_name = t!("vop-stroke-layer", name = name.as_str());
        let j = doc.insert_shape_copy(i, lines, stroke_name, i + 1);
        doc.group_range(i..j + 1, |_| name.clone());
    }
    n
}

/// Transform Each: each shape mapped about its own reference point (on
/// copies above them with `copy`).
pub(super) fn transform_layers(
    doc: &mut Document,
    ids: &[u64],
    e: &Each,
    seed: u64,
    copy: bool,
) -> usize {
    let identity = Each {
        reference: e.reference,
        strokes: e.strokes,
        random: e.random,
        ..Each::default()
    };
    if *e == identity && !copy {
        // Nothing would move: no step.
        return 0;
    }
    let mut n = 0;
    for (k, (id, shape)) in shapes_of(doc, ids).into_iter().enumerate() {
        let (Some(i), Some(b)) = (doc.layer_index(id), shape.path.bounds()) else {
            continue;
        };
        let m = each_map(b, e, std::array::from_fn(|c| chance(seed, k, c)));
        let moved = mapped(&shape, &m, e.strokes);
        if copy {
            let name = doc.copy_name(&doc.layers[i].name);
            doc.insert_shape_copy(i, moved, name, i + 1);
        } else {
            doc.put_shape(i, moved);
        }
        n += 1;
    }
    n
}

/// A repeat: the shapes side by side, their copies above them, all in a
/// group. How many copies were made.
pub(super) fn repeat_layers(doc: &mut Document, ids: &[u64], r: &RepeatSettings) -> usize {
    let shapes = shapes_of(doc, ids);
    let Some(b) = shapes
        .iter()
        .filter_map(|(_, s)| s.path.bounds())
        .reduce(crate::vector::Bounds::union)
    else {
        return 0;
    };
    let maps = match r.kind {
        RepeatKind::Radial => radial_maps(b, r.instances.clamp(1, 360), r.radius),
        RepeatKind::Grid => grid_maps(b, r.columns.clamp(1, 100), r.rows.clamp(1, 100), r.spacing),
        RepeatKind::Mirror => vec![mirror_map(b, r.vertical, r.gap)],
    };
    let total = maps.len() * shapes.len();
    if total == 0 || total > MAX_COPIES {
        return 0;
    }
    let ids: Vec<u64> = shapes.iter().map(|(id, _)| *id).collect();
    let range = doc.gather_layers(&ids);
    let (start, mut end) = (range.start, range.end);
    for m in &maps {
        for (k, (_, shape)) in shapes.iter().enumerate() {
            let src = if r.reverse {
                end - shapes.len() + k
            } else {
                start + k
            };
            let name = doc.copy_name(&doc.layers[src].name);
            let copy = mapped(shape, m, true);
            // Reverse Overlap: each instance under the ones before it.
            let at = if r.reverse { start } else { end };
            doc.insert_shape_copy(src, copy, name, at);
            end += 1;
        }
    }
    doc.group_range(start..end, |n| t!("vop-repeat-group", number = n));
    total
}

/// Make Blend: the shapes side by side (bottom up), the steps between
/// each two, all in a group. How many steps were made.
pub(super) fn blend_layers(doc: &mut Document, ids: &[u64], s: &BlendSettings) -> usize {
    let ids: Vec<u64> = shapes_of(doc, ids).into_iter().map(|(id, _)| id).collect();
    if ids.len() < 2 {
        return 0;
    }
    let range = doc.gather_layers(&ids);
    let mut made = 0;
    for j in (range.start..range.end - 1).rev() {
        let (Some(a), Some(b)) = (doc.shape_in_canvas(j), doc.shape_in_canvas(j + 1)) else {
            continue;
        };
        let (la, lb) = (&doc.layers[j], &doc.layers[j + 1]);
        let (opacity, fill) = ((la.opacity, lb.opacity), (la.fill, lb.fill));
        let steps = blend_steps(&a, &b, s.spacing());
        for (k, shape) in blend(&a, &b, steps).into_iter().enumerate() {
            let t = (k + 1) as f32 / (steps + 1) as f32;
            let name = doc.copy_name(&doc.layers[j].name);
            let at = doc.insert_shape_copy(j, shape, name, j + 1 + k);
            let l = &mut doc.layers[at];
            l.opacity = opacity.0 + (opacity.1 - opacity.0) * t;
            l.fill = fill.0 + (fill.1 - fill.0) * t;
            made += 1;
        }
    }
    let end = range.end + made;
    doc.group_range(range.start..end, |n| t!("vop-blend-group", number = n));
    made
}

impl Dialog {
    fn title(&self) -> String {
        match self {
            Dialog::Offset(_) => t!("vop-offset-title"),
            Dialog::Each(..) => t!("vop-each-title"),
            Dialog::Repeat(r) => match r.kind {
                RepeatKind::Radial => t!("vop-radial-title"),
                RepeatKind::Grid => t!("vop-grid-title"),
                RepeatKind::Mirror => t!("vop-mirror-title"),
            },
            Dialog::Blend(_) => t!("vop-blend-title"),
        }
    }
}

impl AtelierApp {
    /// The selected shape layers that can change (ids, bottom up).
    pub(super) fn shape_targets(&self) -> Vec<u64> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        self.selected_indices()
            .into_iter()
            .filter(|&i| doc.layers[i].shape.is_some() && !doc.is_locked(i))
            .map(|i| doc.layers[i].id)
            .collect()
    }

    /// The menu entries: Layer › Path, Layer › Repeat, Layer › Blend.
    pub(super) fn vop_path_menu(&self) -> Vec<MenuEntry> {
        let shapes = self.doc.is_some() && !self.shape_targets().is_empty();
        let item = |label: String, cmd: Command| {
            MenuEntry::Item(label, shapes, None, Action::VectorOps(cmd))
        };
        vec![
            item(t!("vop-menu-offset-path"), Command::OffsetPath),
            item(t!("vop-menu-outline-stroke"), Command::OutlineStroke),
        ]
    }

    pub(super) fn vop_repeat_menu(&self) -> Vec<MenuEntry> {
        let shapes = self.doc.is_some() && !self.shape_targets().is_empty();
        [
            (t!("vop-menu-radial"), Command::Radial),
            (t!("vop-menu-grid"), Command::Grid),
            (t!("vop-menu-mirror"), Command::Mirror),
        ]
        .into_iter()
        .map(|(label, cmd)| MenuEntry::Item(label, shapes, None, Action::VectorOps(cmd)))
        .collect()
    }

    pub(super) fn vop_blend_menu(&self) -> Vec<MenuEntry> {
        let two = self.doc.is_some() && self.shape_targets().len() >= 2;
        vec![
            MenuEntry::Item(
                t!("vop-menu-make-blend"),
                two,
                Some(&SHORTCUT_MAKE_BLEND),
                Action::VectorOps(Command::MakeBlend),
            ),
            MenuEntry::Item(
                t!("vop-menu-blend-options"),
                self.doc.is_some(),
                None,
                Action::VectorOps(Command::BlendOptions),
            ),
        ]
    }

    /// Edit › Transform › Transform Each….
    pub(super) fn vop_transform_entries(&self) -> Vec<MenuEntry> {
        let shapes = self.doc.is_some() && !self.shape_targets().is_empty();
        vec![
            MenuEntry::Separator,
            MenuEntry::Item(
                t!("vop-menu-transform-each"),
                shapes,
                Some(&SHORTCUT_TRANSFORM_EACH),
                Action::VectorOps(Command::TransformEach),
            ),
        ]
    }

    pub(super) fn vector_ops_command(&mut self, command: Command) {
        if self.doc.is_none() || self.vop.dialog.is_some() {
            return;
        }
        let targets = self.shape_targets();
        let blend = matches!(command, Command::MakeBlend);
        if command != Command::BlendOptions && targets.len() < if blend { 2 } else { 1 } {
            self.status_cannot(if blend {
                t!("vop-status-two-shapes")
            } else {
                t!("vop-status-no-shape")
            });
            return;
        }
        self.vop.targets = targets;
        let v = &mut self.vop;
        let dialog = match command {
            Command::OffsetPath => Dialog::Offset(v.offset),
            Command::TransformEach => {
                v.seed = v.seed.wrapping_add(1);
                Dialog::Each(v.each, v.seed)
            }
            Command::Radial | Command::Grid | Command::Mirror => {
                let kind = match command {
                    Command::Radial => RepeatKind::Radial,
                    Command::Grid => RepeatKind::Grid,
                    _ => RepeatKind::Mirror,
                };
                let mut r = RepeatSettings { kind, ..v.repeat };
                // The radius from the shapes' size: the instances side by
                // side around the circle.
                if kind == RepeatKind::Radial
                    && let Some(doc) = &self.doc
                    && let Some(b) = shapes_of(doc, &v.targets)
                        .iter()
                        .filter_map(|(_, s)| s.path.bounds())
                        .reduce(crate::vector::Bounds::union)
                {
                    let size = b.width().max(b.height()).max(1.0);
                    let n = r.instances.max(2) as f32;
                    r.radius = (size * n / std::f32::consts::TAU * 1.25).max(size).round();
                }
                Dialog::Repeat(r)
            }
            Command::BlendOptions => Dialog::Blend(v.blend),
            Command::OutlineStroke => {
                self.run_vop(None, false);
                return;
            }
            Command::MakeBlend => {
                let b = v.blend;
                self.run_vop(Some(Dialog::Blend(b)), false);
                return;
            }
        };
        self.vop.dialog = Some(dialog);
        self.vop.shown = None;
    }

    /// Runs a command on the targets as one history step (`None`: Outline
    /// Stroke). How many shapes it made or changed (none: no step).
    fn apply_vop(&mut self, d: Option<Dialog>, copy: bool) -> usize {
        let ids = self.vop.targets.clone();
        let Some(doc) = &mut self.doc else {
            return 0;
        };
        let step = match d {
            None => t!("vop-menu-outline-stroke"),
            Some(Dialog::Blend(_)) => t!("vop-hist-blend"),
            Some(d) => d.title(),
        };
        doc.checkpoint(step);
        let n = match &d {
            None => outline_layers(doc, &ids),
            Some(Dialog::Offset(s)) => offset_layers(doc, &ids, s),
            Some(Dialog::Each(e, seed)) => transform_layers(doc, &ids, e, *seed, copy),
            Some(Dialog::Repeat(r)) => repeat_layers(doc, &ids, r),
            Some(Dialog::Blend(b)) => blend_layers(doc, &ids, b),
        };
        if n == 0 {
            doc.discard_step();
        }
        n
    }

    /// Runs a command for good, and says what it did.
    fn run_vop(&mut self, d: Option<Dialog>, copy: bool) {
        let n = self.apply_vop(d, copy);
        self.vop_report(d, n);
    }

    fn vop_report(&mut self, d: Option<Dialog>, n: usize) {
        let what = d.map_or_else(|| t!("vop-menu-outline-stroke"), |d| d.title());
        if n == 0 && matches!(d, Some(Dialog::Each(..))) {
            // Transform Each left as it was.
            return;
        }
        if n == 0 {
            self.status_cannot(match d {
                None => t!("vop-status-no-stroke"),
                Some(Dialog::Blend(_)) => t!("vop-status-two-shapes"),
                _ => t!("vop-status-nothing", what = what.as_str()),
            });
            return;
        }
        // A group made: it is what is selected now.
        if !matches!(d, Some(Dialog::Each(..) | Dialog::Offset(_))) {
            self.layer_set.clear();
        }
        self.status.set(match d {
            Some(Dialog::Blend(_)) => t!("vop-status-blend", count = n),
            _ => t!("vop-status-done", what = what.as_str(), count = n),
        });
    }

    /// Undoes the preview, if the document shows one.
    fn drop_vop_preview(&mut self) {
        if self.vop.shown.take().is_some()
            && let Some(doc) = &mut self.doc
        {
            doc.discard_step();
        }
    }

    /// The dialog of the open command, its preview kept in step.
    pub(super) fn vector_ops_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.vop.dialog else {
            return;
        };
        if self.doc.is_none() {
            self.vop.dialog = None;
            return;
        }
        let mut preview = self.vop.preview;
        let center = ctx.content_rect().center();
        let copy_button = matches!(d, Dialog::Each(..)).then(|| t!("vop-copy"));
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                // Room for Preview and three buttons.
                width: if copy_button.is_some() { 400.0 } else { 320.0 },
                preview: Some(&mut preview),
                other: copy_button,
                ..DialogSpec::new("vector_ops", d.title(), center)
            },
            |ui| match &mut d {
                Dialog::Offset(s) => offset_body(ui, s),
                Dialog::Each(e, seed) => each_body(ui, e, seed),
                Dialog::Repeat(r) => repeat_body(ui, r),
                Dialog::Blend(b) => blend_body(ui, b),
            },
        );
        self.vop.preview = preview;
        if out.cancel {
            self.drop_vop_preview();
            self.vop.dialog = None;
            return;
        }
        // The settings stay for the next time.
        match d {
            Dialog::Offset(s) => self.vop.offset = s,
            Dialog::Each(e, _) => self.vop.each = e,
            Dialog::Repeat(r) => {
                let kind = self.vop.repeat.kind;
                self.vop.repeat = RepeatSettings { kind, ..r };
            }
            Dialog::Blend(b) => self.vop.blend = b,
        }
        let blend_alone = matches!(d, Dialog::Blend(_)) && self.vop.targets.len() < 2;
        if out.ok || out.other {
            self.vop.dialog = None;
            if blend_alone {
                // Blend Options without shapes: the settings only.
                return;
            }
            let copy = out.other;
            if self.vop.shown == Some(d) && !copy {
                // Already done: the preview stays.
                self.vop.shown = None;
                let n = self.vop_count(d);
                self.vop_report(Some(d), n);
                return;
            }
            self.drop_vop_preview();
            self.run_vop(Some(d), copy);
            return;
        }
        self.vop.dialog = Some(d);
        if !preview || blend_alone {
            self.drop_vop_preview();
        } else if self.vop.shown != Some(d) {
            self.drop_vop_preview();
            if self.apply_vop(Some(d), false) > 0 {
                self.vop.shown = Some(d);
            }
        }
    }

    /// How many shapes the previewed command made (for its report).
    fn vop_count(&self, d: Dialog) -> usize {
        let n = self.vop.targets.len();
        let Some(doc) = &self.doc else {
            return n;
        };
        match d {
            Dialog::Repeat(_) | Dialog::Blend(_) => {
                // The group made: what it holds, the originals aside.
                let held = doc.block(doc.active).len().saturating_sub(1);
                held.saturating_sub(n)
            }
            _ => n,
        }
    }
}

/// A row of two number fields, side by side.
fn pair<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    labels: [&str; 2],
    values: [&mut N; 2],
    range: std::ops::RangeInclusive<N>,
    unit: &str,
) {
    let w = (ui.available_width() - 8.0) / 2.0;
    ui.horizontal(|ui| {
        let [a, b] = values;
        ui_kit::number_field(ui, labels[0], a, range.clone(), unit, w);
        ui_kit::number_field(ui, labels[1], b, range, unit, w);
    });
}

fn offset_body(ui: &mut egui::Ui, s: &mut OffsetSettings) {
    let width = ui.available_width();
    ui_kit::number_field(
        ui,
        &t!("vop-offset"),
        &mut s.offset,
        -1000.0..=1000.0,
        " px",
        width,
    );
    let joins = [
        (Join::Miter, t!("vector-join-miter")),
        (Join::Round, t!("vector-join-round")),
        (Join::Bevel, t!("vector-join-bevel")),
    ];
    let shown = joins
        .iter()
        .find(|(j, _)| *j == s.join)
        .map_or("", |(_, l)| l.as_str());
    let label = t!("vop-joins");
    ui_kit::combo(ui, "vop_joins", Some(&label), shown, width, |ui| {
        for (j, l) in &joins {
            ui.selectable_value(&mut s.join, *j, l);
        }
    });
    ui.add_enabled_ui(s.join == Join::Miter, |ui| {
        let label = t!("vop-miter-limit");
        ui_kit::number_field(ui, &label, &mut s.miter, 1.0..=500.0, "", width);
    });
}

fn each_body(ui: &mut egui::Ui, e: &mut Each, seed: &mut u64) {
    let (h, v) = (t!("xform-horizontal"), t!("xform-vertical"));
    let percent = i18n::percent("");
    block(ui, |ui| {
        ui_kit::field_label(ui, &t!("vop-scale"));
        let [sx, sy] = &mut e.scale;
        pair(ui, [&h, &v], [sx, sy], -4000.0..=4000.0, &percent);
    });
    gap_between_blocks(ui);
    block(ui, |ui| {
        ui_kit::field_label(ui, &t!("vop-move"));
        let [mx, my] = &mut e.moved;
        pair(ui, [&h, &v], [mx, my], -100_000.0..=100_000.0, " px");
    });
    gap_between_blocks(ui);
    block(ui, |ui| {
        ui_kit::field_label(ui, &t!("vop-rotate"));
        let width = ui.available_width();
        ui_kit::number_field(
            ui,
            &t!("vop-angle"),
            &mut e.angle,
            -360.0..=360.0,
            "°",
            width,
        );
    });
    gap_between_blocks(ui);
    block(ui, |ui| {
        ui_kit::field_label(ui, &t!("vop-options"));
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui_kit::checkbox(ui, &mut e.strokes, &t!("vop-scale-strokes"));
                ui_kit::checkbox(ui, &mut e.reflect[0], &t!("vop-reflect-x"));
                ui_kit::checkbox(ui, &mut e.reflect[1], &t!("vop-reflect-y"));
                let was = e.random;
                ui_kit::checkbox(ui, &mut e.random, &t!("vop-random"));
                if e.random && !was {
                    // Other amounts each time it is turned on.
                    *seed = seed.wrapping_add(0x5DEE_CE66);
                }
            });
            ui.add_space(12.0);
            reference_point(ui, &mut e.reference);
        });
    });
}

/// The reference point locator: nine points of a box, one chosen.
fn reference_point(ui: &mut egui::Ui, at: &mut [u8; 2]) {
    let size = 54.0;
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let painter = ui.painter_at(rect.expand(4.0));
    let inner = rect.shrink(9.0);
    painter.rect_stroke(
        inner,
        0.0,
        UiStroke::new(1.0, ui_kit::color::MUTED),
        StrokeKind::Middle,
    );
    for row in 0..3u8 {
        for col in 0..3u8 {
            let c = pos2(
                inner.left() + inner.width() * col as f32 / 2.0,
                inner.top() + inner.height() * row as f32 / 2.0,
            );
            let hit = Rect::from_center_size(c, Vec2::splat(14.0));
            let id = ui.id().with(("vop_reference", col, row));
            let response = ui
                .interact(hit, id, Sense::click())
                .on_hover_text(t!("vop-reference"));
            if response.clicked() {
                *at = [col, row];
            }
            let chosen = *at == [col, row];
            let fill = if chosen {
                ui_kit::color::ACCENT
            } else if response.hovered() {
                ui_kit::color::TEXT
            } else {
                ui_kit::color::BG2
            };
            let r = Rect::from_center_size(c, Vec2::splat(7.0));
            painter.rect(
                r,
                1.0,
                fill,
                UiStroke::new(1.0, ui_kit::color::TEXT),
                StrokeKind::Inside,
            );
        }
    }
}

fn repeat_body(ui: &mut egui::Ui, r: &mut RepeatSettings) {
    let width = ui.available_width();
    match r.kind {
        RepeatKind::Radial => {
            ui_kit::number_field(
                ui,
                &t!("vop-instances"),
                &mut r.instances,
                2..=360,
                "",
                width,
            );
            ui_kit::number_field(
                ui,
                &t!("vop-radius"),
                &mut r.radius,
                0.0..=100_000.0,
                " px",
                width,
            );
            ui_kit::checkbox(ui, &mut r.reverse, &t!("vop-reverse-overlap"));
        }
        RepeatKind::Grid => {
            let labels = [t!("vop-columns"), t!("vop-rows")];
            let [c, w] = [&mut r.columns, &mut r.rows];
            pair(ui, [&labels[0], &labels[1]], [c, w], 1..=100, "");
            let labels = [t!("vop-spacing-h"), t!("vop-spacing-v")];
            let [x, y] = &mut r.spacing;
            pair(
                ui,
                [&labels[0], &labels[1]],
                [x, y],
                -10_000.0..=10_000.0,
                " px",
            );
        }
        RepeatKind::Mirror => {
            let (v, h) = (t!("shp-vertical-axis"), t!("shp-horizontal-axis"));
            ui.horizontal(|ui| {
                ui_kit::field_label(ui, &t!("vop-axis"));
                ui_kit::segmented(ui, &mut r.vertical, &[(true, &v, ""), (false, &h, "")]);
            });
            ui_kit::number_field(
                ui,
                &t!("vop-gap"),
                &mut r.gap,
                -10_000.0..=10_000.0,
                " px",
                width,
            );
        }
    }
}

fn blend_body(ui: &mut egui::Ui, b: &mut BlendSettings) {
    let width = ui.available_width();
    let kinds = [
        (SpacingKind::Smooth, t!("vop-smooth-color")),
        (SpacingKind::Steps, t!("vop-specified-steps")),
        (SpacingKind::Distance, t!("vop-specified-distance")),
    ];
    let shown = kinds
        .iter()
        .find(|(k, _)| *k == b.spacing)
        .map_or("", |(_, l)| l.as_str());
    let label = t!("vop-spacing");
    ui_kit::combo(ui, "vop_blend_spacing", Some(&label), shown, width, |ui| {
        for (k, l) in &kinds {
            ui.selectable_value(&mut b.spacing, *k, l);
        }
    });
    match b.spacing {
        SpacingKind::Smooth => {}
        SpacingKind::Steps => {
            let max = copies::MAX_STEPS as u32;
            ui_kit::number_field(ui, &t!("vop-steps"), &mut b.steps, 1..=max, "", width);
        }
        SpacingKind::Distance => {
            let label = t!("vop-distance");
            ui_kit::number_field(ui, &label, &mut b.distance, 0.1..=10_000.0, " px", width);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{Bounds, Live, ShapeKind, pt};
    use image::{Rgba, RgbaImage};

    fn doc_with(shapes: &[Shape]) -> (Document, Vec<u64>) {
        let mut doc = Document::new(RgbaImage::from_pixel(200, 120, Rgba([255; 4])), None);
        for (k, s) in shapes.iter().enumerate() {
            let name = format!("S{k}");
            doc.add_shape_layer(name.clone(), &name, s.clone());
        }
        let ids = doc.layers[1..].iter().map(|l| l.id).collect();
        (doc, ids)
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Shape {
        Shape::live(
            Live::new(ShapeKind::Rectangle, Bounds::of(pt(x0, y0), pt(x1, y1))),
            Paint::Color([200, 0, 0]),
            ShapeStroke {
                paint: Paint::Color([0, 0, 0]),
                width: 4.0,
                ..Default::default()
            },
        )
    }

    fn bounds(doc: &Document, i: usize) -> Bounds {
        doc.shape_in_canvas(i).unwrap().path.bounds().unwrap()
    }

    fn near(a: crate::vector::Pt, x: f32, y: f32) -> bool {
        a.dist(pt(x, y)) < 0.01
    }

    #[test]
    fn offset_copies_go_below_when_grown_above_when_shrunk() {
        let (mut doc, ids) = doc_with(&[rect(20.0, 20.0, 60.0, 60.0)]);
        let s = OffsetSettings {
            offset: 5.0,
            join: Join::Miter,
            miter: 4.0,
        };
        assert_eq!(offset_layers(&mut doc, &ids, &s), 1);
        assert_eq!(doc.layers.len(), 3);
        assert_eq!(doc.layers[2].id, ids[0]);
        let b = bounds(&doc, 1);
        assert!(near(b.min, 15.0, 15.0) && near(b.max, 65.0, 65.0), "{b:?}");
        let s = OffsetSettings { offset: -5.0, ..s };
        assert_eq!(offset_layers(&mut doc, &ids, &s), 1);
        assert_eq!(doc.layers[2].id, ids[0]);
        assert!(near(bounds(&doc, 3).min, 25.0, 25.0));
        // Shrunk to nothing: no copy.
        let s = OffsetSettings { offset: -50.0, ..s };
        assert_eq!(offset_layers(&mut doc, &ids, &s), 0);
    }

    #[test]
    fn an_outlined_stroke_is_grouped_with_its_fill() {
        let (mut doc, ids) = doc_with(&[rect(20.0, 20.0, 60.0, 60.0)]);
        let name = doc.layers[1].name.clone();
        assert_eq!(outline_layers(&mut doc, &ids), 1);
        // Fill, stroke, their group named after the layer.
        assert_eq!(doc.layers.len(), 4);
        assert!(doc.layers[3].is_group() && doc.layers[3].name == name);
        let fill = doc.layers[1].shape.as_deref().unwrap();
        assert!(!fill.stroke.drawn() && fill.live.is_some());
        let lines = doc.layers[2].shape.as_deref().unwrap();
        assert_eq!(lines.fill, Paint::Color([0, 0, 0]));
        assert!(!lines.stroke.drawn());
        // Inside the rectangle: a band 4 px wide.
        let b = bounds(&doc, 2);
        assert!((b.min.x - 20.0).abs() < 0.01 && (b.max.x - 60.0).abs() < 0.01);
        // Without a fill: the layer itself.
        let mut only = rect(0.0, 0.0, 10.0, 10.0);
        only.fill = Paint::None;
        let (mut doc, ids) = doc_with(&[only]);
        assert_eq!(outline_layers(&mut doc, &ids), 1);
        assert_eq!(doc.layers.len(), 2);
        // No stroke: nothing.
        let mut bare = rect(0.0, 0.0, 10.0, 10.0);
        bare.stroke.paint = Paint::None;
        let (mut doc, ids) = doc_with(&[bare]);
        assert_eq!(outline_layers(&mut doc, &ids), 0);
    }

    #[test]
    fn transform_each_turns_each_about_its_center_or_copies() {
        let (mut doc, ids) =
            doc_with(&[rect(0.0, 0.0, 20.0, 10.0), rect(100.0, 50.0, 120.0, 60.0)]);
        // Nothing to do: nothing done.
        assert_eq!(
            transform_layers(&mut doc, &ids, &Each::default(), 1, false),
            0
        );
        let e = Each {
            angle: 90.0,
            ..Default::default()
        };
        assert_eq!(transform_layers(&mut doc, &ids, &e, 1, false), 2);
        let (a, b) = (bounds(&doc, 1), bounds(&doc, 2));
        assert!((a.width() - 10.0).abs() < 0.01 && (a.center().x - 10.0).abs() < 0.01);
        assert!((b.height() - 20.0).abs() < 0.01 && (b.center().y - 55.0).abs() < 0.01);
        // Copy: the originals stay.
        let e = Each {
            moved: [5.0, 0.0],
            ..Default::default()
        };
        assert_eq!(transform_layers(&mut doc, &ids, &e, 1, true), 2);
        assert_eq!(doc.layers.len(), 5);
        assert!((bounds(&doc, 2).min.x - bounds(&doc, 1).min.x - 5.0).abs() < 0.01);
    }

    #[test]
    fn repeats_make_a_group_of_copies() {
        let (mut doc, ids) = doc_with(&[rect(90.0, 10.0, 110.0, 30.0)]);
        let r = RepeatSettings {
            kind: RepeatKind::Radial,
            instances: 6,
            radius: 40.0,
            ..VectorOps::default().repeat
        };
        assert_eq!(repeat_layers(&mut doc, &ids, &r), 5);
        assert_eq!(doc.layers.len(), 8);
        assert!(doc.layers[7].is_group());
        // The third instance: opposite the original, around (100, 60).
        let c = bounds(&doc, 4).center();
        assert!(c.dist(pt(100.0, 100.0)) < 0.01, "{c:?}");
        let grid = RepeatSettings {
            kind: RepeatKind::Grid,
            columns: 2,
            rows: 2,
            spacing: [5.0, 5.0],
            ..r
        };
        let (mut doc, ids) = doc_with(&[rect(0.0, 0.0, 10.0, 10.0)]);
        assert_eq!(repeat_layers(&mut doc, &ids, &grid), 3);
        assert!(near(bounds(&doc, 4).min, 15.0, 15.0));
        let mirror = RepeatSettings {
            kind: RepeatKind::Mirror,
            ..r
        };
        let (mut doc, ids) = doc_with(&[rect(0.0, 0.0, 10.0, 10.0)]);
        assert_eq!(repeat_layers(&mut doc, &ids, &mirror), 1);
        assert!(near(bounds(&doc, 2).min, 10.0, 0.0));
        // Too many: refused.
        let huge = RepeatSettings {
            columns: 100,
            rows: 100,
            ..grid
        };
        assert_eq!(repeat_layers(&mut doc, &ids, &huge), 0);
    }

    #[test]
    fn a_blend_puts_its_steps_between_the_shapes() {
        let mut far = rect(150.0, 50.0, 190.0, 90.0);
        far.fill = Paint::Color([0, 0, 200]);
        let (mut doc, ids) = doc_with(&[rect(0.0, 0.0, 20.0, 20.0), far]);
        doc.layers[2].opacity = 0.5;
        let b = BlendSettings {
            spacing: SpacingKind::Steps,
            steps: 3,
            distance: 10.0,
        };
        assert_eq!(blend_layers(&mut doc, &ids, &b), 3);
        assert_eq!(doc.layers.len(), 7);
        assert!(doc.layers[6].is_group());
        assert_eq!((doc.layers[1].id, doc.layers[5].id), (ids[0], ids[1]));
        let mid = doc.layers[3].shape.as_deref().unwrap();
        assert_eq!(mid.fill, Paint::Color([100, 0, 100]));
        assert!((doc.layers[3].opacity - 0.75).abs() < 1e-5);
        let c = bounds(&doc, 3).center();
        assert!(c.dist(pt(90.0, 40.0)) < 0.01, "{c:?}");
        // One shape: no blend.
        let (mut doc, ids) = doc_with(&[rect(0.0, 0.0, 20.0, 20.0)]);
        assert_eq!(blend_layers(&mut doc, &ids, &b), 0);
    }

    #[test]
    fn random_amounts_stay_between_0_and_1() {
        for k in 0..50 {
            for i in 0..5 {
                let c = chance(7, k, i);
                assert!((0.0..1.0).contains(&c));
            }
        }
        assert_ne!(chance(7, 0, 0), chance(7, 1, 0));
        assert_eq!(chance(7, 3, 2), chance(7, 3, 2));
    }
}
