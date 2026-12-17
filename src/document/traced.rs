//! Image Trace's result: shape layers added at once.

use super::*;

impl Document {
    /// Shape layers above the active one (canvas coordinates), the first at
    /// the bottom, in a new group named `group` if given: the history step
    /// `step`. The group (or the top layer) becomes the active layer.
    pub fn add_traced_layers(
        &mut self,
        step: String,
        group: Option<String>,
        shapes: Vec<(String, Shape)>,
    ) {
        self.checkpoint(step);
        let grouped = group.is_some();
        if let Some(name) = group {
            let mut g = self.make_layer(name, RgbaImage::new(0, 0), (0, 0));
            g.kind = LayerKind::Group { expanded: true };
            g.blend = BlendMode::PassThrough;
            self.insert_layer(g);
        }
        let limit = self.shape_limit();
        for (name, shape) in shapes {
            let mut layer = self.make_layer(name, RgbaImage::new(0, 0), (0, 0));
            layer.set_shape(shape, limit);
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
