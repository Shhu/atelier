//! What the clipboard commands take and give: Copy (the active layer or
//! its targeted mask), Copy Merged (everything visible), and the pasted
//! layers, in place or into the selection. Without a selection, Copy takes
//! the selected layers themselves ([`LayerClip`]).

use std::collections::HashMap;
use std::sync::Arc;

use image::{GrayImage, RgbaImage};

use super::{Document, Layer, LayerKind, Mask, PixelRect, intersect, next_rev};
use crate::compose::{self, FullSize, Options};
use crate::pixel_ops::scale;
use crate::selection::Selection;

impl Document {
    /// What Copy takes ([`Self::copied_pixels`]), with its box on the
    /// canvas (where Paste in Place puts it back).
    pub fn copied(&self, selection: Option<&Selection>) -> Option<(RgbaImage, PixelRect)> {
        let r = match selection {
            Some(s) => s.bounds(self.full_rect())?,
            None if self.mask_targeted() => self.full_rect(),
            None => self.active_layer().content_bounds()?,
        };
        Some((self.copied_pixels(selection)?, r))
    }

    /// Copy Merged: the visible layers together inside the selection (all
    /// of the canvas without one), with its box.
    pub fn merged_pixels(&self, selection: Option<&Selection>) -> Option<(RgbaImage, PixelRect)> {
        let canvas = self.full_rect();
        let r = match selection {
            Some(s) => intersect(s.bounds(canvas)?, canvas)?,
            None => canvas,
        };
        let mut image = self.composite(r, None);
        if let Some(s) = selection.filter(|s| s.inverted || s.mask.is_some()) {
            for (x, y, p) in image.enumerate_pixels_mut() {
                p.0[3] = scale(p.0[3], s.coverage(r.x + x as i64, r.y + y as i64));
            }
        }
        image.pixels().any(|p| p.0[3] > 0).then_some((image, r))
    }

    /// Paste in Place: `image` as a new layer at `offset` (canvas
    /// coordinates). One history step.
    pub fn paste_at(&mut self, step: String, name: String, image: RgbaImage, offset: (i64, i64)) {
        self.add_layer_as(step, name, image, offset);
    }

    /// Paste Into: `image` as a new layer centered on the selection, shown
    /// only inside it by a layer mask (unlinked, to move the pasted pixels
    /// in it). One history step.
    pub fn paste_into(
        &mut self,
        step: String,
        name: String,
        image: RgbaImage,
        selection: &Selection,
    ) {
        let canvas = self.full_rect();
        let Some(r) = selection.bounds(canvas) else {
            return self.add_centered_layer(step, name, image);
        };
        let offset = (
            r.x + (r.w as i64 - image.width() as i64) / 2,
            r.y + (r.h as i64 - image.height() as i64) / 2,
        );
        self.add_layer_as(step, name, image, offset);
        let coverage = GrayImage::from_fn(r.w, r.h, |x, y| {
            image::Luma([selection.coverage(r.x + x as i64, r.y + y as i64)])
        });
        let layer = self.active_layer_mut();
        let mut mask = Mask::new(coverage, (r.x, r.y), 0, layer.offset);
        mask.set_linked(false, layer.offset);
        layer.mask = Some(mask);
    }
}

/// Layers copied as they are (Copy without a selection): a shape stays
/// vector, a text editable, a smart object keeps its contents, a group its
/// layers; styles, masks, blending and opacity kept. Apart from any
/// document, to paste into any.
#[derive(Clone)]
pub struct LayerClip {
    /// Bottom up, their depths counted from the clip's top level.
    layers: Vec<Layer>,
    /// Box of their pixels on the canvas copied from (Paste centers it).
    bounds: Option<PixelRect>,
    /// What shapes and smart objects were rendered within (canvas
    /// coordinates of the document copied from).
    limit: PixelRect,
}

impl LayerClip {
    /// The layers at its top level (a group counts as one).
    pub fn count(&self) -> usize {
        self.layers.iter().filter(|l| l.depth == 0).count()
    }

    /// The name of its only top-level layer.
    pub fn name(&self) -> Option<&str> {
        let mut top = self.layers.iter().filter(|l| l.depth == 0);
        match (top.next(), top.next()) {
            (Some(l), None) => Some(&l.name),
            _ => None,
        }
    }

    /// Box of their pixels where they were copied from.
    pub fn bounds(&self) -> Option<PixelRect> {
        self.bounds
    }

    /// The bytes of pixels only it holds (their document closed, or
    /// changed since): what it adds to the memory used.
    pub fn held_bytes(&self) -> usize {
        let held = |l: &&Layer| match &l.pixels {
            super::Pixels::Image(i) => Arc::strong_count(i) == 1,
            super::Pixels::Cover(c, _) => Arc::strong_count(c) == 1,
        };
        self.layers.iter().filter(held).map(Layer::pixel_bytes).sum()
    }
}

