//! A page interpreted without being drawn, before it is: what it draws
//! and where, to bound the work and the memory of its rendering. The
//! renderer keeps every shape's coverage of a tile until the tile is
//! done, so a tile's memory grows with the area its shapes cover and the
//! length of their edges; each clip or group nested holds a row of the
//! tile per level; each image is decoded whole by every tile it touches;
//! and every tile interprets the whole page again. A page asking for more
//! operations than any drawing needs (a form drawing a form ten times,
//! nine levels deep: a billion) is stopped as soon as it is past them.

use std::sync::atomic::{AtomicBool, Ordering};

use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::pattern::Pattern;
use hayro::hayro_interpret::shading::ShadingType;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, Paint, SoftMask, interpret_page,
};
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};

use crate::vector_import::{Halt, guarded, too_complex};

/// Most operations a page may draw (shapes, glyphs, images, clips and
/// forms, a long path counting for its segments), whatever the tile.
pub const MAX_CALLS: u64 = 3_000_000;

/// Most operations × tiles a rendering may interpret.
pub const MAX_WORK: u64 = 200_000_000;

/// Side of the cells the cost is counted on (the smallest tile).
pub const CELL: u32 = 256;

/// Work of function shadings (pixels × operations of their function, a
/// nanosecond or two each): most in a tile (as long as a cancel may wait),
/// and in all.
pub const MAX_TILE_SHADING: f64 = 1e9;
pub const MAX_SHADING: f64 = 4e10;

/// Segments of a path counting for one operation (a glyph's outline).
const SEGMENTS_PER_CALL: u64 = 16;

/// Most large things (see [`WHOLE`]) a page may draw.
const MAX_WHOLE: usize = 1_000_000;

/// Bytes from which what each tile touching a thing takes whole is
/// counted for those tiles alone (below, in every cell it touches).
const WHOLE: f64 = 64.0 * 1024.0;

/// Bytes the renderer keeps per pixel a shape covers (its commands per
/// strip of 256 × 4 pixels, its coverage at the edges), and per shape.
const BYTES_PER_PIXEL: f64 = 1.0 / 16.0;
const BYTES_PER_SHAPE: f64 = 64.0;

/// Bytes per pixel of edge (its length across and down: the 4 × 4
/// cells it crosses).
const BYTES_PER_EDGE: f64 = 4.0;

/// Bytes per segment of a path filled, stroked (its outline, with joins),
/// taken by each tile the path touches: it is flattened whole there.
const BYTES_PER_SEGMENT: f64 = 128.0;
const BYTES_PER_STROKED_SEGMENT: f64 = 1024.0;

/// Bytes per edge of a path (two for a stroke) and per pixel of a tile's
/// height it crosses: an edge left of a tile still marks the tile's rows
/// it crosses (its winding), so every tile it reaches keeps them.
const BYTES_PER_EDGE_ROW: f64 = 2.0;

/// Bytes per column of a tile each clip or group nested holds (a row
/// of 4 pixels).
const BYTES_PER_LEVEL: u64 = 16;

/// Bytes per pixel of a decoded image (its colors, its alpha, scaled).
const BYTES_PER_IMAGE_PIXEL: f64 = 4.0;

/// What a page draws over a `w` × `h` rendering.
pub struct Census {
    /// Operations drawn.
    pub calls: u64,
    cols: usize,
    rows: usize,
    /// Bytes per cell, as differences (summed in [`Self::finish`]).
    cost: Vec<f64>,
    /// Pixels per cell a function shading is computed at, likewise.
    shaded: Vec<f64>,
    /// Images decoded, long paths flattened: the cells they touch (x0,
    /// y0, x1, y1, ends excluded) and what each tile touching them takes
    /// (see [`Whole`]).
    whole: Vec<([usize; 4], Whole)>,
    /// Most clips and groups nested at once.
    depth: u32,
}

