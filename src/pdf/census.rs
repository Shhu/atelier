//! A page interpreted without being drawn, before it is: what it draws
//! and where, to bound the work and the memory of its rendering. The
//! renderer keeps every shape's coverage of a tile until the tile is
//! done, so a tile's memory grows with the area its shapes cover and the
//! length of their edges; each clip or group nested holds a row of the
//! tile per level; each image is decoded whole by every tile it touches;
//! and every tile interprets the whole page again. A page asking for more
//! operations than any drawing needs (a form drawing a form ten times,
//! nine levels deep: a billion) is stopped as soon as it is past them.
//!
//! A tiling pattern is drawn by each tile it shows in: its cell is
//! interpreted once per copy overlapping the cell's pixmap (as many as
//! the cell is wider than its step), with no way to stop midway. Its
//! content is counted here once, into a census of its own, then charged
//! once per copy: its operations (refused past [`MAX_CALLS`] in all, so
//! that a tile stays short enough for a cancel to be seen), and the
//! memory of the copies and of the cell's pixmap, to every tile the
//! pattern shows in.

use std::sync::atomic::{AtomicBool, Ordering};

use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::pattern::{Pattern, TilingPattern};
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

/// Most pixels of a stencil image decoded to see what paints it (a
/// pattern may): larger ones are taken as painted by a color.
const MAX_STENCIL_LOOK: u64 = 4 << 20;

/// Widest tile (see `TILES` in `pdf.rs`): a pattern cell's pixmap is at
/// most as wide.
const MAX_TILE: f64 = 2048.0;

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
    /// Function shadings in patterns' cells, computed again by each tile
    /// they show in: the cells they touch, their pixels in a cell's
    /// pixmap, and the pixmap's (a tile smaller than the pixmap draws a
    /// part of it as large as the tile).
    shaded_whole: Vec<([usize; 4], f64, f64)>,
    /// Images decoded, long paths flattened: the cells they touch (x0,
    /// y0, x1, y1, ends excluded) and what each tile touching them takes
    /// (see [`Whole`]).
    whole: Vec<([usize; 4], Whole)>,
    /// Most clips and groups nested at once.
    depth: u32,
    /// A tiling pattern's cell (a single cell then): what it draws,
    /// charged once per copy it shows in.
    fold: Option<Fold>,
}

