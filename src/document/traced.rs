//! Image Trace's result: shape layers made off the UI thread, then added
//! at once.

use std::sync::atomic::{AtomicBool, Ordering};

use super::vectors::{render_shape, shape_area};
use super::*;

/// A shape layer made on another thread: its shape (layer coordinates),
/// its position and its rendering.
pub struct TracedLayer {
    shape: Shape,
    offset: (i64, i64),
    image: RgbaImage,
}

/// The memory [`traced_layers`] takes for `shapes`: their renderings.
pub fn traced_bytes(shapes: &[Shape], limit: PixelRect) -> u64 {
    shapes
        .iter()
        .map(|s| {
            let a = shape_area(s, (0, 0), limit);
            // The rendering, and its coverage while it is made.
            a.w as u64 * a.h as u64 * 5
        })
        .sum()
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
        let (shape, offset, image) = render_shape(shape, (0, 0), limit);
        out.push(TracedLayer {
            shape,
            offset,
            image,
        });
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
            layer.put_shape(t.shape, t.offset, t.image);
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
