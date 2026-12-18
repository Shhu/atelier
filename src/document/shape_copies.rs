//! Shape layers made from others (Offset Path, Outline Stroke, Transform
//! Each, the repeats and blends): copies showing new shapes, layers
//! gathered side by side and grouped. Without history steps: the caller
//! makes one for the whole command.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::*;
use crate::vector::pt;
use vectors::RenderedShape;

impl Document {
    /// The shape of layer `i`, in canvas coordinates.
    pub fn shape_in_canvas(&self, i: usize) -> Option<Shape> {
        let l = self.layers.get(i)?;
        let mut s = l.shape.as_deref()?.clone();
        s.translate(pt(l.offset.0 as f32, l.offset.1 as f32));
        Some(s)
    }

    /// Layer `i` shows `shape` (canvas coordinates).
    #[cfg(test)]
    pub fn put_shape(&mut self, i: usize, mut shape: Shape) {
        let (x, y) = self.layers[i].offset;
        shape.translate(pt(-x as f32, -y as f32));
        self.set_shape(i, shape);
    }

    /// A copy of layer `src` (its settings, styles and mask) named `name`,
    /// showing `shape` (canvas coordinates), put at index `at` (in the
    /// group of `src`); its index.
    #[cfg(test)]
    pub fn insert_shape_copy(
        &mut self,
        src: usize,
        shape: Shape,
        name: String,
        at: usize,
    ) -> usize {
        let r = vectors::render_shape(shape, (0, 0), self.shape_limit());
        let layer = self.shape_copy(src, r, name);
        self.insert_layers(at, vec![layer]).start
    }

    /// A copy of layer `src` (its settings, styles and mask) named `name`,
    /// showing a shape rendered beforehand; not in the document yet.
    pub fn shape_copy(&mut self, src: usize, r: RenderedShape, name: String) -> Layer {
        self.next_id += 1;
        let mut layer = self.layers[src].copy_as(self.next_id);
        layer.name = name;
        layer.set_rendered(r);
        layer
    }

    /// `layers` put at index `at`, in one go; the range they take.
    pub fn insert_layers(&mut self, at: usize, layers: Vec<Layer>) -> Range<usize> {
        let (at, n) = (at.min(self.layers.len()), layers.len());
        self.layers.splice(at..at, layers);
        if n > 0 && self.active >= at {
            self.active += n;
        }
        self.mark_modified();
        at..at + n
    }

    /// Layer `i` shows a shape rendered beforehand for it (in its place:
    /// see [`vectors::render_shape`]).
    pub fn put_rendered(&mut self, i: usize, r: RenderedShape) {
        self.layers[i].anchor_styles();
        self.layers[i].set_rendered(r);
        self.mark_modified();
    }

    /// Names for many copies at once (see [`Document::copy_name`]).
    pub fn copy_namer(&self) -> CopyNamer {
        CopyNamer {
            used: self.layers.iter().map(|l| l.name.clone()).collect(),
            next: HashMap::new(),
        }
    }

    /// The layers `ids` side by side, in their order, where the topmost of
    /// them is (in its group); the range they take.
    pub fn gather_layers(&mut self, ids: &[u64]) -> Range<usize> {
        let mut at: Vec<usize> = ids.iter().filter_map(|&id| self.layer_index(id)).collect();
        at.sort_unstable();
        at.dedup();
        let Some(&top) = at.last() else {
            return 0..0;
        };
        let (depth, active) = (self.layers[top].depth, self.layers[self.active].id);
        let mut moved: Vec<Layer> = Vec::with_capacity(at.len());
        for &i in at.iter().rev() {
            moved.push(self.layers.remove(i));
        }
        moved.reverse();
        for l in &mut moved {
            l.depth = depth;
        }
        let start = top + 1 - at.len();
        let n = moved.len();
        self.layers.splice(start..start, moved);
        self.fix_depths();
        self.active = self.layer_index(active).unwrap_or(start);
        self.mark_modified();
        start..start + n
    }

