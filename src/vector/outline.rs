//! Geometry made from outlines: a path's filled area as polygons, offset
//! outward or inward (Offset Path), the area a stroke covers (Outline
//! Stroke), and polygons turned back into Bézier paths. The boolean
//! operations, offsets and strokes of polygons are `i_overlay`'s; the
//! curves are fitted again afterwards (Schneider's algorithm), corners
//! kept.

use std::sync::atomic::{AtomicBool, Ordering};

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::stroke::offset::StrokeOffset;
use i_overlay::mesh::float::style::{LineCap, LineJoin, OutlineStyle, StrokeStyle as IStroke};

use super::fitting::{Bez, V, fit_cubics, signed_area, simplify};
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
/// Finest step of the round joins and caps (radians per segment), for
/// the largest radii; smaller ones take fewer segments.
const ROUND_STEP: f64 = 0.04;
/// Coarsest step of the round joins and caps (radians per segment).
const ROUND_STEP_MAX: f64 = 0.5;
/// Coordinates beyond this are ignored (px): no geometry that large.
const FAR: f32 = 1.0e7;
/// How far the flattened outlines may be simplified before their
/// overlays (px).
const SIMPLIFY: f64 = 0.05;
/// Most points the overlays take (more: simplified more, down to what
/// keeps each component, and no further than [`SIMPLIFY_MAX`]).
const MAX_POINTS: usize = 200_000;
/// Points past which the outlines are simplified more coarsely, by the
/// offset or the width (their overlays grow fast with the details).
const HEAVY_POINTS: usize = 50_000;
/// Farthest the outlines are simplified to stay within [`MAX_POINTS`] (px).
const SIMPLIFY_MAX: f64 = 0.5;
/// Parts of less area than this are dropped from the results (px²).
const MIN_AREA: f64 = 0.01;
/// Most dashes outlined (more: the stroke outlined solid).
const MAX_DASHES: f64 = 100_000.0;
/// Most points a stroke's outline may take before its union (more: the
/// result is refused as too complex).
const MAX_STROKE_POINTS: usize = 3_000_000;
/// Points of the polygons overlaid together before their results are
/// merged (each step checks whether to stop).
const CHUNK_POINTS: usize = 20_000;

/// Why a geometry was not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// Its `stop` flag was set.
    Cancelled,
    /// It would take more points than the overlays are given.
    TooComplex,
}

/// Fails once `stop` is set: checked between the steps of the work.
fn go_on(stop: &AtomicBool) -> Result<(), Stopped> {
    if stop.load(Ordering::Relaxed) {
        Err(Stopped::Cancelled)
    } else {
        Ok(())
    }
}

/// Never set: the work goes to its end.
#[cfg(test)]
fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn to_p(q: Pt) -> P {
    [q.x as f64, q.y as f64]
}

fn usable(q: Pt) -> bool {
    q.x.is_finite() && q.y.is_finite() && q.x.abs() < FAR && q.y.abs() < FAR
}

/// Where the work on `path` is done from: the center of its anchors (in
/// whole pixels), so that the polygons and fitted curves keep their
/// precision far from the origin, and are made however far it is (geom
/// N7: nothing was made past [`FAR`]).
fn local_origin(path: &Path) -> Pt {
    let mut b: Option<[f32; 4]> = None;
    for a in path.subpaths.iter().flat_map(|s| &s.anchors) {
        let q = a.p;
        if q.x.is_finite() && q.y.is_finite() {
            b = Some(b.map_or([q.x, q.y, q.x, q.y], |b| {
                [b[0].min(q.x), b[1].min(q.y), b[2].max(q.x), b[3].max(q.y)]
            }));
        }
    }
    b.map_or(pt(0.0, 0.0), |b| {
        pt(((b[0] + b[2]) / 2.0).round(), ((b[1] + b[3]) / 2.0).round())
    })
}

/// How far the many outlines of a stroke in `style` are simplified (see
/// [`HEAVY_POINTS`]): details finer than a fortieth of its width go.
fn stroke_eps(style: &StrokeStyle) -> f64 {
    f64::from(style.width) / 40.0
}

/// The segment angle of round joins and caps of `radius` px: the arcs
/// within about [`FLATTEN`] px of the circle.
fn round_step(radius: f64) -> f64 {
    let r = radius.abs().max(1e-6);
    (8.0 * f64::from(FLATTEN) / r)
        .sqrt()
        .clamp(ROUND_STEP, ROUND_STEP_MAX)
}

/// A component's outline flattened (closing point not repeated), its
/// unusable and repeated points dropped, simplified within `eps`.
fn polyline(s: &SubPath, eps: f64) -> Vec<P> {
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
    simplify(&out, s.closed, eps)
}

/// The components' polylines (see [`polyline`]), with at most
/// [`MAX_POINTS`] points in all if possible: simplified more, each no
/// further than what keeps it (a triangle, a segment) nor than
/// [`SIMPLIFY_MAX`]; past that the overlays take them all. Past
/// [`HEAVY_POINTS`], they are simplified within `coarse` at once.
fn polylines<'a>(
    subs: impl Iterator<Item = &'a SubPath>,
    coarse: f64,
    stop: &AtomicBool,
) -> Result<Vec<(&'a SubPath, Vec<P>)>, Stopped> {
    let mut lines: Vec<(&SubPath, Vec<P>)> = Vec::new();
    for (k, s) in subs.enumerate() {
        if k % 256 == 0 {
            go_on(stop)?;
        }
        lines.push((s, polyline(s, SIMPLIFY)));
    }
    let mut total: usize = lines.iter().map(|(_, l)| l.len()).sum();
    let mut eps = SIMPLIFY;
    if total > HEAVY_POINTS && coarse > eps {
        eps = coarse.min(SIMPLIFY_MAX);
        total = simplified(&mut lines, eps, stop)?;
    }
    while total > MAX_POINTS && eps < SIMPLIFY_MAX {
        eps = (eps * (total as f64 / MAX_POINTS as f64).max(2.0)).min(SIMPLIFY_MAX);
        total = simplified(&mut lines, eps, stop)?;
    }
    Ok(lines)
}

/// `lines` simplified within `eps`, each no further than what keeps it:
/// how many points they have left.
fn simplified(lines: &mut [(&SubPath, Vec<P>)], eps: f64, stop: &AtomicBool) -> Result<usize, Stopped> {
    let mut total = 0;
    for (k, (s, l)) in lines.iter_mut().enumerate() {
        if k % 256 == 0 {
            go_on(stop)?;
        }
        let least = if s.closed { 3 } else { 2 };
        if l.len() > least {
            let fewer = simplify(l, s.closed, eps);
            if fewer.len() >= least {
                *l = fewer;
            }
        }
        total += l.len();
    }
    Ok(total)
}

fn rule(op: PathOp) -> OverlayRule {
    match op {
        PathOp::Combine => OverlayRule::Union,
        PathOp::Subtract => OverlayRule::Difference,
        PathOp::Intersect => OverlayRule::Intersect,
        PathOp::Exclude => OverlayRule::Xor,
    }
}