impl Document {
    /// Copy without a selection: layers `indices` (a group with its
    /// layers) as a [`LayerClip`], and what they show together on their own
    /// with its box (for other programs; `None` if nothing shows or too
    /// large).
    pub fn copy_layers(&self, indices: &[usize]) -> Option<(LayerClip, Option<(RgbaImage, PixelRect)>)> {
        let n = self.layers.len();
        let mut taken = vec![false; n];
        for &i in indices.iter().filter(|&&i| i < n) {
            for j in self.block(i) {
                taken[j] = true;
            }
        }
        let chosen: Vec<usize> = (0..n).filter(|&i| taken[i]).collect();
        if chosen.is_empty() {
            return None;
        }
        // Depths among the copied groups only.
        let depth = |i: usize| {
            let mut d = 0;
            let mut at = self.parent(i);
            while let Some(j) = at {
                d += u32::from(taken[j]);
                at = self.parent(j);
            }
            d
        };
        // A clipped layer stays clipped with its base, copied too, just below.
        let mut clipped = vec![false; n];
        for &i in &chosen {
            let l = &self.layers[i];
            clipped[i] = l.clipped
                && i > 0
                && taken[i - 1]
                && self.layers[i - 1].depth == l.depth
                && (!self.layers[i - 1].clipped || clipped[i - 1]);
        }
        let layers: Vec<Layer> = chosen
            .iter()
            .map(|&i| {
                let mut l = self.layers[i].copy_as(self.layers[i].id);
                l.depth = depth(i);
                l.clipped = clipped[i];
                l.shed();
                l
            })
            .collect();
        let bounds = (chosen.iter())
            .filter_map(|&i| self.layers[i].content_bounds())
            .reduce(PixelRect::union);
        let image = match indices {
            // One layer: its own pixels, as when copied from a selection.
            [_] if !self.layers[chosen[chosen.len() - 1]].is_group() => self.copied(None),
            _ => self.merge_region(chosen.iter().copied()).ok().and_then(|r| {
                let plan = compose::plan(&layers, self.full_rect(), &mut FullSize, &Options::default());
                let image = plan.render(r);
                image.pixels().any(|p| p.0[3] > 0).then_some((image, r))
            }),
        };
        let mut layers = layers;
        for l in &mut layers {
            l.shed();
        }
        let clip = LayerClip {
            layers,
            bounds,
            limit: self.shape_limit(),
        };
        Some((clip, image))
    }

    /// Paste of a [`LayerClip`]: its layers above the active one, in its
    /// group (as a new layer goes), moved by `shift`, the topmost active.
    /// Chained layers stay chained among themselves, smart objects become
    /// their own (as New Smart Object via Copy). One history step. Returns
    /// the ids of the layers at its top level.
    pub fn paste_layers(&mut self, step: String, clip: &LayerClip, shift: (i64, i64)) -> Vec<u64> {
        self.checkpoint(step);
        let (at, depth, clipping) = match self.layers.get(self.active) {
            None => (0, 0, false),
            Some(a) if matches!(a.kind, LayerKind::Group { expanded: true }) => {
                (self.active, a.depth + 1, false)
            }
            Some(a) => (self.active + 1, a.depth, a.clipped),
        };
        let mut links = HashMap::new();
        let mut contents = HashMap::new();
        let mut top = Vec::new();
        let mut pasted = Vec::with_capacity(clip.layers.len());
        for l in &clip.layers {
            self.next_id += 1;
            let mut c = l.copy_as(self.next_id);
            if c.depth == 0 {
                top.push(c.id);
                // Inside a clipping group, as a new layer would be.
                c.clipped |= clipping && !c.is_group();
            }
            c.depth += depth;
            if c.depth > 0 {
                c.artboard = None;
            }
            c.translate(shift.0, shift.1);
            if let Some(k) = c.link {
                let count = clip.layers.iter().filter(|o| o.link == Some(k)).count();
                c.link = (count > 1).then(|| {
                    *links.entry(k).or_insert_with(|| {
                        self.next_id += 1;
                        self.next_id
                    })
                });
            }
            if let Some(s) = c.smart.as_deref_mut() {
                s.contents.id = *contents.entry(s.contents.id).or_insert_with(next_rev);
            }
            pasted.push(c);
        }
        let n = pasted.len();
        self.layers.splice(at..at, pasted);
        self.active = at + n - 1;
        self.fix_depths();
        // Rendered again where the area they could show in differs.
        let limit = self.shape_limit();
        let ids: Vec<u64> = self.layers[at..at + n].iter().map(|l| l.id).collect();
        self.refresh_shapes(Some(ids.as_slice()));
        if clip.limit.translate(shift.0, shift.1) != limit {
            for l in &mut self.layers[at..at + n] {
                if l.smart.is_some() {
                    l.render_smart(limit);
                }
            }
        }
        top
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn copy_merged_takes_what_shows_inside_the_selection() {
        let mut doc = Document::new(RgbaImage::from_pixel(10, 10, Rgba([255, 0, 0, 255])), None);
        doc.add_layer(
            "top".into(),
            RgbaImage::from_pixel(2, 2, Rgba([0, 0, 255, 255])),
            (4, 4),
        );
        let rect = PixelRect {
            x: 3,
            y: 3,
            w: 4,
            h: 4,
        };
        let (image, at) = doc.merged_pixels(Some(&rect.into())).unwrap();
        assert_eq!(at, rect);
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 1).0, [0, 0, 255, 255]);
        // Copy takes the active layer only, from its own box.
        let (image, at) = doc.copied(None).unwrap();
        assert_eq!((image.dimensions(), (at.x, at.y)), ((2, 2), (4, 4)));
    }
}
