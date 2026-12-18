//! Editing commands on paths' anchors: Reverse Path Direction, Join,
//! Average, and corners rounded (round, inverted round, chamfer).

use std::f32::consts::PI;

use super::geom::{Anchor, Cubic, Path, Pt, SubPath, cubic_at, pt, split_cubic};

/// Coincident anchors (px): joined, they become one.
const SAME: f32 = 0.01;

/// The component run the other way, its first anchor kept first when
/// closed.
pub fn reverse(s: &mut SubPath) {
    s.anchors.reverse();
    for a in &mut s.anchors {
        std::mem::swap(&mut a.before, &mut a.after);
    }
    if s.closed && !s.anchors.is_empty() {
        s.anchors.rotate_right(1);
    }
}

/// The open ends of the open component `s` (first, last).
fn is_end(path: &Path, (s, a): (usize, usize)) -> bool {
    path.subpaths
        .get(s)
        .is_some_and(|c| !c.closed && c.anchors.len() >= 2 && (a == 0 || a + 1 == c.anchors.len()))
}

/// Joins the end anchor `from` of an open component to `to`: the same
/// component's other end closes it, another's end merges both into one.
/// Coincident ends become one anchor, others a straight segment.
/// Returns the joined component's index.
pub fn join_ends(path: &mut Path, from: (usize, usize), to: (usize, usize)) -> Option<usize> {
    if !is_end(path, from) || !is_end(path, to) || from == to {
        return None;
    }
    if from.0 == to.0 {
        let s = &mut path.subpaths[from.0];
        let last = s.anchors.len() - 1;
        let (first, end) = (s.anchors[0], s.anchors[last]);
        if first.p.dist(end.p) <= SAME && s.anchors.len() > 2 {
            s.anchors[0].before = end.before;
            s.anchors[0].smooth = false;
            s.anchors.pop();
        } else {
            s.anchors[0].before = first.p;
            s.anchors[last].after = end.p;
        }
        s.closed = true;
        return Some(from.0);
    }
    // `from`'s component ends at `from`, `to`'s starts at `to`.
    if from.1 == 0 {
        reverse(&mut path.subpaths[from.0]);
    }
    if to.1 != 0 {
        reverse(&mut path.subpaths[to.0]);
    }
    let mut tail = path.subpaths[to.0].anchors.clone();
    let head = &mut path.subpaths[from.0].anchors;
    let end = head.last_mut().expect("an end");
    if end.p.dist(tail[0].p) <= SAME {
        end.after = tail[0].after;
        end.smooth = false;
        tail.remove(0);
    } else {
        end.after = end.p;
        tail[0].before = tail[0].p;
    }
    head.extend(tail);
    path.subpaths.remove(to.0);
    Some(if to.0 < from.0 { from.0 - 1 } else { from.0 })
}

/// The components all of whose anchors are among `anchors`.
fn whole_components(path: &Path, anchors: &[(usize, usize)]) -> Vec<usize> {
    let mut counts = vec![0usize; path.subpaths.len()];
    let mut sorted = anchors.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    for (k, i) in sorted {
        if path.subpaths.get(k).is_some_and(|s| i < s.anchors.len()) {
            counts[k] += 1;
        }
    }
    (0..path.subpaths.len())
        .filter(|&k| counts[k] == path.subpaths[k].anchors.len())
        .collect()
}

/// Whether [`join`] would join something (without changing the path).
pub fn can_join(path: &Path, anchors: &[(usize, usize)], components: &[usize]) -> bool {
    let ends = anchors.iter().filter(|&&e| is_end(path, e)).take(3).count();
    if ends == 2 {
        let e: Vec<_> = anchors.iter().filter(|&&e| is_end(path, e)).collect();
        return e[0] != e[1];
    }
    let mut subs: Vec<usize> = components.to_vec();
    if subs.is_empty() {
        subs = whole_components(path, anchors);
    }
    subs.sort_unstable();
    subs.dedup();
    subs.retain(|&k| is_end(path, (k, 0)));
    matches!(subs.len(), 1 | 2)
}