    /// The layers `range` (side by side, at one depth) in a new group named
    /// after `name` ("Blend 1"…), where they are; its index.
    pub fn group_range(&mut self, range: Range<usize>, name: impl Fn(u32) -> String) -> usize {
        let depth = self.layers[range.start].depth;
        let held = self.layers[range.clone()]
            .iter()
            .filter_map(Layer::content_bounds)
            .reduce(PixelRect::union);
        for l in &mut self.layers[range.clone()] {
            l.depth += 1;
        }
        let name = self.unused_name(name);
        let mut group = self.make_layer(name, RgbaImage::new(0, 0), (0, 0));
        group.kind = LayerKind::Group { expanded: true };
        (group.depth, group.blend) = (depth, BlendMode::PassThrough);
        if let Some(b) = held {
            group.offset = (b.x, b.y);
        }
        self.layers.insert(range.end, group);
        self.active = range.end;
        self.fix_depths();
        self.mark_modified();
        range.end
    }
}

/// Names of copies, "Logo copy", then "Logo copy 2"…, each one no layer
/// has, without looking through all the layers for each.
pub struct CopyNamer {
    used: HashSet<String>,
    /// For each stem, the number to try next.
    next: HashMap<String, u32>,
}

impl CopyNamer {
    /// The name of a new copy of a layer named `name` (taken).
    pub fn name(&mut self, name: &str) -> String {
        let stem = layers::copy_stem(name);
        let n = self.next.entry(stem.to_owned()).or_insert(1);
        loop {
            let candidate = if *n == 1 {
                t!("doc-layer-copy-name", name = stem)
            } else {
                t!("tools5-layer-copy-numbered", name = stem, number = *n)
            };
            *n += 1;
            if self.used.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{Bounds, Live, Paint, ShapeKind, ShapeStroke};
    use image::Rgba;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Shape {
        let live = Live::new(ShapeKind::Rectangle, Bounds::of(pt(x0, y0), pt(x1, y1)));
        Shape::live(live, Paint::Color([255, 0, 0]), ShapeStroke::default())
    }

    #[test]
    fn copies_are_gathered_and_grouped() {
        let mut doc = Document::new(RgbaImage::from_pixel(80, 60, Rgba([255; 4])), None);
        doc.add_shape_layer("A".into(), "A", rect(10.0, 10.0, 20.0, 20.0));
        doc.add_layer("L".into(), RgbaImage::new(1, 1), (0, 0));
        doc.add_shape_layer("B".into(), "B", rect(40.0, 10.0, 50.0, 20.0));
        let (a, b) = (doc.layers[1].id, doc.layers[3].id);
        assert_eq!(doc.layers.len(), 4);
        let s = doc.shape_in_canvas(1).unwrap();
        assert_eq!(s.path.bounds().unwrap().min, pt(10.0, 10.0));
        // Side by side where B was.
        let r = doc.gather_layers(&[b, a]);
        assert_eq!(r, 2..4);
        assert_eq!((doc.layers[2].id, doc.layers[3].id), (a, b));
        // A copy of A above it, moved.
        let mut moved = s.clone();
        moved.translate(pt(5.0, 0.0));
        let c = doc.insert_shape_copy(2, moved, "A copy".into(), 3);
        assert_eq!(c, 3);
        let shown = doc.shape_in_canvas(3).unwrap();
        assert_eq!(shown.path.bounds().unwrap().min, pt(15.0, 10.0));
        // The three in a group.
        let g = doc.group_range(2..5, |n| format!("Group {n}"));
        assert_eq!((g, doc.layers.len()), (5, 6));
        assert!(doc.layers[5].is_group() && doc.layers[2..5].iter().all(|l| l.depth == 1));
        assert_eq!(doc.layers[5].name, "Group 1");
        // A shape put back in place.
        doc.put_shape(2, rect(0.0, 0.0, 4.0, 4.0));
        assert_eq!(
            doc.shape_in_canvas(2).unwrap().path.bounds().unwrap().max,
            pt(4.0, 4.0)
        );
    }
}
