//! Documents written as SVG 1.1 (File › Export › Export As SVG), with
//! the SVG Options vector apps offer: styling (presentation attributes,
//! inline style, internal CSS), images (embedded, linked or left out),
//! object IDs (layer names, minimal, unique), decimal places, minified,
//! responsive.
//!
//! Shape layers become paths, filled and stroked (width, caps, joins,
//! dashes; a stroke inside or outside the outline through a mask), their
//! path operations as a single compound path (see [`area`]); their
//! gradients as SVG gradients, a gradient along or across a stroke as an
//! image of the stroke. Groups become groups, a simple point text a
//! `<text>`, type on a path a `<textPath>` (turned with the path, as the
//! Rainbow effect), the Work Path and the saved paths unpainted paths,
//! pixel layers PNG images. What SVG can't hold is left out and listed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use base64::Engine as _;
use image::RgbaImage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::compose::gradient::GradientFill;
use crate::compose::BlendMode;
use crate::document::{Document, Fill, Layer, LayerKind};
use crate::i18n::t;
use crate::paint::gradient::Shape as Style;
use crate::text::on_path::{PathAlign, PathEffect, Placer, TextPath};
use crate::text::{CharStyle, Layout, TextAlign, TextData};
use crate::vector::path_edit::reverse;
use crate::vector::{Align, Bounds, Cap, Join, Paint, Pt, Shape, StrokeGradient, SubPath};

#[path = "export_area.rs"]
mod area;

/// How the paints and strokes are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Styling {
    /// Classes in a `<style>` element.
    #[default]
    InternalCss,
    /// A `style` attribute on each element.
    InlineStyle,
    /// `fill`, `stroke`… attributes.
    PresentationAttributes,
}

impl Styling {
    pub const ALL: [Styling; 3] = [
        Styling::PresentationAttributes,
        Styling::InlineStyle,
        Styling::InternalCss,
    ];
}

/// What becomes of the pixel layers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Images {
    /// PNG within the file.
    #[default]
    Embed,
    /// PNG files beside it.
    Link,
    /// Left out.
    None,
}

impl Images {
    pub const ALL: [Images; 3] = [Images::Embed, Images::Link, Images::None];
}

/// The `id`s of the elements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObjectIds {
    /// The layers' names (made valid and unique).
    #[default]
    LayerNames,
    /// Only where an element is referred to, as short as can be.
    Minimal,
    /// Names unlikely to clash with another file's (for pasting into
    /// web pages).
    Unique,
}

impl ObjectIds {
    pub const ALL: [ObjectIds; 3] = [ObjectIds::LayerNames, ObjectIds::Minimal, ObjectIds::Unique];
}

/// SVG Options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SvgOptions {
    pub styling: Styling,
    pub images: Images,
    pub ids: ObjectIds,
    /// Decimal places of the coordinates, 1 to 7.
    pub decimals: u8,
    /// No line breaks nor indentation.
    pub minify: bool,
    /// No width and height: the drawing fills where it is placed.
    pub responsive: bool,
    /// The Work Path and the saved paths, as unpainted paths.
    pub paths: bool,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self {
            styling: Styling::InternalCss,
            images: Images::Embed,
            ids: ObjectIds::LayerNames,
            decimals: 2,
            minify: false,
            responsive: true,
            paths: true,
        }
    }
}

/// Decimal places offered.
pub const DECIMALS: std::ops::RangeInclusive<u8> = 1..=7;

/// An SVG file made: its text, the PNG files it links to (name beside
/// it, bytes), what it could not hold.
pub struct Exported {
    pub svg: String,
    pub linked: Vec<(String, Vec<u8>)>,
    pub notes: Vec<String>,
}

/// What an export needs besides the document, and how it is followed.
#[derive(Default)]
pub struct Job {
    /// The layouts of the type on a path, by layer id (the text engine's).
    pub layouts: HashMap<u64, Arc<Layout>>,
    /// Stops the export.
    pub cancel: Arc<AtomicBool>,
    /// Done, in thousandths.
    pub progress: Arc<AtomicU32>,
}