/// Join on a selection, like the Join command: two end anchors selected
/// are joined; else one open component selected (or all its anchors) is
/// closed, two are joined by their nearest ends. Returns the joined
/// component.
pub fn join(path: &mut Path, anchors: &[(usize, usize)], components: &[usize]) -> Option<usize> {
    let ends: Vec<(usize, usize)> = anchors
        .iter()
        .copied()
        .filter(|&e| is_end(path, e))
        .collect();
    if let [a, b] = ends[..] {
        return join_ends(path, a, b);
    }
    // Else the components selected, or those whose anchors all are.
    let mut subs: Vec<usize> = components.to_vec();
    if subs.is_empty() {
        subs = whole_components(path, anchors);
    }
    subs.sort_unstable();
    subs.dedup();
    subs.retain(|&k| is_end(path, (k, 0)));
    match subs[..] {
        [k] => {
            let last = path.subpaths[k].anchors.len() - 1;
            join_ends(path, (k, last), (k, 0))
        }
        [a, b] => {
            let ends = |k: usize| {
                let n = path.subpaths[k].anchors.len();
                [(k, 0), (k, n - 1)]
            };
            let p = |(s, i): (usize, usize)| path.subpaths[s].anchors[i].p;
            let (from, to) = ends(a)
                .into_iter()
                .flat_map(|x| ends(b).map(|y| (x, y)))
                .min_by(|x, y| p(x.0).dist(p(x.1)).total_cmp(&p(y.0).dist(p(y.1))))?;
            join_ends(path, from, to)
        }
        _ => None,
    }
}

/// Which coordinates Average lines up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
    #[default]
    Both,
}

/// Moves `anchors` (with their handles) to their average position: their
/// mean y (Horizontal: on a horizontal line), x (Vertical), or both.
pub fn average(path: &mut Path, anchors: &[(usize, usize)], axis: Axis) -> bool {
    let points: Vec<Pt> = anchors
        .iter()
        .filter_map(|&(s, i)| Some(path.subpaths.get(s)?.anchors.get(i)?.p))
        .collect();
    if points.len() < 2 {
        return false;
    }
    let n = points.len() as f32;
    let mean = points.iter().fold(pt(0.0, 0.0), |m, &p| m + p) * (1.0 / n);
    for &(s, i) in anchors {
        let Some(a) = path.subpaths.get_mut(s).and_then(|s| s.anchors.get_mut(i)) else {
            continue;
        };
        let to = match axis {
            Axis::Horizontal => pt(a.p.x, mean.y),
            Axis::Vertical => pt(mean.x, a.p.y),
            Axis::Both => mean,
        };
        let d = to - a.p;
        (a.p, a.before, a.after) = (to, a.before + d, a.after + d);
    }
    true
}

/// How a corner is cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CornerKind {
    #[default]
    Round,
    /// An arc around the corner, hollowed.
    Inverted,
    Chamfer,
}

fn unit(v: Pt) -> Option<Pt> {
    let l = v.len();
    (l > 1e-6 && l.is_finite()).then(|| v * (1.0 / l))
}

/// Length of a cubic, flattened.
fn cubic_length(c: &Cubic) -> f32 {
    let mut pts = vec![c[0]];
    super::geom::flatten_cubic(c, 0.05, &mut pts);
    pts.windows(2).map(|w| w[0].dist(w[1])).sum()
}

/// A corner of a component: the anchor, its neighbors, the directions
/// along its two segments, its half angle.
struct Corner {
    p: Pt,
    /// Towards the previous anchor, towards the next.
    u: Pt,
    v: Pt,
    half: f32,
    /// The lengths of its two segments.
    lengths: (f32, f32),
}

/// Direction from `p` along a segment whose nearest handle is `h` and far
/// handle and end `far`.
fn along(p: Pt, h: Pt, far: Pt, end: Pt) -> Option<Pt> {
    unit(h - p)
        .or_else(|| unit(far - p))
        .or_else(|| unit(end - p))
}

fn corner(s: &SubPath, i: usize) -> Option<Corner> {
    let n = s.anchors.len();
    if n < 3 && !(n == 2 && s.closed) || (!s.closed && (i == 0 || i + 1 >= n)) || i >= n {
        return None;
    }
    let (prev, next) = (s.anchors[(i + n - 1) % n], s.anchors[(i + 1) % n]);
    corner_between(prev, s.anchors[i], next)
}

