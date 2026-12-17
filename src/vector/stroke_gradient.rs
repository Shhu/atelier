//! A gradient on a stroke, laid as Illustrator lays it: within the stroke
//! (over the shape's box, like a fill), along it (from the path's start to
//! its end) or across it (from one edge of the stroke to the other).

use super::geom::{Path, Pt, pt};

/// How a stroke's gradient lies on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokeGradient {
    /// Over the shape's box, as a fill would be.
    #[default]
    Within,
    /// From the start of each component to its end.
    Along,
    /// From one edge of the stroke to the other.
    Across,
}

/// A piece of the flattened outline.
struct Piece {
    a: Pt,
    b: Pt,
    /// Distance along its component to `a`.
    start: f32,
    /// Length of its component.
    total: f32,
}

/// Where each point near the outline is on it: how far along, how far to
/// the side. Pieces sorted into a grid of cells.
pub struct StrokeMap {
    pieces: Vec<Piece>,
    origin: Pt,
    cell: f32,
    cols: usize,
    rows: usize,
    cells: Vec<Vec<u32>>,
}

/// Flattening tolerance (px).
const TOLERANCE: f32 = 0.1;
/// Cells at most.
const MAX_CELLS: usize = 1 << 20;

impl StrokeMap {
    /// For points at most `reach` px from the outline of `path`.
    pub fn new(path: &Path, reach: f32) -> StrokeMap {
        let mut pieces = Vec::new();
        for s in &path.subpaths {
            let mut points = s.flatten(TOLERANCE);
            if points.len() < 2 {
                continue;
            }
            if s.closed {
                points.push(points[0]);
            }
            let total: f32 = points.windows(2).map(|w| w[0].dist(w[1])).sum();
            let mut start = 0.0;
            for w in points.windows(2) {
                let len = w[0].dist(w[1]);
                if !len.is_finite() {
                    continue;
                }
                pieces.push(Piece {
                    a: w[0],
                    b: w[1],
                    start,
                    total,
                });
                start += len;
            }
        }
        let reach = if reach.is_finite() {
            reach.max(1.0)
        } else {
            1.0
        };
        let bounds = path.bounds();
        let (origin, size) = match bounds {
            Some(b) if b.min.x.is_finite() && b.max.x.is_finite() => {
                let b = b.expand(reach);
                (b.min, pt(b.width(), b.height()))
            }
            _ => (pt(0.0, 0.0), pt(1.0, 1.0)),
        };
        // Cells about the reach wide, not too many.
        let mut cell = (reach * 2.0).max(4.0);
        while ((size.x / cell).ceil() * (size.y / cell).ceil()) as usize > MAX_CELLS {
            cell *= 2.0;
        }
        let cols = ((size.x / cell).ceil() as usize).max(1);
        let rows = ((size.y / cell).ceil() as usize).max(1);
        let mut cells = vec![Vec::new(); cols * rows];
        let at = |v: f32, o: f32, n: usize| (((v - o) / cell).floor().max(0.0) as usize).min(n - 1);
        // Each piece in the cells it passes within `reach` of (in each
        // direction): a row of cells gets the part of the piece within the
        // reach of its band, widened by the reach (a long diagonal piece
        // crosses a few cells per row, not its whole box).
        for (i, p) in pieces.iter().enumerate() {
            let (y0, y1) = (p.a.y.min(p.b.y) - reach, p.a.y.max(p.b.y) + reach);
            for y in at(y0, origin.y, rows)..=at(y1, origin.y, rows) {
                let top = origin.y + y as f32 * cell - reach;
                let Some((xa, xb)) = x_within(p.a, p.b, top, top + cell + 2.0 * reach) else {
                    continue;
                };
                for x in at(xa - reach, origin.x, cols)..=at(xb + reach, origin.x, cols) {
                    cells[y * cols + x].push(i as u32);
                }
            }
        }
        StrokeMap {
            pieces,
            origin,
            cell,
            cols,
            rows,
            cells,
        }
    }

