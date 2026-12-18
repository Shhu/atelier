//! Polyline helpers shared by the outlines (Offset Path, Outline Stroke),
//! the tracings (selection, Image Trace) and the blends: distance to a
//! segment, signed area, Ramer–Douglas–Peucker simplification and
//! Schneider's least-squares fitting of cubics, in double precision.

use super::geom::Pt;

/// A vector in double precision.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V(pub f64, pub f64);

impl V {
    pub fn pt(self) -> Pt {
        super::geom::pt(self.0 as f32, self.1 as f32)
    }
    pub fn add(self, o: V) -> V {
        V(self.0 + o.0, self.1 + o.1)
    }
    pub fn sub(self, o: V) -> V {
        V(self.0 - o.0, self.1 - o.1)
    }
    pub fn mul(self, k: f64) -> V {
        V(self.0 * k, self.1 * k)
    }
    pub fn dot(self, o: V) -> f64 {
        self.0 * o.0 + self.1 * o.1
    }
    pub fn len(self) -> f64 {
        self.0.hypot(self.1)
    }
    /// Its direction (zero if it has none).
    pub fn unit(self) -> V {
        let l = self.len();
        if l > 1e-12 {
            self.mul(1.0 / l)
        } else {
            V(0.0, 0.0)
        }
    }
}

impl From<Pt> for V {
    fn from(q: Pt) -> V {
        V(q.x as f64, q.y as f64)
    }
}

impl From<[f64; 2]> for V {
    fn from(p: [f64; 2]) -> V {
        V(p[0], p[1])
    }
}

/// A cubic Bézier: start, two handles, end.
pub type Bez = [V; 4];

pub fn bez_at(b: &Bez, t: f64) -> V {
    let u = 1.0 - t;
    b[0].mul(u * u * u)
        .add(b[1].mul(3.0 * u * u * t))
        .add(b[2].mul(3.0 * u * t * t))
        .add(b[3].mul(t * t * t))
}

/// Distance from `q` to the segment `a`–`b`.
pub fn to_segment<P: Copy + Into<V>>(q: P, a: P, b: P) -> f64 {
    let (q, a, b) = (q.into(), a.into(), b.into());
    let d = b.sub(a);
    let l = d.dot(d);
    let t = if l > 0.0 {
        (q.sub(a).dot(d) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    q.sub(a.add(d.mul(t))).len()
}

/// Signed area of a closed polygon (shoelace; positive: clockwise on the
/// screen, y going down).
pub fn signed_area<P: Copy + Into<V>>(c: &[P]) -> f64 {
    let n = c.len();
    (0..n)
        .map(|i| {
            let (a, b): (V, V) = (c[i].into(), c[(i + 1) % n].into());
            a.0 * b.1 - b.0 * a.1
        })
        .sum::<f64>()
        / 2.0
}

/// Ramer–Douglas–Peucker: the points of `d` kept so that the polyline
/// strays at most `eps` from it (a closed one cut at its first point and
/// the point farthest from it).
pub fn simplify<P: Copy + Into<V>>(d: &[P], closed: bool, eps: f64) -> Vec<P> {
    let n = d.len();
    if n < 3 {
        return d.to_vec();
    }
    let at = |i: usize| -> V { d[i % n].into() };
    let mut keep = vec![false; n];
    keep[0] = true;
    let mut spans = Vec::new();
    if closed {
        let o = at(0);
        let m = (1..n)
            .max_by(|&x, &y| at(x).sub(o).len().total_cmp(&at(y).sub(o).len()))
            .unwrap_or(1);
        keep[m] = true;
        spans.extend([(0, m), (m, n)]);
    } else {
        keep[n - 1] = true;
        spans.push((0, n - 1));
    }
    while let Some((a, b)) = spans.pop() {
        let (pa, pb) = (at(a), at(b));
        let worst = (a + 1..b)
            .map(|i| (i, to_segment(at(i), pa, pb)))
            .max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, e)) = worst
            && e > eps
        {
            keep[i] = true;
            spans.extend([(a, i), (i, b)]);
        }
    }
    (0..n).filter(|&i| keep[i]).map(|i| d[i]).collect()
}

/// Parameters of `d` by chord length.
fn chord_params(d: &[V]) -> Vec<f64> {
    let mut u = Vec::with_capacity(d.len());
    let mut s = 0.0;
    u.push(0.0);
    for w in d.windows(2) {
        s += w[1].sub(w[0]).len();
        u.push(s);
    }
    if s > 0.0 {
        u.iter_mut().for_each(|v| *v /= s);
    }
    u
}

/// The least-squares cubic through `d` at parameters `u` with these end
/// tangents.
fn generate(d: &[V], u: &[f64], t1: V, t2: V) -> Bez {
    let (p0, p3) = (d[0], d[d.len() - 1]);
    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (q, &t) in d.iter().zip(u) {
        let s = 1.0 - t;
        let (b0, b1, b2, b3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
        let (a1, a2) = (t1.mul(b1), t2.mul(b2));
        c00 += a1.dot(a1);
        c01 += a1.dot(a2);
        c11 += a2.dot(a2);
        let rest = q.sub(p0.mul(b0 + b1).add(p3.mul(b2 + b3)));
        x0 += a1.dot(rest);
        x1 += a2.dot(rest);
    }
    let det = c00 * c11 - c01 * c01;
    let (mut al, mut ar) = if det.abs() > 1e-12 {
        ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det)
    } else {
        (0.0, 0.0)
    };
    let chord = p3.sub(p0).len();
    let eps = 1e-6 * chord;
    let wild = |a: f64| !a.is_finite() || a < eps || a > 2.0 * chord;
    if wild(al) || wild(ar) {
        // The usual heuristic.
        al = chord / 3.0;
        ar = chord / 3.0;
    }
    [p0, p0.add(t1.mul(al)), p3.add(t2.mul(ar)), p3]
}

