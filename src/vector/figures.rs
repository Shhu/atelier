//! Figures of the extra shape tools: star, spiral, arc, rectangular and
//! polar grids, as the paths they draw.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::geom::{Anchor, Bounds, PathOp, Pt, SubPath, pt};

/// Handle length of a quarter circle, per unit of radius.
const KAPPA: f32 = 0.552_284_8;

/// Unit vector at `angle` (radians, y down: clockwise on screen).
fn dir(angle: f32) -> Pt {
    pt(angle.cos(), angle.sin())
}

fn finite(p: Pt) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

/// A star: `points` outer vertices at `r1` from `c`, the first at `angle`,
/// and as many inner ones at `r2` between them.
pub fn star(c: Pt, r1: f32, r2: f32, points: u32, angle: f32) -> SubPath {
    let n = points.clamp(3, 1000) * 2;
    let step = TAU / n as f32;
    SubPath::polygon((0..n).map(|i| {
        let r = if i % 2 == 0 { r1 } else { r2 };
        c + dir(angle + i as f32 * step) * r
    }))
}

/// Inner radius over the outer one for which the star's shoulders line up
/// (each edge continues the one two points further).
pub fn aligned_shoulders(points: u32) -> f32 {
    let n = points.clamp(3, 1000) as f32;
    ((TAU / n).cos() / (PI / n).cos()).max(0.05)
}

/// A spiral of `segments` quarter turns from `c` + `radius` at `angle`
/// inwards (outwards past a `decay` of 1), each turn's radius `decay`
/// times the previous one's;
/// `clockwise` on screen, else counterclockwise.
pub fn spiral(
    c: Pt,
    radius: f32,
    decay: f32,
    segments: u32,
    clockwise: bool,
    angle: f32,
) -> SubPath {
    let segments = segments.clamp(1, 1000);
    let decay = decay.clamp(0.05, 1.5);
    let turn = |v: Pt| {
        if clockwise {
            pt(-v.y, v.x)
        } else {
            pt(v.y, -v.x)
        }
    };
    let mut center = c;
    let mut v = dir(angle) * radius;
    let mut r = radius;
    let start = center + v;
    let mut anchors = vec![Anchor {
        smooth: true,
        ..Anchor::corner(start)
    }];
    for _ in 0..segments {
        let w = turn(v);
        let end = center + w;
        anchors.last_mut().expect("an anchor").after = center + v + w * KAPPA;
        anchors.push(Anchor {
            p: end,
            before: end + v * KAPPA,
            after: end,
            smooth: true,
        });
        // The next quarter turns about a point on the same radius, closer.
        let next = r * decay;
        if r > 0.0 {
            center = end + (center - end) * (next / r);
        }
        v = end - center;
        r = next;
    }
    if !anchors.iter().all(|a| finite(a.p)) {
        return SubPath::new(vec![Anchor::corner(c)], false);
    }
    SubPath::new(anchors, false)
}

/// Length of that spiral: its quarter circles.
#[cfg(test)]
pub fn spiral_length(radius: f32, decay: f32, segments: u32) -> f32 {
    let decay = decay.clamp(0.05, 1.5);
    (0..segments.clamp(1, 1000))
        .map(|i| FRAC_PI_2 * radius * decay.powi(i as i32))
        .sum()
}

/// Settings of an arc (the Arc tool's).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcSpec {
    /// Closed: back to its corner by two straight lines.
    pub closed: bool,
    /// The arc leaves its start along the Y axis (else along X).
    pub base_y: bool,
    /// −100 (concave) … 100 (convex); 0: straight.
    pub slope: f32,
}

/// An arc from `a` to `b`: it leaves `a` along its base axis and bends
/// towards the corner of the box past which it goes (convex) or the other
/// one (concave).
pub fn arc(a: Pt, b: Pt, spec: ArcSpec) -> SubPath {
    let (kx, ky) = (pt(b.x, a.y), pt(a.x, b.y));
    let (k, other) = if spec.base_y { (ky, kx) } else { (kx, ky) };
    let s = spec.slope.clamp(-100.0, 100.0) / 100.0;
    // Convex: towards the corner of its base; concave: the other one,
    // leaving along the other axis.
    let toward = if s >= 0.0 { k } else { other };
    let h = s.abs();
    let start = Anchor {
        after: a + (toward - a) * h,
        ..Anchor::corner(a)
    };
    let end = Anchor {
        before: b + (toward - b) * h,
        ..Anchor::corner(b)
    };
    if spec.closed {
        let corner = if s >= 0.0 { other } else { k };
        SubPath::new(vec![start, end, Anchor::corner(corner)], true)
    } else {
        SubPath::new(vec![start, end], false)
    }
}