impl Census {
    /// Page `page` through `map` (user space → pixels) over a `w` × `h`
    /// rendering; stopped once `cancel` is set, or past [`MAX_CALLS`].
    pub fn of(page: &Page, map: Affine, (w, h): (u32, u32), cancel: Option<&AtomicBool>) -> Result<Self, Halt> {
        let (cols, rows) = (w.div_ceil(CELL) as usize, h.div_ceil(CELL) as usize);
        let mut census = Self {
            calls: 0,
            cols,
            rows,
            cost: vec![0.0; (cols + 1) * (rows + 1)],
            shaded: vec![0.0; (cols + 1) * (rows + 1)],
            whole: Vec::new(),
            depth: 0,
        };
        let done = {
            let mut device = Counter {
                census: &mut census,
                size: (f64::from(w), f64::from(h)),
                cancel,
                clips: Vec::new(),
                layers: 0,
            };
            guarded(|| {
                let cache = InterpreterCache::new();
                let target = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
                let settings = InterpreterSettings::default();
                let mut context = Context::new(map, target, &cache, page.xref(), settings);
                interpret_page(page, &mut context, &mut device);
            })
        };
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(Halt::Cancelled);
        }
        if census.calls > MAX_CALLS || census.whole.len() > MAX_WHOLE {
            return Err(Halt::TooComplex);
        }
        done.ok_or(Halt::Failed)?;
        census.finish();
        Ok(census)
    }

    /// The cells' values from their differences (2D prefix sums).
    fn finish(&mut self) {
        let stride = self.cols + 1;
        for grid in [&mut self.cost, &mut self.shaded] {
            prefix_sums(grid, stride, self.rows + 1);
        }
    }

    /// The most a `k` × `k`-cell tile of `grid` sums to.
    fn most(&self, grid: &[f64], k: usize, extra: impl Fn(usize, usize) -> f64) -> f64 {
        let stride = self.cols + 1;
        let mut most: f64 = 0.0;
        for ty in (0..self.rows).step_by(k) {
            for tx in (0..self.cols).step_by(k) {
                let sum: f64 = (ty..(ty + k).min(self.rows))
                    .flat_map(|y| (tx..(tx + k).min(self.cols)).map(move |x| (x, y)))
                    .map(|(x, y)| grid[y * stride + x])
                    .sum();
                most = most.max(sum + extra(tx / k, ty / k));
            }
        }
        most
    }

    /// Bytes the costliest `side` × `side` tile keeps (`side` a multiple
    /// of [`CELL`]).
    pub fn tile_cost(&self, side: u32) -> u64 {
        let k = (side / CELL).max(1) as usize;
        // What each tile takes whole, as differences then summed.
        let (cols, rows) = (self.cols.div_ceil(k), self.rows.div_ceil(k));
        let mut whole = vec![0.0; (cols + 1) * (rows + 1)];
        for &([x0, y0, x1, y1], w) in &self.whole {
            let r = [x0 / k, y0 / k, (x1 - 1) / k + 1, (y1 - 1) / k + 1];
            add(&mut whole, cols + 1, r, w.bytes(side));
        }
        prefix_sums(&mut whole, cols + 1, rows + 1);
        let most = self.most(&self.cost, k, |x, y| whole[y * (cols + 1) + x]);
        let levels = u64::from(self.depth) * u64::from(side) * BYTES_PER_LEVEL;
        (most.ceil() as u64).saturating_add(levels)
    }

    /// Pixels function shadings are computed at: in the `side` × `side`
    /// tile that has the most, and in all.
    pub fn shaded(&self, side: u32) -> (f64, f64) {
        let k = (side / CELL).max(1) as usize;
        let stride = self.cols + 1;
        let total = (0..self.rows)
            .flat_map(|y| (0..self.cols).map(move |x| y * stride + x))
            .map(|i| self.shaded[i])
            .sum();
        (self.most(&self.shaded, k, |_, _| 0.0), total)
    }

    /// The cells `r` (pixels) touches, if it shows.
    fn cells(&self, r: Rect, (w, h): (f64, f64)) -> Option<[usize; 4]> {
        let r = r.intersect(Rect::new(0.0, 0.0, w, h));
        if !(r.width() > 0.0 && r.height() > 0.0) {
            return None;
        }
        let cell = f64::from(CELL);
        let x0 = ((r.x0 / cell) as usize).min(self.cols - 1);
        let y0 = ((r.y0 / cell) as usize).min(self.rows - 1);
        let x1 = ((r.x1 / cell).ceil() as usize).clamp(x0 + 1, self.cols);
        let y1 = ((r.y1 / cell).ceil() as usize).clamp(y0 + 1, self.rows);
        Some([x0, y0, x1, y1])
    }

    /// Adds a shape covering `r` (pixels) to the cells it touches,
    /// `spread` bytes over its area, and `whole` bytes taken by each tile
    /// it touches.
    fn cover(&mut self, r: Rect, size: (f64, f64), spread: f64, whole: Whole) {
        let Some(cells) = self.cells(r, size) else { return };
        let cell = f64::from(CELL) * f64::from(CELL);
        let area = r.width().max(1.0) * r.height().max(1.0);
        let shown = r.intersect(Rect::new(0.0, 0.0, size.0, size.1)).area();
        let mut each = shown.min(cell) * BYTES_PER_PIXEL + BYTES_PER_SHAPE + spread * area.min(cell) / area;
        // At most, in a cell.
        let small = whole.bytes(CELL);
        if small >= WHOLE {
            self.whole.push((cells, whole));
            if self.whole.len() > MAX_WHOLE {
                too_complex();
            }
        } else {
            each += small;
        }
        add(&mut self.cost, self.cols + 1, cells, each);
    }

    /// A function shading computed over `r` (pixels).
    fn shade(&mut self, r: Rect, size: (f64, f64)) {
        let Some(cells) = self.cells(r, size) else { return };
        let cell = f64::from(CELL) * f64::from(CELL);
        let shown = r.intersect(Rect::new(0.0, 0.0, size.0, size.1)).area();
        add(&mut self.shaded, self.cols + 1, cells, shown.min(cell));
    }
}

