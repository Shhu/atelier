//! What drawing an SVG's tree at a size asks of the renderer, found from
//! the tree before it draws: the memory of a tile (the layers isolated
//! groups, filters, masks and clipping paths nest, a pattern's tile, an
//! image decoded) and the work (pixels each element covers, and what
//! every tile touching it does again). Rendering is cut into tiles small
//! enough for one to be done quickly (Cancel and the progress land
//! between them), and refused past what any drawing needs.
//!
//! Resources (patterns, masks, clipping paths, filter images, SVGs
//! within) are costed once each, in their own units, and scaled where
//! they are used: a crafted chain of patterns each using the next twice
//! costs its length, not two to its length, to count. A raster image's
//! decoding is not scaled: the renderer decodes it whole wherever it
//! is, however small it is drawn.

use std::collections::HashMap;

use usvg::filtra_types::Primitive;
use usvg::{Group, ImageKind, Node, Paint, Rect, Transform};

/// Work of a tile, in about a nanosecond each (a pixel blended): past it,
/// smaller tiles.
pub const TILE_WORK: f64 = 1e8;

/// Most work of a whole rendering.
pub const MAX_WORK: f64 = 6e10;

/// Work of looking at an element, for every tile.
const NODE_WORK: f64 = 20.0;

/// Work of a path's segment, for every tile drawing it.
const SEGMENT_WORK: f64 = 4.0;

/// Work per pixel of a filter (its region made, converted to linear RGB
/// and back), and of each of its primitives.
const FILTER_WORK: f64 = 4.0;
const PRIMITIVE_WORK: f64 = 4.0;

/// Layers within a filter reach two tiles around the one drawn: bands
/// five times as high.
const FILTER_REACH: f64 = 5.0;

/// The largest tile, for an SVG within an image (drawn on a layer the
/// tile's size).
const MAX_TILE_PIXELS: f64 = 2048.0 * 2048.0;

/// The cost of a rendering (see the module).
#[derive(Debug, Default)]
pub struct Census {
    /// Work proportional to the pixels covered, done once.
    pub area: f64,
    /// Work every tile touching an element does again, summed over the
    /// elements times 1, the width, the height and the area they cover
    /// (in pixels): a tile of `w` × `h` touches about (1 + ew / w) ×
    /// (1 + eh / h) of them.
    fixed: [f64; 4],
    /// Elements looked at by every tile.
    visits: f64,
    /// Bytes per pixel of a tile for the layers nested deepest.
    pub layers: f64,
    /// Bytes beside them, at most at once (a pattern's tile).
    pub memory: f64,
    /// Bytes of the largest raster image decoded, at its own size
    /// whatever the size it is drawn at.
    pub decoded: f64,
    /// Filters: their layers reach past the tile drawn.
    pub filtered: bool,
    /// Of the elements drawn in one go (no Cancel within): most work
    /// done again per tile, most work, most work per pixel covered.
    most_fixed: f64,
    most_work: f64,
    most_density: f64,
    /// Pixels of the rendering.
    canvas: f64,
}

/// What some elements cost: work proportional to the pixels covered
/// (for a resource: per unit of area at the scale used), work done again
/// per tile (per use), layers and memory.
#[derive(Clone, Copy, Debug, Default)]
struct Sum {
    area: f64,
    fixed: f64,
    /// Bytes per pixel of the layer drawn on (deepest).
    layers: f64,
    /// Bytes beside it (for a resource: per unit of area).
    memory: f64,
    /// Bytes of the largest raster image decoded (never scaled: the
    /// renderer decodes it whole however small it is drawn).
    decoded: f64,
    filtered: bool,
}

/// Where elements are measured: on the rendering (through the map to
/// its pixels, clipped to it), or in a resource's own units.
#[derive(Clone, Copy)]
enum Space {
    Canvas { map: Transform, w: f64, h: f64 },
    Local,
}

impl Space {
    /// Pixels (or units) of `r` (in the tree's coordinates) and its box;
    /// `filtered`: on a filter's layer, which reaches two tiles (bands as
    /// wide as the drawing) left and right.
    fn rect(&self, r: Rect, filtered: bool) -> Option<(f64, f64, f64)> {
        match *self {
            Space::Canvas { map, w, h } => {
                let r = r.transform(map)?;
                let (left, right) = if filtered { (-2.0 * w, 3.0 * w) } else { (0.0, w) };
                let x = (f64::from(r.right()).min(right) - f64::from(r.left()).max(left)).max(0.0);
                let y = (f64::from(r.bottom()).min(h) - f64::from(r.top()).max(0.0)).max(0.0);
                Some((x * y, x, y))
            }
            Space::Local => {
                let (x, y) = (f64::from(r.width()), f64::from(r.height()));
                Some((x * y, x, y))
            }
        }
    }