/// Position (0…1) of divider `i` of `n` across a span, spread unevenly by
/// `skew` (−100…100: towards the start…towards the end).
pub fn skewed(i: u32, n: u32, skew: f32) -> f32 {
    spread(i as f32 / (n + 1) as f32, skew)
}

/// `t` (0…1) moved towards 1 by a positive `skew`, towards 0 by a
/// negative one; 0 and 1 stay.
fn spread(t: f32, skew: f32) -> f32 {
    let e = 2f32.powf(skew.clamp(-100.0, 100.0) / 50.0);
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powf(e)
}

/// Settings of a grid (the grid tools').
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSpec {
    /// Rectangular: horizontal dividers (rows − 1); polar: concentric.
    pub first: u32,
    /// Rectangular: vertical dividers (columns − 1); polar: radial.
    pub second: u32,
    /// Skew of each kind of divider, −100…100.
    pub first_skew: f32,
    pub second_skew: f32,
    /// Rectangular: the outside rectangle as one closed frame (else four
    /// lines); polar: the ellipses as a compound path (alternate rings).
    pub frame: bool,
}

/// A rectangular grid in `b`: its dividers as lines, its frame.
pub fn rect_grid(b: Bounds, g: GridSpec) -> Vec<SubPath> {
    let line = |p: Pt, q: Pt| SubPath::new(vec![Anchor::corner(p), Anchor::corner(q)], false);
    let mut out = Vec::new();
    if g.frame {
        out.push(SubPath::polygon([
            b.min,
            pt(b.max.x, b.min.y),
            b.max,
            pt(b.min.x, b.max.y),
        ]));
    } else {
        let (tl, tr, br, bl) = (b.min, pt(b.max.x, b.min.y), b.max, pt(b.min.x, b.max.y));
        out.extend([line(tl, tr), line(tr, br), line(bl, br), line(tl, bl)]);
    }
    // Horizontal dividers: top to bottom, skewed towards the top for a
    // positive skew.
    for i in 1..=g.first {
        let y = b.max.y - b.height() * skewed(i, g.first, g.first_skew);
        out.push(line(pt(b.min.x, y), pt(b.max.x, y)));
    }
    for i in 1..=g.second {
        let x = b.min.x + b.width() * skewed(i, g.second, g.second_skew);
        out.push(line(pt(x, b.min.y), pt(x, b.max.y)));
    }
    out
}

/// An ellipse through four smooth anchors, from its top, clockwise.
fn ellipse(c: Pt, rx: f32, ry: f32) -> SubPath {
    let anchors = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]
        .map(|(x, y)| {
            let p = c + pt(x * rx, y * ry);
            Anchor::smooth(p, p + pt(-y * rx, x * ry) * KAPPA)
        })
        .to_vec();
    SubPath::new(anchors, true)
}

