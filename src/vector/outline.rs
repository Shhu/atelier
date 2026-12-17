//! Geometry made from outlines: a path's filled area as polygons, offset
//! outward or inward (Offset Path), the area a stroke covers (Outline
//! Stroke), and polygons turned back into Bézier paths. The boolean
//! operations, offsets and strokes of polygons are `i_overlay`'s; the
//! curves are fitted again afterwards (Schneider's algorithm), corners
//! kept.

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::stroke::offset::StrokeOffset;
use i_overlay::mesh::float::style::{LineCap, LineJoin, OutlineStyle, StrokeStyle as IStroke};

use super::geom::{Anchor, Path, PathOp, Pt, SubPath, pt};
use super::raster::{Cap, Join, MITER_LIMIT, StrokeStyle};
use super::shape::{Align, Shape};

/// A point of `i_overlay`'s polygons.
type P = [f64; 2];
/// Filled areas: each an outer contour and its holes.
pub type Areas = Vec<Vec<Vec<P>>>;

/// Flattening tolerance of the outlines (px).
const FLATTEN: f32 = 0.02;
/// How far the fitted curves may stray from the polygons (px).
const FIT: f32 = 0.08;
/// Turns sharper than this (radians) stay corners when fitting.
const CORNER: f64 = 0.6;
/// Step of the round joins and caps (radians per segment).
const ROUND_STEP: f64 = 0.04;
/// Coordinates beyond this are ignored (px): no geometry that large.
const FAR: f32 = 1.0e7;

fn to_p(q: Pt) -> P {
    [q.x as f64, q.y as f64]
}

fn usable(q: Pt) -> bool {
    q.x.is_finite() && q.y.is_finite() && q.x.abs() < FAR && q.y.abs() < FAR
}

/// A component's outline flattened (closing point not repeated), its
/// unusable and repeated points dropped.
fn polyline(s: &SubPath) -> Vec<P> {
    let mut out: Vec<P> = Vec::new();
    for q in s.flatten(FLATTEN) {
        if !usable(q) {
            continue;
        }
        let p = to_p(q);
        if out
            .last()
            .is_none_or(|l| (l[0] - p[0]).abs() + (l[1] - p[1]).abs() > 1e-6)
        {
            out.push(p);
        }
    }
    if s.closed && out.len() > 1 && out[0] == out[out.len() - 1] {
        out.pop();
    }
    out
}

fn rule(op: PathOp) -> OverlayRule {
    match op {
        PathOp::Combine => OverlayRule::Union,
        PathOp::Subtract => OverlayRule::Difference,
        PathOp::Intersect => OverlayRule::Intersect,
        PathOp::Exclude => OverlayRule::Xor,
    }
}

/// The area `path` fills: each component nonzero (implicitly closed),
/// combined with those below it by its operation, as the shape layers
/// draw it.
pub fn area(path: &Path) -> Areas {
    let mut acc: Option<Areas> = None;
    for s in path.subpaths.iter().filter(|s| s.anchors.len() >= 2) {
        let c = polyline(s);
        let part = if c.len() >= 3 { vec![c] } else { Vec::new() };
        acc = Some(match acc {
            // The bottom component is the base, whatever its operation.
            None => part.simplify_shape(FillRule::NonZero),
            Some(a) => a.overlay(&part, rule(s.op), FillRule::NonZero),
        });
    }
    acc.unwrap_or_default()
}

fn line_join(join: Join, miter_limit: f32) -> LineJoin<f64> {
    match join {
        // The miter is cut where it would reach `miter_limit` half widths:
        // at turns sharper than 2 asin(1 / limit).
        Join::Miter => LineJoin::Miter(2.0 * (1.0 / miter_limit.max(1.0) as f64).asin()),
        Join::Round => LineJoin::Round(ROUND_STEP),
        Join::Bevel => LineJoin::Bevel,
    }
}

fn line_cap(cap: Cap) -> LineCap<P> {
    match cap {
        Cap::Butt => LineCap::Butt,
        Cap::Round => LineCap::Round(ROUND_STEP),
        Cap::Square => LineCap::Square,
    }
}

/// Union of areas (overlapping ones merged).
fn union(parts: Areas) -> Areas {
    if parts.is_empty() {
        return parts;
    }
    parts.simplify_shape(FillRule::NonZero)
}

