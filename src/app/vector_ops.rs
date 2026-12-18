//! Commands that make shapes from the selected shape layers, with
//! Illustrator's dialogs and shortcuts: Layer › Path › Offset Path… and
//! Outline Stroke, Edit › Transform › Transform Each… (Alt+Shift+Ctrl+D),
//! Layer › Repeat › Radial / Grid / Mirror, Layer › Blend › Make
//! (Alt+Ctrl+B) and Blend Options…. The shapes are computed and rendered
//! on another thread (the latest settings win, progress and Cancel while
//! applying); the dialogs preview their result in the document itself (a
//! history step undone when the settings change or on Cancel).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use rayon::prelude::*;

use super::dialogs::{DialogSpec, block, floating_dialog, gap_between_blocks};
use super::*;
use crate::document::{RenderedShape, render_shape};
use crate::vector::copies::{
    self, Each, Spacing, blend, blend_steps, each_map, grid_maps, mapped, mirror_map, radial_maps,
};
use crate::vector::outline::{self, Stopped, offset_path_within, outline_stroke_within};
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

/// Most copies a repeat or a blend makes (in all).
const MAX_COPIES: usize = 2000;
/// A preview is computed once its settings have stayed this long (s).
const SETTLE: f64 = 0.1;
/// Share of the progress (per mille) the outlines take before rendering
/// (about their share of the time: heavy F5).
const PLAN_SHARE: u32 = 900;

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
/// document previews, the computation under way.
pub(super) struct VectorOps {
    pub dialog: Option<Dialog>,
    pub(super) offset: OffsetSettings,
    pub(super) each: Each,
    pub(super) repeat: RepeatSettings,
    blend: BlendSettings,
    pub preview: bool,
    /// The layers the dialog works on (ids, bottom up).
    targets: Vec<u64>,
    /// Those layers as they were when the command started, and the
    /// document then (its id, its last step).
    sources: Arc<Vec<Source>>,
    base: Option<(u64, Option<u64>)>,
    /// The preview the document shows (its last history step).
    shown: Option<Shown>,
    /// The settings last computed for the preview (shown or refused).
    tried: Option<Dialog>,
    /// The settings in the dialog, and since when (s).
    settled: Option<(Dialog, f64)>,
    running: Option<Running>,
    /// The work of the last computation stopped, until it has ended.
    ending: Option<Arc<AtomicBool>>,
    /// A computation to start once that one has ended (never two at
    /// once: geom N6), and since when (s). Waited for here, never on the
    /// pool: a task waiting there could run inside the parallel loop of
    /// the one it waits for (code M1, a deadlock).
    pending: Option<(Task, bool, f64)>,
    seed: u64,
}

impl VectorOps {
    /// A dialog, or a command being computed, keeps the keyboard.
    pub(super) fn busy(&self) -> bool {
        self.dialog.is_some() || self.running.is_some() || self.pending.is_some()
    }

    /// A command being applied for good (the window's close waits for
    /// it).
    pub(super) fn applying(&self) -> bool {
        self.running.as_ref().is_some_and(|r| r.commit) || self.pending.is_some_and(|p| p.1)
    }

    /// Stops the computation under way (it ends on its own), and forgets
    /// the one waiting for it.
    fn stop(&mut self) {
        self.pending = None;
        if let Some(r) = self.running.take() {
            r.task.cancel();
            self.ending = Some(r.ended);
        }
    }

    /// The work of the computation stopped last is still going on.
    fn still_ending(&mut self) -> bool {
        if self.ending.as_ref().is_some_and(|e| e.load(Ordering::Acquire)) {
            self.ending = None;
        }
        self.ending.is_some()
    }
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
            sources: Arc::default(),
            base: None,
            shown: None,
            tried: None,
            settled: None,
            running: None,
            ending: None,
            pending: None,
            seed: 1,
        }
    }
}

/// A preview in the document: its settings, the document and the step.
struct Shown {
    d: Dialog,
    doc: u64,
    step: Option<u64>,
    count: usize,
}

/// What a computation is for: a command (`None`: Outline Stroke), on
/// copies (Transform Each's Copy).
type Task = (Option<Dialog>, bool);

/// A command computed on another thread.
struct Running {
    key: Task,
    task: jobs::Task<Result<Made<RenderedShape>, Refusal>>,
    /// Applied for good once done (else previewed).
    commit: bool,
    /// Its work has ended (see [`Job::ended`]).
    ended: Arc<AtomicBool>,
    #[cfg(test)]
    overlapped: Arc<AtomicBool>,
}

/// Progress (per mille) and cancellation of a computation.
#[derive(Default)]
struct Job {
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    /// Its work is done with it (no memory taken any more).
    ended: Arc<AtomicBool>,
    /// It was computed while the one before it still was (tests).
    #[cfg(test)]
    overlapped: Arc<AtomicBool>,
}