/// Areas with their bounding box (`None`: empty).
#[derive(Default)]
struct Set {
    shapes: Areas,
    bounds: Option<[f64; 4]>,
}

// Points taken by the overlays of `area` so far (tests: the work done).
#[cfg(test)]
thread_local! {
    static OVERLAID: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn overlay(a: &Areas, b: &Areas, rule: OverlayRule) -> Areas {
    #[cfg(test)]
    OVERLAID.with(|c| {
        let n: usize = a.iter().chain(b).flatten().map(Vec::len).sum();
        c.set(c.get() + n);
    });
    a.overlay(b, rule, FillRule::NonZero)
}

impl Set {
    fn of(shapes: Areas) -> Set {
        let bounds = shapes
            .iter()
            .flat_map(|s| s.first())
            .flatten()
            .fold(None, |b: Option<[f64; 4]>, p| {
                Some(b.map_or([p[0], p[1], p[0], p[1]], |b| {
                    [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]
                }))
            });
        Set { shapes, bounds }
    }

    fn apart(&self, o: &Set) -> bool {
        match (self.bounds, o.bounds) {
            (Some(a), Some(b)) => a[2] < b[0] || b[2] < a[0] || a[3] < b[1] || b[3] < a[1],
            _ => true,
        }
    }

    fn union(mut self, o: Set) -> Set {
        if o.bounds.is_none() {
            return self;
        }
        if self.bounds.is_none() {
            return o;
        }
        if self.apart(&o) {
            // Side by side: both as they are.
            let b = (self.bounds.unwrap_or_default(), o.bounds.unwrap_or_default());
            self.shapes.extend(o.shapes);
            self.bounds = Some([
                b.0[0].min(b.1[0]),
                b.0[1].min(b.1[1]),
                b.0[2].max(b.1[2]),
                b.0[3].max(b.1[3]),
            ]);
            return self;
        }
        Set::of(overlay(&self.shapes, &o.shapes, OverlayRule::Union))
    }

    fn minus(self, o: &Set) -> Set {
        if self.apart(o) {
            return self;
        }
        Set::of(overlay(&self.shapes, &o.shapes, OverlayRule::Difference))
    }
}

/// Components each combined with (`true`) or subtracted from what is
/// below them, from the bottom: where the topmost covering a point
/// combines (in), where it subtracts (out). Halves merged two by two, so
/// that each point goes through a few overlays only.
fn painted(mut parts: Vec<(bool, Set)>, out: bool, stop: &AtomicBool) -> Result<(Set, Set), Stopped> {
    go_on(stop)?;
    if parts.len() == 1 {
        let (combine, set) = parts.pop().expect("one");
        return Ok(if combine {
            (set, Set::default())
        } else {
            (Set::default(), set)
        });
    }
    let upper = parts.split_off(parts.len() / 2);
    let (lower_in, lower_out) = painted(parts, true, stop)?;
    let (upper_in, upper_out) = painted(upper, true, stop)?;
    let inside = lower_in.minus(&upper_out);
    let outside = if out {
        lower_out.minus(&upper_in).union(upper_out)
    } else {
        Set::default()
    };
    Ok((inside.union(upper_in), outside))
}

/// The union of `sets`, merged two by two.
fn merged(mut sets: Vec<Set>, stop: &AtomicBool) -> Result<Set, Stopped> {
    go_on(stop)?;
    if sets.len() <= 1 {
        return Ok(sets.pop().unwrap_or_default());
    }
    let upper = sets.split_off(sets.len() / 2);
    let (a, b) = (merged(sets, stop)?, merged(upper, stop)?);
    Ok(a.union(b))
}

/// The area `path` fills: each component nonzero (implicitly closed),
/// combined with those below it by its operation, as the shape layers
/// draw it.
#[cfg(test)]
pub fn area(path: &Path) -> Areas {
    area_within(path, SIMPLIFY, &never()).unwrap_or_default()
}

/// [`area`], its outlines simplified within `eps` (see [`polylines`]),
/// stopped once `stop` is set.
fn area_within(path: &Path, eps: f64, stop: &AtomicBool) -> Result<Areas, Stopped> {
    let mut acc = Set::default();
    // Combined and subtracted components not yet applied.
    let mut run: Vec<(bool, Set)> = Vec::new();
    let flush = |acc: Set, run: &mut Vec<(bool, Set)>| -> Result<Set, Stopped> {
        if run.is_empty() {
            return Ok(acc);
        }
        let (inside, outside) = painted(std::mem::take(run), true, stop)?;
        Ok(acc.minus(&outside).union(inside))
    };
    let subs = path.subpaths.iter().filter(|s| s.anchors.len() >= 2);
    for (k, (s, c)) in polylines(subs, eps, stop)?.into_iter().enumerate() {
        if k % 256 == 0 {
            go_on(stop)?;
        }
        let part = if c.len() >= 3 { vec![vec![c]] } else { Vec::new() };
        // The bottom component is the base, whatever its operation.
        let op = if k == 0 { PathOp::Combine } else { s.op };
        match op {
            PathOp::Combine | PathOp::Subtract => {
                let set = Set::of(part.simplify_shape(FillRule::NonZero));
                run.push((op == PathOp::Combine, set));
            }
            PathOp::Intersect | PathOp::Exclude => {
                acc = flush(acc, &mut run)?;
                acc = Set::of(overlay(&acc.shapes, &part, rule(op)));
            }
        }
    }
    Ok(flush(acc, &mut run)?.shapes)
}

/// The joins `i_overlay` makes for `join`: miters are beveled there and
/// their tips added apart (see [`miter_tips`]); its own miters become long
/// clipped ones past the limit, where the drawn stroke bevels (geom M2).
fn line_join(join: Join, radius: f64) -> LineJoin<f64> {
    match join {
        Join::Round => LineJoin::Round(round_step(radius)),
        Join::Miter | Join::Bevel => LineJoin::Bevel,
    }
}

/// The tips miter joins add to bevel ones along `points` (`closed`: a
/// ring), `r` px aside: at each corner whose outer side is `side` (1: the
/// left of the travel, -1: its right; 0: whichever it is), as long as the
/// miter reaches at most `limit` times `r` (beyond, the corner stays
/// beveled, as drawn). Each a triangle (counterclockwise): the two
/// beveled points and the tip.
fn miter_tips(points: &[P], closed: bool, r: f64, limit: f64, side: f64, out: &mut Areas) {
    let n = points.len();
    if n < 3 || r.is_nan() || r <= 0.0 {
        return;
    }
    let unit = |a: P, b: P| {
        let (x, y) = (b[0] - a[0], b[1] - a[1]);
        let l = x.hypot(y);
        (l > 1e-12).then(|| [x / l, y / l])
    };
    let corners = if closed { 0..n } else { 1..n - 1 };
    for i in corners {
        let v = points[i];
        let (a, b) = (points[(i + n - 1) % n], points[(i + 1) % n]);
        let (Some(u1), Some(u2)) = (unit(a, v), unit(v, b)) else {
            continue;
        };
        let turn = u1[0] * u2[1] - u1[1] * u2[0];
        // The outer side: away from the turn.
        let s = if side == 0.0 { -turn.signum() } else { side };
        if s * turn >= 0.0 {
            continue;
        }
        let (n1, n2) = ([-u1[1] * s, u1[0] * s], [-u2[1] * s, u2[0] * s]);
        let cos = n1[0] * n2[0] + n1[1] * n2[1];
        // Reach of the miter, in `r`: 1 / cos(half the normals' angle).
        let reach = (2.0 / (1.0 + cos).max(1e-12)).sqrt();
        // Within the limit, and beyond the bevel by more than the fit's
        // tolerance (the corners of flattened curves stay beveled: closer
        // to the curve's offset anyway).
        if reach > limit || r * (reach - 1.0 / reach) < f64::from(FIT) / 2.0 {
            continue;
        }
        let k = r / (1.0 + cos);
        let p1 = [v[0] + n1[0] * r, v[1] + n1[1] * r];
        let p2 = [v[0] + n2[0] * r, v[1] + n2[1] * r];
        let tip = [v[0] + (n1[0] + n2[0]) * k, v[1] + (n1[1] + n2[1]) * k];
        let mut tri = vec![p1, tip, p2];
        if signed_area(&tri) < 0.0 {
            tri.reverse();
        }
        out.push(vec![tri]);
    }
}

/// Miter tips (neighbors together) as sets of a chunk's points each, to
/// merge with the rest.
fn tip_sets(mut tips: Areas) -> Vec<Set> {
    let mut sets = Vec::new();
    while !tips.is_empty() {
        let rest = tips.split_off(tips.len().min(CHUNK_POINTS / 3));
        sets.push(Set::of(union(std::mem::replace(&mut tips, rest))));
    }
    sets
}

/// The miter tips of the contours of `shape` (an outer one and its holes)
/// offset by `d`: outward when growing (added), inward when shrinking
/// (taken away).
fn contour_tips(shape: &[Vec<P>], d: f64, limit: f64, out: &mut Areas) {
    for (k, c) in shape.iter().enumerate() {
        let a = signed_area(c);
        // The area is on the left of an outer contour going around
        // positively, on the right of such a hole.
        let inside_left = (k == 0) == (a > 0.0);
        let outward = if inside_left { -1.0 } else { 1.0 };
        miter_tips(c, true, d.abs(), limit, if d > 0.0 { outward } else { -outward }, out);
    }
}

fn line_cap(cap: Cap, radius: f64) -> LineCap<P> {
    match cap {
        Cap::Butt => LineCap::Butt,
        Cap::Round => LineCap::Round(round_step(radius)),
        Cap::Square => LineCap::Square,
    }
}

/// Union of the strokes of `lines` (`closed`: rings) in `style`, stroked
/// and merged a chunk at a time.
fn strokes(
    lines: Vec<Vec<P>>,
    style: &IStroke<P>,
    closed: bool,
    stop: &AtomicBool,
) -> Result<Vec<Set>, Stopped> {
    let mut sets = Vec::new();
    let mut chunk: Vec<Vec<P>> = Vec::new();
    let mut points = 0;
    let mut flush = |chunk: &mut Vec<Vec<P>>| -> Result<(), Stopped> {
        go_on(stop)?;
        if !chunk.is_empty() {
            let parts = std::mem::take(chunk).stroke(style.clone(), closed);
            sets.push(Set::of(union(parts)));
        }
        Ok(())
    };
    for l in lines {
        points += l.len();
        chunk.push(l);
        if points >= CHUNK_POINTS {
            flush(&mut chunk)?;
            points = 0;
        }
    }
    flush(&mut chunk)?;
    Ok(sets)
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
#[cfg(test)]
pub fn offset_path(path: &Path, offset: f32, join: Join, miter_limit: f32) -> Path {
    offset_path_within(path, offset, join, miter_limit, &never()).unwrap_or_default()
}

/// [`offset_path`], stopped once `stop` is set.
pub fn offset_path_within(
    path: &Path,
    offset: f32,
    join: Join,
    miter_limit: f32,
    stop: &AtomicBool,
) -> Result<Path, Stopped> {
    if !offset.is_finite() {
        return Ok(Path::default());
    }
    let o = local_origin(path);
    let mut out = offset_local(&path.translated(-o), offset, join, miter_limit, stop)?;
    out.translate(o);
    Ok(out)
}

fn offset_local(
    path: &Path,
    offset: f32,
    join: Join,
    miter_limit: f32,
    stop: &AtomicBool,
) -> Result<Path, Stopped> {
    let d = f64::from(offset);
    let lj = line_join(join, d);
    let limit = f64::from(miter_limit.max(1.0));
    let mitered = join == Join::Miter;
    let closed = Path {
        subpaths: path.subpaths.iter().filter(|s| s.closed).cloned().collect(),
    };
    // Many points: details finer than a fiftieth of the offset are not
    // kept (the work grows fast with them: geom C1).
    let eps = d.abs() / 50.0;
    let mut parts = area_within(&closed, eps, stop)?;
    if offset != 0.0 && !parts.is_empty() {
        // Each shape on its own (so that the work can stop between them):
        // shrunk, they stay apart; grown, they are merged again.
        let style = OutlineStyle::new(d).line_join(lj.clone());
        let mut sets = Vec::with_capacity(parts.len());
        for (k, shape) in parts.into_iter().enumerate() {
            if k % 64 == 0 {
                go_on(stop)?;
            }
            let mut tips = Vec::new();
            if mitered {
                contour_tips(&shape, d, limit, &mut tips);
            }
            let mut grown = vec![shape].outline(&style);
            let set = if tips.is_empty() {
                Set::of(grown)
            } else if d < 0.0 {
                // Shrunk: the tips are where the beveled corners went too
                // far in.
                Set::of(grown).minus(&Set::of(tips))
            } else {
                grown.extend(tips);
                Set::of(union(grown))
            };
            sets.push(set);
        }
        parts = if offset < 0.0 {
            sets.into_iter().flat_map(|s| s.shapes).collect()
        } else {
            merged(sets, stop)?.shapes
        };
    }
    let open = path.subpaths.iter().filter(|s| !s.closed && s.anchors.len() >= 2);
    let lines: Vec<Vec<P>> = polylines(open, eps, stop)?
        .into_iter()
        .map(|(_, l)| l)
        .filter(|l| l.len() >= 2)
        .collect();
    if !lines.is_empty() && offset != 0.0 {
        let style = IStroke::new(2.0 * d.abs()).line_join(lj);
        let mut tips = Vec::new();
        if mitered {
            for l in &lines {
                miter_tips(l, false, d.abs(), limit, 0.0, &mut tips);
            }
        }
        let mut sets = strokes(lines, &style, false, stop)?;
        sets.extend(tip_sets(tips));
        sets.push(Set::of(parts));
        parts = merged(sets, stop)?.shapes;
    }
    areas_to_path_within(parts, stop)
}

/// The dashes of a polyline (`dash` on, `gap` off, from its start; a
/// closed one goes on around): the open polylines drawn. Dashes of no
/// length are dots (a tiny segment along the line, for the caps).
fn dashes(points: &[P], closed: bool, dash: f64, gap: f64) -> Vec<Vec<P>> {
    let mut out = Vec::new();
    if points.len() < 2 || dash < 0.0 || dash + gap <= 0.01 {
        return out;
    }
    let mut ring: Vec<P> = points.to_vec();
    if closed {
        ring.push(points[0]);
    }
    if dash <= 1e-6 {
        let mut next = 0.0;
        let mut walked = 0.0;
        let total = length(&ring);
        for w in ring.windows(2) {
            let (a, b) = (w[0], w[1]);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            if len <= 0.0 {
                continue;
            }
            let (ux, uy) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
            // A closed ring's last dot would be its first.
            while next <= walked + len && !(closed && next > total - gap * 0.5) {
                let t = next - walked;
                let q = [a[0] + ux * t, a[1] + uy * t];
                out.push(vec![q, [q[0] + ux * 1e-3, q[1] + uy * 1e-3]]);
                next += gap;
            }
            walked += len;
        }
        return out;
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
    } else if !closed && phase <= 1e-9 && current.len() == 1 && ring.len() >= 2 {
        // A dash starting right at the end: a dot (for the caps), as drawn.
        let (a, b) = (ring[ring.len() - 2], ring[ring.len() - 1]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len > 0.0 {
            let (ux, uy) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
            out.push(vec![[b[0] - ux * 1e-3, b[1] - uy * 1e-3], b]);
        }
    }
    out
}

/// Length of a polyline.
fn length(points: &[P]) -> f64 {
    points
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

/// The dash pattern actually outlined (px): none when the dashes would
/// be too many, or when square caps close the gaps anyway (round caps
/// leave scallops: their dashes stay).
fn dash_pattern(style: &StrokeStyle, lines: &[(&SubPath, Vec<P>)]) -> Option<[f64; 2]> {
    let [d, g] = style.dash.filter(|[d, g]| d + g > 0.01)?.map(f64::from);
    if !(d.is_finite() && g.is_finite()) || d < 0.0 || g < 0.0 {
        return None;
    }
    // Square caps reach half the width beyond each end.
    if style.cap == Cap::Square && g <= style.width as f64 {
        return None;
    }
    let total: f64 = lines
        .iter()
        .map(|(s, l)| match (s.closed, l.first(), l.last()) {
            (true, Some(&a), Some(&z)) => length(l) + length(&[z, a]),
            _ => length(l),
        })
        .sum();
    (total / (d + g) <= MAX_DASHES).then_some([d, g])
}

/// The area the stroke `style` covers along `path` (centered on it):
/// caps, joins and dashes; stopped once `stop` is set, refused past
/// [`MAX_STROKE_POINTS`].
fn stroke_area_within(path: &Path, style: &StrokeStyle, stop: &AtomicBool) -> Result<Areas, Stopped> {
    if !style.width.is_finite() || style.width <= 0.0 {
        return Ok(Vec::new());
    }
    let eps = stroke_eps(style);
    let all = polylines(path.subpaths.iter().filter(|s| s.anchors.len() >= 2), eps, stop)?;
    let pattern = dash_pattern(style, &all);
    let (mut rings, mut lines) = (Vec::new(), Vec::new());
    for (s, points) in all {
        if points.is_empty() {
            continue;
        }
        match pattern {
            // Dots without caps: nothing drawn.
            Some([d, _]) if d <= 1e-6 && style.cap == Cap::Butt => {}
            Some([d, g]) => lines.extend(dashes(&points, s.closed, d, g)),
            None if s.closed && points.len() >= 3 => rings.push(points),
            None if points.len() >= 2 => lines.push(points),
            // A single point: a dot, with round or square caps.
            None => {
                let q = points[0];
                lines.push(vec![q, [q[0] + 1e-3, q[1]]]);
            }
        }
        go_on(stop)?;
    }
    let radius = f64::from(style.width) / 2.0;
    let mut tips = Vec::new();
    if style.join == Join::Miter {
        // As drawn: zeno bevels the corners sharper than a right angle
        // too (their miters reach past √2 half widths), whatever the limit.
        let limit = f64::from(MITER_LIMIT).min(std::f64::consts::SQRT_2 + 1e-9);
        for r in &rings {
            miter_tips(r, true, radius, limit, 0.0, &mut tips);
        }
        for l in &lines {
            miter_tips(l, false, radius, limit, 0.0, &mut tips);
        }
    }
    // The points the strokes take: both sides, and the caps.
    let cap_points = match style.cap {
        Cap::Round => (std::f64::consts::PI / round_step(radius)).ceil() as usize + 1,
        _ => 2,
    };
    let points: usize = rings.iter().map(|r| 2 * r.len()).sum::<usize>()
        + lines.iter().map(|l| 2 * (l.len() + cap_points)).sum::<usize>();
    let points = points + 3 * tips.len();
    if points > MAX_STROKE_POINTS {
        return Err(Stopped::TooComplex);
    }
    let style = IStroke::new(f64::from(style.width))
        .line_join(line_join(style.join, radius))
        .start_cap(line_cap(style.cap, radius))
        .end_cap(line_cap(style.cap, radius));
    let mut sets = strokes(rings, &style, true, stop)?;
    sets.extend(strokes(lines, &style, false, stop)?);
    sets.extend(tip_sets(tips));
    Ok(merged(sets, stop)?.shapes)
}

/// Memory the overlays take for each component of an outline (bytes,
/// measured).
const COMPONENT_BYTES: f64 = 1024.0;
/// And for each of its points (bytes, measured).
const POINT_BYTES: f64 = 100.0;
/// And for each point, by how many are within reach of it, to the power
/// 1.5 (bytes, measured): the denser the outline for the offset or the
/// width, the more its offset segments cross each other.
const NEAR_BYTES: f64 = 15.0;
/// Memory each point of a stroke's dashes takes (bytes, measured).
const DASH_POINT_BYTES: f64 = 256.0;
/// Most memory a point takes, however dense the outline (bytes, measured).
const DENSE_POINT_BYTES: f64 = 16_384.0;

/// About how many points each component of `path` takes in the overlays
/// (flattened as [`polyline`] does, then simplified as [`polylines`]
/// does, `coarse` past [`HEAVY_POINTS`]), with its length (px, along its
/// chords, at most around its box: a jagged outline is as dense as it
/// looks).
fn flat_points(path: &Path, coarse: f64) -> Vec<(f64, f64)> {
    let mut parts: Vec<(f64, f64)> = path
        .subpaths
        .iter()
        .filter(|s| s.anchors.len() >= 2)
        .map(|s| {
            let (mut points, mut length) = (0.0f64, 0.0f64);
            let around = s.bounds().map_or(0.0, |b| 2.0 * f64::from(b.width() + b.height()));
            for [p0, c1, c2, p3] in s.segments() {
                let chord = f64::from(p0.dist(p3));
                if !chord.is_finite() {
                    continue;
                }
                length += chord;
                let dd = f64::from((p0 - c1 * 2.0 + c2).len().max((c1 - c2 * 2.0 + p3).len()));
                points += if c1 == p0 && c2 == p3 {
                    1.0
                } else {
                    (0.75 * dd / f64::from(FLATTEN)).sqrt().clamp(1.0, 1000.0)
                };
            }
            (points, if around.is_finite() { length.min(around) } else { length })
        })
        .collect();
    let total: f64 = parts.iter().map(|p| p.0).sum();
    // Simplified: steps √(eps / FLATTEN) longer; a component keeps three.
    let eps = if total * (f64::from(FLATTEN) / SIMPLIFY).sqrt() > HEAVY_POINTS as f64 {
        coarse.clamp(SIMPLIFY, SIMPLIFY_MAX)
    } else {
        SIMPLIFY
    };
    let mut k = (f64::from(FLATTEN) / eps).sqrt();
    let kept = total * k;
    if kept > MAX_POINTS as f64 {
        k *= (MAX_POINTS as f64 / kept).max((f64::from(FLATTEN) / SIMPLIFY_MAX).sqrt() / k);
    }
    for p in &mut parts {
        p.0 = (p.0 * k).max(3.0);
    }
    parts
}

/// The memory (bytes, about) the overlays take for outlines of `path`
/// reaching `reach` px across (see [`flat_points`]): each point, and the
/// points of the same component within that reach of each (geom M3:
/// counting anchors alone was 5-9 times too little on dense outlines).
fn overlay_bytes(path: &Path, reach: f64, coarse: f64) -> f64 {
    flat_points(path, coarse)
        .into_iter()
        .map(|(n, length)| {
            let near = (reach * n / length.max(1e-3)).clamp(1.0, n);
            COMPONENT_BYTES + n * (POINT_BYTES + NEAR_BYTES * near.powf(1.5)).min(DENSE_POINT_BYTES)
        })
        .sum()
}

/// About the memory Offset Path takes for `path` by `offset` (bytes).
pub fn offset_bytes(path: &Path, offset: f32) -> u64 {
    let d = f64::from(offset.abs());
    overlay_bytes(path, 2.0 * d, d / 50.0) as u64
}

/// About the memory Outline Stroke takes for `shape` (bytes): its
/// outlines, its dashes and caps, its area when the stroke is inside or
/// outside.
pub fn stroke_bytes(shape: &Shape) -> u64 {
    if !shape.stroke.drawn() {
        return 0;
    }
    let style = shape.stroke.style();
    let width = f64::from(style.width.max(0.0));
    // Both sides of each outline, each segment stroked on its own then
    // merged (measured: four times an outline).
    let eps = stroke_eps(&style);
    let mut bytes = 4.0 * overlay_bytes(&shape.path, width, eps);
    if shape.stroke.align != Align::Center {
        bytes += overlay_bytes(&shape.path, 0.0, eps);
    }
    if let Some([d, g]) = style.dash.map(|d| d.map(f64::from))
        && d + g > 0.01
    {
        let length: f64 = flat_points(&shape.path, eps).iter().map(|p| p.1).sum();
        let caps = match style.cap {
            Cap::Round => (std::f64::consts::PI / round_step(width / 2.0)).ceil() + 1.0,
            _ => 2.0,
        };
        let dashes = (length / (d + g)).min(MAX_DASHES);
        bytes += dashes * 2.0 * (2.0 + caps) * DASH_POINT_BYTES;
    }
    bytes as u64
}

/// Outline Stroke: the stroke of `shape` as drawn (inside, centered on or
/// outside its outline) as a path to fill.
#[cfg(test)]
pub fn outline_stroke(shape: &Shape) -> Path {
    outline_stroke_within(shape, &never()).unwrap_or_default()
}

/// [`outline_stroke`], stopped once `stop` is set, or refused when it
/// would be too complex.
pub fn outline_stroke_within(shape: &Shape, stop: &AtomicBool) -> Result<Path, Stopped> {
    if !shape.stroke.drawn() {
        return Ok(Path::default());
    }
    let o = local_origin(&shape.path);
    let path = shape.path.translated(-o);
    let style = shape.stroke.style();
    let lines = stroke_area_within(&path, &style, stop)?;
    let parts = match shape.stroke.align {
        Align::Center => lines,
        Align::Inside => lines.overlay(
            &area_within(&path, stroke_eps(&style), stop)?,
            OverlayRule::Intersect,
            FillRule::NonZero,
        ),
        Align::Outside => lines.overlay(
            &area_within(&path, stroke_eps(&style), stop)?,
            OverlayRule::Difference,
            FillRule::NonZero,
        ),
    };
    let mut out = areas_to_path_within(parts, stop)?;
    out.translate(o);
    Ok(out)
}

/// Areas as a path: each outer contour added, its holes subtracted; the
/// largest first, so that an island in another's hole comes after it.
fn areas_to_path_within(mut parts: Areas, stop: &AtomicBool) -> Result<Path, Stopped> {
    let size = |s: &Vec<Vec<P>>| signed_area(&s[0]).abs();
    // Near a collapse, slivers of no area are left (geom m4).
    parts.retain(|s| s.first().is_some_and(|c| c.len() >= 3) && size(s) >= MIN_AREA);
    parts.sort_by(|a, b| size(b).total_cmp(&size(a)));
    let mut subpaths = Vec::new();
    for (n, shape) in parts.into_iter().enumerate() {
        if n % 64 == 0 {
            go_on(stop)?;
        }
        for (k, c) in shape.iter().enumerate() {
            let points: Vec<Pt> = c.iter().map(|p| pt(p[0] as f32, p[1] as f32)).collect();
            let mut s = fit(&points, true, FIT);
            // Fitted to fewer than three points: open, nothing to fill (its
            // holes with it).
            if !s.closed || s.anchors.len() < 2 {
                if k == 0 {
                    break;
                }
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
    Ok(Path { subpaths })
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

/// Bézier curves through `points` (a closed polygon or an open polyline),
/// within `tol` px of them: corners where it turns sharply, smooth anchors
/// elsewhere, straight segments without handles.
pub fn fit(points: &[Pt], closed: bool, tol: f32) -> SubPath {
    let mut d: Vec<V> = Vec::with_capacity(points.len() + 1);
    let tol = tol.max(1e-3) as f64;
    for &q in points.iter().filter(|q| usable(**q)) {
        let v = V::from(q);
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
                fit_cubics(&seq[a..=b], t1, t2, tol, false, &mut beziers);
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
    // Distance of `q` from the line through `a` and `b`.
    let off = |a: V, b: V, q: V| {
        let (e, w) = (b.sub(a), q.sub(a));
        let l = e.len();
        if l < 1e-12 {
            w.len()
        } else {
            (w.0 * e.1 - w.1 * e.0).abs() / l
        }
    };
    // Compacted in place (one pass).
    let mut kept = 0;
    for k in 0..beziers.len() {
        let b = beziers[k];
        if k > 0 {
            let a = beziers[kept - 1];
            if flat(&a) && flat(&b) && !at_corner[k] && off(a[0], b[3], a[3]) < tol / 2.0 {
                beziers[kept - 1] = [a[0], a[0], b[3], b[3]];
                continue;
            }
        }
        beziers[kept] = b;
        at_corner[kept] = at_corner[k];
        kept += 1;
    }
    beziers.truncate(kept);
    at_corner.truncate(kept);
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

    /// `path`'s area the slow way: each component overlaid on the result
    /// of those below it.
    fn area_one_by_one(path: &Path) -> Areas {
        let mut acc: Option<Areas> = None;
        for s in path.subpaths.iter().filter(|s| s.anchors.len() >= 2) {
            let c = polyline(s, SIMPLIFY);
            let part = if c.len() >= 3 { vec![vec![c]] } else { Vec::new() };
            acc = Some(match acc {
                None => part.simplify_shape(FillRule::NonZero),
                Some(a) => a.overlay(&part, rule(s.op), FillRule::NonZero),
            });
        }
        acc.unwrap_or_default()
    }

    fn filled(a: &Areas) -> f64 {
        a.iter().flatten().map(|c| -signed_area(c)).sum::<f64>().abs()
    }

    /// A small pseudo-random generator (xorshift).
    fn rng(seed: u64) -> impl FnMut() -> f32 {
        let mut x = seed.max(1);
        move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 40) as f32 / (1u64 << 24) as f32
        }
    }

    #[test]
    fn many_components_are_combined_in_few_passes() {
        // Overlapping squares combined, subtracted, intersected, excluded:
        // the same area as overlaid one by one.
        for seed in 1..30 {
            let mut r = rng(seed);
            let ops = [PathOp::Combine, PathOp::Subtract, PathOp::Intersect, PathOp::Exclude];
            let subpaths: Vec<SubPath> = (0..12)
                .map(|k| {
                    let (x, y, w) = (r() * 80.0, r() * 80.0, 5.0 + r() * 40.0);
                    let mut s = square(x, y, x + w, y + w).subpaths.remove(0);
                    let pick = (r() * if k % 5 == 4 { 4.0 } else { 2.0 }) as usize;
                    s.op = ops[pick.min(3)];
                    s
                })
                .collect();
            let path = Path { subpaths };
            let (fast, slow) = (filled(&area(&path)), filled(&area_one_by_one(&path)));
            assert!(close(fast, slow, 0.05), "seed {seed}: {fast} vs {slow}");
        }
        // Image Trace's output: 2000 outlines and holes, largest first,
        // combined and subtracted in turn (geom C2, about 50M points
        // overlaid one by one).
        let mut subpaths = Vec::new();
        for k in 0..2000 {
            let (x, y) = ((k % 50) as f32 * 30.0, (k / 50) as f32 * 30.0);
            let mut outer = circle(pt(x + 12.0, y + 12.0), 11.0).subpaths.remove(0);
            outer.op = PathOp::Combine;
            let mut hole = circle(pt(x + 12.0, y + 12.0), 4.0).subpaths.remove(0);
            hole.op = PathOp::Subtract;
            subpaths.push(if k % 2 == 0 { outer } else { hole });
        }
        let path = Path { subpaths };
        OVERLAID.with(|c| c.set(0));
        let a = area(&path);
        let fed = OVERLAID.with(std::cell::Cell::get);
        let points: usize = path
            .subpaths
            .iter()
            .map(|s| polyline(s, SIMPLIFY).len())
            .sum();
        assert!(fed <= points * 20, "{fed} points overlaid for {points}");
        let want = 1000.0 * std::f64::consts::PI * 121.0;
        assert!(close(filled(&a), want, want * 0.01), "{}", filled(&a));
    }

    #[test]
    fn dense_outlines_are_simplified_before_the_overlays() {
        // 50 000 anchors of tiny curves (Image Trace's): 385k points
        // flattened, at most MAX_POINTS once simplified (geom C1).
        let n = 50_000;
        let anchors: Vec<Anchor> = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let r = 2000.0 + (i % 7) as f32 * 0.3;
                let p = pt(2500.0 + r * a.cos(), 2500.0 + r * a.sin());
                let t = pt(-a.sin(), a.cos()) * 0.08;
                Anchor {
                    p,
                    before: p - t,
                    after: p + t,
                    smooth: true,
                }
            })
            .collect();
        let path = Path {
            subpaths: vec![SubPath::new(anchors, true)],
        };
        let lines = polylines(path.subpaths.iter(), SIMPLIFY, &never()).unwrap();
        let total: usize = lines.iter().map(|(_, l)| l.len()).sum();
        assert!(total <= MAX_POINTS, "{total}");
        // An offset of 10 px keeps details down to 0.2 px only (geom C1
        // residual: 147k points, 20 s and 3.5 GB for a 10 px offset).
        let mut r = rng(12345);
        let jagged: Vec<Anchor> = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let rad = 800.0 + 40.0 * (a * 37.0).sin() + r() * 4.0 - 2.0;
                let p = pt(1000.0 + a.cos() * rad, 1000.0 + a.sin() * rad);
                Anchor::smooth(p, p + pt(-a.sin(), a.cos()) * 0.3)
            })
            .collect();
        let subs = [SubPath::new(jagged, true)];
        let count = |eps| -> usize {
            let lines = polylines(subs.iter(), eps, &never()).unwrap();
            lines.iter().map(|(_, l)| l.len()).sum()
        };
        let (fine, coarse) = (count(SIMPLIFY), count(10.0 / 50.0));
        assert!(fine > HEAVY_POINTS && coarse * 3 < fine, "{coarse} of {fine}");
        let grown = offset_path(&path, 10.0, Join::Round, 4.0);
        let b = grown.bounds().expect("grown");
        assert!(close(b.width() as f64, 4021.0, 3.0), "{b:?}");
    }

    #[test]
    fn dotted_lines_and_fine_dashes() {
        let line = |dash: [f32; 2], cap: Cap, width: f32| Shape {
            path: Path {
                subpaths: vec![SubPath::new(
                    vec![Anchor::corner(pt(10.0, 10.0)), Anchor::corner(pt(190.0, 10.0))],
                    false,
                )],
            },
            fill: Paint::None,
            stroke: ShapeStroke {
                paint: Paint::Color([0, 0, 0]),
                width,
                align: Align::Center,
                cap,
                dash: Some(dash),
                ..Default::default()
            },
            live: None,
        };
        // Dashes of no length, round caps: dots (geom M2), one every 2
        // widths, each a disc of the width.
        let dots = outline_stroke(&line([0.0, 2.0], Cap::Round, 6.0));
        assert_eq!(dots.subpaths.len(), 16);
        let disc = std::f64::consts::PI * 9.0;
        assert!(close(path_area(&dots), 16.0 * disc, 16.0 * disc * 0.03));
        // Butt caps: nothing is drawn.
        assert!(outline_stroke(&line([0.0, 2.0], Cap::Butt, 6.0)).subpaths.is_empty());
        // Gaps the caps close: the line solid.
        let closed_gaps = outline_stroke(&line([0.5, 0.5], Cap::Square, 6.0));
        assert_eq!(closed_gaps.subpaths.len(), 1);
        // Too many dashes (geom M4, code M3): solid too, at once.
        let mut long = line([0.001, 0.001], Cap::Butt, 2.0);
        long.path.subpaths[0].anchors[1].p = pt(200_010.0, 10.0);
        long.path.subpaths[0].anchors[1].before = pt(200_010.0, 10.0);
        long.path.subpaths[0].anchors[1].after = pt(200_010.0, 10.0);
        let solid = outline_stroke(&long);
        assert_eq!(solid.subpaths.len(), 1);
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
        // Dashes of no length: dots.
        assert_eq!(dashes(&[[0.0, 0.0], [10.0, 0.0]], false, 0.0, 2.0).len(), 6);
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

    fn squares(k: usize, side: f32) -> Path {
        let cols = (k as f32).sqrt().ceil() as usize;
        Path {
            subpaths: (0..k)
                .map(|j| {
                    let (x, y) = ((j % cols) as f32 * side * 2.0, (j / cols) as f32 * side * 2.0);
                    SubPath::polygon([pt(x, y), pt(x + side, y), pt(x + side, y + side), pt(x, y + side)])
                })
                .collect(),
        }
    }

    #[test]
    fn many_components_keep_each_part_under_the_point_cap() {
        // geom N1: past 66k components each was simplified to 2 points
        // (all dropped); past 100k the loop never ended.
        for k in [70_000, 110_000] {
            let p = squares(k, 3.0);
            let lines = polylines(p.subpaths.iter(), SIMPLIFY, &never()).unwrap();
            assert_eq!(lines.len(), k);
            assert!(lines.iter().all(|(_, l)| l.len() >= 3));
        }
        // Offset: each square stays (fewer of them, for the debug build).
        let p = squares(52_000, 3.0);
        let grown = offset_path(&p, 0.5, Join::Miter, 4.0);
        assert_eq!(grown.subpaths.len(), 52_000);
    }

    #[test]
    fn the_work_stops_once_asked() {
        let stop = AtomicBool::new(true);
        let p = squares(500, 3.0);
        assert_eq!(area_within(&p, SIMPLIFY, &stop).err(), Some(Stopped::Cancelled));
        assert_eq!(
            offset_path_within(&p, 2.0, Join::Round, 4.0, &stop).err(),
            Some(Stopped::Cancelled)
        );
        let s = Shape {
            path: p.clone(),
            fill: Paint::None,
            stroke: ShapeStroke {
                paint: Paint::Color([0, 0, 0]),
                width: 1.0,
                ..Default::default()
            },
            live: None,
        };
        assert_eq!(outline_stroke_within(&s, &stop).err(), Some(Stopped::Cancelled));
        // Stopped in the middle (geom N6): sooner than the whole work.
        let p = squares(20_000, 3.0);
        let t = std::time::Instant::now();
        let full = offset_path(&p, 2.0, Join::Round, 4.0);
        let whole = t.elapsed();
        assert!(!full.subpaths.is_empty());
        // A run can end before the stop is asked (a warm second run is
        // faster than the first): that says nothing, so try again with an
        // earlier stop.
        let p = std::sync::Arc::new(p);
        let mut wait = whole / 4;
        let mut seen = false;
        for _ in 0..6 {
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let flag = std::sync::Arc::clone(&stop);
            let path = std::sync::Arc::clone(&p);
            let worker = std::thread::spawn(move || {
                let r = offset_path_within(&path, 2.0, Join::Round, 4.0, &flag);
                (r.err(), std::time::Instant::now())
            });
            std::thread::sleep(wait);
            let asked = std::time::Instant::now();
            stop.store(true, Ordering::Relaxed);
            let (err, ended) = worker.join().unwrap();
            if err.is_none() && ended <= asked {
                wait /= 2;
                continue;
            }
            assert_eq!(err, Some(Stopped::Cancelled));
            assert!(ended.saturating_duration_since(asked) < whole / 2, "{whole:?}");
            seen = true;
            break;
        }
        assert!(seen, "the work always ended before the stop");
    }

    /// Pixels where the outlined stroke and the drawn one differ by more
    /// than half.
    fn wrong_pixels(s: &Shape, w: u32) -> usize {
        use crate::document::PixelRect;
        let win = PixelRect { x: 0, y: 0, w, h: w };
        let drawn = s.coverage(win);
        let got = crate::vector::raster::fill_coverage(&outline_stroke(s), win);
        drawn
            .as_raw()
            .iter()
            .zip(got.as_raw())
            .filter(|(a, b)| (**a as i32 - **b as i32).abs() > 128)
            .count()
    }

    #[test]
    fn round_dots_and_dashes_stay_apart_when_their_caps_touch() {
        // geom N3: round caps with gaps up to the width were outlined solid.
        let stroked = |sub: SubPath, w: f32, dash: [f32; 2], cap: Cap, align: Align| Shape {
            path: Path { subpaths: vec![sub] },
            fill: Paint::None,
            stroke: ShapeStroke {
                paint: Paint::Color([0, 0, 0]),
                width: w,
                align,
                cap,
                join: Join::Round,
                dash: Some(dash),
                ..Default::default()
            },
            live: None,
        };
        let line = SubPath::new(
            vec![Anchor::corner(pt(20.0, 100.0)), Anchor::corner(pt(180.0, 100.0))],
            false,
        );
        let ring = ellipse(Bounds::of(pt(30.0, 30.0), pt(170.0, 170.0)));
        for (s, most) in [
            (stroked(line.clone(), 20.0, [0.0, 1.0], Cap::Round, Align::Center), 40),
            (stroked(line.clone(), 20.0, [1.0, 1.0], Cap::Round, Align::Center), 40),
            (stroked(line, 20.0, [1.0, 1.0], Cap::Square, Align::Center), 40),
            (stroked(ring.clone(), 10.0, [0.0, 2.0], Cap::Round, Align::Inside), 60),
            (stroked(ring, 10.0, [0.0, 2.0], Cap::Round, Align::Outside), 60),
        ] {
            let wrong = wrong_pixels(&s, 200);
            assert!(wrong <= most, "{:?}: {wrong} px wrong", s.stroke);
        }
    }

    #[test]
    fn small_round_caps_take_few_points_and_huge_strokes_are_refused() {
        // geom M4: every round cap took 78 segments, whatever its size.
        assert!(round_step(1.0) > 0.3 && round_step(1000.0) == ROUND_STEP);
        let dotted = |len: f32, w: f32| Shape {
            path: Path {
                subpaths: vec![SubPath::new(
                    vec![Anchor::corner(pt(0.0, 0.0)), Anchor::corner(pt(len, 0.0))],
                    false,
                )],
            },
            fill: Paint::None,
            stroke: ShapeStroke {
                paint: Paint::Color([0, 0, 0]),
                width: w,
                align: Align::Center,
                cap: Cap::Round,
                dash: Some([0.0, 2.0]),
                ..Default::default()
            },
            live: None,
        };
        let dots = outline_stroke(&dotted(400.0, 2.0));
        assert_eq!(dots.subpaths.len(), 101);
        let anchors: usize = dots.subpaths.iter().map(|s| s.anchors.len()).sum();
        assert!(anchors <= 101 * 8, "{anchors}");
        // 75 000 dots of 20 px: refused, at once.
        assert_eq!(
            outline_stroke_within(&dotted(3.0e6, 20.0), &never()).err(),
            Some(Stopped::TooComplex)
        );
    }

    #[test]
    fn far_from_the_origin_an_offset_keeps_its_precision() {
        // geom N7: 194 anchors and 1.7 px off at 5e6 px.
        // Past 1e7 px, made too (it was empty), within what f32 keeps there
        // (2 px steps, measured in f32 too).
        for at in [0.0f32, 1.0e6, 5.0e6, 2.0e7] {
            let c = at + 50.0;
            let p = circle(pt(c, c), 50.0);
            let o = offset_path(&p, 5.0, Join::Round, 4.0);
            let s = &o.subpaths[0];
            let (most, off) = if at > 1.0e7 { (24, 4.0) } else { (12, 0.6) };
            assert!(s.anchors.len() <= most, "{at}: {} anchors", s.anchors.len());
            let mut worst = 0.0f64;
            for seg in s.segments() {
                for k in 0..=8 {
                    let q = crate::vector::geom::cubic_at(&seg, k as f32 / 8.0);
                    let r = (f64::from(q.x) - f64::from(c)).hypot(f64::from(q.y) - f64::from(c));
                    worst = worst.max((r - 55.0).abs());
                }
            }
            assert!(worst < off, "{at}: {worst} px off");
        }
    }

    #[test]
    fn miters_past_their_limit_are_beveled_as_drawn() {
        // geom M2: a corner sharper than the miter limit became a long
        // clipped miter (x = 339.5) where the drawn stroke bevels.
        let sliver = Path {
            subpaths: vec![SubPath::polygon([pt(100.0, 100.0), pt(300.0, 100.0), pt(100.0, 120.0)])],
        };
        let stroke = |path: Path, join: Join| Shape {
            path,
            fill: Paint::None,
            stroke: ShapeStroke {
                paint: Paint::Color([0, 0, 0]),
                width: 20.0,
                align: Align::Center,
                join,
                ..Default::default()
            },
            live: None,
        };
        let s = stroke(sliver.clone(), Join::Miter);
        let right = outline_stroke(&s).bounds().expect("an outline").max.x;
        assert!(right < 302.0, "outline reaches {right}");
        assert!(wrong_pixels(&s, 400) <= 4, "{} px wrong", wrong_pixels(&s, 400));
        for join in [Join::Miter, Join::Bevel] {
            let o = offset_path(&sliver, 10.0, join, 4.0);
            let right = o.bounds().expect("grown").max.x;
            assert!(right < 302.0, "{join:?}: offset reaches {right}");
        }
        // Within the limit, corners stay mitered: a square's stroke and
        // offset, a right-angled notch shrunk.
        let sq = square(50.0, 50.0, 150.0, 150.0);
        let s = stroke(sq.clone(), Join::Miter);
        let b = outline_stroke(&s).bounds().expect("an outline");
        assert!(close(b.min.x as f64, 40.0, 0.1) && close(b.max.y as f64, 160.0, 0.1), "{b:?}");
        assert!(wrong_pixels(&s, 200) <= 4, "{} px wrong", wrong_pixels(&s, 200));
        let notched = Path {
            subpaths: vec![SubPath::polygon([
                pt(0.0, 0.0),
                pt(100.0, 0.0),
                pt(100.0, 100.0),
                pt(50.0, 100.0),
                pt(50.0, 50.0),
                pt(0.0, 50.0),
            ])],
        };
        // 7500 px², shrunk by 10: (80 × 30) + (30 × 50) with the miter, less
        // the bevel's corner otherwise.
        let m = path_area(&offset_path(&notched, -10.0, Join::Miter, 4.0));
        let b = path_area(&offset_path(&notched, -10.0, Join::Bevel, 4.0));
        assert!(close(m, 80.0 * 30.0 + 30.0 * 50.0, 1.0), "miter {m}");
        assert!(close(b - m, 50.0, 1.0), "bevel {b}");
    }

    #[test]
    fn an_offset_near_collapse_leaves_no_open_slivers() {
        // geom m4: 1000 squares of 3 px shrunk by 1.48 gave 1000 open parts
        // of 2 anchors.
        let p = squares(1000, 3.0);
        for d in [-1.4f32, -1.45, -1.48, -1.49, -1.5] {
            let o = offset_path(&p, d, Join::Miter, 4.0);
            assert!(o.subpaths.iter().all(|s| s.closed && s.anchors.len() >= 3), "{d}");
        }
        assert_eq!(offset_path(&p, -1.4, Join::Miter, 4.0).subpaths.len(), 1000);
    }

    #[test]
    fn the_memory_of_dense_outlines_is_planned() {
        // geom M3: planned by anchors (97 MB), a jagged 50k-anchor outline
        // took 447-1040 MB offset, 878 MB outlined (4 px).
        let n = 50_000;
        let mut r = rng(12345);
        let jagged: Vec<Anchor> = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let rad = 800.0 + 40.0 * (a * 37.0).sin() + r() * 4.0 - 2.0;
                let p = pt(1000.0 + a.cos() * rad, 1000.0 + a.sin() * rad);
                Anchor::smooth(p, p + pt(-a.sin(), a.cos()) * 0.3)
            })
            .collect();
        let path = Path {
            subpaths: vec![SubPath::new(jagged, true)],
        };
        const MB: u64 = 1 << 20;
        for (d, peak) in [(10.0, 513), (-10.0, 447), (4.0, 1040), (0.5, 216)] {
            let planned = offset_bytes(&path, d);
            assert!(planned >= peak * MB, "{d}: {} MB", planned / MB);
        }
        let stroked = |path: Path, width: f32| Shape {
            path,
            fill: Paint::None,
            stroke: ShapeStroke {
                paint: Paint::Color([0, 0, 0]),
                width,
                ..Default::default()
            },
            live: None,
        };
        assert!(stroke_bytes(&stroked(path.clone(), 4.0)) >= 878 * MB);
        assert!(stroke_bytes(&stroked(path, 1.0)) >= 521 * MB);
        // Many small parts (110 000 squares: 111-305 MB) stay near what
        // they take, so that they are computed side by side.
        let many = squares(110_000, 3.0);
        for d in [10.0, 0.5] {
            let planned = offset_bytes(&many, d) / MB;
            assert!((111..=600).contains(&planned), "{d}: {planned} MB");
        }
    }
}