/// Offset Path: the area of `path` grown by `offset` px (shrunk when
/// negative), its corners joined by `join`; its open components become
/// the outline around them (`|offset|` on each side).
pub fn offset_path(path: &Path, offset: f32, join: Join, miter_limit: f32) -> Path {
    if !offset.is_finite() {
        return Path::default();
    }
    let lj = line_join(join, miter_limit);
    let closed = Path {
        subpaths: path.subpaths.iter().filter(|s| s.closed).cloned().collect(),
    };
    let mut parts = area(&closed);
    if offset != 0.0 && !parts.is_empty() {
        let style = OutlineStyle::new(offset as f64).line_join(lj.clone());
        parts = parts.outline(&style);
    }
    let lines: Vec<Vec<P>> = path
        .subpaths
        .iter()
        .filter(|s| !s.closed && s.anchors.len() >= 2)
        .map(polyline)
        .filter(|l| l.len() >= 2)
        .collect();
    if !lines.is_empty() && offset != 0.0 {
        let style = IStroke::new(2.0 * offset.abs() as f64).line_join(lj);
        parts.extend(lines.stroke(style, false));
        parts = union(parts);
    }
    areas_to_path(parts)
}

/// The dashes of a polyline (`dash` on, `gap` off, from its start; a
/// closed one goes on around): the open polylines drawn.
fn dashes(points: &[P], closed: bool, dash: f64, gap: f64) -> Vec<Vec<P>> {
    let mut out = Vec::new();
    if points.len() < 2 || dash <= 0.0 || dash + gap <= 0.01 {
        return out;
    }
    let mut ring: Vec<P> = points.to_vec();
    if closed {
        ring.push(points[0]);
    }
    let period = dash + gap;
    // Position within the pattern, and the dash being drawn.
    let mut phase = 0.0;
    let mut current: Vec<P> = vec![ring[0]];
    for w in ring.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let at = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        let mut done = 0.0;
        while done < len {
            let on = phase < dash;
            let left = if on { dash - phase } else { period - phase };
            let step = left.min(len - done);
            done += step;
            phase += step;
            let q = at(if len > 0.0 { done / len } else { 1.0 });
            if on {
                current.push(q);
            }
            if phase >= period - 1e-9 {
                phase = 0.0;
                current = vec![q];
            } else if on && phase >= dash - 1e-9 {
                out.push(std::mem::take(&mut current));
            }
        }
    }
    if phase < dash && current.len() >= 2 {
        out.push(current);
    }
    out
}

/// The area the stroke `style` covers along `path` (centered on it):
/// caps, joins and dashes.
pub fn stroke_area(path: &Path, style: &StrokeStyle) -> Areas {
    if !style.width.is_finite() || style.width <= 0.0 {
        return Vec::new();
    }
    let (mut rings, mut lines) = (Vec::new(), Vec::new());
    for s in path.subpaths.iter().filter(|s| s.anchors.len() >= 2) {
        let points = polyline(s);
        if points.is_empty() {
            continue;
        }
        match style.dash.filter(|[d, g]| d + g > 0.01) {
            Some([d, g]) => lines.extend(dashes(&points, s.closed, d as f64, g as f64)),
            None if s.closed && points.len() >= 3 => rings.push(points),
            None if points.len() >= 2 => lines.push(points),
            // A single point: a dot, with round or square caps.
            None => {
                let q = points[0];
                lines.push(vec![q, [q[0] + 1e-3, q[1]]]);
            }
        }
    }
    let make = || {
        IStroke::new(style.width as f64)
            .line_join(line_join(style.join, MITER_LIMIT))
            .start_cap(line_cap(style.cap))
            .end_cap(line_cap(style.cap))
    };
    let mut parts: Areas = Vec::new();
    if !rings.is_empty() {
        parts.extend(rings.stroke(make(), true));
    }
    if !lines.is_empty() {
        parts.extend(lines.stroke(make(), false));
    }
    union(parts)
}

/// Outline Stroke: the stroke of `shape` as drawn (inside, centered on or
/// outside its outline) as a path to fill.
pub fn outline_stroke(shape: &Shape) -> Path {
    if !shape.stroke.drawn() {
        return Path::default();
    }
    let lines = stroke_area(&shape.path, &shape.stroke.style());
    let parts = match shape.stroke.align {
        Align::Center => lines,
        Align::Inside => lines.overlay(
            &area(&shape.path),
            OverlayRule::Intersect,
            FillRule::NonZero,
        ),
        Align::Outside => lines.overlay(
            &area(&shape.path),
            OverlayRule::Difference,
            FillRule::NonZero,
        ),
    };
    areas_to_path(parts)
}