/// The corner at `a`, between `prev` and `next`.
fn corner_between(prev: Anchor, a: Anchor, next: Anchor) -> Option<Corner> {
    let u = along(a.p, a.before, prev.after, prev.p)?;
    let v = along(a.p, a.after, next.before, next.p)?;
    let half = u.dot(v).clamp(-1.0, 1.0).acos() / 2.0;
    // Straight through, or folded back: nothing to round.
    if !(1e-3..=PI / 2.0 - 1e-3).contains(&half) {
        return None;
    }
    let incoming = [prev.p, prev.after, a.before, a.p];
    let outgoing = [a.p, a.after, next.before, next.p];
    Some(Corner {
        p: a.p,
        u,
        v,
        half,
        lengths: (cubic_length(&incoming), cubic_length(&outgoing)),
    })
}

/// Anchor `i` of `s` is a corner that can be rounded: where its corner
/// widget goes (`gap` from it along its bisector) and its half angle.
pub fn corner_widget(s: &SubPath, i: usize, gap: f32) -> Option<(Pt, Pt, f32)> {
    let c = corner(s, i)?;
    let bisector = unit(c.u + c.v)?;
    Some((c.p + bisector * gap, bisector, c.half))
}

/// Distance from the corner to where a cut of `radius` meets its segments.
fn reach(c: &Corner, radius: f32) -> f32 {
    (radius.max(0.0) / c.half.tan())
        .min(c.lengths.0 / 2.0)
        .min(c.lengths.1 / 2.0)
}

/// The radius a cut has once clamped to half its segments.
#[cfg(test)]
pub fn clamped_radius(s: &SubPath, i: usize, radius: f32) -> Option<f32> {
    let c = corner(s, i)?;
    Some(reach(&c, radius) * c.half.tan())
}