    /// How many times wider than the drawing a filter's layer of `x`
    /// pixels is (at least once).
    fn wider(&self, x: f64) -> f64 {
        match *self {
            Space::Canvas { w, .. } => (x / w.max(1.0)).max(1.0),
            Space::Local => 1.0,
        }
    }

    /// How `t` (from a resource's units) scales areas.
    fn scale(&self, t: Transform) -> f64 {
        let t = match *self {
            Space::Canvas { map, .. } => map.pre_concat(t),
            Space::Local => t,
        };
        f64::from(t.sx * t.sy - t.kx * t.ky).abs()
    }
}

/// Walks trees, resources costed once each.
struct Walker {
    resources: HashMap<usize, Sum>,
}

impl Census {
    /// The tree drawn through `map` (its coordinates to pixels) over `w`
    /// × `h` pixels.
    pub fn of(tree: &usvg::Tree, map: Transform, (w, h): (u32, u32)) -> Self {
        let (w, h) = (f64::from(w), f64::from(h));
        let space = Space::Canvas { map, w, h };
        let mut census = Census {
            canvas: (w * h).max(1.0),
            ..Census::default()
        };
        let mut walker = Walker {
            resources: HashMap::new(),
        };
        // As the renderer goes: into groups drawn straight on the tile,
        // the others (and every shape) drawn in one go.
        let mut groups = vec![tree.root()];
        while let Some(g) = groups.pop() {
            for node in g.children() {
                census.visits += 1.0;
                if let Node::Group(child) = node
                    && !child.should_isolate()
                {
                    groups.push(child);
                    continue;
                }
                let Some((px, ew, eh)) = node.abs_layer_bounding_box().and_then(|r| space.rect(r.to_rect(), false))
                else {
                    continue;
                };
                let sum = walker.walk(std::slice::from_ref(node), space, 0.0);
                census.add(sum, px, ew, eh);
            }
        }
        census
    }

    /// One element drawn in one go, covering `px` pixels (`ew` × `eh`).
    fn add(&mut self, sum: Sum, px: f64, ew: f64, eh: f64) {
        self.area += sum.area;
        for (f, k) in self.fixed.iter_mut().zip([1.0, ew, eh, ew * eh]) {
            *f += sum.fixed * k;
        }
        self.layers = self.layers.max(sum.layers);
        self.memory = self.memory.max(sum.memory);
        self.decoded = self.decoded.max(sum.decoded);
        self.filtered |= sum.filtered;
        self.most_fixed = self.most_fixed.max(sum.fixed);
        self.most_work = self.most_work.max(sum.area);
        if px > 0.0 {
            self.most_density = self.most_density.max(sum.area / px);
        }
    }

    /// Work of a tile of `w` × `h` pixels, at most (its share of the whole,
    /// or of an element drawn in one go: none can be cancelled midway).
    pub fn tile_work(&self, w: u32, h: u32) -> f64 {
        let px = f64::from(w) * f64::from(h);
        let share = self.area * (px / self.canvas).min(1.0);
        let one = self.most_fixed + self.most_work.min(self.most_density * px);
        share.max(one)
    }

    /// Work of the whole rendering in tiles of `w` × `h` pixels.
    pub fn work(&self, w: u32, h: u32, tiles: u64) -> f64 {
        let (w, h) = (f64::from(w).max(1.0), f64::from(h).max(1.0));
        let [f, fw, fh, fwh] = self.fixed;
        self.area + f + fw / w + fh / h + fwh / (w * h) + self.visits * NODE_WORK * tiles as f64
    }
}

/// How many times what lies within a filter (or not) is drawn.
fn reach(filtered: bool) -> f64 {
    if filtered { FILTER_REACH } else { 1.0 }
}

