//! Cutting paths: Scissors (a component cut open, or in two, at a point)
//! and Knife (closed components split along a freehand line into closed
//! pieces).

use super::geom::{Anchor, Cubic, Path, Pt, SubPath, cubic_at, split_cubic};

/// Cuts component `sub` at anchor `at`: a closed component opens there
/// (both ends on it), an open one splits in two (an end can't be cut).
/// Returns the two new ends (component, anchor), in the cut path.
pub fn cut_at_anchor(path: &mut Path, sub: usize, at: usize) -> Option<[(usize, usize); 2]> {
    let s = path.subpaths.get_mut(sub)?;
    let n = s.anchors.len();
    if at >= n || n < 2 {
        return None;
    }
    if s.closed {
        s.anchors.rotate_left(at);
        let mut last = s.anchors[0];
        last.after = last.p;
        s.anchors[0].before = s.anchors[0].p;
        s.anchors.push(last);
        s.closed = false;
        return Some([(sub, 0), (sub, n)]);
    }
    if at == 0 || at + 1 == n {
        return None;
    }
    let mut rest = s.anchors.split_off(at);
    s.anchors.push(rest[0]);
    // Each half keeps only the handles of its own segments.
    let end = s.anchors.last_mut().expect("an end");
    end.after = end.p;
    rest[0].before = rest[0].p;
    let op = s.op;
    let mut tail = SubPath::new(rest, false);
    tail.op = op;
    path.subpaths.insert(sub + 1, tail);
    Some([(sub, at), (sub + 1, 0)])
}

/// Cuts component `sub` at `t` on its segment `seg` (at an anchor when
/// `t` is at an end of it).
pub fn cut_at(path: &mut Path, sub: usize, seg: usize, t: f32) -> Option<[(usize, usize); 2]> {
    let s = path.subpaths.get(sub)?;
    let n = s.anchors.len();
    if seg >= s.segment_count() {
        return None;
    }
    let at = if t <= 1e-4 {
        seg
    } else if t >= 1.0 - 1e-4 {
        (seg + 1) % n
    } else {
        path.insert_anchor(sub, seg, t)
    };
    cut_at_anchor(path, sub, at)
}

/// Where along a component (segment + parameter, as one number).
type Along = f32;

/// A crossing of the knife and a component.
#[derive(Clone, Copy, Debug)]
struct Crossing {
    /// Along the component.
    at: Along,
    /// Along the knife (point index + fraction).
    knife: f32,
}

/// Points along a segment with their parameters, at most `tolerance` from
/// the curve.
fn flatten_t(c: &Cubic, tolerance: f32) -> Vec<(f32, Pt)> {
    let [p0, c1, c2, p3] = *c;
    let straight = c1 == p0 && c2 == p3;
    let dd = (p0 - c1 * 2.0 + c2).len().max((c1 - c2 * 2.0 + p3).len());
    let n = if straight {
        1
    } else {
        ((0.75 * dd / tolerance.max(1e-3)).sqrt().ceil() as usize).clamp(4, 2000)
    };
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            (t, cubic_at(c, t))
        })
        .collect()
}

/// Where segments `a0`–`a1` and `b0`–`b1` cross: their parameters.
fn crossing(a0: Pt, a1: Pt, b0: Pt, b1: Pt) -> Option<(f32, f32)> {
    let (r, s) = (a1 - a0, b1 - b0);
    let den = r.x * s.y - r.y * s.x;
    if den.abs() < 1e-12 {
        return None;
    }
    let q = b0 - a0;
    let t = (q.x * s.y - q.y * s.x) / den;
    let u = (q.x * r.y - q.y * r.x) / den;
    // Half open: a crossing at a shared vertex counts once.
    ((0.0..1.0).contains(&t) && (0.0..1.0).contains(&u)).then_some((t, u))
}

/// The box of points (min x, min y, max x, max y).
fn box_of(pts: &[Pt]) -> [f32; 4] {
    pts.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| {
        [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)]
    })
}