/// What each tile a thing touches takes, whatever the part it touches:
/// `fixed` bytes, and `per_row` for each row of the tile (at most its
/// side) the thing's `height` (pixels) crosses.
#[derive(Clone, Copy, Default)]
struct Whole {
    fixed: f64,
    per_row: f64,
    height: f64,
}

impl Whole {
    fn bytes(&self, side: u32) -> f64 {
        self.fixed + self.per_row * self.height.min(f64::from(side))
    }
}

/// Adds `each` to the cells `[x0, y0, x1, y1]` of differences `grid`.
fn add(grid: &mut [f64], stride: usize, [x0, y0, x1, y1]: [usize; 4], each: f64) {
    grid[y0 * stride + x0] += each;
    grid[y0 * stride + x1] -= each;
    grid[y1 * stride + x0] -= each;
    grid[y1 * stride + x1] += each;
}

/// The values of a `stride` × `rows` grid of differences.
fn prefix_sums(grid: &mut [f64], stride: usize, rows: usize) {
    for y in 0..rows {
        for x in 0..stride {
            let i = y * stride + x;
            let left = if x > 0 { grid[i - 1] } else { 0.0 };
            let up = if y > 0 { grid[i - stride] } else { 0.0 };
            let corner = if x > 0 && y > 0 { grid[i - stride - 1] } else { 0.0 };
            grid[i] += left + up - corner;
        }
    }
}

/// Segments of `path` and the length of its edges through `map`, across
/// and down (in pixels; curves by their control points, which is more).
fn edges(path: &BezPath, map: Affine) -> (u64, f64) {
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    let (mut segments, mut length) = (0u64, 0.0);
    let mut to = |at: &mut Point, p: Point| {
        length += (p.x - at.x).abs() + (p.y - at.y).abs();
        *at = p;
    };
    for el in path.elements() {
        segments += 1;
        match *el {
            PathEl::MoveTo(p) => {
                at = map * p;
                start = at;
            }
            PathEl::LineTo(p) => to(&mut at, map * p),
            PathEl::QuadTo(a, p) => {
                to(&mut at, map * a);
                to(&mut at, map * p);
            }
            PathEl::CurveTo(a, b, p) => {
                to(&mut at, map * a);
                to(&mut at, map * b);
                to(&mut at, map * p);
            }
            PathEl::ClosePath => to(&mut at, start),
        }
    }
    (segments, if length.is_finite() { length } else { f64::MAX })
}