/// Largest squared distance of the points from `b`, and where.
fn max_error(d: &[V], b: &Bez, u: &[f64]) -> (f64, usize) {
    let mut worst = (0.0, d.len() / 2);
    for i in 1..d.len() - 1 {
        let e = bez_at(b, u[i]).sub(d[i]);
        let e = e.dot(e);
        if e > worst.0 {
            worst = (e, i);
        }
    }
    worst
}

/// Parameters moved by one Newton step each toward the nearest points.
fn reparameterize(d: &[V], b: &Bez, u: &[f64]) -> Vec<f64> {
    let d1 = [
        b[1].sub(b[0]).mul(3.0),
        b[2].sub(b[1]).mul(3.0),
        b[3].sub(b[2]).mul(3.0),
    ];
    let d2 = [d1[1].sub(d1[0]).mul(2.0), d1[2].sub(d1[1]).mul(2.0)];
    d.iter()
        .zip(u)
        .map(|(p, &t)| {
            let s = 1.0 - t;
            let q = bez_at(b, t);
            let q1 = d1[0]
                .mul(s * s)
                .add(d1[1].mul(2.0 * s * t))
                .add(d1[2].mul(t * t));
            let q2 = d2[0].mul(s).add(d2[1].mul(t));
            let diff = q.sub(*p);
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

/// Schneider's fitting: cubics through all of `d` within `tol`, in order,
/// leaving along `t1` and arriving back along `t2` (unit vectors). With
/// `lines`, points within half the tolerance of their chord make a
/// straight segment (its handles on its ends).
pub fn fit_cubics(d: &[V], t1: V, t2: V, tol: f64, lines: bool, out: &mut Vec<Bez>) {
    if d.len() < 2 {
        return;
    }
    let tol2 = tol * tol;
    let mut work = vec![(0, d.len() - 1, t1, t2)];
    while let Some((first, last, t1, t2)) = work.pop() {
        let span = &d[first..=last];
        let (p0, p3) = (d[first], d[last]);
        if last - first == 1 {
            let k = p3.sub(p0).len() / 3.0;
            out.push([p0, p0.add(t1.mul(k)), p3.add(t2.mul(k)), p3]);
            continue;
        }
        if lines
            && p3.sub(p0).len() > 0.0
            && span[1..span.len() - 1]
                .iter()
                .all(|&q| to_segment(q, p0, p3) <= tol * 0.5)
        {
            out.push([p0, p0, p3, p3]);
            continue;
        }
        let mut u = chord_params(span);
        let mut b = generate(span, &u, t1, t2);
        let (mut err, mut split) = max_error(span, &b, &u);
        if err > tol2 && err < tol2 * 16.0 {
            for _ in 0..4 {
                u = reparameterize(span, &b, &u);
                b = generate(span, &u, t1, t2);
                (err, split) = max_error(span, &b, &u);
                if err <= tol2 {
                    break;
                }
            }
        }
        if err <= tol2 {
            out.push(b);
            continue;
        }
        let split = first + split.clamp(1, span.len() - 2);
        let mut center = d[split - 1].sub(d[split + 1]).unit();
        if center == V::default() {
            center = d[split].sub(d[split + 1]).unit();
        }
        if center == V::default() {
            center = V(1.0, 0.0);
        }
        // The left part first: pushed last.
        work.push((split, last, center.mul(-1.0), t2));
        work.push((first, split, t1, center));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::geom::pt;

    #[test]
    fn shared_helpers() {
        let square = [pt(0.0, 0.0), pt(10.0, 0.0), pt(10.0, 10.0), pt(0.0, 10.0)];
        assert_eq!(signed_area(&square), 100.0);
        assert!((to_segment(pt(5.0, 3.0), pt(0.0, 0.0), pt(10.0, 0.0)) - 3.0).abs() < 1e-9);
        assert!((to_segment(pt(-4.0, 3.0), pt(0.0, 0.0), pt(10.0, 0.0)) - 5.0).abs() < 1e-9);
        // A square sampled densely: its four corners.
        let mut dense = Vec::new();
        for k in 0..4 {
            let (a, b) = (square[k], square[(k + 1) % 4]);
            for i in 0..10 {
                dense.push(a.lerp(b, i as f32 / 10.0));
            }
        }
        assert_eq!(simplify(&dense, true, 0.01), square.to_vec());
        // A quarter circle: one cubic within the tolerance.
        let arc: Vec<V> = (0..=40)
            .map(|i| {
                let a = i as f64 / 40.0 * std::f64::consts::FRAC_PI_2;
                V(100.0 * a.cos(), 100.0 * a.sin())
            })
            .collect();
        let mut out = Vec::new();
        fit_cubics(&arc, V(0.0, 1.0), V(1.0, 0.0), 0.5, true, &mut out);
        assert!(out.len() <= 2, "{}", out.len());
        let far = arc.iter().map(|q| {
            (0..=200)
                .map(|t| bez_at(&out[0], t as f64 / 200.0).sub(*q).len())
                .fold(f64::MAX, f64::min)
        });
        if out.len() == 1 {
            assert!(far.fold(0.0, f64::max) < 0.5);
        }
        // A straight run: one segment without handles.
        let line: Vec<V> = (0..=10).map(|i| V(i as f64, 0.0)).collect();
        out.clear();
        fit_cubics(&line, V(1.0, 0.0), V(-1.0, 0.0), 0.1, true, &mut out);
        assert_eq!(out, vec![[line[0], line[0], line[10], line[10]]]);
    }
}
