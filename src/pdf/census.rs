//! A page interpreted without being drawn, before it is: what it draws
//! and where, to bound the work and the memory of its rendering. The
//! renderer keeps every shape's coverage of a tile until the tile is
//! done, so a tile's memory grows with the area its shapes cover; and
//! every tile interprets the whole page again. A page asking for more
//! operations than any drawing needs (a form drawing a form ten times,
//! nine levels deep: a billion) is stopped as soon as it is past them.

use std::sync::atomic::{AtomicBool, Ordering};

use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::{Affine, BezPath, Rect, Shape};

use crate::vector_import::{Halt, guarded, too_complex};

/// Most operations a page may draw (shapes, glyphs, images, clips and
/// forms), whatever the tile.
pub const MAX_CALLS: u64 = 3_000_000;

/// Most operations × tiles a rendering may interpret.
pub const MAX_WORK: u64 = 200_000_000;

/// Side of the cells the cost is counted on (the smallest tile).
pub const CELL: u32 = 256;

/// Bytes the renderer keeps per pixel a shape covers (its commands per
/// strip of 256 × 4 pixels, its coverage at the edges), and per shape.
const BYTES_PER_PIXEL: f64 = 1.0 / 16.0;
const BYTES_PER_SHAPE: f64 = 64.0;

/// What a page draws over a `w` × `h` rendering.
pub struct Census {
    /// Operations drawn.
    pub calls: u64,
    cols: usize,
    rows: usize,
    /// Bytes per cell, as differences (summed in [`Self::finish`]).
    cost: Vec<f64>,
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
        };
        let done = {
            let mut device = Counter {
                census: &mut census,
                size: (f64::from(w), f64::from(h)),
                cancel,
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
        if census.calls > MAX_CALLS {
            return Err(Halt::TooComplex);
        }
        done.ok_or(Halt::Failed)?;
        census.finish();
        Ok(census)
    }

    /// The cells' costs from their differences (2D prefix sums).
    fn finish(&mut self) {
        let stride = self.cols + 1;
        for y in 0..=self.rows {
            for x in 0..=self.cols {
                let i = y * stride + x;
                let left = if x > 0 { self.cost[i - 1] } else { 0.0 };
                let up = if y > 0 { self.cost[i - stride] } else { 0.0 };
                let corner = if x > 0 && y > 0 { self.cost[i - stride - 1] } else { 0.0 };
                self.cost[i] += left + up - corner;
            }
        }
    }

    /// Bytes the costliest `side` × `side` tile keeps (`side` a multiple
    /// of [`CELL`]).
    pub fn tile_cost(&self, side: u32) -> u64 {
        let k = (side / CELL).max(1) as usize;
        let stride = self.cols + 1;
        let mut most: f64 = 0.0;
        for ty in (0..self.rows).step_by(k) {
            for tx in (0..self.cols).step_by(k) {
                let sum: f64 = (ty..(ty + k).min(self.rows))
                    .flat_map(|y| (tx..(tx + k).min(self.cols)).map(move |x| (x, y)))
                    .map(|(x, y)| self.cost[y * stride + x])
                    .sum();
                most = most.max(sum);
            }
        }
        most.ceil() as u64
    }

    /// Adds a shape covering `r` (pixels) to the cells it touches.
    fn cover(&mut self, r: Rect, (w, h): (f64, f64)) {
        let r = r.intersect(Rect::new(0.0, 0.0, w, h));
        if !(r.width() > 0.0 && r.height() > 0.0) {
            return;
        }
        let cell = f64::from(CELL);
        let each = r.area().min(cell * cell) * BYTES_PER_PIXEL + BYTES_PER_SHAPE;
        let x0 = ((r.x0 / cell) as usize).min(self.cols - 1);
        let y0 = ((r.y0 / cell) as usize).min(self.rows - 1);
        let x1 = ((r.x1 / cell).ceil() as usize).clamp(x0 + 1, self.cols);
        let y1 = ((r.y1 / cell).ceil() as usize).clamp(y0 + 1, self.rows);
        let stride = self.cols + 1;
        self.cost[y0 * stride + x0] += each;
        self.cost[y0 * stride + x1] -= each;
        self.cost[y1 * stride + x0] -= each;
        self.cost[y1 * stride + x1] += each;
    }
}

/// The device the page is interpreted into: counts, never draws.
struct Counter<'c> {
    census: &'c mut Census,
    size: (f64, f64),
    cancel: Option<&'c AtomicBool>,
}

impl Counter<'_> {
    /// One more operation: past [`MAX_CALLS`], or cancelled, the
    /// interpretation stops.
    fn call(&mut self) {
        self.census.calls += 1;
        if self.census.calls > MAX_CALLS
            || (self.census.calls.is_multiple_of(4096)
                && self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)))
        {
            too_complex();
        }
    }

    fn shape(&mut self, bounds: Rect, map: Affine) {
        self.call();
        let r = map.transform_rect_bbox(bounds);
        if r.is_finite() {
            self.census.cover(r, self.size);
        }
    }
}

impl<'a> Device<'a> for Counter<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, _: &DrawMode) {
        self.shape(path.bounding_box(), props.transform);
    }

    fn push_clip_path(&mut self, clip: &ClipPath) {
        self.call();
        let _ = clip;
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
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, _: DrawProps<'a>, _: &DrawMode) {
        for _ in run.glyphs() {
            self.call();
        }
    }

    fn draw_image(&mut self, _: Image<'a, '_>, props: ImageDrawProps<'a>) {
        // An image fills the unit square of its space.
        self.shape(Rect::new(0.0, 0.0, 1.0, 1.0), props.transform);
    }

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}
}