impl Walker {
    /// The cost of `nodes` (and all within), measured in `space`, drawn
    /// on layers `layers` bytes per pixel deep already.
    fn walk(&mut self, nodes: &[Node], space: Space, layers: f64) -> Sum {
        let mut sum = Sum {
            layers,
            ..Sum::default()
        };
        // Nodes, the layers above them, within a filter.
        let mut stack: Vec<(&Node, f64, bool)> = nodes.iter().rev().map(|n| (n, layers, false)).collect();
        let mut texts: Vec<(&Group, f64, bool)> = Vec::new();
        loop {
            let (group, above, filtered) = match stack.pop() {
                Some((node, above, filtered)) => {
                    sum.fixed += NODE_WORK;
                    match node {
                        Node::Group(g) => (g.as_ref(), above, filtered),
                        Node::Text(t) => (t.flattened(), above, filtered),
                        Node::Path(p) => {
                            self.path(p, space, reach(filtered), &mut sum);
                            continue;
                        }
                        Node::Image(i) => {
                            self.image(i, space, above, reach(filtered), &mut sum);
                            continue;
                        }
                    }
                }
                None => match texts.pop() {
                    Some(t) => t,
                    None => break,
                },
            };
            let (above, filtered) = self.group(group, space, above, filtered, &mut sum);
            for child in group.children().iter().rev() {
                match child {
                    // Laid out: its own group.
                    Node::Text(t) => texts.push((t.flattened(), above, filtered)),
                    _ => stack.push((child, above, filtered)),
                }
            }
        }
        sum
    }

    /// A group's own cost (its layer, filters, mask, clipping path); the
    /// layers its children are drawn on, within a filter.
    fn group(&mut self, g: &Group, space: Space, above: f64, filtered: bool, sum: &mut Sum) -> (f64, bool) {
        if !g.should_isolate() {
            return (above, filtered);
        }
        let filtered = filtered || !g.filters().is_empty();
        sum.filtered |= filtered;
        let reach = reach(filtered);
        let (px, wide, _) = g.abs_layer_bounding_box().and_then(|r| space.rect(r.to_rect(), filtered)).unwrap_or_default();
        let px = px * reach;
        let primitives = g.filters().iter().map(|f| FILTER_WORK + f.nodes().len() as f64 * PRIMITIVE_WORK);
        let mut bytes = 4.0;
        // The layer made, put down.
        sum.area += px * (4.0 + primitives.sum::<f64>());
        if !g.filters().is_empty() {
            bytes += 12.0;
        }
        let at = g.abs_transform();
        let mut resources: Vec<(&Group, Transform)> = Vec::new();
        for f in g.filters() {
            for node in f.nodes() {
                if let Primitive::Image(root) = &node.primitive {
                    resources.push((root, at));
                }
            }
        }
        let mut mask = g.mask();
        while let Some(m) = mask {
            bytes += 5.0;
            sum.area += px * 4.0;
            resources.push((m.root(), at));
            mask = m.mask();
        }
        let mut clip = g.clip_path();
        while let Some(c) = clip {
            bytes += 4.0;
            sum.area += px * 3.0;
            resources.push((c.root(), at.pre_concat(c.transform())));
            clip = c.clip_path();
        }
        let layers = above + bytes * reach * if filtered { space.wider(wide) } else { 1.0 };
        sum.layers = sum.layers.max(layers);
        for (root, t) in resources {
            // Drawn on a layer of the group's size: at most each of its
            // elements over all of it.
            let r = self.resource(root);
            sum.area += (r.area * space.scale(t)).min((r.fixed / NODE_WORK + 1.0) * px);
            sum.fixed += r.fixed;
            sum.layers = sum.layers.max(layers + r.layers * reach);
            sum.memory = sum.memory.max(r.memory * space.scale(t));
            sum.decoded = sum.decoded.max(r.decoded);
            sum.filtered |= r.filtered;
        }
        (layers, filtered)
    }

    /// A path, drawn `reach` times (within a filter, by each tile its
    /// layer reaches).
    fn path(&mut self, p: &usvg::Path, space: Space, reach: f64, sum: &mut Sum) {
        let bbox = p.abs_stroke_bounding_box().or(p.abs_bounding_box());
        let px = bbox.and_then(|r| space.rect(r, reach > 1.0)).map_or(0.0, |r| r.0) * reach;
        // Transformed again by every tile drawing it.
        sum.fixed += p.data().len() as f64 * SEGMENT_WORK;
        let paints = [p.fill().map(|f| (f.paint(), f.opacity().get())), p.stroke().map(|s| (s.paint(), s.opacity().get()))];
        for (paint, opacity) in paints.into_iter().flatten() {
            // About a nanosecond each: an opaque color is copied, others
            // blended.
            let weight = match paint {
                Paint::Color(_) if opacity >= 1.0 => 0.25,
                Paint::Color(_) => 2.5,
                Paint::LinearGradient(_) | Paint::RadialGradient(_) => 3.0,
                Paint::Pattern(pattern) => {
                    // Its tile made again for every tile drawing the path.
                    let scale = space.scale(p.abs_transform().pre_concat(pattern.transform()));
                    let rect = pattern.rect();
                    let tile = f64::from(rect.width()) * f64::from(rect.height()) * scale;
                    let r = self.resource(pattern.root());
                    sum.fixed += tile * 2.0 + r.area * scale + r.fixed;
                    sum.memory = sum.memory.max(tile * (4.0 + r.layers) + r.memory * scale);
                    sum.decoded = sum.decoded.max(r.decoded);
                    sum.filtered |= r.filtered;
                    3.0
                }
            };
            sum.area += px * weight;
        }
    }