/// The parameter of the point of `seg` at `d` from its end (`from_end`) or
/// start: found by halving, the distance growing away from it.
fn at_distance(seg: &Cubic, d: f32, from_end: bool) -> f32 {
    let origin = if from_end { seg[3] } else { seg[0] };
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        let t = if from_end { 1.0 - mid } else { mid };
        if cubic_at(seg, t).dist(origin) < d {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mid = (lo + hi) / 2.0;
    if from_end { 1.0 - mid } else { mid }
}

/// A component's anchors while its corners are cut, from the last: each
/// anchor and the second anchor its cut made, if any.
struct Cuts {
    anchors: Vec<Anchor>,
    second: Vec<Option<Anchor>>,
}

impl Cuts {
    /// The anchor a segment leaves from at `i`.
    fn last(&mut self, i: usize) -> &mut Anchor {
        match &mut self.second[i] {
            Some(a) => a,
            None => &mut self.anchors[i],
        }
    }

    /// Corner `i` cut at `d` from it along both segments: the anchor
    /// becomes two, joined by an arc, a hollow arc or a straight line.
    fn cut(&mut self, i: usize, d: f32, kind: CornerKind) {
        let n = self.anchors.len();
        let (pi, ni) = ((i + n - 1) % n, (i + 1) % n);
        let (prev, next) = (*self.last(pi), self.anchors[ni]);
        let Some(c) = corner_between(prev, self.anchors[i], next) else {
            return;
        };
        if d <= 1e-4 {
            return;
        }
        let a = self.anchors[i];
        let incoming = [prev.p, prev.after, a.before, a.p];
        let outgoing = [a.p, a.after, next.before, next.p];
        let t_in = at_distance(&incoming, d, true);
        let t_out = at_distance(&outgoing, d, false);
        let (keep_in, _) = split_cubic(incoming, t_in);
        let (_, keep_out) = split_cubic(outgoing, t_out);
        let (a, z) = (keep_in[3], keep_out[0]);
        // Directions of travel at both ends of the cut.
        let ta = unit(keep_in[3] - keep_in[2]).unwrap_or(-c.u);
        let tz = unit(keep_out[1] - keep_out[0]).unwrap_or(c.v);
        let (after, before, smooth) = match kind {
            CornerKind::Round => {
                let r = d * c.half.tan();
                let sweep = PI - 2.0 * c.half;
                let h = 4.0 / 3.0 * (sweep / 4.0).tan() * r;
                (a + ta * h, z - tz * h, true)
            }
            CornerKind::Inverted => {
                // Around the corner itself: leaving `a` square to its radius.
                let wa = unit(c.v - c.u * c.u.dot(c.v)).unwrap_or(ta);
                let wz = unit(c.u - c.v * c.u.dot(c.v)).unwrap_or(-tz);
                let h = 4.0 / 3.0 * (c.half / 2.0).tan() * d;
                (a + wa * h, z + wz * h, false)
            }
            CornerKind::Chamfer => (a, z, false),
        };
        self.last(pi).after = keep_in[1];
        self.anchors[ni].before = keep_out[2];
        self.anchors[i] = Anchor {
            p: a,
            before: keep_in[2],
            after,
            smooth,
        };
        self.second[i] = Some(Anchor {
            p: z,
            before,
            after: keep_out[1],
            smooth,
        });
    }
}

/// The corners `which` of `path` rounded (or cut) by `radius`, each cut at
/// most halfway along its segments.
pub fn round_corners(path: &Path, which: &[(usize, usize)], radius: f32, kind: CornerKind) -> Path {
    let mut which = which.to_vec();
    which.sort_unstable();
    which.dedup();
    let mut out = path.clone();
    let mut from = 0;
    for (si, s) in out.subpaths.iter_mut().enumerate() {
        let to = from + which[from..].partition_point(|&(k, _)| k <= si);
        let original = &path.subpaths[si];
        let mine: Vec<(usize, f32)> = which[from..to]
            .iter()
            .filter_map(|&(_, i)| Some((i, reach(&corner(original, i)?, radius))))
            .collect();
        from = to;
        if mine.is_empty() {
            continue;
        }
        let n = s.anchors.len();
        let mut cuts = Cuts {
            anchors: std::mem::take(&mut s.anchors),
            second: vec![None; n],
        };
        // From the last: what was cut after a corner is its next segment.
        for &(i, d) in mine.iter().rev() {
            cuts.cut(i, d, kind);
        }
        s.anchors = Vec::with_capacity(n + mine.len());
        for (a, second) in cuts.anchors.into_iter().zip(cuts.second) {
            s.anchors.push(a);
            s.anchors.extend(second);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f32, x1: f32) -> SubPath {
        SubPath::polygon([pt(x0, x0), pt(x1, x0), pt(x1, x1), pt(x0, x1)])
    }

    fn area(s: &SubPath) -> f32 {
        let p = s.flatten(0.001);
        let mut a = 0.0;
        for i in 0..p.len() {
            let (u, v) = (p[i], p[(i + 1) % p.len()]);
            a += u.x * v.y - v.x * u.y;
        }
        (a / 2.0).abs()
    }

    fn open(points: &[(f32, f32)]) -> SubPath {
        SubPath::new(
            points
                .iter()
                .map(|&(x, y)| Anchor::corner(pt(x, y)))
                .collect(),
            false,
        )
    }

    #[test]
    fn reversing_keeps_the_outline() {
        let mut s = open(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
        s.anchors[1].after = pt(12.0, 2.0);
        let before: Vec<Pt> = s.flatten(0.01);
        reverse(&mut s);
        assert_eq!(s.anchors[0].p, pt(10.0, 10.0));
        assert_eq!(s.anchors[1].before, pt(12.0, 2.0));
        let mut after = s.flatten(0.01);
        after.reverse();
        assert_eq!(before.len(), after.len());
        let mut sq = square(0.0, 10.0);
        reverse(&mut sq);
        assert_eq!(sq.anchors[0].p, pt(0.0, 0.0));
        assert_eq!(sq.anchors[1].p, pt(0.0, 10.0));
        let mut empty = SubPath::default();
        reverse(&mut empty);
    }

    #[test]
    fn joining_ends() {
        // Two open lines: their nearest ends joined by a segment.
        let mut path = Path {
            subpaths: vec![
                open(&[(0.0, 0.0), (10.0, 0.0)]),
                open(&[(30.0, 0.0), (20.0, 0.0)]),
            ],
        };
        assert_eq!(join(&mut path, &[], &[0, 1]), Some(0));
        let s = &path.subpaths;
        assert_eq!(s.len(), 1);
        let xs: Vec<f32> = s[0].anchors.iter().map(|a| a.p.x).collect();
        assert_eq!(xs, [0.0, 10.0, 20.0, 30.0]);
        // Then closed.
        assert_eq!(join(&mut path, &[(0, 0), (0, 3)], &[]), Some(0));
        assert!(path.subpaths[0].closed && path.subpaths[0].anchors.len() == 4);
        // Coincident ends merge into one anchor.
        let mut path = Path {
            subpaths: vec![
                open(&[(0.0, 0.0), (10.0, 0.0)]),
                open(&[(10.0, 0.0), (10.0, 10.0)]),
            ],
        };
        assert_eq!(join(&mut path, &[(0, 1), (1, 0)], &[]), Some(0));
        assert_eq!(path.subpaths[0].anchors.len(), 3);
        // A component whose ends coincide closes on one anchor.
        let mut path = Path {
            subpaths: vec![open(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 0.0)])],
        };
        assert_eq!(join(&mut path, &[], &[0]), Some(0));
        assert!(path.subpaths[0].closed && path.subpaths[0].anchors.len() == 3);
        // Nothing to join: an interior anchor, a closed path, nothing.
        let mut path = Path {
            subpaths: vec![
                square(0.0, 10.0),
                open(&[(0.0, 0.0), (5.0, 5.0), (9.0, 0.0)]),
            ],
        };
        assert_eq!(join(&mut path, &[(1, 1), (1, 2)], &[]), None);
        assert_eq!(join(&mut path, &[], &[0]), None);
        assert_eq!(join(&mut Path::default(), &[], &[]), None);
        // The later component joined to an earlier one.
        let mut path = Path {
            subpaths: vec![
                square(50.0, 60.0),
                open(&[(0.0, 0.0), (10.0, 0.0)]),
                open(&[(20.0, 0.0), (30.0, 0.0)]),
            ],
        };
        assert_eq!(join(&mut path, &[(2, 0), (1, 1)], &[]), Some(2 - 1));
        assert_eq!(path.subpaths.len(), 2);
        assert_eq!(path.subpaths[1].anchors.len(), 4);
    }

    #[test]
    fn averaging_lines_anchors_up() {
        let mut path = Path {
            subpaths: vec![open(&[(0.0, 0.0), (10.0, 4.0), (20.0, 8.0)])],
        };
        path.subpaths[0].anchors[2].before = pt(18.0, 10.0);
        let all = [(0, 0), (0, 1), (0, 2)];
        assert!(average(&mut path, &all, Axis::Horizontal));
        assert!(path.subpaths[0].anchors.iter().all(|a| a.p.y == 4.0));
        assert_eq!(path.subpaths[0].anchors[0].p.x, 0.0);
        // The handles came along.
        assert_eq!(path.subpaths[0].anchors[2].before, pt(18.0, 6.0));
        assert!(average(&mut path, &all[..2], Axis::Vertical));
        assert_eq!(path.subpaths[0].anchors[0].p, pt(5.0, 4.0));
        assert!(average(&mut path, &all, Axis::Both));
        let p = path.subpaths[0].anchors[2].p;
        assert!((p.x - 10.0).abs() < 1e-5 && (p.y - 4.0).abs() < 1e-5);
        assert!(!average(&mut path, &[(0, 0)], Axis::Both));
        assert!(!average(&mut path, &[(3, 0), (0, 9)], Axis::Both));
    }

    #[test]
    fn corners_round_within_their_segments() {
        let path = Path {
            subpaths: vec![square(0.0, 10.0)],
        };
        let all = [(0, 0), (0, 1), (0, 2), (0, 3)];
        // A radius of 2: the area loses (4 − π) r².
        let round = round_corners(&path, &all, 2.0, CornerKind::Round);
        assert_eq!(round.subpaths[0].anchors.len(), 8);
        let want = 100.0 - (4.0 - PI) * 4.0;
        assert!(
            (area(&round.subpaths[0]) - want).abs() < 0.05,
            "{}",
            area(&round.subpaths[0])
        );
        // Too large: clamped to half of each side, a circle of radius 5.
        let big = round_corners(&path, &all, 100.0, CornerKind::Round);
        assert!((area(&big.subpaths[0]) - PI * 25.0).abs() < 0.2);
        let a = big.subpaths[0].anchors[0].p;
        assert!(
            (a.x - 0.0).abs() < 1e-3 && (a.y - 5.0).abs() < 1e-3,
            "{a:?}"
        );
        assert_eq!(clamped_radius(&path.subpaths[0], 0, 100.0), Some(5.0));
        // Chamfer: triangles of 2 × 2 off; inverted: quarter circles off.
        let chamfer = round_corners(&path, &all, 2.0, CornerKind::Chamfer);
        assert!((area(&chamfer.subpaths[0]) - (100.0 - 8.0)).abs() < 0.01);
        let inv = round_corners(&path, &all, 2.0, CornerKind::Inverted);
        let want = 100.0 - PI * 4.0;
        assert!(
            (area(&inv.subpaths[0]) - want).abs() < 0.05,
            "{}",
            area(&inv.subpaths[0])
        );
        // One corner of a triangle; the ends of an open path stay.
        let tri = Path {
            subpaths: vec![SubPath::polygon([
                pt(0.0, 0.0),
                pt(40.0, 0.0),
                pt(0.0, 30.0),
            ])],
        };
        let t = round_corners(&tri, &[(0, 0)], 5.0, CornerKind::Round);
        assert_eq!(t.subpaths[0].anchors.len(), 4);
        assert!((t.subpaths[0].anchors[0].p.y - 5.0).abs() < 1e-3);
        let line = Path {
            subpaths: vec![open(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)])],
        };
        let l = round_corners(&line, &[(0, 0), (0, 1), (0, 2)], 3.0, CornerKind::Round);
        assert_eq!(l.subpaths[0].anchors.len(), 4);
        // Degenerate: coincident points, straight through, zero radius.
        let flat = Path {
            subpaths: vec![open(&[(0.0, 0.0), (0.0, 0.0), (5.0, 0.0), (10.0, 0.0)])],
        };
        let f = round_corners(&flat, &[(0, 1), (0, 2)], 3.0, CornerKind::Round);
        assert_eq!(f, flat);
        assert_eq!(round_corners(&path, &all, 0.0, CornerKind::Round), path);
        // A curved segment: the cut points are on it, at the distance.
        let mut curved = square(0.0, 10.0);
        curved.anchors[0].after = pt(3.0, -3.0);
        curved.anchors[1].before = pt(7.0, -3.0);
        let c = round_corners(
            &Path {
                subpaths: vec![curved.clone()],
            },
            &[(0, 1)],
            2.0,
            CornerKind::Round,
        );
        let z = c.subpaths[0].anchors[1].p;
        assert!(
            Path {
                subpaths: vec![curved]
            }
            .nearest(z, 0.01)
            .is_some()
        );
        assert!(
            c.subpaths[0]
                .anchors
                .iter()
                .all(|a| a.p.x.is_finite() && a.after.y.is_finite())
        );
    }

    #[test]
    fn many_corners_at_once_take_one_pass() {
        // A polygon of `n` corners, all of them selected.
        let polygon = |n: usize| Path {
            subpaths: vec![SubPath::polygon((0..n).map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let r = if i % 2 == 0 { 1000.0 } else { 990.0 };
                pt(r * a.cos(), r * a.sin())
            }))],
        };
        let all = |n: usize| (0..n).map(|i| (0, i)).collect::<Vec<_>>();
        let (small, large) = (polygon(400), polygon(400));
        // The same as cut one by one, from the last.
        let mut one_by_one = small.subpaths[0].clone();
        let reach_of = |i| reach(&corner(&large.subpaths[0], i).unwrap(), 2.0);
        for i in (0..400).rev() {
            let n = one_by_one.anchors.len();
            let mut cuts = Cuts {
                anchors: one_by_one.anchors.clone(),
                second: vec![None; n],
            };
            cuts.cut(i, reach_of(i), CornerKind::Round);
            one_by_one.anchors = cuts
                .anchors
                .into_iter()
                .zip(cuts.second)
                .flat_map(|(a, b)| std::iter::once(a).chain(b))
                .collect();
        }
        let rounded = round_corners(&small, &all(400), 2.0, CornerKind::Round);
        assert_eq!(rounded.subpaths[0], one_by_one);
        assert_eq!(rounded.subpaths[0].anchors.len(), 800);
        // Linear (geom m1: 50k corners took 0.94 s), and so is Join's
        // check with every anchor selected (geom C3: 535 ms per frame).
        // The best of three runs: a loaded machine stalls single ones.
        let timed = |n: usize| {
            let (p, which) = (polygon(n), all(n));
            (0..3)
                .map(|_| {
                    let t = std::time::Instant::now();
                    let r = round_corners(&p, &which, 2.0, CornerKind::Chamfer);
                    assert_eq!(r.subpaths[0].anchors.len(), 2 * n);
                    assert!(!can_join(&p, &which, &[]));
                    t.elapsed().as_secs_f64()
                })
                .fold(f64::MAX, f64::min)
        };
        let (a, b) = (timed(2000), timed(40_000));
        assert!(b < a * 60.0 + 0.05, "{a} s, then {b} s");
    }
}