impl Job {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// `doc` as SVG; `stem`: the file's name without extension (its linked
/// images are named after it). Type on a path without its layout is
/// written as an image.
#[cfg(test)]
pub fn export(doc: &Document, options: &SvgOptions, stem: &str) -> Exported {
    let job = Job::default();
    export_with(doc, options, stem, &job).unwrap_or_else(|| unreachable!("not cancelled"))
}

/// Shape areas computed at once, at most: each holds its outlines and
/// their overlays (tens of MB for a large trace).
const AREA_THREADS: usize = 8;

/// The shape layers' areas, computed side by side, by index.
fn fills(
    shapes: Vec<(usize, (i64, i64), &Shape)>,
    job: &Job,
    done: &AtomicU32,
    total: u32,
    decimals: u8,
) -> HashMap<usize, Area> {
    let one = |(i, offset, s): (usize, (i64, i64), &Shape)| {
        if job.cancelled() {
            return None;
        }
        let parts = parts(s);
        let d = Pt {
            x: offset.0 as f32,
            y: offset.1 as f32,
        };
        let fill = area_of(area::fill(&parts, &job.cancel)?, &parts, d, decimals);
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        job.progress.store(n * 1000 / total.max(1), Ordering::Relaxed);
        Some((i, fill))
    };
    // At most AREA_THREADS lanes, each taking the next shape, on the pool
    // this runs on (the app's background pool): no thread started.
    let lanes = rayon::current_num_threads().min(AREA_THREADS).min(shapes.len());
    if lanes <= 1 {
        return shapes.into_iter().filter_map(&one).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    (0..lanes)
        .into_par_iter()
        .flat_map_iter(|_| {
            std::iter::from_fn(|| {
                let i = next.fetch_add(1, Ordering::Relaxed);
                Some(*shapes.get(i)?)
            })
            .filter_map(&one)
            .collect::<Vec<_>>()
        })
        .collect()
}

/// `doc` as SVG, followed by `job`: `None` if cancelled.
pub fn export_with(doc: &Document, options: &SvgOptions, stem: &str, job: &Job) -> Option<Exported> {
    let shapes: Vec<(usize, (i64, i64), &Shape)> = (doc.layers.iter().enumerate())
        .filter(|(_, l)| l.visible)
        .filter_map(|(i, l)| Some((i, l.offset, l.shape.as_deref()?)))
        .filter(|(_, _, s)| needs_area(s))
        .collect();
    // Units of work: each shape's area, then each layer written.
    let areas = shapes.len();
    let total = (areas + doc.layers.len()) as u32;
    let done = AtomicU32::new(0);
    let fills = fills(shapes, job, &done, total, options.decimals);
    if job.cancelled() {
        return None;
    }
    done.store(areas as u32, Ordering::Relaxed);
    let mut w = Writer {
        o: options.clone(),
        stem: stem.to_owned(),
        defs: Vec::new(),
        used: HashSet::new(),
        counts: BTreeMap::new(),
        next: 0,
        linked: Vec::new(),
        notes: Notes::default(),
        fills,
        job,
        done,
        total,
    };
    let (cw, ch) = (doc.width(), doc.height());
    let mut body = w.range(doc, 0, doc.layers.len(), 0);
    if job.cancelled() {
        return None;
    }
    if options.paths {
        body.extend(w.paths(doc));
    }
    let mut root = El::new("svg");
    root.attr("xmlns", "http://www.w3.org/2000/svg");
    if w.defs.iter().any(El::uses_href) || body.iter().any(El::uses_href) {
        root.attr("xmlns:xlink", "http://www.w3.org/1999/xlink");
    }
    root.attr("version", "1.1");
    root.attr("viewBox", &format!("0 0 {cw} {ch}"));
    if !options.responsive {
        root.attr("width", &format!("{cw}px"));
        root.attr("height", &format!("{ch}px"));
    }
    let mut defs = std::mem::take(&mut w.defs);
    // Internal CSS: the styles as classes, in order of appearance.
    if options.styling == Styling::InternalCss {
        let mut classes: Vec<String> = Vec::new();
        for el in defs.iter_mut().chain(body.iter_mut()) {
            el.classify(&mut classes);
        }
        if !classes.is_empty() {
            let mut css = String::new();
            let sep = if options.minify { "" } else { "\n" };
            for (i, s) in classes.iter().enumerate() {
                let _ = write!(css, "{sep}.cls-{}{{{s}}}", i + 1);
            }
            if !options.minify {
                css.push('\n');
            }
            let mut style = El::new("style");
            style.text = Some(css);
            defs.insert(0, style);
        }
    }
    if !defs.is_empty() {
        let mut d = El::new("defs");
        d.children = defs;
        root.children.push(d);
    }
    root.children.extend(body);
    let mut svg = String::with_capacity(root.size() + 64);
    svg.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    if !options.minify {
        svg.push('\n');
    }
    root.write(&mut svg, options, 0);
    job.progress.store(1000, Ordering::Relaxed);
    if !options.minify {
        svg.push('\n');
    }
    Some(Exported {
        svg,
        linked: w.linked,
        notes: w.notes.into_strings(),
    })
}

/// A path of the area, unpainted.
fn area_path(area: Area) -> El {
    let mut el = El::new("path");
    el.attrs.push(("d", area.d));
    if area.evenodd {
        el.style("fill-rule", "evenodd");
    }
    el
}

/// Whether the shape's area is drawn: filled, or stroked inside or
/// outside.
fn needs_area(s: &Shape) -> bool {
    !s.fill.is_none() || (s.stroke.drawn() && s.stroke.align != Align::Center)
}

/// A shape's components that can show (two anchors or more).
fn parts(shape: &Shape) -> Vec<SubPath> {
    (shape.path.subpaths.iter())
        .filter(|s| s.anchors.len() >= 2)
        .cloned()
        .collect()
}

/// What the file could not hold, by layer names.
#[derive(Default)]
struct Notes {
    text: Vec<String>,
    styles: Vec<String>,
    masks: Vec<String>,
    blend: Vec<String>,
    adjustments: Vec<String>,
    patterns: Vec<String>,
    gradients: Vec<String>,
    stroke_gradients: Vec<String>,
}

impl Notes {
    fn into_strings(self) -> Vec<String> {
        let names = |v: &[String]| {
            let mut seen: Vec<&String> = Vec::new();
            for n in v {
                if !seen.contains(&n) {
                    seen.push(n);
                }
            }
            // At most three, like the other files' notes.
            const SHOWN: usize = 3;
            let quoted: Vec<String> = (seen.iter().take(SHOWN))
                .map(|n| t!("files3-quoted-name", name = n.as_str()))
                .collect();
            let mut s = quoted.join(", ");
            if seen.len() > SHOWN {
                s.push('…');
            }
            s
        };
        let notes = [
            (&self.text, t!("svg-note-text", names = names(&self.text))),
            (&self.styles, t!("svg-note-styles", names = names(&self.styles))),
            (&self.masks, t!("svg-note-masks", names = names(&self.masks))),
            (&self.blend, t!("svg-note-blend", names = names(&self.blend))),
            (&self.adjustments, t!("svg-note-adjustments", names = names(&self.adjustments))),
            (&self.patterns, t!("svg-note-patterns", names = names(&self.patterns))),
            (&self.gradients, t!("svg-note-gradients", names = names(&self.gradients))),
            (
                &self.stroke_gradients,
                t!("svg-note-stroke-gradients", names = names(&self.stroke_gradients)),
            ),
        ];
        notes
            .into_iter()
            .filter(|(v, _)| !v.is_empty())
            .map(|(_, note)| note)
            .collect()
    }
}

/// An element being written.
#[derive(Clone, Debug, Default)]
struct El {
    name: &'static str,
    attrs: Vec<(&'static str, String)>,
    /// Paint and stroke properties: attributes, inline style or a class.
    style: Vec<(&'static str, String)>,
    children: Vec<El>,
    text: Option<String>,
}

impl El {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }

    fn attr(&mut self, key: &'static str, value: &str) -> &mut Self {
        self.attrs.push((key, value.to_owned()));
        self
    }

    fn style(&mut self, key: &'static str, value: &str) -> &mut Self {
        self.style.push((key, value.to_owned()));
        self
    }

    fn with(mut self, children: Vec<El>) -> Self {
        self.children = children;
        self
    }

    /// About the length of the element written (to reserve it once).
    fn size(&self) -> usize {
        let own = |v: &[(&str, String)]| v.iter().map(|(k, v)| k.len() + v.len() + 4).sum::<usize>();
        let text = self.text.as_ref().map_or(0, String::len);
        let children: usize = self.children.iter().map(El::size).sum();
        2 * self.name.len() + own(&self.attrs) + own(&self.style) + text + 16 + children
    }

    fn uses_href(&self) -> bool {
        self.attrs.iter().any(|(k, _)| *k == "xlink:href") || self.children.iter().any(El::uses_href)
    }

    /// Its style (and its children's) as a class of `classes`.
    fn classify(&mut self, classes: &mut Vec<String>) {
        if !self.style.is_empty() && self.name != "style" {
            let css: String = self.style.iter().map(|(k, v)| format!("{k}:{v};")).collect();
            let i = match classes.iter().position(|c| *c == css) {
                Some(i) => i,
                None => {
                    classes.push(css);
                    classes.len() - 1
                }
            };
            self.style.clear();
            self.attrs.push(("class", format!("cls-{}", i + 1)));
        }
        for c in &mut self.children {
            c.classify(classes);
        }
    }

    fn write(&self, out: &mut String, o: &SvgOptions, depth: usize) {
        let indent = |out: &mut String, depth: usize| {
            if !o.minify {
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
        };
        indent(out, depth);
        out.push('<');
        out.push_str(self.name);
        let attr = |out: &mut String, k: &str, v: &str| {
            let _ = write!(out, " {k}=\"");
            escape_into(out, v);
            out.push('"');
        };
        for (k, v) in &self.attrs {
            attr(out, k, v);
        }
        if !self.style.is_empty() {
            match o.styling {
                Styling::PresentationAttributes => {
                    for (k, v) in &self.style {
                        attr(out, k, v);
                    }
                }
                _ => {
                    let css: Vec<String> = self.style.iter().map(|(k, v)| format!("{k}:{v}")).collect();
                    attr(out, "style", &css.join(";"));
                }
            }
        }
        let newline = if o.minify { "" } else { "\n" };
        match (&self.text, self.children.is_empty()) {
            (Some(text), _) => {
                // Text content as it is (no indentation inside).
                out.push('>');
                escape_into(out, text);
                let _ = write!(out, "</{}>", self.name);
            }
            (None, true) => out.push_str("/>"),
            (None, false) => {
                out.push('>');
                // Text elements stay on one line: spaces would show.
                let inline = self.name == "text";
                for c in &self.children {
                    if !inline {
                        out.push_str(newline);
                    }
                    c.write(out, &SvgOptions { minify: o.minify || inline, ..o.clone() }, depth + 1);
                }
                if !inline {
                    out.push_str(newline);
                    indent(out, depth);
                }
                let _ = write!(out, "</{}>", self.name);
            }
        }
    }
}

/// `s` escaped at the end of `out`.
fn escape_into(out: &mut String, s: &str) {
    // Path data and numbers: nothing to escape.
    if !s.bytes().any(|b| matches!(b, b'&' | b'<' | b'>' | b'"') || b < 0x20) {
        out.push_str(s);
        return;
    }
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Characters XML 1.0 forbids.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
}

/// `v` with at most `decimals` places, without trailing zeros.
pub fn number(v: f64, decimals: u8) -> String {
    let mut s = String::new();
    push_number(&mut s, v, decimals);
    s
}

/// [`number`] written at the end of `out` (millions of them in a large
/// path: no allocation).
fn push_number(out: &mut String, v: f64, decimals: u8) {
    let places = u32::from(decimals.clamp(*DECIMALS.start(), *DECIMALS.end()));
    let scale = 10i64.pow(places);
    let r = (v * scale as f64).round();
    // Beyond what the coordinates reach: nothing to write.
    if !(r.is_finite() && r.abs() < 9.0e15) || r == 0.0 {
        out.push('0');
        return;
    }
    let n = r as i64;
    if n < 0 {
        out.push('-');
    }
    let n = n.unsigned_abs();
    let scale = scale.unsigned_abs();
    let (whole, mut fraction) = (n / scale, n % scale);
    let _ = write!(out, "{whole}");
    if fraction != 0 {
        let mut width = places as usize;
        while fraction % 10 == 0 {
            fraction /= 10;
            width -= 1;
        }
        let _ = write!(out, ".{fraction:0width$}");
    }
}

/// The `d` of `subpaths` moved by `d`, with `decimals` places.
fn path_data(subpaths: &[SubPath], d: Pt, decimals: u8) -> String {
    let mut out = String::new();
    let pt = |out: &mut String, p: Pt| {
        push_number(out, f64::from(p.x + d.x), decimals);
        out.push(' ');
        push_number(out, f64::from(p.y + d.y), decimals);
    };
    for s in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push('M');
        pt(&mut out, s.anchors[0].p);
        let n = s.segment_count();
        for (k, [p0, c1, c2, p3]) in s.segments().enumerate() {
            // A straight way back to the start: the close draws it.
            if s.closed && k + 1 == n && c1 == p0 && c2 == p3 {
                break;
            }
            if c1 == p0 && c2 == p3 {
                out.push_str(" L");
                pt(&mut out, p3);
            } else {
                out.push_str(" C");
                pt(&mut out, c1);
                out.push(' ');
                pt(&mut out, c2);
                out.push(' ');
                pt(&mut out, p3);
            }
        }
        if s.closed {
            out.push_str(" Z");
        }
    }
    out
}

/// The area of a shape's components `parts` (moved by `d`) as `fill`
/// says.
fn area_of(fill: area::Fill, parts: &[SubPath], d: Pt, decimals: u8) -> Area {
    match fill {
        area::Fill::Parts(turned) => {
            let oriented: Vec<SubPath> = (parts.iter().zip(turned))
                .map(|(s, t)| {
                    let mut s = s.clone();
                    if t {
                        reverse(&mut s);
                    }
                    s
                })
                .collect();
            Area {
                d: path_data(&oriented, d, decimals),
                evenodd: false,
            }
        }
        area::Fill::Contours(contours) => Area {
            d: path_data(&contours, d, decimals),
            evenodd: true,
        },
    }
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Mask colors, written as [`hex`] writes them (one class each).
const WHITE: &str = "#ffffff";
const BLACK: &str = "#000000";

/// The fill area of a shape as SVG holds it: one compound path.
#[derive(Clone)]
struct Area {
    d: String,
    evenodd: bool,
}

struct Writer<'a> {
    o: SvgOptions,
    stem: String,
    defs: Vec<El>,
    /// Ids given.
    used: HashSet<String>,
    /// Ids given by kind (`linear-gradient-2`…).
    counts: BTreeMap<&'static str, usize>,
    /// Minimal ids given.
    next: usize,
    linked: Vec<(String, Vec<u8>)>,
    notes: Notes,
    /// The shape layers' areas, by index.
    fills: HashMap<usize, Area>,
    job: &'a Job,
    /// Units of work done, of `total`.
    done: AtomicU32,
    total: u32,
}

impl Writer<'_> {
    fn num(&self, v: f32) -> String {
        number(f64::from(v), self.o.decimals)
    }

    /// An id for something referred to (a gradient, a mask…).
    fn def_id(&mut self, kind: &'static str) -> String {
        loop {
            let id = match self.o.ids {
                ObjectIds::Minimal => {
                    let id = minimal(self.next);
                    self.next += 1;
                    id
                }
                _ => {
                    let n = self.counts.entry(kind).or_insert(0);
                    *n += 1;
                    if *n == 1 { kind.to_owned() } else { format!("{kind}-{n}") }
                }
            };
            if self.used.insert(id.clone()) {
                return id;
            }
        }
    }

    /// An id for a layer's element, if the option gives one.
    fn object_id(&mut self, name: &str, uid: u64) -> Option<String> {
        let base = match self.o.ids {
            ObjectIds::Minimal => return None,
            ObjectIds::LayerNames => valid_id(name),
            ObjectIds::Unique => {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                std::hash::Hash::hash(&(name, uid, &self.stem), &mut h);
                format!("a{:016x}", std::hash::Hasher::finish(&h))
            }
        };
        let mut id = base.clone();
        let mut n = 1;
        while !self.used.insert(id.clone()) {
            n += 1;
            id = format!("{base}-{n}");
        }
        Some(id)
    }

    /// The layers `lo..hi` at `depth`, bottom first (paint order).
    fn range(&mut self, doc: &Document, lo: usize, hi: usize, depth: u32) -> Vec<El> {
        let mut out = Vec::new();
        let mut i = hi;
        while i > lo && !self.job.cancelled() {
            i -= 1;
            let layer = &doc.layers[i];
            let span = doc.block(i);
            if layer.depth == depth
                && layer.visible
                && let Some(el) = self.layer(doc, i, span.start)
            {
                out.push(el);
            }
            i = span.start.max(lo);
        }
        out.reverse();
        out
    }

    /// Layer `i` (a group holding the layers from `first`), if it shows
    /// anything SVG holds.
    fn layer(&mut self, doc: &Document, i: usize, first: usize) -> Option<El> {
        let layer = &doc.layers[i];
        let n = self.done.fetch_add(1, Ordering::Relaxed) + 1;
        (self.job.progress).store(n * 1000 / self.total.max(1), Ordering::Relaxed);
        let name = layer.name.clone();
        if layer.effects.any() {
            self.notes.styles.push(name.clone());
        }
        if layer.mask.is_some() || layer.clipped {
            self.notes.masks.push(name.clone());
        }
        if !matches!(layer.blend, BlendMode::Normal | BlendMode::PassThrough) {
            self.notes.blend.push(name.clone());
        }
        let mut els = match &layer.kind {
            LayerKind::Group { .. } => {
                let children = self.range(doc, first, i, layer.depth + 1);
                if children.is_empty() {
                    return None;
                }
                vec![El::new("g").with(children)]
            }
            LayerKind::Adjustment(_) => {
                self.notes.adjustments.push(name);
                return None;
            }
            LayerKind::Fill(fill) => self.fill_layer(doc, layer, fill)?,
            LayerKind::Pixels => match (&layer.shape, &layer.text) {
                (Some(shape), _) => {
                    let fill = self.fills.remove(&i);
                    self.shape(shape, layer, fill)
                }
                (None, Some(text)) => match self.text(text, layer) {
                    Some(el) => vec![el],
                    None => {
                        self.notes.text.push(name);
                        self.image(&layer.flat_image(), layer.offset).into_iter().collect()
                    }
                },
                (None, None) => self.image(&layer.flat_image(), layer.offset).into_iter().collect(),
            },
        };
        if els.is_empty() {
            return None;
        }
        let opacity = layer.opacity * layer.fill;
        let mut el = if els.len() == 1 {
            els.pop()?
        } else {
            El::new("g").with(els)
        };
        if let Some(id) = self.object_id(&layer.name, layer.id) {
            el.attrs.insert(0, ("id", id));
        }
        if opacity < 1.0 {
            let v = number(f64::from(opacity.max(0.0)), 3);
            el.style("opacity", &v);
        }
        Some(el)
    }

    /// A fill layer over the canvas.
    fn fill_layer(&mut self, doc: &Document, layer: &Layer, fill: &Fill) -> Option<Vec<El>> {
        let (w, h) = (doc.width() as f32, doc.height() as f32);
        let paint = match fill {
            Fill::Solid(c) => hex(*c),
            Fill::Gradient(g) => {
                let b = Bounds::of(Pt { x: 0.0, y: 0.0 }, Pt { x: w, y: h });
                self.gradient(g, b, &layer.name)
            }
            Fill::Pattern(_) => {
                self.notes.patterns.push(layer.name.clone());
                return None;
            }
        };
        let mut rect = El::new("rect");
        rect.attr("width", &self.num(w)).attr("height", &self.num(h));
        rect.style("fill", &paint);
        Some(vec![rect])
    }

    /// A paint as a `fill` or `stroke` value; `b`: the box a gradient
    /// spans (canvas coordinates).
    fn paint(&mut self, p: &Paint, b: Bounds, name: &str) -> String {
        match p {
            Paint::None => "none".into(),
            Paint::Color(c) => hex(*c),
            Paint::Gradient(g) => self.gradient(g, b, name),
        }
    }

    /// A gradient laid over the box `b`, as defined: its reference.
    fn gradient(&mut self, g: &GradientFill, b: Bounds, name: &str) -> String {
        let (x, y, w, h) = (b.min.x, b.min.y, b.width(), b.height());
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let (s, c) = g.angle.to_radians().sin_cos();
        let (dx, dy) = (c, -s);
        let half = ((w * c).abs() + (h * s).abs()) / 2.0;
        let half = (half * g.scale.max(0.01)).max(0.5);
        // Where to sample the gradient: its stops, and between the ones
        // whose midpoint isn't halfway (SVG mixes linearly).
        let mut ts: Vec<f32> = vec![0.0, 1.0];
        let colors = g.gradient.colors.iter().map(|s| (s.location, s.midpoint));
        let opacities = g.gradient.opacities.iter().map(|s| (s.location, s.midpoint));
        for stops in [colors.collect::<Vec<_>>(), opacities.collect()] {
            let mut stops = stops;
            stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (k, &(t, mid)) in stops.iter().enumerate() {
                ts.push(t);
                if let Some(&(next, _)) = stops.get(k + 1)
                    && (mid - 0.5).abs() > 0.01
                {
                    for j in 1..16 {
                        ts.push(t + (next - t) * j as f32 / 16.0);
                    }
                }
            }
        }
        for t in &mut ts {
            *t = t.clamp(0.0, 1.0);
        }
        ts.retain(|t| t.is_finite());
        ts.sort_by(f32::total_cmp);
        ts.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        const N: usize = 1024;
        let ramp = g.gradient.ramp(N + 1);
        let color = |t: f32| {
            let t = if g.reverse { 1.0 - t } else { t };
            ramp[(t.clamp(0.0, 1.0) * N as f32).round() as usize]
        };
        // Offsets along the SVG gradient, with the position each shows.
        let pairs: Vec<(f32, f32)> = match g.style {
            Style::Reflected => {
                let mut p: Vec<(f32, f32)> = ts.iter().map(|&t| ((1.0 - t) / 2.0, t)).collect();
                p.extend(ts.iter().map(|&t| ((1.0 + t) / 2.0, t)));
                p.sort_by(|a, b| a.0.total_cmp(&b.0));
                p.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-5);
                p
            }
            _ => ts.iter().map(|&t| (t, t)).collect(),
        };
        if matches!(g.style, Style::Angle | Style::Diamond) {
            self.notes.gradients.push(name.to_owned());
        }
        let radial = matches!(g.style, Style::Radial | Style::Diamond);
        let kind = if radial { "radial-gradient" } else { "linear-gradient" };
        let id = self.def_id(kind);
        let mut el = El::new(if radial { "radialGradient" } else { "linearGradient" });
        el.attr("id", &id);
        if radial {
            el.attr("cx", &self.num(cx))
                .attr("cy", &self.num(cy))
                .attr("r", &self.num(half));
        } else {
            el.attr("x1", &self.num(cx - dx * half))
                .attr("y1", &self.num(cy - dy * half))
                .attr("x2", &self.num(cx + dx * half))
                .attr("y2", &self.num(cy + dy * half));
        }
        el.attr("gradientUnits", "userSpaceOnUse");
        for (offset, t) in pairs {
            let [r, g, b, a] = color(t);
            let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let mut stop = El::new("stop");
            stop.attr("offset", &number(f64::from(offset), 4));
            stop.style("stop-color", &hex([q(r), q(g), q(b)]));
            if a < 1.0 {
                stop.style("stop-opacity", &number(f64::from(a.max(0.0)), 3));
            }
            el.children.push(stop);
        }
        self.defs.push(el);
        format!("url(#{id})")
    }

    /// The `d` of `subpaths` moved by `d`.
    fn d(&self, subpaths: &[SubPath], d: Pt) -> String {
        path_data(subpaths, d, self.o.decimals)
    }

    /// A shape layer's elements: its fill, then its stroke; `area`: its
    /// area, if computed already.
    fn shape(&mut self, shape: &Shape, layer: &Layer, area: Option<Area>) -> Vec<El> {
        let d = Pt {
            x: layer.offset.0 as f32,
            y: layer.offset.1 as f32,
        };
        let parts = parts(shape);
        let bounds = (parts.iter().filter_map(SubPath::bounds)).reduce(|a, b| a.add(b.min).add(b.max));
        let Some(b) = bounds else {
            return Vec::new();
        };
        let b = Bounds::of(b.min + d, b.max + d);
        let stroke = &shape.stroke;
        let stroked = stroke.drawn();
        let need_area = needs_area(shape);
        if !need_area && !stroked {
            return Vec::new();
        }
        // The box masks cover: what the shape shows, with room for joins.
        let room = if stroked { stroke.width * 2.0 * 4.0 + 2.0 } else { 2.0 };
        let cover = Bounds::of(b.min, b.max).expand(room);
        // Computed beforehand (see `fills`), else here.
        let area = match area {
            Some(a) => Some(a),
            None if need_area => {
                // Cancelled.
                let Some(fill) = area::fill(&parts, &self.job.cancel) else {
                    return Vec::new();
                };
                Some(area_of(fill, &parts, d, self.o.decimals))
            }
            None => None,
        };
        // A gradient along or across the stroke: SVG has none, the stroke
        // as an image.
        let as_image = stroked
            && stroke.gradient != StrokeGradient::Within
            && matches!(stroke.paint, Paint::Gradient(_));
        let mask = match (&area, stroke.align) {
            (_, Align::Center) | (None, _) => None,
            _ if !stroked || as_image => None,
            (Some(area), Align::Inside) => Some(self.area_mask(area, cover)),
            (Some(area), Align::Outside) => Some(self.outside_mask(area, cover)),
        };
        let outline = (stroked && !as_image).then(|| self.d(&parts, d));
        // One element when the fill's path is the outline as it is.
        let same = matches!((&area, &outline), (Some(a), Some(o)) if a.d == *o && !a.evenodd);
        let mut els = Vec::new();
        let mut fill_el = None;
        if !shape.fill.is_none()
            && let Some(area) = area
        {
            let paint = self.paint(&shape.fill, b, &layer.name);
            let mut el = area_path(area);
            el.style("fill", &paint);
            fill_el = Some(el);
        }
        if as_image {
            els.extend(fill_el);
            let alone = Shape {
                fill: Paint::None,
                ..shape.clone()
            };
            let (w, h) = layer.size();
            let image = alone.render(crate::document::PixelRect { x: 0, y: 0, w, h });
            self.notes.stroke_gradients.push(layer.name.clone());
            els.extend(self.image(&image, layer.offset));
            return els;
        }
        if let Some(outline) = outline {
            let paint = self.paint(&stroke.paint, b, &layer.name);
            let k = if stroke.align == Align::Center { 1.0 } else { 2.0 };
            let mut el = match (same && mask.is_none(), fill_el.take()) {
                (true, Some(el)) => el,
                (_, f) => {
                    els.extend(f);
                    let mut el = El::new("path");
                    el.attrs.push(("d", outline));
                    el.style("fill", "none");
                    el
                }
            };
            el.style("stroke", &paint);
            el.style("stroke-width", &self.num(stroke.width * k));
            match stroke.cap {
                Cap::Butt => {}
                Cap::Round => {
                    el.style("stroke-linecap", "round");
                }
                Cap::Square => {
                    el.style("stroke-linecap", "square");
                }
            }
            match stroke.join {
                Join::Miter => {}
                Join::Round => {
                    el.style("stroke-linejoin", "round");
                }
                Join::Bevel => {
                    el.style("stroke-linejoin", "bevel");
                }
            }
            if let Some([dash, gap]) = stroke.dash.filter(|[d, g]| d + g > 0.01) {
                let (a, b) = (self.num(dash * stroke.width), self.num(gap * stroke.width));
                el.style("stroke-dasharray", &format!("{a} {b}"));
            }
            if let Some(m) = mask {
                el.attr("mask", &format!("url(#{m})"));
            }
            els.push(el);
        } else {
            els.extend(fill_el);
        }
        els
    }


    fn rect(&self, b: Bounds) -> El {
        let mut el = El::new("rect");
        el.attr("x", &self.num(b.min.x))
            .attr("y", &self.num(b.min.y))
            .attr("width", &self.num(b.width()))
            .attr("height", &self.num(b.height()));
        el
    }

    /// A `<mask>` over `cover`, holding `children`: its id.
    fn mask(&mut self, cover: Bounds, children: Vec<El>) -> String {
        let id = self.def_id("mask");
        let mut el = El::new("mask");
        el.attr("id", &id)
            .attr("x", &self.num(cover.min.x))
            .attr("y", &self.num(cover.min.y))
            .attr("width", &self.num(cover.width()))
            .attr("height", &self.num(cover.height()))
            .attr("maskUnits", "userSpaceOnUse");
        el.children = children;
        self.defs.push(el);
        id
    }

    /// A mask showing the area.
    fn area_mask(&mut self, area: &Area, cover: Bounds) -> String {
        let mut el = area_path(area.clone());
        el.style("fill", WHITE);
        self.mask(cover, vec![el])
    }

    /// A mask showing all but the area.
    fn outside_mask(&mut self, area: &Area, cover: Bounds) -> String {
        let mut all = self.rect(cover);
        all.style("fill", WHITE);
        let mut hole = area_path(area.clone());
        hole.style("fill", BLACK);
        self.mask(cover, vec![all, hole])
    }

    /// A simple point text as `<text>`, one `<tspan>` per line, or along
    /// its path in a `<textPath>`; `None` if its layout needs what SVG 1.1
    /// lacks.
    fn text(&mut self, text: &TextData, layer: &Layer) -> Option<El> {
        if text.frame.is_some() || text.text.is_empty() {
            return None;
        }
        let first = &text.runs.first()?.style;
        let same = |p: &crate::text::ParagraphStyle| {
            p.align == text.paragraphs[0].align
                && p.indent_left == 0.0
                && p.indent_right == 0.0
                && p.indent_first == 0.0
                && p.space_before == 0.0
                && p.space_after == 0.0
        };
        if text.paragraphs.is_empty() || !text.paragraphs.iter().all(same) {
            return None;
        }
        // One style for all, but for its color and weight.
        let simple = text.runs.iter().all(|r| {
            let s = &r.style;
            s.family == first.family
                && s.size == first.size
                && s.leading == first.leading
                && s.italic == first.italic
                && s.stretch == first.stretch
                && s.tracking == 0.0
                && s.horizontal_scale == 1.0
                && s.vertical_scale == 1.0
                && s.baseline_shift == 0.0
                && !s.faux_bold
                && !s.faux_italic
                && !s.all_caps
                && !s.small_caps
        });
        if !simple {
            return None;
        }
        let on_path = match &text.path {
            Some(tp) => Some(self.on_path(text, tp, layer)?),
            None => None,
        };
        let anchor = match text.paragraphs[0].align {
            TextAlign::Left | TextAlign::Justify => None,
            TextAlign::Center => Some("middle"),
            TextAlign::Right => Some("end"),
        };
        let [a, b, c, dd] = text.transform;
        let (ox, oy) = (
            layer.offset.0 as f32 + text.anchor.0,
            layer.offset.1 as f32 + text.anchor.1,
        );
        let mut el = El::new("text");
        if text.transform == crate::text::IDENTITY {
            el.attr("transform", &format!("translate({} {})", self.num(ox), self.num(oy)));
        } else {
            let m = [a, c, b, dd, ox, oy].map(|v| self.num(v));
            el.attr("transform", &format!("matrix({})", m.join(" ")));
        }
        let family = if first.family.is_empty() {
            "sans-serif".to_owned()
        } else {
            format!("'{}'", first.family.replace('\'', ""))
        };
        el.style("font-family", &family);
        el.style("font-size", &self.num(first.size));
        // The type layers keep a variable font's optical size as it is.
        el.style("font-optical-sizing", "none");
        if first.italic {
            el.style("font-style", "italic");
        }
        if first.stretch != 5 {
            let s = [
                "ultra-condensed",
                "extra-condensed",
                "condensed",
                "semi-condensed",
                "normal",
                "semi-expanded",
                "expanded",
                "extra-expanded",
                "ultra-expanded",
            ];
            el.style("font-stretch", s[usize::from(first.stretch.clamp(1, 9)) - 1]);
        }
        if let Some(anchor) = anchor {
            el.style("text-anchor", anchor);
        }
        // The runs' styles that differ, by byte ranges.
        let mut runs: Vec<(std::ops::Range<usize>, &CharStyle)> = Vec::new();
        let mut at = 0;
        for r in &text.runs {
            runs.push((at..at + r.len, &r.style));
            at += r.len;
        }
        // Shared by every run: on the text itself.
        let base = run_style(first);
        let shared: Vec<(&'static str, String)> = base
            .iter()
            .filter(|p| runs.iter().all(|(_, s)| run_style(s).contains(p)))
            .cloned()
            .collect();
        el.style.extend(shared.iter().cloned());
        // The text of `start..end` into `span`: as it is, or in pieces
        // styled as they differ.
        let fill = |span: &mut El, start: usize, end: usize| {
            let pieces: Vec<El> = runs
                .iter()
                .filter_map(|(r, s)| {
                    let (a, b) = (r.start.max(start), r.end.min(end));
                    (a < b).then(|| {
                        let mut piece = El::new("tspan");
                        piece.style = run_style(s).into_iter().filter(|p| !shared.contains(p)).collect();
                        piece.text = Some(text.text[a..b].to_owned());
                        piece
                    })
                })
                .collect();
            match &pieces[..] {
                [one] if one.style.is_empty() => span.text = one.text.clone(),
                _ => span.children = pieces,
            }
            if span.text.is_none() && span.children.is_empty() {
                span.text = Some(String::new());
            }
        };
        if let Some((id, offset, shift)) = on_path {
            let mut span = El::new("textPath");
            span.attr("xlink:href", &format!("#{id}"));
            span.attr("startOffset", &self.num(offset));
            if shift != 0.0 {
                // Up from the path, where the line goes down.
                span.style("baseline-shift", &self.num(-shift));
            }
            fill(&mut span, 0, text.text.len());
            el.children.push(span);
            return Some(el);
        }
        let line = first.line_height();
        let mut start = 0;
        for (n, line_text) in text.text.split('\n').enumerate() {
            let end = start + line_text.len();
            let mut tspan = El::new("tspan");
            tspan.attr("x", "0");
            tspan.attr("y", &self.num(line * n as f32));
            fill(&mut tspan, start, end);
            el.children.push(tspan);
            start = end + 1;
        }
        Some(el)
    }

    /// Type on a path as SVG lays it (glyphs turned with the path by
    /// their middle, the Rainbow effect): the path's id (defined, in the
    /// text's coordinates, the other way when flipped), the start offset
    /// along it and the line's shift down from it. `None` when SVG would
    /// show it otherwise: another effect, more than a line, glyphs past
    /// the start or the end (hidden here, shown by SVG), no layout.
    fn on_path(&mut self, text: &TextData, tp: &TextPath, layer: &Layer) -> Option<(String, f32, f32)> {
        if tp.effect != PathEffect::Rainbow || text.text.contains('\n') {
            return None;
        }
        let layout = self.job.layouts.get(&layer.id)?;
        let [line] = &layout.lines[..] else {
            return None;
        };
        let placer = Placer::of(text, layout)?;
        let (lo, hi) = placer.span();
        let origin = match text.paragraphs.first().map_or(TextAlign::Left, |p| p.align) {
            TextAlign::Left | TextAlign::Justify => lo,
            TextAlign::Center => (lo + hi) / 2.0,
            TextAlign::Right => hi,
        };
        const SLACK: f32 = 0.5;
        if origin + line.x0 < lo - SLACK || origin + line.x1 > hi + SLACK {
            return None;
        }
        let (ascent, descent) = (-line.top, line.bottom);
        let shift = match tp.align {
            PathAlign::Baseline => 0.0,
            PathAlign::Ascender => ascent,
            PathAlign::Descender => -descent,
            PathAlign::Center => (ascent - descent) / 2.0,
        };
        let mut path = tp.path.clone();
        if tp.flip {
            reverse(&mut path);
        }
        let id = self.def_id("text-path");
        let mut el = El::new("path");
        el.attr("id", &id);
        el.attr("d", &self.d(&[path], Pt { x: 0.0, y: 0.0 }));
        self.defs.push(el);
        Some((id, origin, shift))
    }

    /// Pixels at `offset` as a PNG image, if the options keep them.
    fn image(&mut self, image: &RgbaImage, offset: (i64, i64)) -> Option<El> {
        if self.o.images == Images::None {
            return None;
        }
        let (w, h) = image.dimensions();
        if w == 0 || h == 0 || image.pixels().all(|p| p[3] == 0) {
            return None;
        }
        let png = png(image)?;
        let href = match self.o.images {
            Images::Link => {
                let name = format!("{}-{}.png", self.stem, self.linked.len() + 1);
                self.linked.push((name.clone(), png));
                name
            }
            _ => {
                let data = base64::engine::general_purpose::STANDARD.encode(&png);
                format!("data:image/png;base64,{data}")
            }
        };
        let mut el = El::new("image");
        el.attr("x", &offset.0.to_string())
            .attr("y", &offset.1.to_string())
            .attr("width", &w.to_string())
            .attr("height", &h.to_string())
            .attr("xlink:href", &href);
        Some(el)
    }

    /// The Work Path and the saved paths, unpainted, in a group.
    fn paths(&mut self, doc: &Document) -> Option<El> {
        let mut els = Vec::new();
        let work = doc.work_path.as_ref().map(|p| (t!("vector-work-path"), p));
        let saved = doc.paths.iter().map(|p| (p.name.clone(), &p.path));
        for (name, path) in work.into_iter().chain(saved) {
            let parts: Vec<SubPath> = (path.subpaths.iter())
                .filter(|s| !s.anchors.is_empty())
                .cloned()
                .collect();
            if parts.is_empty() {
                continue;
            }
            let mut el = El::new("path");
            if let Some(id) = self.object_id(&name, 0) {
                el.attr("id", &id);
            }
            el.attr("d", &self.d(&parts, Pt { x: 0.0, y: 0.0 }));
            el.style("fill", "none");
            els.push(el);
        }
        if els.is_empty() {
            return None;
        }
        let mut g = El::new("g").with(els);
        if let Some(id) = self.object_id(&t!("vector-paths-title"), 0) {
            g.attrs.insert(0, ("id", id));
        }
        Some(g)
    }
}

/// A run's own style: color, weight, decorations.
fn run_style(s: &CharStyle) -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = Vec::new();
    let [r, g, b, a] = s.color;
    v.push(("fill", hex([r, g, b])));
    if a < 255 {
        v.push(("fill-opacity", number(f64::from(a) / 255.0, 3)));
    }
    if s.weight != 400 {
        v.push(("font-weight", s.weight.to_string()));
    }
    let mut deco = Vec::new();
    if s.underline {
        deco.push("underline");
    }
    if s.strikethrough {
        deco.push("line-through");
    }
    if !deco.is_empty() {
        v.push(("text-decoration", deco.join(" ")));
    }
    v
}

/// The `n`th minimal id: a, b, … z, aa, ab…
fn minimal(mut n: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'a' + (n % 26) as u8);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// A layer's name as an XML id: letters, digits, `-`, `_` and `.`,
/// spaces as `_`, starting with a letter or `_`.
fn valid_id(name: &str) -> String {
    let mut id: String = name
        .trim()
        .chars()
        .map(|c| match c {
            c if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') => c,
            _ => '_',
        })
        .collect();
    if !id.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        id.insert(0, '_');
    }
    id
}

fn png(image: &RgbaImage) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