impl Census {
    /// Page `page` through `map` (user space → pixels) over a `w` × `h`
    /// rendering; stopped once `cancel` is set, or past [`MAX_CALLS`].
    pub fn of(page: &Page, map: Affine, (w, h): (u32, u32), cancel: Option<&AtomicBool>) -> Result<Self, Halt> {
        let mut census = Self::new(w, h);
        let done = {
            let mut device = Counter::new(&mut census, (f64::from(w), f64::from(h)), cancel, MAX_CALLS);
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
        if census.calls > MAX_CALLS || census.whole.len() + census.shaded_whole.len() > MAX_WHOLE {
            return Err(Halt::TooComplex);
        }
        done.ok_or(Halt::Failed)?;
        census.finish();
        Ok(census)
    }

    /// Nothing yet, over a `w` × `h` rendering.
    fn new(w: u32, h: u32) -> Self {
        let (cols, rows) = (w.div_ceil(CELL).max(1) as usize, h.div_ceil(CELL).max(1) as usize);
        Self {
            calls: 0,
            cols,
            rows,
            cost: vec![0.0; (cols + 1) * (rows + 1)],
            shaded: vec![0.0; (cols + 1) * (rows + 1)],
            shaded_whole: Vec::new(),
            whole: Vec::new(),
            depth: 0,
            fold: None,
        }
    }

    /// Nothing yet, in a pattern's cell.
    fn folded(fold: Fold) -> Self {
        Self { fold: Some(fold), ..Self::new(1, 1) }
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
        let (whole, stride) = self.per_tile(k, self.whole.iter().map(|&(cells, w)| (cells, w.bytes(side))));
        let most = self.most(&self.cost, k, |x, y| whole[y * stride + x]);
        let levels = u64::from(self.depth) * u64::from(side) * BYTES_PER_LEVEL;
        (most.ceil() as u64).saturating_add(levels)
    }

    /// Pixels function shadings are computed at: in the `side` × `side`
    /// tile that has the most, and in all.
    pub fn shaded(&self, side: u32) -> (f64, f64) {
        let k = (side / CELL).max(1) as usize;
        let stride = self.cols + 1;
        let cells: f64 = (0..self.rows)
            .flat_map(|y| (0..self.cols).map(move |x| y * stride + x))
            .map(|i| self.shaded[i])
            .sum();
        let tiles = |[x0, y0, x1, y1]: [usize; 4]| ((x1 - 1) / k + 1 - x0 / k) * ((y1 - 1) / k + 1 - y0 / k);
        let tile = f64::from(side) * f64::from(side);
        let per_tile = |n: f64, pixmap: f64| n * (tile / pixmap).min(1.0);
        let whole: f64 = self.shaded_whole.iter().map(|&(c, n, p)| per_tile(n, p) * tiles(c) as f64).sum();
        let (each, stride) = self.per_tile(k, self.shaded_whole.iter().map(|&(c, n, p)| (c, per_tile(n, p))));
        (self.most(&self.shaded, k, |x, y| each[y * stride + x]), cells + whole)
    }

    /// What each `k` × `k`-cell tile takes of `items` (the cells each
    /// touches, what each tile touching them takes), and the grid's
    /// stride.
    fn per_tile(&self, k: usize, items: impl Iterator<Item = ([usize; 4], f64)>) -> (Vec<f64>, usize) {
        let (cols, rows) = (self.cols.div_ceil(k), self.rows.div_ceil(k));
        let mut grid = vec![0.0; (cols + 1) * (rows + 1)];
        for ([x0, y0, x1, y1], each) in items {
            let r = [x0 / k, y0 / k, (x1 - 1) / k + 1, (y1 - 1) / k + 1];
            add(&mut grid, cols + 1, r, each);
        }
        prefix_sums(&mut grid, cols + 1, rows + 1);
        (grid, cols + 1)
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
        if let Some(fold) = self.fold {
            let n = fold.times(r);
            if n > 0.0 {
                let area = r.width().max(1.0) * r.height().max(1.0);
                let (w, h) = fold.pixmap;
                let shown = r.width().clamp(0.0, w) * r.height().clamp(0.0, h);
                let shown = if shown.is_nan() { w * h } else { shown };
                let side = w.max(h).min(MAX_TILE) as u32;
                let each = shown * BYTES_PER_PIXEL
                    + BYTES_PER_SHAPE
                    + spread * (shown / area).min(1.0)
                    + whole.bytes(side);
                add(&mut self.cost, 2, [0, 0, 1, 1], each * n);
            }
            return;
        }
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

    /// A function shading computed over `r` (pixels): at its pixels, or
    /// (a pattern's cell) at `each` pixels of a pixmap of `each.1` in each
    /// tile it touches.
    fn shade(&mut self, r: Rect, size: (f64, f64), each: Option<(f64, f64)>) {
        if let Some(fold) = self.fold {
            let (w, h) = fold.pixmap;
            let shown = r.width().clamp(0.0, w) * r.height().clamp(0.0, h);
            add(&mut self.shaded, 2, [0, 0, 1, 1], each.map_or(shown, |e| e.0) * fold.times(r));
            return;
        }
        let Some(cells) = self.cells(r, size) else { return };
        match each {
            Some((n, pixmap)) => self.shaded_whole.push((cells, n, pixmap.max(1.0))),
            None => {
                let cell = f64::from(CELL) * f64::from(CELL);
                let shown = r.intersect(Rect::new(0.0, 0.0, size.0, size.1)).area();
                add(&mut self.shaded, self.cols + 1, cells, shown.min(cell));
            }
        }
    }
}

/// A tiling pattern's cell as the renderer draws it in a tile: copies
/// of it shifted by its step (pixels), at most `most` on each axis,
/// into a pixmap of `pixmap` pixels whose origin is the cell's.
#[derive(Clone, Copy)]
struct Fold {
    step: (f64, f64),
    most: (f64, f64),
    pixmap: (f64, f64),
}

impl Fold {
    /// Copies in which `r` (pixels, in the cell) shows in the pixmap.
    fn times(&self, r: Rect) -> f64 {
        // Shifts by a step taking [a, b] over [0, w].
        let axis = |a: f64, b: f64, w: f64, step: f64, most: f64| {
            let n = ((w - a) / step).ceil() - (-b / step).floor() - 1.0;
            if n.is_nan() { most } else { n.clamp(0.0, most) }
        };
        axis(r.x0, r.x1, self.pixmap.0, self.step.0, self.most.0)
            * axis(r.y0, r.y1, self.pixmap.1, self.step.1, self.most.1)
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

/// One axis of a tiling pattern's cell, as the renderer lays it out
/// over what the pattern fills.
struct Axis {
    /// Most copies of the cell interpreted in a tile: as many as the
    /// cell is wider than its step, one more where a tile shows less than
    /// a step.
    most: f64,
    /// Pixels per unit of pattern space, and of the pixmap the copies
    /// are drawn into.
    scale: f64,
    pixels: f64,
}

impl Axis {
    /// The axis of a cell spanning `cell` with a `step`, `advance`
    /// pixels per unit, over `seen` (pattern space): as the renderer
    /// computes it.
    fn new((c0, c1): (f64, f64), step: f32, (s0, s1): (f64, f64), advance: f64) -> Self {
        let step = f64::from(step.abs());
        let width = c1 - c0;
        let visible = (s1 - s0).max(0.0);
        let scale = (step * advance).round().max(1.0) / step;
        // Counted in i32 (saturated) by the renderer too.
        let most = (width / step).ceil() as i32 as f64 + 1.0;
        // A step where one shows, what shows otherwise.
        let pixels = match visible >= step {
            true => (step * scale).round(),
            false => (visible * scale).ceil() + 1.0,
        };
        Self {
            most: most.max(1.0),
            scale,
            pixels: if pixels.is_finite() { pixels.clamp(1.0, f64::from(u16::MAX)) } else { 1.0 },
        }
    }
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
    /// Most operations it may count.
    limit: u64,
}

impl<'c> Counter<'c> {
    /// Counting into `census` (over a rendering of `size`), at most
    /// `limit` operations.
    fn new(census: &'c mut Census, size: (f64, f64), cancel: Option<&'c AtomicBool>, limit: u64) -> Self {
        Self { census, size, cancel, clips: Vec::new(), layers: 0, limit }
    }
}

impl Counter<'_> {
    /// `n` more operations: past the limit, or cancelled, the
    /// interpretation stops.
    fn calls(&mut self, n: u64) {
        let before = self.census.calls;
        self.census.calls = before.saturating_add(n);
        if self.census.calls > self.limit
            || (before / 4096 != self.census.calls / 4096
                && self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)))
        {
            too_complex();
        }
    }

    fn call(&mut self) {
        self.calls(1);
    }

    /// A path through `map` (`stroke`: its width, in user space): the
    /// box it covers (pixels).
    fn path(&mut self, path: &BezPath, map: Affine, stroke: Option<f64>) -> Rect {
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
        r
    }

    fn level(&mut self) {
        self.layers += 1;
        self.census.depth = self.census.depth.max(self.layers);
    }

    /// `paint` used `uses` times over `area` (pixels).
    fn paint(&mut self, paint: &Paint<'_>, area: Rect, uses: u32) {
        let Paint::Pattern(p) = paint else { return };
        for _ in 0..uses {
            match p.as_ref() {
                Pattern::Shading(s) => match *s.shading.shading_type {
                    // Gradients are drawn as such.
                    ShadingType::RadialAxial { .. } | ShadingType::Dummy => {}
                    _ if !area.is_finite() => {}
                    // The others are drawn into an image of the box they
                    // fill, held until the tile is drawn: a function's
                    // computed at each of its pixels, meshes triangle by
                    // triangle.
                    ref kind => {
                        let pixels = area.width().max(1.0) * area.height().max(1.0);
                        let image = pixels * BYTES_PER_IMAGE_PIXEL;
                        self.census.cover(area, self.size, image, Whole::default());
                        // Computed within its domain only.
                        if let ShadingType::FunctionBased { domain: [x0, x1, y0, y1], matrix, .. } = kind {
                            let domain = Rect::new(f64::from(*x0), f64::from(*y0), f64::from(*x1), f64::from(*y1));
                            let domain = (s.matrix * *matrix).transform_rect_bbox(domain);
                            let r = if domain.is_finite() { area.intersect(domain) } else { area };
                            self.census.shade(r, self.size, None);
                        }
                    }
                },
                Pattern::Tiling(t) => self.tiling(t, area),
            }
        }
    }

    /// A tiling pattern filling `area` (pixels): its cell interpreted
    /// once here, charged once per copy each tile draws.
    fn tiling(&mut self, t: &TilingPattern<'_>, area: Rect) {
        // Drawn by every tile, even one it misses (an empty area there).
        let shown = area.intersect(Rect::new(0.0, 0.0, self.size.0, self.size.1));
        let seen = t.matrix.inverse().transform_rect_bbox(shown);
        let [a, b, c, d, _, _] = t.matrix.as_coeffs();
        let x = Axis::new((t.bbox.x0, t.bbox.x1), t.x_step, (seen.x0, seen.x1), a.hypot(b));
        let y = Axis::new((t.bbox.y0, t.bbox.y1), t.y_step, (seen.y0, seen.y1), c.hypot(d));
        let most = x.most * y.most;
        if most.is_nan() || most > MAX_CALLS as f64 {
            self.calls(u64::MAX);
        }
        let most = most as u64;
        // One copy, at the pixmap's scale; what it draws charged once per
        // copy it shows in.
        let mut cell = Census::folded(Fold {
            step: (f64::from(t.x_step.abs()) * x.scale, f64::from(t.y_step.abs()) * y.scale),
            most: (x.most, y.most),
            pixmap: (x.pixels, y.pixels),
        });
        let map = Affine::scale_non_uniform(x.scale, y.scale) * Affine::translate((-t.bbox.x0, -t.bbox.y0));
        let room = self.limit.saturating_sub(self.census.calls) / most;
        let done = guarded(|| {
            let mut device = Counter::new(&mut cell, (x.pixels, y.pixels), self.cancel, room);
            t.interpret(&mut device, map);
        });
        // Past its share, the page is past its own.
        self.calls(most.saturating_mul(cell.calls.max(1)));
        if done.is_none() {
            too_complex();
        }
        if !(shown.width() > 0.0 && shown.height() > 0.0) {
            return;
        }
        cell.finish();
        let side = (x.pixels.max(y.pixels).min(MAX_TILE) as u32).div_ceil(CELL).max(1) * CELL;
        // The copies, held until the pixmap is drawn, and the pixmap.
        let whole = Whole {
            fixed: cell.tile_cost(side) as f64,
            per_row: x.pixels.min(MAX_TILE) * 4.0,
            height: y.pixels,
        };
        self.census.cover(shown, self.size, 0.0, whole);
        let (_, shaded) = cell.shaded(side);
        if shaded > 0.0 {
            self.census.shade(shown, self.size, Some((shaded, x.pixels * y.pixels)));
        }
    }
}

impl<'a> Device<'a> for Counter<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        let (stroke, uses) = match mode {
            DrawMode::Stroke(s) => (Some(f64::from(s.line_width)), 1),
            DrawMode::FillAndStroke(_, s) => (Some(f64::from(s.line_width)), 2),
            DrawMode::Fill(_) => (None, 1),
            DrawMode::Invisible => (None, 0),
        };
        let area = self.path(path, props.transform, stroke);
        self.paint(&props.paint, area, uses);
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

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        for _ in run.glyphs() {
            self.call();
        }
        // A run painted by a pattern: once for its fills, once for its
        // strokes, over the box of its outlines.
        if let Paint::Pattern(_) = props.paint {
            let (width, uses) = match mode {
                DrawMode::Stroke(s) => (f64::from(s.line_width), 1),
                DrawMode::FillAndStroke(_, s) => (f64::from(s.line_width), 2),
                DrawMode::Fill(_) => (0.0, 1),
                DrawMode::Invisible => (0.0, 0),
            };
            let area = run
                .glyphs()
                .iter()
                .filter_map(|g| match &**g {
                    Glyph::Outline(o) => {
                        let map = props.transform * g.transform();
                        let w = width * map.as_coeffs()[..4].iter().fold(0.0f64, |m, v| m.max(v.abs()));
                        Some(map.transform_rect_bbox(o.outline().bounding_box()).inflate(w, w))
                    }
                    Glyph::Type3(_) => None,
                })
                .reduce(|a, b| a.union(b))
                .unwrap_or(Rect::ZERO);
            self.paint(&props.paint, area, uses);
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
        // A stencil is painted like a path: by a pattern, maybe.
        if let Image::Stencil(s) = &image
            && u64::from(s.width()) * u64::from(s.height()) <= MAX_STENCIL_LOOK
        {
            let mut paint = None;
            s.with_stencil(|_, p| paint = Some(p.clone()), None);
            if let Some(p) = paint {
                self.paint(&p, r, 1);
            }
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
