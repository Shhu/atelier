//! The area a shape layer fills, as one SVG path: its components combined
//! by their operations (`i_overlay`), then written either as they are,
//! each turned so that the nonzero rule gives that area, or, when no
//! turning does, as the area's own contours (fitted again as curves),
//! filled evenodd.
//!
//! The operations are applied in O(n log n): a run of Combine and
//! Subtract maps any area X below it to (X − D) ∪ U, and two such maps
//! compose into one ((D₁ ∪ D₂), (U₁ − D₂) ∪ U₂), so the runs are merged
//! pairwise instead of each component being overlaid on all those below.

use std::sync::atomic::{AtomicBool, Ordering};

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;

use crate::vector::outline::fit;
use crate::vector::{PathOp, Pt, SubPath, pt};

type P = [f64; 2];
type Areas = Vec<Vec<Vec<P>>>;

/// Flattening tolerance of the outlines (px).
const FLATTEN: f32 = 0.25;
/// How far the refitted contours may stray (px).
const FIT: f32 = 0.08;
/// Coordinates beyond this are left out (px).
const FAR: f32 = 1.0e7;

/// How a shape's area is written.
#[derive(Debug, PartialEq)]
pub(super) enum Fill {
    /// The components as they are, those marked turned the other way,
    /// filled nonzero.
    Parts(Vec<bool>),
    /// The area's contours, filled evenodd.
    Contours(Vec<SubPath>),
}

/// A component's outline flattened, implicitly closed; unusable and
/// repeated points dropped. Empty if it has no area.
fn polyline(s: &SubPath) -> Vec<P> {
    let mut out: Vec<P> = Vec::new();
    for q in s.flatten(FLATTEN) {
        if !(q.x.is_finite() && q.y.is_finite() && q.x.abs() < FAR && q.y.abs() < FAR) {
            continue;
        }
        let p = [f64::from(q.x), f64::from(q.y)];
        if out.last().is_none_or(|l| (l[0] - p[0]).abs() + (l[1] - p[1]).abs() > 1e-6) {
            out.push(p);
        }
    }
    if out.len() > 1 && out[0] == out[out.len() - 1] {
        out.pop();
    }
    if out.len() < 3 {
        out.clear();
    }
    out
}