/// A polar grid in `b`: its outer ellipse, the concentric ones inside
/// (skewed towards the outside for a positive skew), its radial lines
/// from the top, clockwise.
pub fn polar_grid(b: Bounds, g: GridSpec) -> Vec<SubPath> {
    let (c, rx, ry) = (b.center(), b.width() / 2.0, b.height() / 2.0);
    let mut out = vec![ellipse(c, rx, ry)];
    for i in (1..=g.first).rev() {
        let k = skewed(i, g.first, g.first_skew);
        let mut e = ellipse(c, rx * k, ry * k);
        if g.frame {
            e.op = PathOp::Exclude;
        }
        out.push(e);
    }
    for i in 0..g.second {
        let a = -FRAC_PI_2 + TAU * spread(i as f32 / g.second as f32, g.second_skew);
        let q = c + pt(a.cos() * rx, a.sin() * ry);
        out.push(SubPath::new(
            vec![Anchor::corner(c), Anchor::corner(q)],
            false,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::geom::cubic_at;

    fn close(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    /// Length of a component, its curves flattened finely.
    fn length(s: &SubPath) -> f32 {
        let p = s.flatten(0.001);
        p.windows(2).map(|w| w[0].dist(w[1])).sum()
    }

    #[test]
    fn star_vertices_alternate_between_the_radii() {
        let c = pt(50.0, 50.0);
        let s = star(c, 40.0, 20.0, 5, -FRAC_PI_2);
        assert_eq!(s.anchors.len(), 10);
        assert!(s.closed);
        // The first point is straight up, the next inner one 36° further.
        assert!(close(s.anchors[0].p.x, 50.0, 1e-4) && close(s.anchors[0].p.y, 10.0, 1e-4));
        let a = -FRAC_PI_2 + PI / 5.0;
        let q = s.anchors[1].p;
        assert!(close(q.x, 50.0 + 20.0 * a.cos(), 1e-4) && close(q.y, 50.0 + 20.0 * a.sin(), 1e-4));
        for (i, v) in s.anchors.iter().enumerate() {
            let r = if i % 2 == 0 { 40.0 } else { 20.0 };
            assert!(close(v.p.dist(c), r, 1e-3));
        }
        // Shoulders aligned: points 0, 1 and 3 on one line (5 points).
        let k = aligned_shoulders(5);
        assert!(close(k, 0.381_966, 1e-4), "{k}");
        let s = star(c, 40.0, 40.0 * k, 5, -FRAC_PI_2);
        let (p0, p1, p3) = (s.anchors[0].p, s.anchors[1].p, s.anchors[3].p);
        let cross = (p1 - p0).x * (p3 - p0).y - (p1 - p0).y * (p3 - p0).x;
        assert!(cross.abs() < 1e-2, "{cross}");
        // Degenerate: no NaN.
        let s = star(c, 0.0, 0.0, 0, 0.0);
        assert_eq!(s.anchors.len(), 6);
        assert!(s.anchors.iter().all(|a| finite(a.p)));
        assert!(aligned_shoulders(3) > 0.0 && aligned_shoulders(4) > 0.0);
    }

    #[test]
    fn spirals_have_the_length_of_their_quarter_turns() {
        let c = pt(100.0, 100.0);
        for (decay, segments, cw) in [(0.8, 10, true), (0.5, 3, false), (1.0, 4, true)] {
            let s = spiral(c, 50.0, decay, segments, cw, 0.0);
            assert_eq!(s.anchors.len(), segments as usize + 1);
            assert!(!s.closed);
            assert!(close(s.anchors[0].p.x, 150.0, 1e-4));
            let want = spiral_length(50.0, decay, segments);
            // Bézier quarter circles: within 0.03 %.
            assert!(
                close(length(&s), want, want * 4e-4),
                "{} {want}",
                length(&s)
            );
        }
        // Decay 1: a circle, back to its start after 4 quarter turns.
        let s = spiral(c, 50.0, 1.0, 4, true, 0.0);
        assert!(s.anchors[4].p.dist(s.anchors[0].p) < 1e-3);
        // Clockwise on screen (y down): the first quarter goes down.
        assert!(s.anchors[1].p.y > 100.0 + 49.0);
        let ccw = spiral(c, 50.0, 1.0, 4, false, 0.0);
        assert!(ccw.anchors[1].p.y < 100.0 - 49.0);
        // Tangent all along: the handles at each anchor are opposite.
        let s = spiral(c, 50.0, 0.8, 10, true, 0.3);
        for a in &s.anchors[1..s.anchors.len() - 1] {
            let (u, v) = (a.before - a.p, a.after - a.p);
            let cos = u.dot(v) / (u.len() * v.len());
            assert!(cos < -0.9999, "{cos}");
        }
        // Degenerate.
        let s = spiral(c, 0.0, 0.0, 0, true, 0.0);
        assert!(s.anchors.iter().all(|a| finite(a.p)));
        assert_eq!(length(&s), 0.0);
        let s = spiral(c, 1e30, 0.8, 1000, true, 0.0);
        assert!(s.anchors.iter().all(|a| finite(a.p)));
    }

    #[test]
    fn arcs_leave_along_their_base_axis() {
        let (a, b) = (pt(0.0, 0.0), pt(100.0, 60.0));
        let spec = ArcSpec {
            closed: false,
            base_y: false,
            slope: 50.0,
        };
        let s = arc(a, b, spec);
        let seg = s.segment(0);
        // Leaves along X, arrives along Y.
        let t0 = seg[1] - seg[0];
        assert!(t0.y.abs() < 1e-6 && t0.x > 0.0);
        let t1 = seg[3] - seg[2];
        assert!(t1.x.abs() < 1e-6 && t1.y > 0.0);
        // Convex: bulges towards (100, 0).
        let mid = cubic_at(&seg, 0.5);
        assert!(mid.x > 50.0 && mid.y < 30.0, "{mid:?}");
        // Base along Y, concave: towards (100, 0) still, leaving along X.
        let s = arc(
            a,
            b,
            ArcSpec {
                base_y: true,
                slope: -50.0,
                ..spec
            },
        );
        let seg = s.segment(0);
        let t0 = seg[1] - seg[0];
        assert!(t0.y.abs() < 1e-6 && t0.x > 0.0);
        let s = arc(
            a,
            b,
            ArcSpec {
                base_y: true,
                ..spec
            },
        );
        let t0 = s.segment(0)[1] - a;
        assert!(t0.x.abs() < 1e-6 && t0.y > 0.0);
        // Straight at slope 0; closed: back by its corner.
        let s = arc(a, b, ArcSpec { slope: 0.0, ..spec });
        assert_eq!(s.segment(0)[1], a);
        let s = arc(
            a,
            b,
            ArcSpec {
                closed: true,
                ..spec
            },
        );
        assert!(s.closed && s.anchors.len() == 3);
        assert_eq!(s.anchors[2].p, pt(0.0, 60.0));
        // Degenerate: a point.
        let s = arc(a, a, spec);
        assert!(s.anchors.iter().all(|q| finite(q.p) && finite(q.after)));
    }

    #[test]
    fn grids_have_their_lines() {
        let b = Bounds::of(pt(0.0, 0.0), pt(120.0, 60.0));
        let g = GridSpec {
            first: 5,
            second: 3,
            first_skew: 0.0,
            second_skew: 0.0,
            frame: true,
        };
        let r = rect_grid(b, g);
        assert_eq!(r.len(), 1 + 5 + 3);
        assert!(r[0].closed && r[1..].iter().all(|s| !s.closed && s.anchors.len() == 2));
        // Even: rows of 10 px, columns of 30 px.
        assert!(close(r[1].anchors[0].p.y, 50.0, 1e-4));
        assert!(close(r[6].anchors[0].p.x, 30.0, 1e-4));
        let open = rect_grid(b, GridSpec { frame: false, ..g });
        assert_eq!(open.len(), 4 + 5 + 3);
        // Skewed towards the top: the dividers gather there.
        let skew = rect_grid(
            b,
            GridSpec {
                first_skew: 80.0,
                ..g
            },
        );
        let ys: Vec<f32> = skew[1..6].iter().map(|s| s.anchors[0].p.y).collect();
        assert!(ys.windows(2).all(|w| w[0] > w[1]), "{ys:?}");
        assert!(ys[4] < 6.0 && ys[3] - ys[4] < ys[0] - ys[1], "{ys:?}");
        let none = rect_grid(
            b,
            GridSpec {
                first: 0,
                second: 0,
                ..g
            },
        );
        assert_eq!(none.len(), 1);

        let p = polar_grid(b, g);
        assert_eq!(p.len(), 1 + 5 + 3);
        assert!(p[..6].iter().all(|s| s.closed));
        // Concentric: from the outside in, evenly.
        let rx: Vec<f32> = p[..6]
            .iter()
            .map(|s| s.bounds().unwrap().width() / 2.0)
            .collect();
        for (i, r) in rx.iter().enumerate() {
            assert!(close(*r, 60.0 * (6 - i) as f32 / 6.0, 1e-3), "{rx:?}");
        }
        // The first radial line goes up.
        assert!(p[6].anchors[1].p.dist(pt(60.0, 0.0)) < 1e-4);
        let compound = polar_grid(b, GridSpec { frame: true, ..g });
        assert!(compound[1..6].iter().all(|s| s.op == PathOp::Exclude));
        let plain = polar_grid(b, GridSpec { frame: false, ..g });
        assert!(plain.iter().all(|s| s.op == PathOp::Combine));
        let skew = polar_grid(
            b,
            GridSpec {
                second_skew: 50.0,
                ..g
            },
        );
        assert_eq!(skew.len(), 9);
        assert!(skew.iter().all(|s| s.anchors.iter().all(|a| finite(a.p))));
        // One radial line, skewed: no NaN.
        let one = polar_grid(
            b,
            GridSpec {
                second: 1,
                second_skew: 30.0,
                ..g
            },
        );
        assert!(one.iter().all(|s| s.anchors.iter().all(|a| finite(a.p))));
    }
}