/// Marks its job ended when dropped (even by a panic).
struct Ended(Arc<AtomicBool>);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl Job {
    fn cancelled(&self) -> Result<(), Refusal> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(Refusal::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Why a command made nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Refusal {
    Nothing,
    Cancelled,
    /// That many copies, more than [`MAX_COPIES`].
    TooMany(usize),
    /// The layers would take that many bytes, more than is free.
    TooLarge(u64),
    /// The outlines would take more points than they are given.
    TooComplex,
}

impl From<Stopped> for Refusal {
    fn from(s: Stopped) -> Refusal {
        match s {
            Stopped::Cancelled => Refusal::Cancelled,
            Stopped::TooComplex => Refusal::TooComplex,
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

/// A shape layer a command works on, as it was when the command started.
#[derive(Clone)]
pub(super) struct Source {
    id: u64,
    offset: (i64, i64),
    /// In canvas coordinates.
    shape: Shape,
}

/// The shape layers among `ids`, bottom up, with their shapes.
fn sources_of(doc: &Document, ids: &[u64]) -> Vec<Source> {
    let mut found: Vec<(usize, Source)> = ids
        .iter()
        .filter_map(|&id| {
            let i = doc.layer_index(id)?;
            let shape = doc.shape_in_canvas(i)?;
            let offset = doc.layers[i].offset;
            Some((i, Source { id, offset, shape }))
        })
        .collect();
    found.sort_by_key(|(i, _)| *i);
    found.into_iter().map(|(_, s)| s).collect()
}

/// A shape to render, in the coordinates of a layer at `origin`.
struct Piece {
    shape: Shape,
    origin: (i64, i64),
}

impl Piece {
    /// A new layer's (at the canvas origin).
    fn new(shape: Shape) -> Piece {
        Piece {
            shape,
            origin: (0, 0),
        }
    }

    /// For the layer of `src` itself.
    fn at(mut shape: Shape, src: &Source) -> Piece {
        let (x, y) = src.offset;
        shape.translate(crate::vector::pt(-x as f32, -y as f32));
        Piece {
            shape,
            origin: src.offset,
        }
    }
}

/// What a command makes: its shapes (`items`, to render, then rendered),
/// and where they go.
pub(super) struct Made<T> {
    kind: Kind,
    items: Vec<T>,
}

enum Kind {
    /// Offset Path: a copy of each of these layers, above or below it.
    Offset { above: bool, of: Vec<u64> },
    /// Outline Stroke: each layer's outlined stroke, then its fill alone
    /// (`true`: it has one, the two grouped).
    Outline(Vec<(u64, bool)>),
    /// Transform Each: the layers' new shapes, or copies above them.
    Each { copy: bool, of: Vec<u64> },
    /// A repeat: the copies of the sources, instance after instance.
    Repeat { reverse: bool },
    /// A blend: how many steps between each two sources, from the bottom.
    Blend(Vec<usize>),
}

impl<T> Made<T> {
    /// How many shapes it made or changed (the report's).
    fn count(&self) -> usize {
        match &self.kind {
            Kind::Outline(of) => of.len(),
            _ => self.items.len(),
        }
    }
}

/// The memory the outlines of `shape` may take while computed for `d`
/// (`None`: Outline Stroke; bytes): by their points and how close they are
/// for the offset or the width (geom M3).
fn plan_bytes(shape: &Shape, d: Option<Dialog>) -> u64 {
    match d {
        None => outline::stroke_bytes(shape),
        Some(Dialog::Offset(s)) => outline::offset_bytes(&shape.path, s.offset),
        _ => 0,
    }
}

/// Memory the rasterizer takes for each pixel along an outline it fills
/// (bytes: its cells, their vector grown by doubling).
const EDGE_BYTES: f64 = 32.0;

/// The memory rendering `shape` takes besides its coverage (bytes): the
/// rasterizer's cells along its outlines, both sides of its stroke (heavy
/// F5: thousands of components rendered at once went past the budget).
fn edge_bytes(shape: &Shape) -> u64 {
    let length: f64 = shape
        .path
        .subpaths
        .iter()
        .flat_map(|s| s.segments())
        .map(|[p0, c1, c2, p3]| f64::from(p0.dist(c1) + c1.dist(c2) + c2.dist(p3)))
        .filter(|l| l.is_finite())
        .sum();
    let sides = 1.0 + if shape.stroke.drawn() { 2.0 } else { 0.0 };
    (length * sides * EDGE_BYTES).min(u64::MAX as f64 / 4.0) as u64
}

/// The memory a copy of `shape` takes (bytes): its anchors.
fn path_bytes(shape: &Shape) -> u64 {
    let anchors: usize = shape.path.subpaths.iter().map(|s| s.anchors.len()).sum();
    (anchors * std::mem::size_of::<crate::vector::Anchor>()) as u64
}

/// `weights` cut into runs of neighbors weighing at most `cap` together
/// (or a single one), to run one after the other.
fn batches(weights: &[u64], cap: u64) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let (mut start, mut sum) = (0, 0u64);
    for (i, &w) in weights.iter().enumerate() {
        if i > start && sum.saturating_add(w) > cap {
            out.push(start..i);
            (start, sum) = (i, 0);
        }
        sum = sum.saturating_add(w);
    }
    if start < weights.len() {
        out.push(start..weights.len());
    }
    out
}

/// `f` of each source, in parallel within `budget` bytes of working memory
/// (see [`plan_bytes`]), the progress told up to [`PLAN_SHARE`]; stopped
/// once the job is cancelled.
fn each_source<T: Send>(
    sources: &[Source],
    d: Option<Dialog>,
    budget: u64,
    job: &Job,
    f: impl Fn(&Source) -> Result<Option<T>, Stopped> + Sync,
) -> Result<Vec<T>, Refusal> {
    let weights: Vec<u64> = sources.iter().map(|s| plan_bytes(&s.shape, d)).collect();
    let total = weights.iter().map(|w| w + 1).sum::<u64>().max(1);
    let done = std::sync::atomic::AtomicU64::new(0);
    let mut out = Vec::with_capacity(sources.len());
    for run in batches(&weights, budget) {
        let made: Vec<Result<Option<T>, Stopped>> = sources[run.clone()]
            .par_iter()
            .zip(&weights[run])
            .map(|(src, w)| {
                job.cancelled().map_err(|_| Stopped::Cancelled)?;
                let r = f(src);
                let n = done.fetch_add(w + 1, Ordering::Relaxed) + w + 1;
                job.progress
                    .store((u64::from(PLAN_SHARE) * n / total) as u32, Ordering::Relaxed);
                r
            })
            .collect();
        for r in made {
            out.extend(r?);
        }
    }
    job.cancelled()?;
    Ok(out)
}

/// The shapes `d` makes from `sources` (`None`: Outline Stroke), not
/// rendered yet, their outlines computed within `budget` bytes.
fn plan(
    sources: &[Source],
    d: Option<Dialog>,
    copy: bool,
    budget: u64,
    job: &Job,
) -> Result<Made<Piece>, Refusal> {
    let made = match d {
        None => {
            let outlined = each_source(sources, None, budget, job, |src| {
                let path = outline_stroke_within(&src.shape, &job.cancel)?;
                if path.is_empty() {
                    return Ok(None);
                }
                let no_stroke = ShapeStroke {
                    paint: Paint::None,
                    ..src.shape.stroke.clone()
                };
                let lines = Shape {
                    path,
                    fill: src.shape.stroke.paint.clone(),
                    stroke: no_stroke.clone(),
                    live: None,
                };
                if src.shape.fill.is_none() {
                    return Ok(Some((src.id, Piece::at(lines, src), None)));
                }
                let fill = Shape {
                    stroke: no_stroke,
                    ..src.shape.clone()
                };
                Ok(Some((src.id, Piece::new(lines), Some(Piece::at(fill, src)))))
            })?;
            let mut made = Made {
                kind: Kind::Outline(Vec::new()),
                items: Vec::new(),
            };
            for (id, lines, fill) in outlined {
                if let Kind::Outline(of) = &mut made.kind {
                    of.push((id, fill.is_some()));
                }
                made.items.push(lines);
                made.items.extend(fill);
            }
            made
        }
        Some(Dialog::Offset(s)) => {
            let grown = each_source(sources, d, budget, job, |src| {
                let path = offset_path_within(&src.shape.path, s.offset, s.join, s.miter, &job.cancel)?;
                let shape = Shape {
                    path,
                    live: None,
                    ..src.shape.clone()
                };
                Ok((!shape.path.is_empty()).then(|| (src.id, Piece::new(shape))))
            })?;
            let (of, items) = grown.into_iter().unzip();
            // Grown: below the shape; shrunk: above it.
            let above = s.offset <= 0.0;
            Made {
                kind: Kind::Offset { above, of },
                items,
            }
        }
        Some(Dialog::Each(e, seed)) => {
            let identity = Each {
                reference: e.reference,
                strokes: e.strokes,
                random: e.random,
                ..Each::default()
            };
            if e == identity && !copy {
                // Nothing would move: no step.
                return Err(Refusal::Nothing);
            }
            let mut made = Made {
                kind: Kind::Each {
                    copy,
                    of: Vec::new(),
                },
                items: Vec::new(),
            };
            for (k, src) in sources.iter().enumerate() {
                let Some(b) = src.shape.path.bounds() else {
                    continue;
                };
                let m = each_map(b, &e, std::array::from_fn(|c| chance(seed, k, c)));
                let moved = mapped(&src.shape, &m, e.strokes);
                if let Kind::Each { of, .. } = &mut made.kind {
                    of.push(src.id);
                }
                made.items
                    .push(if copy { Piece::new(moved) } else { Piece::at(moved, src) });
            }
            made
        }
        Some(Dialog::Repeat(r)) => {
            let Some(b) = sources
                .iter()
                .filter_map(|s| s.shape.path.bounds())
                .reduce(crate::vector::Bounds::union)
            else {
                return Err(Refusal::Nothing);
            };
            let maps = match r.kind {
                RepeatKind::Radial => radial_maps(b, r.instances.clamp(1, 360), r.radius),
                RepeatKind::Grid => {
                    grid_maps(b, r.columns.clamp(1, 100), r.rows.clamp(1, 100), r.spacing)
                }
                RepeatKind::Mirror => vec![mirror_map(b, r.vertical, r.gap)],
            };
            let total = maps.len() * sources.len();
            if total > MAX_COPIES {
                return Err(Refusal::TooMany(total));
            }
            let mut items = Vec::with_capacity(total);
            for m in &maps {
                for s in sources {
                    job.cancelled()?;
                    items.push(Piece::new(mapped(&s.shape, m, true)));
                }
            }
            Made {
                kind: Kind::Repeat { reverse: r.reverse },
                items,
            }
        }
        Some(Dialog::Blend(s)) => {
            if sources.len() < 2 {
                return Err(Refusal::Nothing);
            }
            let pairs: Vec<(&Source, &Source)> = sources.iter().zip(&sources[1..]).collect();
            let steps: Vec<usize> = pairs
                .iter()
                .map(|(a, b)| blend_steps(&a.shape, &b.shape, s.spacing()).min(copies::MAX_STEPS))
                .collect();
            let total = steps.iter().sum();
            if total > MAX_COPIES {
                return Err(Refusal::TooMany(total));
            }
            let blended: Vec<Vec<Shape>> = pairs
                .par_iter()
                .zip(&steps)
                .map(|((a, b), &n)| {
                    if job.cancel.load(Ordering::Relaxed) {
                        return Vec::new();
                    }
                    blend(&a.shape, &b.shape, n)
                })
                .collect();
            job.cancelled()?;
            Made {
                kind: Kind::Blend(blended.iter().map(Vec::len).collect()),
                items: blended.into_iter().flatten().map(Piece::new).collect(),
            }
        }
    };
    if made.items.is_empty() {
        return Err(Refusal::Nothing);
    }
    Ok(made)
}

/// The shapes `d` makes from `sources`, rendered within `limit` (in
/// parallel), refused past `budget` bytes of layers (a quarter of it for
/// the outlines being computed, the rest for the renderings).
fn make(
    sources: &[Source],
    key: Task,
    limit: PixelRect,
    budget: u64,
    job: &Job,
) -> Result<Made<RenderedShape>, Refusal> {
    let Made { kind, items } = plan(sources, key.0, key.1, budget / 4, job)?;
    // What the layers keep (covers for the shapes of one color, and the
    // shapes themselves: heavy F5), and what each needs while it is
    // rendered.
    let sizes: Vec<(u64, u64)> = items
        .iter()
        .map(|p| {
            let (kept, making) = crate::document::shape_bytes(&p.shape, p.origin, limit);
            (kept + path_bytes(&p.shape), making + edge_bytes(&p.shape))
        })
        .collect();
    let kept: u64 = sizes.iter().map(|s| s.0).sum();
    let making = sizes.iter().map(|s| s.1).max().unwrap_or(0);
    if kept.saturating_add(making) > budget {
        return Err(Refusal::TooLarge(kept + making));
    }
    let start = match key.0 {
        None | Some(Dialog::Offset(_)) => PLAN_SHARE,
        _ => 100,
    };
    job.progress.store(start, Ordering::Relaxed);
    let (done, total) = (AtomicU32::new(0), items.len().max(1) as u32);
    let makings: Vec<u64> = sizes.iter().map(|s| s.1).collect();
    // As many rendered at once as the memory left allows.
    let room = budget - kept;
    let mut items = items.into_iter();
    let mut rendered: Vec<RenderedShape> = Vec::with_capacity(makings.len());
    for run in batches(&makings, room) {
        let pieces: Vec<Piece> = items.by_ref().take(run.len()).collect();
        let made: Vec<Option<RenderedShape>> = pieces
            .into_par_iter()
            .map(|p| {
                if job.cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let r = render_shape(p.shape, p.origin, limit);
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                job.progress
                    .store(start + (1000 - start) * n / total, Ordering::Relaxed);
                Some(r)
            })
            .collect();
        job.cancelled()?;
        rendered.extend(made.into_iter().collect::<Option<Vec<_>>>().ok_or(Refusal::Cancelled)?);
    }
    Ok(Made {
        kind,
        items: rendered,
    })
}

/// Puts what a command made into the document (no history step): how
/// many shapes it made or changed.
fn put_made(doc: &mut Document, sources: &[Source], made: Made<RenderedShape>) -> usize {
    let count = made.count();
    let mut items = made.items.into_iter();
    let mut namer = doc.copy_namer();
    match made.kind {
        Kind::Offset { above, of } => {
            for (id, r) in of.into_iter().zip(items) {
                let Some(i) = doc.layer_index(id) else {
                    continue;
                };
                let name = namer.name(&doc.layers[i].name);
                let layer = doc.shape_copy(i, r, name);
                doc.insert_layers(if above { i + 1 } else { i }, vec![layer]);
            }
        }
        Kind::Outline(of) => {
            for (id, grouped) in of {
                let (Some(lines), Some(i)) = (items.next(), doc.layer_index(id)) else {
                    continue;
                };
                let fill = if grouped { items.next() } else { None };
                let Some(fill) = fill else {
                    doc.put_rendered(i, lines);
                    continue;
                };
                let name = doc.layers[i].name.clone();
                doc.put_rendered(i, fill);
                doc.layers[i].name = t!("vop-fill-layer", name = name.as_str());
                let stroke_name = t!("vop-stroke-layer", name = name.as_str());
                let layer = doc.shape_copy(i, lines, stroke_name);
                let j = doc.insert_layers(i + 1, vec![layer]).start;
                doc.group_range(i..j + 1, |_| name.clone());
            }
        }
        Kind::Each { copy, of } => {
            for (id, r) in of.into_iter().zip(items) {
                let Some(i) = doc.layer_index(id) else {
                    continue;
                };
                if copy {
                    let name = namer.name(&doc.layers[i].name);
                    let layer = doc.shape_copy(i, r, name);
                    doc.insert_layers(i + 1, vec![layer]);
                } else {
                    doc.put_rendered(i, r);
                }
            }
        }
        Kind::Repeat { reverse } => {
            let ids: Vec<u64> = sources.iter().map(|s| s.id).collect();
            let range = doc.gather_layers(&ids);
            let per = range.len().max(1);
            let mut layers: Vec<Layer> = items
                .enumerate()
                .map(|(k, r)| {
                    let src = range.start + k % per;
                    let name = namer.name(&doc.layers[src].name);
                    doc.shape_copy(src, r, name)
                })
                .collect();
            let n = layers.len();
            // Reverse Overlap: each instance under the ones before it.
            let at = if reverse {
                layers.reverse();
                range.start
            } else {
                range.end
            };
            doc.insert_layers(at, layers);
            doc.group_range(range.start..range.end + n, |n| t!("vop-repeat-group", number = n));
        }
        Kind::Blend(steps) => {
            let ids: Vec<u64> = sources.iter().map(|s| s.id).collect();
            let range = doc.gather_layers(&ids);
            let mut pairs: Vec<Vec<RenderedShape>> =
                steps.iter().map(|&n| items.by_ref().take(n).collect()).collect();
            let mut made = 0;
            // From the top pair down: the ones below stay in place.
            for (p, shapes) in pairs.drain(..).enumerate().rev() {
                let j = range.start + p;
                if j + 1 >= doc.layers.len() {
                    continue;
                }
                let (la, lb) = (&doc.layers[j], &doc.layers[j + 1]);
                let (opacity, fill) = ((la.opacity, lb.opacity), (la.fill, lb.fill));
                let n = shapes.len();
                let layers: Vec<Layer> = shapes
                    .into_iter()
                    .enumerate()
                    .map(|(k, r)| {
                        let t = (k + 1) as f32 / (n + 1) as f32;
                        let name = namer.name(&doc.layers[j].name);
                        let mut l = doc.shape_copy(j, r, name);
                        l.opacity = opacity.0 + (opacity.1 - opacity.0) * t;
                        l.fill = fill.0 + (fill.1 - fill.0) * t;
                        l
                    })
                    .collect();
                doc.insert_layers(j + 1, layers);
                made += n;
            }
            let end = range.end + made;
            doc.group_range(range.start..end, |n| t!("vop-blend-group", number = n));
        }
    }
    count
}

#[cfg(test)]
impl VectorOps {
    pub(super) fn blend_settings(&self) -> BlendSettings {
        self.blend
    }

    pub(super) fn set_blend_settings(&mut self, b: BlendSettings) {
        self.blend = b;
    }
}

impl AtelierApp {
    /// A computation under way (tests).
    #[cfg(test)]
    pub(super) fn vop_running(&self) -> bool {
        self.vop.running.is_some()
    }

    /// The computation under way, and whether it ran alongside the one
    /// before it (tests).
    #[cfg(test)]
    pub(super) fn vop_job(&self) -> Option<impl Fn() -> (bool, bool) + use<>> {
        let r = self.vop.running.as_ref()?;
        let (ended, overlapped) = (Arc::clone(&r.ended), Arc::clone(&r.overlapped));
        Some(move || (ended.load(Ordering::Acquire), overlapped.load(Ordering::Relaxed)))
    }

    /// No computation under way, the preview (if any) up to date (tests).
    #[cfg(test)]
    pub(super) fn vop_settled(&self) -> bool {
        let v = &self.vop;
        v.running.is_none()
            && v.pending.is_none()
            && v.dialog.is_none_or(|d| {
                !v.preview
                    || matches!(d, Dialog::Blend(_))
                    || v.tried == Some(d)
                    || v.shown.as_ref().is_some_and(|s| s.d == d)
            })
    }
}

/// Runs a command on `ids` at once, without a history step (tests).
#[cfg(test)]
fn run_now(doc: &mut Document, ids: &[u64], d: Option<Dialog>, copy: bool) -> usize {
    let sources = sources_of(doc, ids);
    match make(&sources, (d, copy), doc.shape_limit(), u64::MAX, &Job::default()) {
        Ok(made) => put_made(doc, &sources, made),
        Err(_) => 0,
    }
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

/// The name of a command (`None`: Outline Stroke) for its step and report.
fn command_name(d: Option<Dialog>) -> String {
    match d {
        None => t!("vop-menu-outline-stroke"),
        Some(Dialog::Blend(_)) => t!("vop-hist-blend"),
        Some(d) => d.title(),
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
        if self.doc.is_none() || self.vop.busy() {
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
        self.vop_snapshot(targets);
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
                    && let Some(b) = v
                        .sources
                        .iter()
                        .filter_map(|s| s.shape.path.bounds())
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
                self.vop_start((None, false), true);
                return;
            }
            Command::MakeBlend => {
                let b = v.blend;
                self.vop_start((Some(Dialog::Blend(b)), false), true);
                return;
            }
        };
        self.vop.dialog = Some(dialog);
        (self.vop.shown, self.vop.tried) = (None, None);
        // The first preview at once.
        let now = self.ctx.input(|i| i.time);
        self.vop.settled = Some((dialog, now - SETTLE));
    }

    /// The layers `targets` and the document as they are now: what the
    /// command works on.
    fn vop_snapshot(&mut self, targets: Vec<u64>) {
        let Some(doc) = &self.doc else { return };
        self.vop.sources = Arc::new(sources_of(doc, &targets));
        self.vop.base = Some((doc.uid(), doc.last_step_seq()));
        self.vop.targets = targets;
    }

    /// The document is still as it was when the command started.
    fn vop_base_holds(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|d| self.vop.base == Some((d.uid(), d.last_step_seq())))
    }

    /// Computes a command on another thread: previewed, or applied for
    /// good (`commit`) once done.
    fn vop_start(&mut self, key: Task, commit: bool) {
        if self.doc.is_none() {
            return;
        }
        // The one under way is cancelled; this one starts once it has
        // ended (never two at once: geom N6), from poll_vop.
        self.vop.stop();
        if self.vop.still_ending() {
            let now = self.ctx.input(|i| i.time);
            self.vop.pending = Some((key, commit, now));
            self.ctx.request_repaint_after(std::time::Duration::from_millis(5));
            return;
        }
        let Some(doc) = &self.doc else { return };
        #[cfg(test)]
        let previous = self.vop.ending.clone();
        let job = Job::default();
        let flags = (Arc::clone(&job.cancel), Some(Arc::clone(&job.progress)));
        let ended = Arc::clone(&job.ended);
        #[cfg(test)]
        let overlapped = Arc::clone(&job.overlapped);
        let (sources, limit) = (Arc::clone(&self.vop.sources), doc.shape_limit());
        // On the background pool: the frame never waits for its shapes.
        let work = move || {
            let _ended = Ended(Arc::clone(&job.ended));
            #[cfg(test)]
            if previous.as_ref().is_some_and(|p| !p.load(Ordering::Acquire)) {
                job.overlapped.store(true, Ordering::Relaxed);
            }
            let budget = crate::document::free_memory();
            make(&sources, key, limit, budget, &job)
        };
        let name = command_name(key.0);
        let task = jobs::Task::start_with(&self.ctx, name, "Vector operation", jobs::Runner::Background, flags, work);
        self.vop.running = Some(Running {
            key,
            task,
            commit,
            ended,
            #[cfg(test)]
            overlapped,
        });
    }

    /// The computation under way: its result previewed or applied, its
    /// progress shown while applying (cancellable).
    fn poll_vop(&mut self, ctx: &egui::Context) {
        if let Some((key, commit, since)) = self.vop.pending {
            if !self.vop.still_ending() {
                self.vop.pending = None;
                self.vop_start(key, commit);
            } else if commit {
                // Applying: the progress and Cancel shown meanwhile.
                let name = command_name(key.0);
                if filters_ui::cancellable_indicator(ctx, "vop_busy", &name, since, Some(0.0)) {
                    self.vop.stop();
                    self.status.set(t!("retouch-status-cancelled", name = name.as_str()));
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(5));
                return;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(5));
                return;
            }
        }
        let Some(r) = &self.vop.running else {
            return;
        };
        let out = match r.task.poll() {
            Some(Ok(out)) => Ok(out),
            Some(Err(jobs::Failed)) => Err(jobs::Failed),
            None => {
                if r.commit {
                    if r.task.show(ctx, "vop_busy") {
                        let name = r.task.name.clone();
                        self.vop.stop();
                        self.status
                            .set(t!("retouch-status-cancelled", name = name.as_str()));
                    }
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
                return;
            }
        };
        let Some(Running { key, commit, .. }) = self.vop.running.take() else {
            return;
        };
        let Ok(out) = out else {
            // Failed: said, applied or previewed (the preview stays off).
            if commit {
                self.task_failed(&command_name(key.0));
            } else if let Some(d) = key.0.filter(|d| self.vop.dialog == Some(*d)) {
                self.vop.tried = Some(d);
                self.drop_vop_preview();
                self.task_failed(&command_name(key.0));
            }
            return;
        };
        if commit {
            self.vop_apply(key, out);
            return;
        }
        // A preview of other settings: dropped (the next one starts).
        let Some(d) = key.0.filter(|d| self.vop.dialog == Some(*d)) else {
            return;
        };
        self.vop.tried = Some(d);
        self.drop_vop_preview();
        match out {
            Ok(made) => {
                if !self.vop_base_holds() {
                    self.vop_lost();
                    return;
                }
                let sources = Arc::clone(&self.vop.sources);
                let Some(doc) = &mut self.doc else { return };
                doc.checkpoint(command_name(key.0));
                let count = put_made(doc, &sources, made);
                self.vop.shown = Some(Shown {
                    d,
                    doc: doc.uid(),
                    step: doc.last_step_seq(),
                    count,
                });
            }
            Err(Refusal::Nothing | Refusal::Cancelled) => {}
            Err(why) => self.vop_refused(key.0, why),
        }
    }

    /// The document changed under the command: it ends.
    fn vop_lost(&mut self) {
        self.vop.stop();
        self.vop.dialog = None;
        self.vop.shown = None;
    }

    /// Applies a command's result for good, as one history step, and
    /// says what it did.
    fn vop_apply(&mut self, key: Task, out: Result<Made<RenderedShape>, Refusal>) {
        let made = match out {
            Ok(made) if self.vop_base_holds() => made,
            Ok(_) => {
                // The document changed meanwhile: said, nothing made.
                let what = command_name(key.0);
                self.status_cannot(t!("fix18-jobs-document-changed", name = what.as_str()));
                return;
            }
            Err(Refusal::Cancelled) => return,
            Err(why) => {
                if why == Refusal::Nothing {
                    self.vop_report(key, 0);
                } else {
                    self.vop_refused(key.0, why);
                }
                return;
            }
        };
        let sources = Arc::clone(&self.vop.sources);
        let Some(doc) = &mut self.doc else { return };
        doc.checkpoint(command_name(key.0));
        let n = put_made(doc, &sources, made);
        if n == 0 {
            doc.discard_step();
        }
        self.vop_report(key, n);
    }

    fn vop_refused(&mut self, d: Option<Dialog>, why: Refusal) {
        let what = command_name(d);
        match why {
            Refusal::TooMany(count) => self.status_cannot(t!(
                "vop-status-too-many",
                what = what.as_str(),
                count = i18n::grouped(count as u64),
                max = i18n::grouped(MAX_COPIES as u64)
            )),
            Refusal::TooLarge(bytes) => {
                let size = i18n::memory(bytes);
                self.status_cannot(t!(
                    "vop-status-too-large",
                    what = what.as_str(),
                    size = size.as_str()
                ));
            }
            Refusal::TooComplex => {
                self.status_cannot(t!("vop-status-too-complex", what = what.as_str()));
            }
            Refusal::Nothing | Refusal::Cancelled => {}
        }
    }

    /// `copy`: Transform Each made copies (else it changed the shapes).
    fn vop_report(&mut self, (d, copy): Task, n: usize) {
        let what = command_name(d.filter(|d| !matches!(d, Dialog::Blend(_))));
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
            Some(Dialog::Each(..)) if !copy => {
                t!("vop-status-transformed", what = what.as_str(), count = n)
            }
            _ => t!("vop-status-done", what = what.as_str(), count = n),
        });
    }

    /// Undoes the preview, if the document shows one and it is still its
    /// last step (else it is only forgotten).
    fn drop_vop_preview(&mut self) {
        let Some(shown) = self.vop.shown.take() else {
            return;
        };
        // In its document, even if another tab is shown now.
        let doc = self
            .doc
            .iter_mut()
            .chain(self.parked.iter_mut().map(|p| &mut p.doc))
            .find(|d| d.uid() == shown.doc);
        if let Some(doc) = doc
            && doc.last_step_seq() == shown.step
        {
            doc.discard_step();
        }
    }

    /// The dialog of the open command, its preview computed on another
    /// thread once its settings stay (the latest ones win).
    pub(super) fn vector_ops_window(&mut self, ctx: &egui::Context) {
        self.poll_vop(ctx);
        let Some(mut d) = self.vop.dialog else {
            return;
        };
        let uid = self.doc.as_ref().map(Document::uid);
        if uid.is_none() || self.vop.base.map(|b| b.0) != uid {
            // Its document closed or put aside: the dialog with it.
            self.vop.stop();
            self.drop_vop_preview();
            self.vop.dialog = None;
            return;
        }
        // Blend Options only sets the options (Make makes the blend).
        let options = matches!(d, Dialog::Blend(_));
        let mut preview = self.vop.preview;
        let center = ctx.content_rect().center();
        let copy_button = matches!(d, Dialog::Each(..)).then(|| t!("vop-copy"));
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                // Room for Preview and three buttons.
                width: if copy_button.is_some() { 400.0 } else { 320.0 },
                preview: (!options).then_some(&mut preview),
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
        if preview != self.vop.preview {
            self.vop.preview = preview;
            self.vop.tried = None;
        }
        if out.cancel {
            self.vop.stop();
            self.drop_vop_preview();
            self.vop.dialog = None;
            return;
        }
        if out.ok || out.other {
            // The settings stay for the next time (not those given up on
            // Cancel).
            match d {
                Dialog::Offset(s) => self.vop.offset = s,
                Dialog::Each(e, _) => self.vop.each = e,
                Dialog::Repeat(r) => {
                    let kind = self.vop.repeat.kind;
                    self.vop.repeat = RepeatSettings { kind, ..r };
                }
                Dialog::Blend(b) => self.vop.blend = b,
            }
            self.vop.dialog = None;
            if options {
                return;
            }
            let copy = out.other;
            if !copy && let Some(shown) = self.vop.shown.take_if(|s| s.d == d) {
                // Already done: the preview stays.
                self.vop.stop();
                self.vop_report((Some(d), false), shown.count);
                return;
            }
            self.drop_vop_preview();
            let key = (Some(d), copy);
            match (&mut self.vop.running, &mut self.vop.pending) {
                // Under way, or about to be: applied once done.
                (Some(r), _) if r.key == key => r.commit = true,
                (_, Some(p)) if p.0 == key => p.1 = true,
                _ => self.vop_start(key, true),
            }
            return;
        }
        self.vop.dialog = Some(d);
        let now = ctx.input(|i| i.time);
        if self.vop.settled.is_none_or(|(s, _)| s != d) {
            self.vop.settled = Some((d, now));
        }
        if !preview || options {
            self.vop.stop();
            self.drop_vop_preview();
            return;
        }
        let shown = self.vop.shown.as_ref().is_some_and(|s| s.d == d);
        if shown || self.vop.tried == Some(d) {
            return;
        }
        // Other settings: the computation under way stops; the next starts
        // once it has, and the settings have stayed a moment.
        match (&self.vop.running, &self.vop.pending) {
            (Some(r), _) if r.key.0 == Some(d) => {}
            (_, Some(p)) if p.0.0 == Some(d) => {}
            (Some(r), _) => r.task.cancel(),
            (None, Some(_)) => self.vop.pending = None,
            (None, None) => {
                let since = self.vop.settled.map_or(now, |(_, t)| t);
                if now - since >= SETTLE {
                    self.vop_start((Some(d), false), false);
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(SETTLE - (now - since)));
                }
            }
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

    fn offset_layers(doc: &mut Document, ids: &[u64], s: &OffsetSettings) -> usize {
        run_now(doc, ids, Some(Dialog::Offset(*s)), false)
    }

    fn outline_layers(doc: &mut Document, ids: &[u64]) -> usize {
        run_now(doc, ids, None, false)
    }

    fn transform_layers(doc: &mut Document, ids: &[u64], e: &Each, seed: u64, copy: bool) -> usize {
        run_now(doc, ids, Some(Dialog::Each(*e, seed)), copy)
    }

    fn repeat_layers(doc: &mut Document, ids: &[u64], r: &RepeatSettings) -> usize {
        run_now(doc, ids, Some(Dialog::Repeat(*r)), false)
    }

    fn blend_layers(doc: &mut Document, ids: &[u64], b: &BlendSettings) -> usize {
        run_now(doc, ids, Some(Dialog::Blend(*b)), false)
    }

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

    #[test]
    fn repeats_name_their_copies_in_one_pass() {
        // heavy #6: each copy's name looked through all the layers (4 ms
        // a copy at 2000 layers), each copy inserted on its own.
        let (mut doc, ids) = doc_with(&[rect(0.0, 0.0, 2.0, 2.0)]);
        let grid = RepeatSettings {
            kind: RepeatKind::Grid,
            columns: 50,
            rows: 40,
            spacing: [1.0, 1.0],
            ..VectorOps::default().repeat
        };
        assert_eq!(repeat_layers(&mut doc, &ids, &grid), 1999);
        let names: std::collections::HashSet<&str> =
            doc.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names.len(), doc.layers.len());
        let stem = doc.layers[1].name.clone();
        assert_eq!(doc.layers[2].name, t!("doc-layer-copy-name", name = stem.as_str()));
        let last = t!("tools5-layer-copy-numbered", name = stem.as_str(), number = 1999);
        assert_eq!(doc.layers[2000].name, last);
    }

    #[test]
    fn the_layers_made_stay_within_the_memory_free_and_the_canvas() {
        // geom M3: a copy scaled 40 times rendered its whole extent (239 MB
        // for a 300 x 300 document).
        let mut doc = Document::new(RgbaImage::from_pixel(300, 300, Rgba([255; 4])), None);
        doc.add_shape_layer("S".into(), "S", rect(100.0, 100.0, 200.0, 200.0));
        let ids = vec![doc.layers[1].id];
        let e = Each {
            scale: [-4000.0, -4000.0],
            ..Default::default()
        };
        assert_eq!(transform_layers(&mut doc, &ids, &e, 1, true), 1);
        let (w, h) = doc.layers[2].image().dimensions();
        assert!(w <= 900 && h <= 900, "{w} x {h}");
        // Past the memory given: refused, with the size it would take.
        let sources = sources_of(&doc, &ids);
        let task = (Some(Dialog::Each(e, 1)), true);
        let limit = doc.shape_limit();
        match make(&sources, task, limit, 1_000_000, &Job::default()) {
            Err(Refusal::TooLarge(bytes)) => assert!(bytes > 1_000_000, "{bytes}"),
            other => panic!("{:?}", other.map(|m| m.count())),
        }
        // Cancelled: nothing.
        let job = Job::default();
        job.cancel.store(true, Ordering::Relaxed);
        assert!(matches!(make(&sources, task, limit, u64::MAX, &job), Err(Refusal::Cancelled)));
    }

    #[test]
    fn a_shape_cut_by_the_limit_shows_whole_once_moved_back() {
        let mut doc = Document::new(RgbaImage::from_pixel(100, 100, Rgba([255; 4])), None);
        // From -400 to 20: beyond the limit (-100…200) on the left.
        doc.add_shape_layer("S".into(), "S", rect(-400.0, 10.0, 20.0, 30.0));
        let l = &doc.layers[1];
        assert!(l.image().width() <= 130, "{}", l.image().width());
        // Moved by 300 px (the Move tool's way), then settled.
        let id = l.id;
        doc.layers[1].offset.0 += 300;
        doc.refresh_shapes(Some(&[id]));
        let b = bounds(&doc, 1);
        assert!((b.min.x - -100.0).abs() < 0.01 && (b.max.x - 320.0).abs() < 0.01, "{b:?}");
        let l = &doc.layers[1];
        // Now all of it within the limit, so all of it rendered.
        assert_eq!(l.offset.0, -100);
        assert!(l.image().width() >= 300, "{}", l.image().width());
    }

    #[test]
    fn shapes_cut_by_the_limit_align_by_their_whole_shape() {
        use crate::document::AlignOp;
        // geom N2: aligned by their cut pixels, and not rendered again.
        let mut doc = Document::new(RgbaImage::from_pixel(100, 100, Rgba([255; 4])), None);
        doc.add_shape_layer("A".into(), "A", rect(-400.0, 10.0, 20.0, 30.0));
        doc.add_shape_layer("B".into(), "B", rect(190.0, 10.0, 196.0, 30.0));
        // The shape's box (its stroke inside).
        let b = doc.element_bounds(1).unwrap();
        assert_eq!((b.x, b.right()), (-400, 20));
        assert!(doc.align(&[1, 2], AlignOp::Right, None));
        let a = bounds(&doc, 1);
        assert!((a.max.x - 196.0).abs() < 0.01, "{a:?}");
        // All it shows within the limit (-100…200) is rendered.
        let c = doc.layers[1].content_bounds().unwrap();
        assert_eq!((c.x, c.right()), (-100, 196));
        // Alone, to the canvas: its left edge at 0.
        assert!(doc.align(&[1], AlignOp::Left, None));
        assert_eq!(doc.element_bounds(1).unwrap().x, 0);
        assert!(bounds(&doc, 1).min.x.abs() < 0.01);
        // Centered: by its whole shape too.
        doc.layers[1].offset.0 -= 300;
        doc.refresh_shapes(None);
        doc.active = 1;
        assert!(doc.center_active());
        let b = doc.element_bounds(1).unwrap();
        assert_eq!(b.x, (100 - b.w as i64).div_euclid(2));
        let c = doc.layers[1].content_bounds().unwrap();
        assert_eq!(c.x, -100);
    }

    #[test]
    fn cut_shapes_align_by_what_they_show() {
        use crate::document::AlignOp;
        use crate::vector::{PathOp, SubPath};
        // geom m1: a part taken away far beyond the limit counted in the
        // box: aligned left, the square left the limit (nothing shown).
        let square = |x0: f32, x1: f32, op: PathOp| {
            let mut s = SubPath::polygon([pt(x0, 10.0), pt(x1, 10.0), pt(x1, 30.0), pt(x0, 30.0)]);
            s.op = op;
            s
        };
        let mut doc = Document::new(RgbaImage::from_pixel(100, 100, Rgba([255; 4])), None);
        let shape = Shape {
            path: crate::vector::Path {
                subpaths: vec![square(10.0, 30.0, PathOp::Combine), square(-500.0, -480.0, PathOp::Subtract)],
            },
            fill: Paint::Color([200, 0, 0]),
            stroke: ShapeStroke::default(),
            live: None,
        };
        doc.add_shape_layer("A".into(), "A", shape);
        let b = doc.element_bounds(1).expect("a box");
        assert_eq!((b.x, b.w), (10, 20));
        assert!(doc.align(&[1], AlignOp::Left, None));
        let c = doc.layers[1].content_bounds().expect("shown");
        assert_eq!((c.x, c.w), (0, 20));
        // Intersected with a part beyond the limit: nothing shows, nothing
        // to align.
        let filled = crate::vector::Path {
            subpaths: vec![square(10.0, 30.0, PathOp::Combine), square(-500.0, -480.0, PathOp::Intersect)],
        };
        assert!(filled.filled_bounds().is_none());
    }

    #[test]
    fn copies_count_their_paths_and_the_cells_of_their_outlines() {
        // heavy F5: a Mirror went 43 % past its budget (the copies' paths
        // and the rasterizer's cells along thousands of outlines).
        let mut doc = Document::new(RgbaImage::from_pixel(400, 400, Rgba([255; 4])), None);
        let subpaths = (0..10_000)
            .map(|k| {
                let (x, y) = ((k % 100) as f32 * 2.0, (k / 100) as f32 * 2.0);
                crate::vector::SubPath::polygon([pt(x, y), pt(x + 1.0, y), pt(x + 1.0, y + 1.0), pt(x, y + 1.0)])
            })
            .collect();
        let mut s = rect(0.0, 0.0, 1.0, 1.0);
        (s.path, s.live, s.stroke.paint) = (crate::vector::Path { subpaths }, None, Paint::None);
        doc.add_shape_layer("S".into(), "S", s);
        let sources = sources_of(&doc, &[doc.layers[1].id]);
        let mirror = RepeatSettings {
            kind: RepeatKind::Mirror,
            ..VectorOps::default().repeat
        };
        let task = (Some(Dialog::Repeat(mirror)), false);
        let made = make(&sources, task, doc.shape_limit(), u64::MAX, &Job::default());
        let copy = &made.expect("a copy").items[0].shape;
        // 40 000 px of outline, 40 000 anchors: about 2.4 MB more than the
        // 200 × 200 px coverage.
        assert!(edge_bytes(copy) >= 40_000 * 32 && path_bytes(copy) >= 40_000 * 28);
        let made = make(&sources, task, doc.shape_limit(), 2_000_000, &Job::default());
        assert!(matches!(made, Err(Refusal::TooLarge(_))));
    }

    #[test]
    fn layers_of_one_color_are_budgeted_as_covers() {
        // geom N4, code N5: each counted as RGBA (18 times too much).
        let mut doc = Document::new(RgbaImage::from_pixel(800, 800, Rgba([255; 4])), None);
        let mut square = rect(0.0, 0.0, 600.0, 600.0);
        square.stroke.paint = Paint::None;
        doc.add_shape_layer("S".into(), "S", square);
        let ids = vec![doc.layers[1].id];
        let grid = RepeatSettings {
            kind: RepeatKind::Grid,
            columns: 10,
            rows: 10,
            spacing: [1.0, 1.0],
            ..VectorOps::default().repeat
        };
        let sources = sources_of(&doc, &ids);
        let task = (Some(Dialog::Repeat(grid)), false);
        // 99 copies, about 400 x 400 px each within the limit: 63 MB as
        // RGBA, a few MB as covers.
        let made = make(&sources, task, doc.shape_limit(), 16_000_000, &Job::default());
        assert_eq!(made.map(|m| m.count()).ok(), Some(99));
    }

    #[test]
    fn outlines_are_computed_within_the_memory_given() {
        // heavy N4: up to 32 heavy shapes at once (+5 to 15 GB).
        assert_eq!(batches(&[5, 5, 5, 20, 1, 1], 10), vec![0..2, 2..3, 3..4, 4..6]);
        assert_eq!(batches(&[], 10), Vec::<std::ops::Range<usize>>::new());
        let heavy = |x: f32| {
            let anchors: Vec<crate::vector::Anchor> = (0..20_000)
                .map(|i| crate::vector::Anchor::corner(pt(x + (i % 100) as f32, (i / 100) as f32)))
                .collect();
            Source {
                id: 0,
                offset: (0, 0),
                shape: Shape {
                    path: crate::vector::Path {
                        subpaths: vec![crate::vector::SubPath::new(anchors, true)],
                    },
                    ..rect(0.0, 0.0, 1.0, 1.0)
                },
            }
        };
        let sources: Vec<Source> = (0..8).map(|k| heavy(k as f32 * 200.0)).collect();
        let each = plan_bytes(&sources[0].shape, None);
        let (now, most) = (std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0));
        let job = Job::default();
        let seen = std::sync::Mutex::new(Vec::new());
        let out = each_source(&sources, None, 2 * each, &job, |src| {
            let n = now.fetch_add(each, Ordering::SeqCst) + each;
            most.fetch_max(n, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            now.fetch_sub(each, Ordering::SeqCst);
            seen.lock().unwrap().push(job.progress.load(Ordering::Relaxed));
            Ok(Some(src.id))
        })
        .unwrap();
        assert_eq!(out.len(), 8);
        assert!(most.load(Ordering::SeqCst) <= 2 * each);
        // The progress moves while the outlines are computed.
        let seen = seen.into_inner().unwrap();
        assert!(seen.iter().any(|&p| p > 0 && p < PLAN_SHARE), "{seen:?}");
        assert_eq!(job.progress.load(Ordering::Relaxed), PLAN_SHARE);
    }
}