/// Twice the signed area of a contour.
fn signed(c: &[P]) -> f64 {
    let n = c.len();
    (0..n)
        .map(|i| {
            let (a, b) = (c[i], c[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

/// The surface of areas (px²).
fn surface(a: &Areas) -> f64 {
    a.iter()
        .map(|shape| shape.iter().map(|c| signed(c)).sum::<f64>().abs() / 2.0)
        .sum()
}

/// An area as `i_overlay` gives it (disjoint contours, outer ones turned
/// one way, holes the other) and its box.
#[derive(Clone, Default)]
struct Set {
    areas: Areas,
    bounds: Option<[f64; 4]>,
}

impl Set {
    fn of(areas: Areas) -> Set {
        let bounds = (areas.iter().flatten().flatten()).fold(None, |b: Option<[f64; 4]>, p| {
            Some(b.map_or([p[0], p[1], p[0], p[1]], |b| {
                [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]
            }))
        });
        Set { areas, bounds }
    }

    fn is_empty(&self) -> bool {
        self.areas.is_empty()
    }

    /// Whether the boxes meet: if not, nothing to overlay.
    fn meets(&self, other: &Set) -> bool {
        match (self.bounds, other.bounds) {
            (Some(a), Some(b)) => a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3],
            _ => false,
        }
    }

    fn union(mut self, b: Set) -> Set {
        if self.is_empty() {
            return b;
        }
        if b.is_empty() {
            return self;
        }
        let meets = self.meets(&b);
        self.areas.extend(b.areas);
        if !meets {
            // Apart: the contours as they are.
            let (p, q) = (self.bounds.unwrap_or_default(), b.bounds.unwrap_or_default());
            let bounds = Some([p[0].min(q[0]), p[1].min(q[1]), p[2].max(q[2]), p[3].max(q[3])]);
            return Set { areas: self.areas, bounds };
        }
        Set::of(self.areas.simplify_shape(FillRule::NonZero))
    }

    /// The union of `sets`, overlaid once.
    fn union_all(sets: Vec<Set>) -> Set {
        let mut sets: Vec<Set> = sets.into_iter().filter(|s| !s.is_empty()).collect();
        match sets.len() {
            0 => Set::default(),
            1 => sets.pop().unwrap_or_default(),
            _ => {
                let areas: Areas = sets.into_iter().flat_map(|s| s.areas).collect();
                Set::of(areas.simplify_shape(FillRule::NonZero))
            }
        }
    }

    fn overlay(self, b: &Set, rule: OverlayRule) -> Set {
        Set::of(self.areas.overlay(&b.areas, rule, FillRule::NonZero))
    }

    fn minus(self, b: &Set) -> Set {
        if !self.meets(b) {
            return self;
        }
        self.overlay(b, OverlayRule::Difference)
    }
}

/// The map (D, U) of a run of Combine and Subtract components, made of
/// runs of the same operation, each united.
/// Nothing left to do once `stop` is set.
fn run(mut parts: Vec<(PathOp, Set)>, stop: &AtomicBool) -> (Set, Set) {
    if stop.load(Ordering::Relaxed) {
        return (Set::default(), Set::default());
    }
    if parts.len() > 1 {
        let hi = parts.split_off(parts.len() / 2);
        let ((d1, u1), (d2, u2)) = (run(parts, stop), run(hi, stop));
        let u = u1.minus(&d2).union(u2);
        return (d1.union(d2), u);
    }
    match parts.pop() {
        None => (Set::default(), Set::default()),
        Some((PathOp::Subtract, a)) => (a, Set::default()),
        Some((_, a)) => (Set::default(), a),
    }
}

/// The area the components fill, each nonzero, combined with those below
/// by its operation (the bottom one is the base), as the layers draw it.
fn exact(polys: &[Vec<P>], ops: &[PathOp], stop: &AtomicBool) -> Areas {
    // Each component alone, as disjoint contours; those in a row with the
    // same operation united at once.
    let mut rows: Vec<(PathOp, Vec<Set>)> = Vec::new();
    for (p, &op) in polys.iter().zip(ops) {
        let a = if p.is_empty() {
            Set::default()
        } else {
            Set::of(p.simplify_shape(FillRule::NonZero))
        };
        match rows.last_mut() {
            Some((last, sets)) if *last == op && matches!(op, PathOp::Combine | PathOp::Subtract) => {
                sets.push(a);
            }
            _ => rows.push((op, vec![a])),
        }
    }
    let mut alone: Vec<(PathOp, Set)> =
        rows.into_iter().map(|(op, sets)| (op, Set::union_all(sets))).collect();
    let mut acc = Set::default();
    while !alone.is_empty() {
        let end = (alone.iter().position(|(op, _)| matches!(op, PathOp::Intersect | PathOp::Exclude)))
            .map_or(alone.len(), |k| k.max(1));
        let rest = alone.split_off(end);
        let first = std::mem::replace(&mut alone, rest);
        match &first[..] {
            [(PathOp::Intersect, a)] => {
                acc = if acc.meets(a) {
                    acc.overlay(a, OverlayRule::Intersect)
                } else {
                    Set::default()
                };
            }
            [(PathOp::Exclude, a)] => {
                acc = if acc.meets(a) {
                    acc.overlay(a, OverlayRule::Xor)
                } else {
                    acc.union(a.clone())
                };
            }
            _ => {
                let (d, u) = run(first, stop);
                acc = acc.minus(&d).union(u);
            }
        }
    }
    acc.areas
}

/// Whether few of the components' boxes overlap without one holding the
/// other: else they cross, and checking their nonzero fill (all their
/// crossings) would be long for nothing.
fn mostly_nested(polys: &[Vec<P>]) -> bool {
    let mut boxes: Vec<[f64; 4]> = (polys.iter().filter(|p| !p.is_empty()))
        .map(|p| {
            (p.iter()).fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, q| {
                [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])]
            })
        })
        .collect();
    let allowed = boxes.len() * 4 + 64;
    boxes.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let holds = |a: &[f64; 4], b: &[f64; 4]| a[0] <= b[0] && a[1] <= b[1] && a[2] >= b[2] && a[3] >= b[3];
    // Swept left to right: the boxes still open at each one's left edge.
    let mut open: Vec<usize> = Vec::new();
    let mut crossing = 0;
    for (i, b) in boxes.iter().enumerate() {
        open.retain(|&j| boxes[j][2] >= b[0]);
        for &j in &open {
            let a = &boxes[j];
            if a[1] <= b[3] && b[1] <= a[3] && !holds(a, b) && !holds(b, a) {
                crossing += 1;
                if crossing > allowed {
                    return false;
                }
            }
        }
        open.push(i);
    }
    true
}

/// How to write the area of `parts` (components of two anchors or more);
/// `None` once `stop` is set.
pub(super) fn fill(parts: &[SubPath], stop: &AtomicBool) -> Option<Fill> {
    let polys: Vec<Vec<P>> = parts.iter().map(polyline).collect();
    let ops: Vec<PathOp> = (parts.iter().enumerate())
        .map(|(i, s)| if i == 0 { PathOp::Combine } else { s.op })
        .collect();
    let area = exact(&polys, &ops, stop);
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    // Combined components one way, subtracted ones the other: the nonzero
    // rule gives the area if nothing overlaps but what is nested.
    if ops.iter().all(|o| matches!(o, PathOp::Combine | PathOp::Subtract)) && mostly_nested(&polys) {
        let turned: Vec<bool> = (polys.iter().zip(&ops))
            .map(|(p, op)| (signed(p) >= 0.0) != (*op == PathOp::Combine))
            .collect();
        let contours: Vec<Vec<P>> = (polys.into_iter().zip(&turned))
            .filter(|(p, _)| !p.is_empty())
            .map(|(mut p, &t)| {
                if t {
                    p.reverse();
                }
                p
            })
            .collect();
        let nonzero = if contours.is_empty() {
            Vec::new()
        } else {
            contours.simplify_shape(FillRule::NonZero)
        };
        let off = match (area.is_empty(), nonzero.is_empty()) {
            (true, true) => 0.0,
            (false, true) => surface(&area),
            (true, false) => surface(&nonzero),
            (false, false) => surface(&area.overlay(&nonzero, OverlayRule::Xor, FillRule::NonZero)),
        };
        // Rounding of the overlay only.
        if off <= 0.5 + surface(&area) * 1e-6 {
            return Some(Fill::Parts(turned));
        }
    }
    let contours = (area.iter().flatten())
        .map(|c| {
            let points: Vec<Pt> = c.iter().map(|p| pt(p[0] as f32, p[1] as f32)).collect();
            fit(&points, true, FIT)
        })
        .filter(|s| s.anchors.len() >= 2)
        .collect();
    Some(Fill::Contours(contours))
}