    /// Fraction (0..1) of its component's length at the nearest point of
    /// the outline, and the distance to it (positive on the right of the
    /// path's direction, on screen). `None` far from the outline.
    pub fn locate(&self, p: Pt) -> Option<(f32, f32)> {
        let x = ((p.x - self.origin.x) / self.cell).floor();
        let y = ((p.y - self.origin.y) / self.cell).floor();
        if !(x >= 0.0 && y >= 0.0 && (x as usize) < self.cols && (y as usize) < self.rows) {
            return None;
        }
        let mut best: Option<(f32, f32, f32)> = None;
        for &i in &self.cells[y as usize * self.cols + x as usize] {
            let piece = &self.pieces[i as usize];
            let d = piece.b - piece.a;
            let l2 = d.dot(d);
            let t = if l2 > 0.0 {
                ((p - piece.a).dot(d) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q = piece.a + d * t;
            let dist = p.dist(q);
            if best.is_none_or(|b| dist < b.2) {
                let cross = d.x * (p.y - piece.a.y) - d.y * (p.x - piece.a.x);
                let along = (piece.start + t * l2.sqrt()) / piece.total.max(1e-6);
                let side = if cross >= 0.0 { dist } else { -dist };
                best = Some((along.clamp(0.0, 1.0), side, dist));
            }
        }
        best.map(|(along, side, _)| (along, side))
    }
}

/// The span of x of the part of segment `a`–`b` between heights `top` and
/// `bottom`, if any.
fn x_within(a: Pt, b: Pt, top: f32, bottom: f32) -> Option<(f32, f32)> {
    let dy = b.y - a.y;
    let (t0, t1) = if dy.abs() < 1e-6 {
        if a.y < top || a.y > bottom {
            return None;
        }
        (0.0, 1.0)
    } else {
        let (u, v) = ((top - a.y) / dy, (bottom - a.y) / dy);
        (u.min(v).max(0.0), u.max(v).min(1.0))
    };
    if t0 > t1 {
        return None;
    }
    let (xa, xb) = (a.x + (b.x - a.x) * t0, a.x + (b.x - a.x) * t1);
    Some((xa.min(xb), xa.max(xb)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::geom::{Anchor, SubPath};

    #[test]
    fn points_are_located_along_and_across_the_outline() {
        // A line from (10, 10) to (110, 10).
        let path = Path {
            subpaths: vec![SubPath::new(
                vec![
                    Anchor::corner(pt(10.0, 10.0)),
                    Anchor::corner(pt(110.0, 10.0)),
                ],
                false,
            )],
        };
        let m = StrokeMap::new(&path, 5.0);
        let (along, side) = m.locate(pt(35.0, 13.0)).unwrap();
        assert!((along - 0.25).abs() < 1e-3 && (side - 3.0).abs() < 1e-3);
        let (along, side) = m.locate(pt(110.0, 8.0)).unwrap();
        assert!((along - 1.0).abs() < 1e-3 && (side + 2.0).abs() < 1e-3);
        assert!(m.locate(pt(60.0, 40.0)).is_none());
        // A closed square: around from its first corner.
        let square = Path {
            subpaths: vec![SubPath::polygon([
                pt(0.0, 0.0),
                pt(40.0, 0.0),
                pt(40.0, 40.0),
                pt(0.0, 40.0),
            ])],
        };
        let m = StrokeMap::new(&square, 3.0);
        let (along, _) = m.locate(pt(40.0, 20.0)).unwrap();
        assert!((along - 0.375).abs() < 1e-3, "{along}");
        let (along, _) = m.locate(pt(0.5, 20.0)).unwrap();
        assert!((along - 0.875).abs() < 1e-3, "{along}");
    }

    #[test]
    fn a_stroke_gradient_lies_within_along_or_across() {
        use crate::compose::gradient::GradientFill;
        use crate::document::PixelRect;
        use crate::vector::{Align, Paint, Shape, ShapeStroke};
        // A horizontal line 100 px long, 20 px wide, black to white.
        let line = Path {
            subpaths: vec![SubPath::new(
                vec![
                    Anchor::corner(pt(10.0, 30.0)),
                    Anchor::corner(pt(110.0, 30.0)),
                ],
                false,
            )],
        };
        let shape = |gradient, align| Shape {
            path: line.clone(),
            fill: Paint::None,
            stroke: ShapeStroke {
                paint: Paint::Gradient(GradientFill {
                    angle: 90.0,
                    ..Default::default()
                }),
                width: 20.0,
                align,
                gradient,
                ..Default::default()
            },
            live: None,
        };
        let window = PixelRect {
            x: 0,
            y: 0,
            w: 120,
            h: 60,
        };
        let gray = |s: &Shape, x: u32, y: u32| {
            let p = s.render(window).get_pixel(x, y).0;
            assert_eq!(p[3], 255, "({x}, {y})");
            p[0] as i32
        };
        // Along: dark at its start, light at its end, the same across.
        let along = shape(StrokeGradient::Along, Align::Center);
        assert!(gray(&along, 12, 30) < 15);
        assert!(gray(&along, 108, 30) > 240);
        assert!((gray(&along, 60, 30) - 128).abs() < 8);
        assert_eq!(gray(&along, 60, 22), gray(&along, 60, 38));
        // Across: from the left edge (above, on screen) to the right one.
        let across = shape(StrokeGradient::Across, Align::Center);
        assert!(gray(&across, 60, 21) < 25);
        assert!(gray(&across, 60, 38) > 230);
        assert!((gray(&across, 60, 30) - 128).abs() < 10);
        assert_eq!(gray(&across, 20, 25), gray(&across, 100, 25));
        // Within: over the box, as before (bottom to top at 90°).
        let within = shape(StrokeGradient::Within, Align::Center);
        assert!(gray(&within, 60, 38) < gray(&within, 60, 22));
        assert_eq!(gray(&within, 20, 25), gray(&within, 100, 25));
        // Reversed.
        let mut reversed = along.clone();
        if let Paint::Gradient(g) = &mut reversed.stroke.paint {
            g.reverse = true;
        }
        assert!(gray(&reversed, 12, 30) > 240);
    }

    /// A piece is listed in the cells it passes near, not in every cell of
    /// its box (a star's long diagonal pieces filled whole rectangles of
    /// cells: seconds and hundreds of megabytes per render); points near
    /// the outline are located as before.
    #[test]
    fn pieces_are_listed_only_near_where_they_pass() {
        let star = |points: usize| {
            let anchors: Vec<Anchor> = (0..points * 2)
                .map(|i| {
                    let a = i as f32 / (points * 2) as f32 * std::f32::consts::TAU;
                    let r = if i % 2 == 0 { 2000.0 } else { 200.0 };
                    Anchor::corner(pt(2100.0 + r * a.cos(), 2100.0 + r * a.sin()))
                })
                .collect();
            Path {
                subpaths: vec![SubPath::new(anchors, true)],
            }
        };
        let reach = 4.5;
        let path = star(50);
        let m = StrokeMap::new(&path, reach);
        let length: f32 = m.pieces.iter().map(|p| p.a.dist(p.b)).sum();
        let entries: usize = m.cells.iter().map(Vec::len).sum();
        // A few cells per row crossed, per piece (its box: 2 million).
        let bound = (length / m.cell * 6.0) as usize + m.pieces.len() * 9;
        assert!(entries <= bound, "{entries} entries, {bound} expected at most");
        // Near the outline: the nearest piece of all.
        let mut checked = 0;
        for k in 0..4000 {
            let piece = &m.pieces[(k * 7919) % m.pieces.len()];
            let t = (k % 97) as f32 / 96.0;
            let side = ((k % 13) as f32 / 12.0 - 0.5) * 2.0 * reach;
            let d = piece.b - piece.a;
            let n = pt(-d.y, d.x) * (1.0 / d.dist(pt(0.0, 0.0)).max(1e-6));
            let p = piece.a + d * t + n * side;
            let nearest = m
                .pieces
                .iter()
                .map(|q| {
                    let e = q.b - q.a;
                    let l2 = e.dot(e);
                    let s = if l2 > 0.0 { ((p - q.a).dot(e) / l2).clamp(0.0, 1.0) } else { 0.0 };
                    p.dist(q.a + e * s)
                })
                .fold(f32::INFINITY, f32::min);
            let (_, found) = m.locate(p).expect("near the outline");
            assert!((found.abs() - nearest).abs() < 1e-3, "{p:?}: {found} vs {nearest}");
            checked += 1;
        }
        assert_eq!(checked, 4000);
    }

    #[test]
    fn degenerate_paths_locate_nothing() {
        for path in [
            Path::default(),
            Path {
                subpaths: vec![SubPath::new(vec![Anchor::corner(pt(5.0, 5.0))], false)],
            },
            Path {
                subpaths: vec![SubPath::new(
                    vec![Anchor::corner(pt(5.0, 5.0)), Anchor::corner(pt(5.0, 5.0))],
                    false,
                )],
            },
        ] {
            let m = StrokeMap::new(&path, 4.0);
            if let Some((a, s)) = m.locate(pt(5.0, 6.0)) {
                assert!(a.is_finite() && s.is_finite());
            }
        }
        // Huge values: no panic, bounded cells.
        let far = Path {
            subpaths: vec![SubPath::new(
                vec![Anchor::corner(pt(-1e7, 0.0)), Anchor::corner(pt(1e7, 1e7))],
                false,
            )],
        };
        let m = StrokeMap::new(&far, 2.0);
        assert!(m.cells.len() <= MAX_CELLS);
        let _ = m.locate(pt(0.0, 0.0));
    }
}
