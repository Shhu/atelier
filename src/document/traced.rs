//! Image Trace's result: shape layers made off the UI thread, then added
//! at once.

use std::sync::atomic::{AtomicBool, Ordering};

use super::vectors::{render_shape, shape_area};
use super::*;

/// A shape layer made on another thread: its shape, position and rendering.
pub struct TracedLayer(super::vectors::RenderedShape);

/// The memory [`traced_layers`] takes for `shapes` (at most): their
/// renderings, and the largest one's while it is made.
pub fn traced_bytes(shapes: &[Shape], limit: PixelRect) -> u64 {
    let mut making = 0;
    let kept: u64 = shapes
        .iter()
        .map(|s| {
            let (kept, made) = shape_bytes(s, (0, 0), limit);
            making = making.max(made);
            kept
        })
        .sum();
    kept + making
}

/// The memory [`render_shape`] takes for `shape` (at most; in the
/// coordinates of a layer at `origin`): what its layer keeps, and what
/// it needs while it is made.
pub fn shape_bytes(shape: &Shape, origin: (i64, i64), limit: PixelRect) -> (u64, u64) {
    let a = shape_area(shape, origin, limit);
    let area = a.w as u64 * a.h as u64;
    match shape.single_color() {
        // Its cover: the tiles its outline (or its stroke) crosses (the
        // others are empty or full), kept once made, then copied.
        Some(_) => {
            let tiles = cover_tiles(shape, a);
            (tiles, area + 2 * tiles)
        }
        // An image, made from its coverages.
        None => (area * 4, area * 6),
    }
}

/// The bytes of the cover of `shape` over `area` (its coordinates): one
/// tile for each its segments may reach (their control points' box, with
/// the anti-aliased pixel and the stroke around), the closing ones
/// included.
fn cover_tiles(shape: &Shape, area: PixelRect) -> u64 {
    use crate::compose::cover::SIDE;
    use crate::vector::{Join, raster::MITER_LIMIT};
    // How far the stroke reaches from the outline (its miters included).
    let reach = if shape.stroke.drawn() {
        let half = shape.stroke.style().width / 2.0;
        match shape.stroke.join {
            Join::Miter => half * MITER_LIMIT,
            _ => half * std::f32::consts::SQRT_2,
        }
    } else {
        0.0
    };
    let margin = 2.0 + if reach.is_finite() { reach } else { f32::MAX / 4.0 };
    let (cols, rows) = (area.w.div_ceil(SIDE) as usize, area.h.div_ceil(SIDE) as usize);
    let mut reached = vec![false; cols * rows];
    let mut mark = |pts: &[crate::vector::Pt]| {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in pts {
            (x0, y0, x1, y1) = (x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y));
        }
        let tile = |v: f32, origin: i64, n: usize| {
            ((v as f64 - origin as f64) / SIDE as f64).floor().clamp(0.0, n as f64 - 1.0) as usize
        };
        if cols == 0 || rows == 0 || !(x0 <= x1 && y0 <= y1) {
            return;
        }
        let (c0, c1) = (tile(x0 - margin, area.x, cols), tile(x1 + margin, area.x, cols));
        let (r0, r1) = (tile(y0 - margin, area.y, rows), tile(y1 + margin, area.y, rows));
        for r in r0..=r1 {
            reached[r * cols + c0..=r * cols + c1].fill(true);
        }
    };
    for sub in &shape.path.subpaths {
        for seg in sub.segments() {
            mark(&seg);
        }
        if let (Some(first), Some(last)) = (sub.anchors.first(), sub.anchors.last()) {
            mark(&[first.p, last.p]);
        }
    }
    let tile_bytes = (SIDE * SIDE) as u64;
    let marks = (cols * rows) as u64 * 4;
    reached.iter().filter(|&&r| r).count() as u64 * tile_bytes + marks
}

/// `shapes` (canvas coordinates) as shape layers rendered within `limit`
/// (see [`Document::traced_limit`]), `progress` told the share done;
/// `None` once `cancel` is set (checked at each shape).
pub fn traced_layers(
    shapes: Vec<Shape>,
    limit: PixelRect,
    cancel: &AtomicBool,
    progress: &dyn Fn(f32),
) -> Option<Vec<TracedLayer>> {
    let total = shapes.len().max(1) as f32;
    let mut out = Vec::with_capacity(shapes.len());
    for (n, shape) in shapes.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        out.push(TracedLayer(render_shape(shape, (0, 0), limit)));
        progress((n + 1) as f32 / total);
    }
    Some(out)
}

impl Document {
    /// The area a traced layer's rendering is limited to.
    pub fn traced_limit(&self) -> PixelRect {
        self.shape_limit()
    }

    /// Shape layers above the active one (made by [`traced_layers`]), the
    /// first at the bottom, in a new group named `group` if given: the
    /// history step `step`. The group (or the top layer) becomes the
    /// active layer.
    pub fn add_traced_layers(
        &mut self,
        step: String,
        group: Option<String>,
        layers: Vec<(String, TracedLayer)>,
    ) {
        self.checkpoint(step);
        let grouped = group.is_some();
        if let Some(name) = group {
            let mut g = self.make_layer(name, RgbaImage::new(0, 0), (0, 0));
            g.kind = LayerKind::Group { expanded: true };
            g.blend = BlendMode::PassThrough;
            self.insert_layer(g);
        }
        for (name, t) in layers {
            let mut layer = self.make_layer(name, RgbaImage::new(0, 0), (0, 0));
            layer.set_rendered(t.0);
            self.insert_layer(layer);
        }
        if grouped {
            // The group is right above its layers.
            let depth = self.layers[self.active].depth;
            if let Some(g) = (self.active..self.layers.len())
                .find(|&i| self.layers[i].depth + 1 == depth && self.layers[i].is_group())
            {
                self.active = g;
            }
        }
        self.mark_modified();
    }
}