    fn image(&mut self, i: &usvg::Image, space: Space, above: f64, reach: f64, sum: &mut Sum) {
        let px = space.rect(i.abs_bounding_box(), reach > 1.0).map_or(0.0, |r| r.0) * reach;
        sum.area += px * 2.0;
        match i.kind() {
            ImageKind::SVG(tree) => {
                // Drawn whole on a layer the tile's size, for every tile.
                let r = self.resource(tree.root());
                let scale = space.scale(i.abs_transform());
                sum.area += r.area * scale * reach;
                sum.fixed += r.fixed + MAX_TILE_PIXELS * 2.0;
                sum.layers = sum.layers.max(above + 4.0 + r.layers);
                sum.memory = sum.memory.max(r.memory * scale);
                sum.decoded = sum.decoded.max(r.decoded);
                sum.filtered |= r.filtered;
            }
            _ => {
                // Decoded whole again by every tile drawing it, however
                // small it is drawn (within a resource too).
                let size = i.size();
                let decoded = f64::from(size.width()) * f64::from(size.height());
                sum.fixed += decoded * 4.0;
                sum.decoded = sum.decoded.max(decoded * 8.0);
            }
        }
    }

    /// The cost of a resource's elements, in its own units, once.
    fn resource(&mut self, root: &Group) -> Sum {
        let key = root as *const Group as usize;
        if let Some(r) = self.resources.get(&key) {
            return *r;
        }
        let r = self.walk(root.children(), Space::Local, 0.0);
        self.resources.insert(key, r);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(body: &str) -> usvg::Tree {
        let data = crate::svg::tests::svg("1000", "1000", body);
        let resolvers = usvg::Resolvers::default();
        usvg::Tree::from_data(&data, &usvg::Options::default(), &resolvers).unwrap()
    }

    /// Nested layers add up; a full canvas of fills is its area times
    /// their number; a pattern used by many is costed once.
    #[test]
    fn costs_follow_the_drawing() {
        let one = Census::of(&tree("<rect width=\"1000\" height=\"1000\"/>"), Transform::identity(), (1000, 1000));
        assert!((one.area - 0.25e6).abs() < 1e4, "{one:?}");
        assert_eq!(one.layers, 0.0);
        let nested = tree(&format!("{}<rect width=\"1000\" height=\"1000\"/>{}", "<g opacity=\"0.5\">".repeat(10), "</g>".repeat(10)));
        let nested = Census::of(&nested, Transform::identity(), (1000, 1000));
        assert_eq!(nested.layers, 40.0);
        assert!(nested.area > 30e6, "{nested:?}");
        // Half the size, a quarter of the work (an opaque fill: a quarter
        // of a unit a pixel).
        let half = Census::of(&tree("<rect width=\"1000\" height=\"1000\"/>"), Transform::from_scale(0.5, 0.5), (500, 500));
        assert!((half.area - 0.0625e6).abs() < 1e4);
        // 24 patterns, each tile filled twice with the next: costed
        // in an instant, the work as large as it is.
        let mut body = String::new();
        for i in 0..24 {
            body += &format!(
                "<pattern id=\"p{i}\" width=\"100\" height=\"100\" patternUnits=\"userSpaceOnUse\">\
                 <rect width=\"50\" height=\"100\" fill=\"url(#p{n})\"/>\
                 <rect x=\"50\" width=\"50\" height=\"100\" fill=\"url(#p{n})\"/></pattern>",
                n = i + 1
            );
        }
        body += "<pattern id=\"p24\" width=\"10\" height=\"10\"/><rect width=\"1000\" height=\"1000\" fill=\"url(#p0)\"/>";
        let patterns = tree(&body);
        let started = std::time::Instant::now();
        let patterns = Census::of(&patterns, Transform::identity(), (1000, 1000));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(patterns.work(1000, 1000, 1) > MAX_WORK, "{patterns:?}");
    }
}