/// The device the page is interpreted into: counts, never draws.
struct Counter<'c> {
    census: &'c mut Census,
    size: (f64, f64),
    cancel: Option<&'c AtomicBool>,
    /// The clips pushed: true for those holding a level (not rectangles).
    clips: Vec<bool>,
    /// Clips and groups nested now.
    layers: u32,
}

impl Counter<'_> {
    /// `n` more operations: past [`MAX_CALLS`], or cancelled, the
    /// interpretation stops.
    fn calls(&mut self, n: u64) {
        let before = self.census.calls;
        self.census.calls = before.saturating_add(n);
        if self.census.calls > MAX_CALLS
            || (before / 4096 != self.census.calls / 4096
                && self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)))
        {
            too_complex();
        }
    }

    fn call(&mut self) {
        self.calls(1);
    }

    /// A path through `map` (`stroke`: its width, in user space).
    fn path(&mut self, path: &BezPath, map: Affine, stroke: Option<f64>) {
        let (segments, length) = edges(path, map);
        self.calls(1 + segments / SEGMENTS_PER_CALL);
        let mut r = map.transform_rect_bbox(path.bounding_box());
        // A stroke's two sides, its joins and caps.
        let (edge, each, sides) = match stroke {
            Some(width) => {
                let w = width * map.as_coeffs()[..4].iter().fold(0.0f64, |m, v| m.max(v.abs()));
                r = r.inflate(w, w);
                (length * 2.0 + segments as f64 * w * 2.0, BYTES_PER_STROKED_SEGMENT, 2.0)
            }
            None => (length, BYTES_PER_SEGMENT, 1.0),
        };
        if r.is_finite() {
            let n = segments as f64;
            let whole = Whole {
                fixed: n * each,
                per_row: n * sides * BYTES_PER_EDGE_ROW,
                height: r.height(),
            };
            self.census.cover(r, self.size, edge * BYTES_PER_EDGE, whole);
        }
    }

    fn level(&mut self) {
        self.layers += 1;
        self.census.depth = self.census.depth.max(self.layers);
    }
}

impl<'a> Device<'a> for Counter<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        let stroke = match mode {
            DrawMode::Stroke(s) | DrawMode::FillAndStroke(_, s) => Some(f64::from(s.line_width)),
            DrawMode::Fill(_) | DrawMode::Invisible => None,
        };
        self.path(path, props.transform, stroke);
        // Computed at every pixel (the others are gradients, or meshes
        // drawn triangle by triangle).
        if let Paint::Pattern(p) = &props.paint
            && let Pattern::Shading(s) = p.as_ref()
            && matches!(*s.shading.shading_type, ShadingType::FunctionBased { .. })
        {
            let r = props.transform.transform_rect_bbox(path.bounding_box());
            if r.is_finite() {
                self.census.shade(r, self.size);
            }
        }
    }

    fn push_clip_path(&mut self, clip: &ClipPath) {
        // In pixels already; held as a level of the tile.
        self.path(&clip.path, Affine::IDENTITY, None);
        self.clips.push(true);
        self.level();
    }

    fn push_clip_rect(&mut self, rect: &Rect) {
        // A rectangle only narrows what is drawn.
        self.call();
        self.clips.push(false);
        let _ = rect;
    }

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
        self.call();
        self.level();
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, _: DrawProps<'a>, _: &DrawMode) {
        for _ in run.glyphs() {
            self.call();
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        self.call();
        // An image fills the unit square of its space, decoded whole by
        // each tile it touches.
        let r = props.transform.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0));
        if r.is_finite() {
            let bytes = f64::from(image.width()) * f64::from(image.height()) * BYTES_PER_IMAGE_PIXEL;
            let whole = Whole { fixed: bytes, ..Whole::default() };
            self.census.cover(r, self.size, 0.0, whole);
        }
    }

    fn pop_clip(&mut self) {
        if self.clips.pop() == Some(true) {
            self.layers = self.layers.saturating_sub(1);
        }
    }

    fn pop_transparency_group(&mut self) {
        self.layers = self.layers.saturating_sub(1);
    }
}