/// Signed area of a contour (positive: clockwise on the screen).
fn signed_area(c: &[P]) -> f64 {
    let n = c.len();
    (0..n)
        .map(|i| {
            let (a, b) = (c[i], c[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// Areas as a path: each outer contour added, its holes subtracted; the
/// largest first, so that an island in another's hole comes after it.
pub fn areas_to_path(mut parts: Areas) -> Path {
    parts.retain(|s| s.first().is_some_and(|c| c.len() >= 3));
    let size = |s: &Vec<Vec<P>>| signed_area(&s[0]).abs();
    parts.sort_by(|a, b| size(b).total_cmp(&size(a)));
    let mut subpaths = Vec::new();
    for shape in parts {
        for (k, c) in shape.iter().enumerate() {
            let points: Vec<Pt> = c.iter().map(|p| pt(p[0] as f32, p[1] as f32)).collect();
            let mut s = fit(&points, true, FIT);
            if s.anchors.len() < 2 {
                continue;
            }
            s.op = if k == 0 {
                PathOp::Combine
            } else {
                PathOp::Subtract
            };
            subpaths.push(s);
        }
    }
    Path { subpaths }
}

/// A vector in double precision, for the fitting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct V(f64, f64);

impl V {
    fn of(q: Pt) -> V {
        V(q.x as f64, q.y as f64)
    }
    fn pt(self) -> Pt {
        pt(self.0 as f32, self.1 as f32)
    }
    fn add(self, o: V) -> V {
        V(self.0 + o.0, self.1 + o.1)
    }
    fn sub(self, o: V) -> V {
        V(self.0 - o.0, self.1 - o.1)
    }
    fn mul(self, k: f64) -> V {
        V(self.0 * k, self.1 * k)
    }
    fn dot(self, o: V) -> f64 {
        self.0 * o.0 + self.1 * o.1
    }
    fn len(self) -> f64 {
        self.0.hypot(self.1)
    }
    fn unit(self) -> V {
        let l = self.len();
        if l > 1e-12 {
            self.mul(1.0 / l)
        } else {
            V(0.0, 0.0)
        }
    }
}

type Bez = [V; 4];

fn bez_at(b: &Bez, t: f64) -> V {
    let u = 1.0 - t;
    b[0].mul(u * u * u)
        .add(b[1].mul(3.0 * u * u * t))
        .add(b[2].mul(3.0 * u * t * t))
        .add(b[3].mul(t * t * t))
}

/// Points through which `fit` passes curves: `points[i..=j]`.
struct Span<'a> {
    d: &'a [V],
}

impl Span<'_> {
    /// Distance of `q` from the line through the first two points.
    fn off(&self, q: V) -> f64 {
        let (a, b) = (self.d[0], self.d[1]);
        let e = b.sub(a);
        let l = e.len();
        let w = q.sub(a);
        if l < 1e-12 {
            w.len()
        } else {
            (w.0 * e.1 - w.1 * e.0).abs() / l
        }
    }

    /// Parameters by chord length.
    fn chord_params(&self, first: usize, last: usize) -> Vec<f64> {
        let mut u = vec![0.0];
        for i in first + 1..=last {
            let prev = *u.last().expect("first");
            u.push(prev + self.d[i].sub(self.d[i - 1]).len());
        }
        let total = *u.last().expect("first");
        if total > 0.0 {
            u.iter_mut().for_each(|v| *v /= total);
        }
        u
    }

    /// The least-squares cubic with these end tangents.
    fn generate(&self, first: usize, last: usize, u: &[f64], t1: V, t2: V) -> Bez {
        let (p0, p3) = (self.d[first], self.d[last]);
        let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (k, &t) in u.iter().enumerate() {
            let s = 1.0 - t;
            let (b0, b1, b2, b3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
            let (a1, a2) = (t1.mul(b1), t2.mul(b2));
            c00 += a1.dot(a1);
            c01 += a1.dot(a2);
            c11 += a2.dot(a2);
            let tmp = self.d[first + k].sub(p0.mul(b0 + b1).add(p3.mul(b2 + b3)));
            x0 += a1.dot(tmp);
            x1 += a2.dot(tmp);
        }
        let det = c00 * c11 - c01 * c01;
        let (mut al, mut ar) = if det.abs() > 1e-12 {
            ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det)
        } else {
            (0.0, 0.0)
        };
        let seg = p3.sub(p0).len();
        let eps = 1e-6 * seg;
        if al < eps || ar < eps || !al.is_finite() || !ar.is_finite() {
            // Wild: the usual heuristic.
            al = seg / 3.0;
            ar = seg / 3.0;
        }
        [p0, p0.add(t1.mul(al)), p3.add(t2.mul(ar)), p3]
    }

    /// Largest squared distance of the points from `b`, and where.
    fn max_error(&self, first: usize, last: usize, b: &Bez, u: &[f64]) -> (f64, usize) {
        let mut best = (0.0, (first + last) / 2);
        for i in first + 1..last {
            let d = bez_at(b, u[i - first]).sub(self.d[i]);
            let e = d.dot(d);
            if e >= best.0 {
                best = (e, i);
            }
        }
        best
    }

    /// Better parameters by one Newton step each.
    fn reparameterize(&self, first: usize, b: &Bez, u: &[f64]) -> Vec<f64> {
        let d1 = [
            b[1].sub(b[0]).mul(3.0),
            b[2].sub(b[1]).mul(3.0),
            b[3].sub(b[2]).mul(3.0),
        ];
        let d2 = [d1[1].sub(d1[0]).mul(2.0), d1[2].sub(d1[1]).mul(2.0)];
        u.iter()
            .enumerate()
            .map(|(k, &t)| {
                let s = 1.0 - t;
                let q = bez_at(b, t);
                let q1 = d1[0]
                    .mul(s * s)
                    .add(d1[1].mul(2.0 * s * t))
                    .add(d1[2].mul(t * t));
                let q2 = d2[0].mul(s).add(d2[1].mul(t));
                let diff = q.sub(self.d[first + k]);
                let num = diff.dot(q1);
                let den = q1.dot(q1) + diff.dot(q2);
                if den.abs() < 1e-12 {
                    t
                } else {
                    (t - num / den).clamp(0.0, 1.0)
                }
            })
            .collect()
    }

    /// Cubics through `d[first..=last]` within `tol`, in order, from the
    /// end tangents `t1` (leaving the start) and `t2` (into the end,
    /// pointing back).
    fn fit(&self, first: usize, last: usize, t1: V, t2: V, tol: f64, out: &mut Vec<Bez>) {
        let tol2 = tol * tol;
        let mut work = vec![(first, last, t1, t2)];
        while let Some((first, last, t1, t2)) = work.pop() {
            let (p0, p3) = (self.d[first], self.d[last]);
            if last - first == 1 {
                let k = p3.sub(p0).len() / 3.0;
                out.push([p0, p0.add(t1.mul(k)), p3.add(t2.mul(k)), p3]);
                continue;
            }
            let mut u = self.chord_params(first, last);
            let mut b = self.generate(first, last, &u, t1, t2);
            let (mut err, mut split) = self.max_error(first, last, &b, &u);
            if err > tol2 && err < tol2 * 16.0 {
                for _ in 0..4 {
                    u = self.reparameterize(first, &b, &u);
                    b = self.generate(first, last, &u, t1, t2);
                    (err, split) = self.max_error(first, last, &b, &u);
                    if err <= tol2 {
                        break;
                    }
                }
            }
            if err <= tol2 {
                out.push(b);
                continue;
            }
            let split = split.clamp(first + 1, last - 1);
            let mut center = self.d[split - 1].sub(self.d[split + 1]).unit();
            if center == V::default() {
                center = self.d[split].sub(self.d[split + 1]).unit();
            }
            // The left part first: pushed last.
            work.push((split, last, center.mul(-1.0), t2));
            work.push((first, split, t1, center));
        }
    }
}

/// Whether `b` is a straight segment (its handles on its chord).
fn straight(b: &Bez, tol: f64) -> bool {
    let chord = b[3].sub(b[0]);
    let l = chord.len();
    if l < 1e-9 {
        return b[1].sub(b[0]).len() < tol && b[2].sub(b[3]).len() < tol;
    }
    let dir = chord.mul(1.0 / l);
    [b[1], b[2]].iter().all(|c| {
        let q = c.sub(b[0]);
        let along = q.dot(dir);
        (q.0 * dir.1 - q.1 * dir.0).abs() < tol && (-tol..=l + tol).contains(&along)
    })
}

/// Ramer–Douglas–Peucker: the points of `d` kept so that the polyline
/// strays at most `eps` from it (a closed one cut at its point farthest
/// from the first).
fn simplify(d: &[V], closed: bool, eps: f64) -> Vec<V> {
    let n = d.len();
    if n < 3 {
        return d.to_vec();
    }
    let far = |a: usize, b: usize, i: usize| -> f64 {
        let (pa, pb, q) = (d[a], d[b % n], d[i]);
        let e = pb.sub(pa);
        let l = e.len();
        let w = q.sub(pa);
        if l < 1e-12 {
            w.len()
        } else {
            (w.0 * e.1 - w.1 * e.0).abs() / l
        }
    };
    let mut keep = vec![false; n];
    keep[0] = true;
    let mut spans = Vec::new();
    if closed {
        let m = (1..n)
            .max_by(|&x, &y| d[x].sub(d[0]).len().total_cmp(&d[y].sub(d[0]).len()))
            .expect("points");
        keep[m] = true;
        spans.extend([(0, m), (m, n)]);
    } else {
        keep[n - 1] = true;
        spans.push((0, n - 1));
    }
    while let Some((a, b)) = spans.pop() {
        let worst = (a + 1..b).max_by(|&x, &y| far(a, b, x).total_cmp(&far(a, b, y)));
        if let Some(i) = worst
            && far(a, b, i) > eps
        {
            keep[i] = true;
            spans.extend([(a, i), (i, b)]);
        }
    }
    (0..n).filter(|&i| keep[i]).map(|i| d[i]).collect()
}

/// Bézier curves through `points` (a closed polygon or an open polyline),
/// within `tol` px of them: corners where it turns sharply, smooth anchors
/// elsewhere, straight segments without handles.
pub fn fit(points: &[Pt], closed: bool, tol: f32) -> SubPath {
    let mut d: Vec<V> = Vec::with_capacity(points.len() + 1);
    let tol = tol.max(1e-3) as f64;
    for &q in points.iter().filter(|q| usable(**q)) {
        let v = V::of(q);
        if d.last().is_none_or(|l| l.sub(v).len() > tol / 2.0) {
            d.push(v);
        }
    }
    if closed && d.len() > 1 && d[0].sub(d[d.len() - 1]).len() <= tol / 2.0 {
        d.pop();
    }
    // The points that matter: sides as long as the curvature allows (the
    // tiny joins of an offset outline go).
    let d = simplify(&d, closed, tol / 2.0);
    let n = d.len();
    if n < 2 || (closed && n < 3) {
        return SubPath::new(
            d.into_iter().map(|v| Anchor::corner(v.pt())).collect(),
            false,
        );
    }
    let edge = |i: usize| d[(i + 1) % n].sub(d[i]);
    let turn_at = |d: &[V], i: usize| -> f64 {
        let n = d.len();
        let (a, b) = (
            d[i].sub(d[(i + n - 1) % n]).unit(),
            d[(i + 1) % n].sub(d[i]).unit(),
        );
        (a.0 * b.1 - a.1 * b.0).atan2(a.dot(b)).abs()
    };
    // A corner turns sharply, or more than a curve sampled that finely
    // would (the turn times the length of its sides grows with how far
    // a smooth curve through it would pass).
    let corner: Vec<bool> = (0..n)
        .map(|i| {
            if !closed && (i == 0 || i == n - 1) {
                return true;
            }
            let side = edge((i + n - 1) % n).len().min(edge(i).len());
            let t = turn_at(&d, i);
            t > CORNER || t * side > 16.0 * tol
        })
        .collect();
    // Where a long side meets short ones (a straight line meets a curve):
    // the pieces are fitted apart, the anchor staying smooth.
    let joint: Vec<Option<V>> = (0..n)
        .map(|i| {
            let (a, b) = (edge((i + n - 1) % n), edge(i));
            let (la, lb) = (a.len(), b.len());
            let ends = !closed && (i == 0 || i == n - 1);
            let long = la.max(lb);
            (!ends && la.min(lb) > 1e-9 && long > 3.0 * la.min(lb) && long > 4.0)
                // The line's direction on both sides.
                .then(|| if la > lb { a.unit() } else { b.unit() })
        })
        .collect();
    // Long sides cut into points a few px apart, so that the curves are
    // checked all along them.
    let edges = if closed { n } else { n - 1 };
    let perimeter: f64 = (0..edges).map(|i| edge(i).len()).sum();
    let step = (perimeter / 20_000.0).max(3.0);
    let mut dense: Vec<V> = Vec::with_capacity(n);
    let mut sharp: Vec<bool> = Vec::with_capacity(n);
    let mut cut: Vec<Option<V>> = Vec::with_capacity(n);
    for i in 0..n {
        dense.push(d[i]);
        sharp.push(corner[i]);
        cut.push(joint[i]);
        if i < edges {
            let e = edge(i);
            let k = (e.len() / step).ceil() as usize;
            for j in 1..k {
                dense.push(d[i].add(e.mul(j as f64 / k as f64)));
                sharp.push(false);
                cut.push(None);
            }
        }
    }
    let (d, corner) = (dense, sharp);
    let n = d.len();
    // Points in order, a closed outline starting at a corner (or at its
    // first point) and ending there again.
    let start = if closed {
        (0..n)
            .find(|&i| corner[i])
            .or_else(|| (0..n).find(|&i| cut[i].is_some()))
            .unwrap_or(0)
    } else {
        0
    };
    let order: Vec<usize> = if closed {
        (0..=n).map(|k| (start + k) % n).collect()
    } else {
        (0..n).collect()
    };
    let seq: Vec<V> = order.iter().map(|&i| d[i]).collect();
    let is_corner = |k: usize| corner[order[k]];
    let span = Span { d: &seq };
    // Tangent at a smooth point: along its neighbors.
    let smooth_tangent = |k: usize, forward: bool| {
        let i = order[k];
        let (prev, next) = (d[(i + n - 1) % n], d[(i + 1) % n]);
        let t = cut[i].unwrap_or_else(|| next.sub(prev).unit());
        if forward { t } else { t.mul(-1.0) }
    };
    // Where a piece between corners is cut again: every quarter turn (a
    // cubic follows a quarter circle closely, not much more).
    let breaks = |first: usize, next: usize| -> Vec<usize> {
        let mut cuts = vec![first];
        let mut turned = 0.0;
        for k in first + 1..next {
            turned += turn_at(&d, order[k]);
            if cut[order[k]].is_some() || turned >= std::f64::consts::FRAC_PI_2 * 0.98 {
                cuts.push(k);
                turned = 0.0;
            }
        }
        cuts.push(next);
        cuts
    };
    let mut beziers: Vec<Bez> = Vec::new();
    // Whether each curve starts at a corner.
    let mut at_corner: Vec<bool> = Vec::new();
    let mut first = 0;
    let last = seq.len() - 1;
    while first < last {
        let next = (first + 1..=last)
            .find(|&k| is_corner(k) || k == last)
            .expect("the last");
        let from = beziers.len();
        if next - first == 1 && is_corner(first) && is_corner(next) {
            let (a, b) = (seq[first], seq[next]);
            beziers.push([a, a, b, b]);
        } else {
            for w in breaks(first, next).windows(2) {
                let (a, b) = (w[0], w[1]);
                let t1 = if is_corner(a) {
                    seq[a + 1].sub(seq[a]).unit()
                } else {
                    smooth_tangent(a, true)
                };
                let t2 = if is_corner(b) {
                    seq[b - 1].sub(seq[b]).unit()
                } else {
                    smooth_tangent(b, false)
                };
                span.fit(a, b, t1, t2, tol, &mut beziers);
            }
        }
        for b in &mut beziers[from..] {
            if straight(b, tol * 0.25) {
                (b[1], b[2]) = (b[0], b[3]);
            }
        }
        at_corner.resize(beziers.len(), false);
        at_corner[from] = is_corner(first);
        first = next;
    }
    // Straight segments in line one after the other: one segment.
    let flat = |b: &Bez| b[1] == b[0] && b[2] == b[3];
    let mut k = 0;
    while k + 1 < beziers.len() {
        let (a, b) = (beziers[k], beziers[k + 1]);
        let line = Span { d: &[a[0], b[3]] };
        if flat(&a) && flat(&b) && !at_corner[k + 1] && line.off(a[3]) < tol / 2.0 {
            beziers[k] = [a[0], a[0], b[3], b[3]];
            beziers.remove(k + 1);
            at_corner.remove(k + 1);
        } else {
            k += 1;
        }
    }
    // Anchors: the start of each curve, with the handles around it.
    let m = beziers.len();
    let mut anchors: Vec<Anchor> = Vec::with_capacity(m + 1);
    for (k, b) in beziers.iter().enumerate() {
        let before = if k > 0 {
            beziers[k - 1][2]
        } else if closed {
            beziers[m - 1][2]
        } else {
            b[0]
        };
        // The junctions inside a piece are smooth; corners where the
        // pieces meet.
        anchors.push(Anchor {
            p: b[0].pt(),
            before: before.pt(),
            after: b[1].pt(),
            smooth: !at_corner[k] && b[1] != b[0] && before != b[0],
        });
    }
    if !closed && let Some(b) = beziers.last() {
        anchors.push(Anchor {
            p: b[3].pt(),
            before: b[2].pt(),
            after: b[3].pt(),
            smooth: false,
        });
    }
    SubPath::new(anchors, closed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::geom::Bounds;
    use crate::vector::shape::{Live, Paint, ShapeKind, ShapeStroke, ellipse};

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> Path {
        Path {
            subpaths: vec![SubPath::polygon([
                pt(x0, y0),
                pt(x1, y0),
                pt(x1, y1),
                pt(x0, y1),
            ])],
        }
    }

    fn circle(c: Pt, r: f32) -> Path {
        Path {
            subpaths: vec![ellipse(Bounds::of(c - pt(r, r), c + pt(r, r)))],
        }
    }

    /// Area filled by a path (its components combined), from its polygons.
    fn path_area(p: &Path) -> f64 {
        area(p)
            .iter()
            .flat_map(|s| s.iter())
            .map(|c| -signed_area(c))
            .sum::<f64>()
            .abs()
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn a_square_offset_with_each_join() {
        let sq = square(0.0, 0.0, 100.0, 100.0);
        assert!(close(path_area(&sq), 10_000.0, 1e-6));
        // Miter: a square 20 px larger each way.
        let m = offset_path(&sq, 10.0, Join::Miter, 4.0);
        let b = m.bounds().unwrap();
        assert!(close(b.min.x as f64, -10.0, 0.01) && close(b.max.y as f64, 110.0, 0.01));
        assert!(close(path_area(&m), 14_400.0, 1.0), "{}", path_area(&m));
        assert_eq!(m.subpaths.len(), 1);
        assert_eq!(m.subpaths[0].anchors.len(), 4, "{:?}", m.subpaths[0]);
        // Round: the corners are quarter circles, 4 r² − π r² less.
        let r = offset_path(&sq, 10.0, Join::Round, 4.0);
        let want = 14_400.0 - (4.0 - std::f64::consts::PI) * 100.0;
        assert!(close(path_area(&r), want, 6.0), "{}", path_area(&r));
        assert!(
            r.subpaths[0].anchors.len() <= 20,
            "{}",
            r.subpaths[0].anchors.len()
        );
        // Bevel: half of each 10 × 10 corner.
        let v = offset_path(&sq, 10.0, Join::Bevel, 4.0);
        assert!(
            close(path_area(&v), 14_400.0 - 200.0, 1.0),
            "{}",
            path_area(&v)
        );
        // Inward: 80 × 80.
        let i = offset_path(&sq, -10.0, Join::Miter, 4.0);
        assert!(close(path_area(&i), 6_400.0, 1.0));
        // Too far inward: nothing left.
        assert!(
            offset_path(&sq, -60.0, Join::Miter, 4.0)
                .subpaths
                .is_empty()
        );
    }

    #[test]
    fn a_circle_offset_stays_a_circle() {
        let c = circle(pt(50.0, 50.0), 30.0);
        for (d, want) in [(10.0f32, 40.0f32), (-10.0, 20.0)] {
            let p = offset_path(&c, d, Join::Round, 4.0);
            assert_eq!(p.subpaths.len(), 1);
            let s = &p.subpaths[0];
            assert!(s.anchors.len() <= 12, "{} anchors", s.anchors.len());
            // Every point of the fitted curves at the new radius.
            for seg in s.segments() {
                for k in 0..=8 {
                    let q = crate::vector::geom::cubic_at(&seg, k as f32 / 8.0);
                    assert!((q.dist(pt(50.0, 50.0)) - want).abs() < 0.15, "{q:?}");
                }
            }
            // Within a few hundredths of a pixel all around.
            let area = std::f64::consts::PI * (want as f64).powi(2);
            let perimeter = std::f64::consts::TAU * want as f64;
            assert!(
                close(path_area(&p), area, perimeter * 0.05),
                "{}",
                path_area(&p)
            );
        }
    }

    #[test]
    fn holes_and_islands_survive() {
        // A ring: a square with a hole; grown, the hole shrinks.
        let mut ring = square(0.0, 0.0, 100.0, 100.0);
        let mut hole = square(30.0, 30.0, 70.0, 70.0).subpaths.remove(0);
        hole.op = PathOp::Subtract;
        ring.subpaths.push(hole);
        assert!(close(path_area(&ring), 10_000.0 - 1_600.0, 1e-3));
        let g = offset_path(&ring, 5.0, Join::Miter, 4.0);
        assert_eq!(g.subpaths.len(), 2);
        assert_eq!(g.subpaths[1].op, PathOp::Subtract);
        assert!(close(path_area(&g), 110.0 * 110.0 - 900.0, 1.0));
        // Grown enough, the hole closes.
        let g = offset_path(&ring, 25.0, Join::Miter, 4.0);
        assert_eq!(g.subpaths.len(), 1);
        // Two squares apart grow into one.
        let mut two = square(0.0, 0.0, 10.0, 10.0);
        two.subpaths.extend(square(14.0, 0.0, 24.0, 10.0).subpaths);
        assert_eq!(offset_path(&two, 1.0, Join::Miter, 4.0).subpaths.len(), 2);
        assert_eq!(offset_path(&two, 3.0, Join::Miter, 4.0).subpaths.len(), 1);
    }

    #[test]
    fn an_open_path_is_offset_on_both_sides() {
        let line = Path {
            subpaths: vec![SubPath::new(
                vec![Anchor::corner(pt(0.0, 0.0)), Anchor::corner(pt(100.0, 0.0))],
                false,
            )],
        };
        let p = offset_path(&line, 5.0, Join::Miter, 4.0);
        assert!(close(path_area(&p), 1_000.0, 0.5), "{}", path_area(&p));
    }

    #[test]
    fn an_outlined_stroke_covers_length_times_width() {
        let stroke = |align, cap, dash| {
            let mut s = Shape::live(
                Live::new(
                    ShapeKind::Rectangle,
                    Bounds::of(pt(0.0, 0.0), pt(100.0, 50.0)),
                ),
                Paint::None,
                ShapeStroke {
                    paint: Paint::Color([0, 0, 0]),
                    width: 4.0,
                    align,
                    cap,
                    dash,
                    ..Default::default()
                },
            );
            s.stroke.join = Join::Miter;
            outline_stroke(&s)
        };
        // Centered: the band from 2 px out to 2 px in.
        let c = stroke(Align::Center, Cap::Butt, None);
        assert!(close(path_area(&c), 104.0 * 54.0 - 96.0 * 46.0, 1.0));
        assert_eq!(c.subpaths.len(), 2);
        assert_eq!(c.subpaths[1].op, PathOp::Subtract);
        assert!(c.subpaths.iter().all(|s| s.anchors.len() == 4));
        let i = stroke(Align::Inside, Cap::Butt, None);
        assert!(close(path_area(&i), 100.0 * 50.0 - 92.0 * 42.0, 1.0));
        let o = stroke(Align::Outside, Cap::Butt, None);
        assert!(close(path_area(&o), 108.0 * 58.0 - 100.0 * 50.0, 1.0));
        // Dashes of 2 widths, gaps of 2: about half of it.
        let d = stroke(Align::Center, Cap::Butt, Some([2.0, 2.0]));
        let full = 104.0 * 54.0 - 96.0 * 46.0;
        let half = path_area(&d);
        assert!(half > full * 0.4 && half < full * 0.6, "{half}");
        assert!(d.subpaths.len() > 10);

        // An open line: length × width, plus the square caps.
        let line = Shape {
            path: Path {
                subpaths: vec![SubPath::new(
                    vec![
                        Anchor::corner(pt(10.0, 10.0)),
                        Anchor::corner(pt(60.0, 10.0)),
                    ],
                    false,
                )],
            },
            fill: Paint::None,
            stroke: ShapeStroke {
                paint: Paint::Color([0, 0, 0]),
                width: 6.0,
                align: Align::Center,
                cap: Cap::Butt,
                ..Default::default()
            },
            live: None,
        };
        assert!(close(path_area(&outline_stroke(&line)), 300.0, 0.5));
        let mut square_caps = line.clone();
        square_caps.stroke.cap = Cap::Square;
        assert!(close(path_area(&outline_stroke(&square_caps)), 336.0, 0.5));
        let mut round = line.clone();
        round.stroke.cap = Cap::Round;
        let want = 300.0 + std::f64::consts::PI * 9.0;
        let got = path_area(&outline_stroke(&round));
        assert!(close(got, want, 1.0), "{got} {want}");
        // No stroke: nothing.
        let mut none = line;
        none.stroke.paint = Paint::None;
        assert!(outline_stroke(&none).subpaths.is_empty());
    }

    #[test]
    fn degenerate_inputs_give_nothing_but_no_panic() {
        let empty = Path::default();
        assert!(
            offset_path(&empty, 10.0, Join::Miter, 4.0)
                .subpaths
                .is_empty()
        );
        let dot = Path {
            subpaths: vec![SubPath::new(vec![Anchor::corner(pt(5.0, 5.0))], true)],
        };
        assert!(
            offset_path(&dot, 10.0, Join::Round, 4.0)
                .subpaths
                .is_empty()
        );
        // Coincident anchors, a zero-length segment.
        let same = Path {
            subpaths: vec![SubPath::polygon([pt(5.0, 5.0), pt(5.0, 5.0), pt(5.0, 5.0)])],
        };
        let r = offset_path(&same, 3.0, Join::Miter, 4.0);
        assert!(
            r.subpaths
                .iter()
                .all(|s| s.anchors.iter().all(|a| a.p.x.is_finite()))
        );
        // Huge and not finite values.
        let huge = square(-1.0e9, -1.0e9, 1.0e9, 1.0e9);
        let _ = offset_path(&huge, 10.0, Join::Miter, 4.0);
        let nan = square(f32::NAN, 0.0, 10.0, 10.0);
        let _ = offset_path(&nan, 10.0, Join::Miter, 4.0);
        assert!(
            offset_path(&square(0.0, 0.0, 10.0, 10.0), f32::NAN, Join::Miter, 4.0)
                .subpaths
                .is_empty()
        );
        let big = offset_path(&square(0.0, 0.0, 10.0, 10.0), 1.0e5, Join::Round, 4.0);
        assert!(big.bounds().is_some_and(|b| b.width() > 1.9e5));
        assert!(fit(&[], true, 0.1).anchors.is_empty());
        assert_eq!(fit(&[pt(1.0, 1.0)], false, 0.1).anchors.len(), 1);
        // Dashes along nothing.
        assert!(dashes(&[[0.0, 0.0]], false, 2.0, 2.0).is_empty());
        assert!(dashes(&[[0.0, 0.0], [10.0, 0.0]], false, 0.0, 2.0).is_empty());
    }

    #[test]
    fn fitting_keeps_corners_and_smooth_curves() {
        // A polygon: its corners as they are.
        let tri = [pt(0.0, 0.0), pt(50.0, 0.0), pt(25.0, 40.0)];
        let s = fit(&tri, true, 0.1);
        assert_eq!(s.anchors.len(), 3);
        assert!(
            s.anchors
                .iter()
                .all(|a| !a.smooth && a.before == a.p && a.after == a.p)
        );
        // A flattened circle: a few smooth anchors.
        let poly = circle(pt(0.0, 0.0), 100.0).subpaths[0].flatten(0.02);
        let s = fit(&poly, true, 0.08);
        assert!(
            s.anchors.len() <= 10 && s.anchors.iter().all(|a| a.smooth),
            "{s:?}"
        );
        // An open polyline: its ends are corners.
        let open = fit(&[pt(0.0, 0.0), pt(10.0, 0.0), pt(20.0, 5.0)], false, 0.1);
        assert!(!open.closed && !open.anchors[0].smooth);
        assert_eq!(open.anchors.last().unwrap().p, pt(20.0, 5.0));
    }
}