fn overlap(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The parameter in `t0..t1` where segment `c` crosses the line through
/// `k0` and `k1` (the points of `c` at `t0` and `t1` on either side of
/// it): the chord's fraction is not the curve's parameter (geom M1).
fn crossing_t(c: &Cubic, (t0, t1): (f32, f32), k0: Pt, k1: Pt, guess: f32) -> f32 {
    let d = k1 - k0;
    let side = |t: f32| {
        let q = cubic_at(c, t) - k0;
        d.x * q.y - d.y * q.x
    };
    let (mut lo, mut hi) = (t0, t1);
    let below = side(lo) < 0.0;
    if (side(hi) < 0.0) == below {
        return guess;
    }
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if (side(mid) < 0.0) == below {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

fn crossings(s: &SubPath, knife: &[Pt], tolerance: f32) -> Vec<Crossing> {
    let mut out = Vec::new();
    // Only the segments and the knife's strokes whose boxes meet (geom m2:
    // traced paths have thousands of segments).
    let strokes: Vec<[f32; 4]> = knife.windows(2).map(box_of).collect();
    let all = box_of(knife);
    for (k, seg) in s.segments().enumerate() {
        let b = box_of(&seg);
        if !overlap(&b, &all) {
            continue;
        }
        let near: Vec<usize> = (0..strokes.len()).filter(|&j| overlap(&strokes[j], &b)).collect();
        if near.is_empty() {
            continue;
        }
        let pts = flatten_t(&seg, tolerance);
        for w in pts.windows(2) {
            let ((t0, a0), (t1, a1)) = (w[0], w[1]);
            for &j in &near {
                let (k0, k1) = (knife[j], knife[j + 1]);
                if let Some((t, u)) = crossing(a0, a1, k0, k1) {
                    let t = crossing_t(&seg, (t0, t1), k0, k1, t0 + (t1 - t0) * t);
                    out.push(Crossing {
                        at: k as f32 + t,
                        knife: j as f32 + u,
                    });
                }
            }
        }
    }
    out
}

/// The point of `s` at `at`.
fn point(s: &SubPath, at: Along) -> Pt {
    let seg = (at.floor() as usize).min(s.segment_count() - 1);
    cubic_at(&s.segment(seg), at - seg as f32)
}

/// The part of closed component `s` from `from` to `to` (forwards, around
/// its start if need be), as anchors: its ends' outer handles retracted.
fn part(s: &SubPath, from: Along, to: Along) -> Vec<Anchor> {
    let n = s.segment_count();
    let total = n as f32;
    let to = if to <= from { to + total } else { to };
    let mut out: Vec<Anchor> = Vec::new();
    let mut at = from;
    while at < to - 1e-6 {
        let k = at.floor();
        let seg = s.segment((k as usize) % n);
        let (t0, t1) = (at - k, (to - k).min(1.0));
        // The piece of this segment from t0 to t1.
        let (_, right) = split_cubic(seg, t0);
        let piece = if t1 >= 1.0 {
            right
        } else {
            split_cubic(right, (t1 - t0) / (1.0 - t0).max(1e-9)).0
        };
        match out.last_mut() {
            Some(last) => last.after = piece[1],
            None => out.push(Anchor {
                after: piece[1],
                ..Anchor::corner(piece[0])
            }),
        }
        let smooth = t1 >= 1.0 && s.anchors[((k as usize) + 1) % n].smooth;
        out.push(Anchor {
            p: piece[3],
            before: piece[2],
            after: piece[3],
            smooth,
        });
        at = k + t1;
    }
    if let Some(last) = out.last_mut() {
        last.smooth = false;
    }
    out
}

/// A closed component split along `knife` into closed pieces, if it goes
/// through it (a cut that starts or ends inside is ignored there).
fn split(s: &SubPath, knife: &[Pt], tolerance: f32) -> Option<Vec<SubPath>> {
    if !s.closed || s.segment_count() < 2 || knife.len() < 2 {
        return None;
    }
    let mut by_knife = crossings(s, knife, tolerance);
    by_knife.sort_by(|a, b| a.knife.total_cmp(&b.knife));
    // Inside the component, between crossings 0 and 1, 2 and 3…: the
    // knife's start then must be outside, and its end too.
    let inside = |p: Pt| {
        let poly = s.flatten(tolerance);
        let mut w = 0;
        for (i, a) in poly.iter().enumerate() {
            let b = poly[(i + 1) % poly.len()];
            if (a.y <= p.y) != (b.y <= p.y) && a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) > p.x {
                w += if b.y > a.y { 1 } else { -1 };
            }
        }
        w != 0
    };
    if inside(knife[0]) && !by_knife.is_empty() {
        by_knife.remove(0);
    }
    if by_knife.len() % 2 == 1 {
        by_knife.pop();
    }
    let m = by_knife.len();
    if m < 2 {
        return None;
    }
    // In order along the component; each one's partner across a cut.
    let mut order: Vec<usize> = (0..m).collect();
    order.sort_by(|&a, &b| by_knife[a].at.total_cmp(&by_knife[b].at));
    let rank: Vec<usize> = {
        let mut r = vec![0; m];
        for (i, &k) in order.iter().enumerate() {
            r[k] = i;
        }
        r
    };
    let partner = |k: usize| k ^ 1;
    // The knife's points strictly between two crossings, from one to the
    // other.
    let chord = |from: &Crossing, to: &Crossing| -> Vec<Pt> {
        let (lo, hi) = (from.knife.min(to.knife), from.knife.max(to.knife));
        let mut pts: Vec<Pt> = (0..knife.len())
            .filter(|&i| (i as f32) > lo && (i as f32) < hi)
            .map(|i| knife[i])
            .collect();
        if from.knife > to.knife {
            pts.reverse();
        }
        pts
    };
    let mut done = vec![false; m];
    let mut pieces = Vec::new();
    for start in 0..m {
        if done[start] {
            continue;
        }
        let mut anchors: Vec<Anchor> = Vec::new();
        let mut i = start;
        for _ in 0..=m {
            done[i] = true;
            let (a, b) = (&by_knife[order[i]], &by_knife[order[(i + 1) % m]]);
            let mut arc = part(s, a.at, b.at);
            if arc.is_empty() {
                arc.push(Anchor::corner(point(s, a.at)));
            }
            arc[0].before = arc[0].p;
            anchors.extend(arc);
            // Across the cut to the partner of the arc's end.
            let end = order[(i + 1) % m];
            let other = partner(end);
            anchors.extend(
                chord(&by_knife[end], &by_knife[other])
                    .into_iter()
                    .map(Anchor::corner),
            );
            i = rank[other];
            if i == start || done[i] {
                break;
            }
        }
        if anchors.len() >= 2 {
            let mut piece = SubPath::new(anchors, true);
            piece.op = s.op;
            pieces.push(piece);
        }
    }
    (pieces.len() > 1).then_some(pieces)
}

/// `path` cut along `knife`: each closed component it goes through split
/// into closed pieces (in its place). `None` if it cut nothing.
pub fn knife(path: &Path, knife: &[Pt], tolerance: f32) -> Option<Path> {
    let mut out = Path::default();
    let mut cut = false;
    for s in &path.subpaths {
        match split(s, knife, tolerance) {
            Some(pieces) => {
                out.subpaths.extend(pieces);
                cut = true;
            }
            None => out.subpaths.push(s.clone()),
        }
    }
    cut.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::geom::pt;

    fn area(s: &SubPath) -> f32 {
        let p = s.flatten(0.001);
        let mut a = 0.0;
        for i in 0..p.len() {
            let (u, v) = (p[i], p[(i + 1) % p.len()]);
            a += u.x * v.y - v.x * u.y;
        }
        (a / 2.0).abs()
    }

    fn square(x0: f32, x1: f32) -> SubPath {
        SubPath::polygon([pt(x0, x0), pt(x1, x0), pt(x1, x1), pt(x0, x1)])
    }

    /// A circle of radius 20 around (50, 50).
    fn circle() -> SubPath {
        let k = 20.0 * 0.552_284_8;
        let c = pt(50.0, 50.0);
        let anchors = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]
            .map(|(x, y)| {
                let p = c + pt(x, y) * 20.0;
                Anchor::smooth(p, p + pt(-y, x) * k)
            })
            .to_vec();
        SubPath::new(anchors, true)
    }

    #[test]
    fn scissors_open_or_split() {
        let mut path = Path {
            subpaths: vec![square(0.0, 10.0)],
        };
        // On a side of a closed square: open there, both ends on the cut.
        let ends = cut_at(&mut path, 0, 0, 0.5).unwrap();
        let s = &path.subpaths[0];
        assert!(!s.closed && s.anchors.len() == 6);
        assert_eq!(ends, [(0, 0), (0, 5)]);
        assert_eq!(s.anchors[0].p, pt(5.0, 0.0));
        assert_eq!(s.anchors[5].p, pt(5.0, 0.0));
        // Then in two on that open path's corner.
        let ends = cut_at_anchor(&mut path, 0, 2).unwrap();
        assert_eq!(path.subpaths.len(), 2);
        assert_eq!(ends, [(0, 2), (1, 0)]);
        assert_eq!(path.subpaths[0].anchors.len(), 3);
        assert_eq!(path.subpaths[1].anchors.len(), 4);
        // An end can't be cut.
        assert!(cut_at_anchor(&mut path, 1, 0).is_none());
        assert!(cut_at_anchor(&mut path, 5, 0).is_none());
        // A curve: the outline stays.
        let mut c = Path {
            subpaths: vec![circle()],
        };
        let before = area(&c.subpaths[0]);
        cut_at(&mut c, 0, 1, 0.3).unwrap();
        assert!((area(&c.subpaths[0]) - before).abs() < 0.01);
    }

    #[test]
    fn the_knife_splits_closed_shapes_keeping_their_area() {
        let path = Path {
            subpaths: vec![square(0.0, 100.0)],
        };
        // Straight through: two halves.
        let cut = knife(&path, &[pt(50.0, -10.0), pt(50.0, 110.0)], 0.1).unwrap();
        assert_eq!(cut.subpaths.len(), 2);
        let areas: Vec<f32> = cut.subpaths.iter().map(area).collect();
        assert!(areas.iter().all(|a| (a - 5000.0).abs() < 0.5), "{areas:?}");
        // A zigzag through it twice: three pieces.
        let zig = [
            pt(-10.0, 20.0),
            pt(110.0, 30.0),
            pt(120.0, 50.0),
            pt(-10.0, 70.0),
        ];
        let cut = knife(&path, &zig, 0.1).unwrap();
        assert_eq!(cut.subpaths.len(), 3);
        let sum: f32 = cut.subpaths.iter().map(area).sum();
        assert!((sum - 10000.0).abs() < 1.0, "{sum}");
        assert!(cut.subpaths.iter().all(|s| s.closed));
        // A bent cut through a circle.
        let c = Path {
            subpaths: vec![circle()],
        };
        let whole = area(&c.subpaths[0]);
        let bent = [pt(20.0, 40.0), pt(50.0, 60.0), pt(80.0, 45.0)];
        let cut = knife(&c, &bent, 0.05).unwrap();
        assert_eq!(cut.subpaths.len(), 2);
        let sum: f32 = cut.subpaths.iter().map(area).sum();
        assert!((sum - whole).abs() < 0.5, "{sum} {whole}");
        // Ending inside, outside or along nothing: no cut.
        assert!(knife(&path, &[pt(50.0, -10.0), pt(50.0, 50.0)], 0.1).is_none());
        assert!(knife(&path, &[pt(150.0, -10.0), pt(150.0, 50.0)], 0.1).is_none());
        assert!(knife(&path, &[pt(50.0, 50.0)], 0.1).is_none());
        assert!(knife(&Path::default(), &bent, 0.1).is_none());
        // Starting inside: only the part that goes through cuts.
        let cut = knife(
            &path,
            &[
                pt(50.0, 50.0),
                pt(50.0, 110.0),
                pt(60.0, 110.0),
                pt(60.0, -10.0),
            ],
            0.1,
        )
        .unwrap();
        assert_eq!(cut.subpaths.len(), 2);
        let sum: f32 = cut.subpaths.iter().map(area).sum();
        assert!((sum - 10000.0).abs() < 1.0);
        // Open components aren't cut; the others keep their operation.
        let mut hole = square(40.0, 60.0);
        hole.op = crate::vector::PathOp::Subtract;
        let line = SubPath::new(
            vec![Anchor::corner(pt(0.0, 0.0)), Anchor::corner(pt(9.0, 9.0))],
            false,
        );
        let p = Path {
            subpaths: vec![square(0.0, 100.0), hole, line],
        };
        let cut = knife(&p, &[pt(50.0, -10.0), pt(50.0, 110.0)], 0.1).unwrap();
        assert_eq!(cut.subpaths.len(), 5);
        assert_eq!(cut.subpaths[2].op, crate::vector::PathOp::Subtract);
        assert!(!cut.subpaths[4].closed);
        // Huge values: no NaN.
        let huge = Path {
            subpaths: vec![square(-1e7, 1e7)],
        };
        if let Some(c) = knife(&huge, &[pt(0.0, -2e7), pt(0.0, 2e7)], 0.1) {
            assert!(
                c.subpaths
                    .iter()
                    .all(|s| s.anchors.iter().all(|a| a.p.x.is_finite()))
            );
        }
    }

    #[test]
    fn the_knife_cuts_straight_sides_where_it_crosses_them() {
        // geom M1: a straight side's parameter is not its chord's fraction:
        // a rectangle cut at x = 100 split at x = 28.
        let rect = Path {
            subpaths: vec![SubPath::polygon([
                pt(0.0, 0.0),
                pt(1000.0, 0.0),
                pt(1000.0, 100.0),
                pt(0.0, 100.0),
            ])],
        };
        for x in [100.0f32, 200.0, 500.0, 800.0] {
            let cut = knife(&rect, &[pt(x, -10.0), pt(x, 110.0)], 0.1).unwrap();
            assert_eq!(cut.subpaths.len(), 2);
            let mut areas: Vec<f32> = cut.subpaths.iter().map(area).collect();
            areas.sort_by(f32::total_cmp);
            let want = 100.0 * x.min(1000.0 - x);
            assert!((areas[0] - want).abs() < 1.0, "{x}: {areas:?}");
            for s in &cut.subpaths {
                for a in &s.anchors {
                    assert!(a.p.x.abs() < 0.01 || (a.p.x - x).abs() < 0.01 || (a.p.x - 1000.0).abs() < 0.01, "{x}: {:?}", a.p);
                }
            }
        }
        // A curve: on the knife too.
        let c = Path {
            subpaths: vec![circle()],
        };
        let cut = knife(&c, &[pt(37.0, 0.0), pt(37.0, 100.0)], 0.5).unwrap();
        let ends = cut.subpaths.iter().flat_map(|s| &s.anchors).filter(|a| (a.p.x - 37.0).abs() < 0.01).count();
        assert_eq!(ends, 4);
    }
}
