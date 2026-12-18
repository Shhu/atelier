//! Shapes moved or copied by rules: Transform Each (each about its own
//! reference point), the copies of a repeat (radial, grid, mirror), and
//! the shapes of a blend between two shapes.

use super::geom::{Anchor, Bounds, Path, SubPath, pt, split_cubic};
use super::shape::{Live, Paint, Shape, ShapeKind, ShapeStroke};
use crate::mask_ops::Affine;

const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);

/// `a`, then `b`.
pub fn then(a: &Affine, b: &Affine) -> Affine {
    let [a0, a1, a2, a3, a4, a5] = a.0;
    let [b0, b1, b2, b3, b4, b5] = b.0;
    Affine([
        b0 * a0 + b1 * a3,
        b0 * a1 + b1 * a4,
        b0 * a2 + b1 * a5 + b2,
        b3 * a0 + b4 * a3,
        b3 * a1 + b4 * a4,
        b3 * a2 + b4 * a5 + b5,
    ])
}

fn translate(x: f32, y: f32) -> Affine {
    Affine([1.0, 0.0, x, 0.0, 1.0, y])
}

/// Turned by `degrees` counterclockwise on the screen (y down), around
/// the origin.
fn turn_ccw(degrees: f32) -> Affine {
    let (s, c) = degrees.to_radians().sin_cos();
    Affine([c, s, 0.0, -s, c, 0.0])
}

/// `m` about point (x, y).
fn about(m: &Affine, x: f32, y: f32) -> Affine {
    then(&then(&translate(-x, -y), m), &translate(x, y))
}

/// Settings of Transform Each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Each {
    /// Horizontal and vertical scale (%).
    pub scale: [f32; 2],
    /// Horizontal and vertical move (px, down positive).
    pub moved: [f32; 2],
    /// Angle (degrees, counterclockwise).
    pub angle: f32,
    /// Reflect X (across the horizontal axis: upside down) and Reflect Y
    /// (across the vertical one).
    pub reflect: [bool; 2],
    /// Reference point: column and row (0, 1 or 2) of the box.
    pub reference: [u8; 2],
    /// Each value a random amount up to it.
    pub random: bool,
    /// The strokes scaled with the shapes.
    pub strokes: bool,
}

impl Default for Each {
    fn default() -> Self {
        Self {
            scale: [100.0; 2],
            moved: [0.0; 2],
            angle: 0.0,
            reflect: [false; 2],
            reference: [1, 1],
            random: false,
            strokes: false,
        }
    }
}

/// Random amounts (0..1) for the scales, the moves and the angle.
pub type Chance = [f32; 5];

/// The map Transform Each applies to a shape whose box is `b`: scaled,
/// reflected and turned about its reference point, then moved; `chance`
/// takes part of each value when Random is on.
pub fn each_map(b: Bounds, e: &Each, chance: Chance) -> Affine {
    let k = |i: usize| if e.random { chance[i] } else { 1.0 };
    let sx = (100.0 + (e.scale[0] - 100.0) * k(0)) / 100.0;
    let sy = (100.0 + (e.scale[1] - 100.0) * k(1)) / 100.0;
    let fx = if e.reflect[1] { -1.0 } else { 1.0 };
    let fy = if e.reflect[0] { -1.0 } else { 1.0 };
    let scale = Affine([sx * fx, 0.0, 0.0, 0.0, sy * fy, 0.0]);
    let m = then(&scale, &turn_ccw(e.angle * k(4)));
    let [col, row] = e.reference.map(|v| v.min(2) as f32 / 2.0);
    let (rx, ry) = (b.min.x + b.width() * col, b.min.y + b.height() * row);
    let m = then(
        &about(&m, rx, ry),
        &translate(e.moved[0] * k(2), e.moved[1] * k(3)),
    );
    if m.0.iter().all(|v| v.is_finite()) {
        m
    } else {
        IDENTITY
    }
}

/// Radial repeat: the maps of the copies (the original being the first of
/// `count` instances), around a center `radius` px below the box's
/// center, each turned with its place; clockwise.
pub fn radial_maps(b: Bounds, count: u32, radius: f32) -> Vec<Affine> {
    let c = b.center();
    let (ox, oy) = (c.x, c.y + radius);
    (1..count.max(1))
        .map(|k| about(&turn_ccw(-(k as f32) * 360.0 / count as f32), ox, oy))
        .collect()
}

/// Grid repeat: the maps of the copies of a box over `columns` × `rows`
/// places, `gap` px apart (the original at the top left).
pub fn grid_maps(b: Bounds, columns: u32, rows: u32, gap: [f32; 2]) -> Vec<Affine> {
    let (dx, dy) = (b.width() + gap[0], b.height() + gap[1]);
    (0..rows.max(1))
        .flat_map(|r| (0..columns.max(1)).map(move |c| (c, r)))
        .filter(|&(c, r)| c + r > 0)
        .map(|(c, r)| translate(c as f32 * dx, r as f32 * dy))
        .collect()
}

/// Mirror repeat: the map of the reflected copy, beside the box (to its
/// right across a vertical axis, else below it), `gap` px away.
pub fn mirror_map(b: Bounds, vertical: bool, gap: f32) -> Affine {
    if vertical {
        let axis = b.max.x + gap / 2.0;
        Affine([-1.0, 0.0, 2.0 * axis, 0.0, 1.0, 0.0])
    } else {
        let axis = b.max.y + gap / 2.0;
        Affine([1.0, 0.0, 0.0, 0.0, -1.0, 2.0 * axis])
    }
}

/// How a blend's steps are counted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spacing {
    /// As many as a smooth transition of the colors needs.
    Smooth,
    Steps(u32),
    /// A step every so many px.
    Distance(f32),
}

/// Most steps a blend makes.
pub const MAX_STEPS: usize = 1000;

/// Number of shapes a blend puts between `a` and `b`.
pub fn blend_steps(a: &Shape, b: &Shape, spacing: Spacing) -> usize {
    let centers = || {
        let (ba, bb) = (a.path.bounds(), b.path.bounds());
        ba.zip(bb).map_or(0.0, |(x, y)| x.center().dist(y.center()))
    };
    match spacing {
        Spacing::Steps(n) => (n as usize).clamp(1, MAX_STEPS),
        Spacing::Distance(d) => {
            let d = d.max(0.1);
            (((centers() / d).round() as usize).saturating_sub(1)).clamp(1, MAX_STEPS)
        }
        Spacing::Smooth => {
            let diff = |x: &Paint, y: &Paint| match (x, y) {
                (Paint::Color(p), Paint::Color(q)) => (0..3)
                    .map(|i| p[i].abs_diff(q[i]) as usize)
                    .max()
                    .unwrap_or(0),
                _ => 0,
            };
            let colors = diff(&a.fill, &b.fill).max(diff(&a.stroke.paint, &b.stroke.paint));
            if colors > 0 {
                colors.clamp(1, 256)
            } else {
                // The same colors: by the longest distance between the
                // edges of their boxes, a step every 2 px.
                let far = a.path.bounds().zip(b.path.bounds()).map_or(0.0, |(x, y)| {
                    [
                        x.min.x - y.min.x,
                        x.max.x - y.max.x,
                        x.min.y - y.min.y,
                        x.max.y - y.max.y,
                    ]
                    .into_iter()
                    .fold(0.0f32, |m, v| m.max(v.abs()))
                });
                ((far / 2.0).round() as usize).clamp(1, 256)
            }
        }
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix_paint(a: &Paint, b: &Paint, t: f32) -> Paint {
    match (a, b) {
        (Paint::Color(p), Paint::Color(q)) => Paint::Color(std::array::from_fn(|i| {
            lerp(p[i] as f32, q[i] as f32, t).round().clamp(0.0, 255.0) as u8
        })),
        _ if t < 0.5 => a.clone(),
        _ => b.clone(),
    }
}

fn mix_stroke(a: &ShapeStroke, b: &ShapeStroke, t: f32) -> ShapeStroke {
    let near = if t < 0.5 { a } else { b };
    ShapeStroke {
        paint: mix_paint(&a.paint, &b.paint, t),
        width: lerp(a.width, b.width, t),
        dash: match (a.dash, b.dash) {
            (Some(x), Some(y)) => Some([lerp(x[0], y[0], t), lerp(x[1], y[1], t)]),
            _ => near.dash,
        },
        ..near.clone()
    }
}

/// Two live shapes of the same kind, in between.
fn mix_live(a: &Live, b: &Live, t: f32) -> Option<Live> {
    if a.kind != b.kind || (a.kind == ShapeKind::Polygon && a.sides != b.sides) {
        return None;
    }
    let p = |x: crate::vector::Pt, y: crate::vector::Pt| x.lerp(y, t);
    Some(Live {
        kind: a.kind,
        rect: Bounds {
            min: p(a.rect.min, b.rect.min),
            max: p(a.rect.max, b.rect.max),
        },
        radii: std::array::from_fn(|i| lerp(a.radii[i], b.radii[i], t)),
        sides: a.sides,
        star: lerp(a.star, b.star, t),
        weight: lerp(a.weight, b.weight, t),
        arrows: if t < 0.5 { a.arrows } else { b.arrows },
    })
}

/// A component with its anchors in the other direction.
fn reversed(s: &SubPath) -> SubPath {
    let mut r = s.clone();
    super::path_edit::reverse(&mut r);
    r
}

/// Signed area of a component's outline (its sign: its direction).
fn signed_area(s: &SubPath) -> f64 {
    super::fitting::signed_area(&s.flatten(0.5))
}

/// The same outline with `n` anchors (at least): the segments cut in
/// equal parts, as many cuts each as its share of the length (in one
/// pass).
fn with_anchors(s: &SubPath, n: usize) -> SubPath {
    let len = s.anchors.len();
    if len == 0 || len >= n {
        return s.clone();
    }
    let count = s.segment_count();
    if count == 0 {
        // A single point: repeated.
        return SubPath {
            anchors: vec![s.anchors[0]; n],
            ..s.clone()
        };
    }
    let extra = n - len;
    let size = |i: usize| {
        let [p0, c1, c2, p3] = s.segment(i);
        (p0.dist(c1) + c1.dist(c2) + c2.dist(p3)) as f64
    };
    let sizes: Vec<f64> = (0..count).map(size).collect();
    let total: f64 = sizes.iter().sum();
    let share = |i: usize| {
        if total > 0.0 {
            extra as f64 * sizes[i] / total
        } else {
            extra as f64 / count as f64
        }
    };
    let mut cuts: Vec<usize> = (0..count).map(|i| share(i).floor() as usize).collect();
    // The cuts left to the largest remainders.
    let left = extra.saturating_sub(cuts.iter().sum());
    if left > 0 {
        let mut order: Vec<usize> = (0..count).collect();
        let rest = |i: usize| share(i) - share(i).floor();
        order.sort_by(|&x, &y| rest(y).total_cmp(&rest(x)).then(x.cmp(&y)));
        for &i in order.iter().cycle().take(left) {
            cuts[i] += 1;
        }
    }
    let mut anchors: Vec<Anchor> = Vec::with_capacity(n);
    anchors.extend_from_slice(&s.anchors);
    // Rebuilt: each anchor, then the anchors cut into its next segment.
    let mut out: Vec<Anchor> = Vec::with_capacity(n);
    for i in 0..len {
        let mut a = anchors[i];
        if i < count && cuts[i] > 0 {
            let next = (i + 1) % len;
            let parts = cuts[i] + 1;
            let mut rest = s.segment(i);
            let straight = rest[1] == rest[0] && rest[2] == rest[3];
            for j in 0..cuts[i] {
                let (l, r) = split_cubic(rest, 1.0 / (parts - j) as f32);
                a.after = l[1];
                out.push(a);
                a = Anchor {
                    p: l[3],
                    before: l[2],
                    after: r[1],
                    smooth: !straight,
                };
                rest = r;
            }
            a.after = rest[1];
            out.push(a);
            if next == 0 {
                out[0].before = rest[2];
            } else {
                anchors[next].before = rest[2];
            }
        } else {
            out.push(a);
        }
    }
    SubPath {
        anchors: out,
        ..s.clone()
    }
}

/// Anchors compared all to all below this; beyond, by a sample.
const EXACT_MATCH: usize = 256;

/// Components `a` and `b` with as many anchors, the same direction and
/// their first anchors in the same place, ready to be mixed.
fn matched(a: &SubPath, b: &SubPath) -> (SubPath, SubPath) {
    let n = a.anchors.len().max(b.anchors.len());
    let (a, mut b) = (with_anchors(a, n), with_anchors(b, n));
    if a.anchors.len() != b.anchors.len() || n == 0 {
        return (a, b);
    }
    if a.closed && b.closed {
        if signed_area(&a).signum() * signed_area(&b).signum() < 0.0 {
            b = reversed(&b);
        }
        let center = |s: &SubPath| s.bounds().map_or(pt(0.0, 0.0), |x| x.center());
        let (ca, cb) = (center(&a), center(&b));
        // The rotation of `b` whose anchors fall nearest `a`'s (on a
        // sample of them for large outlines).
        let step = n.div_ceil(EXACT_MATCH).max(1);
        let cost = |k: usize| -> f32 {
            (0..n)
                .step_by(step)
                .map(|i| {
                    let d = (a.anchors[i].p - ca) - (b.anchors[(i + k) % n].p - cb);
                    d.dot(d)
                })
                .sum()
        };
        let best = (0..n)
            .min_by(|&x, &y| cost(x).total_cmp(&cost(y)))
            .unwrap_or(0);
        b.anchors.rotate_left(best);
    } else {
        let (a0, a1) = (a.anchors[0].p, a.anchors[n - 1].p);
        let (b0, b1) = (b.anchors[0].p, b.anchors[n - 1].p);
        if a0.dist(b1) + a1.dist(b0) < a0.dist(b0) + a1.dist(b1) {
            b = reversed(&b);
        }
    }
    (a, b)
}

/// A component reduced to a point, `n` anchors at `at`.
fn point_like(n: usize, at: crate::vector::Pt, closed: bool) -> SubPath {
    SubPath::new(vec![Anchor::corner(at); n.max(1)], closed)
}

/// Paths `a` and `b` made alike: as many components, each with as many
/// anchors as its counterpart (a missing one grows from the other path's
/// center).
fn matched_paths(a: &Path, b: &Path) -> Vec<(SubPath, SubPath)> {
    let n = a.subpaths.len().max(b.subpaths.len());
    let center = |p: &Path| p.bounds().map_or(pt(0.0, 0.0), |x| x.center());
    (0..n)
        .map(|i| match (a.subpaths.get(i), b.subpaths.get(i)) {
            (Some(x), Some(y)) => matched(x, y),
            (Some(x), None) => (x.clone(), point_like(x.anchors.len(), center(b), x.closed)),
            (None, Some(y)) => (point_like(y.anchors.len(), center(a), y.closed), y.clone()),
            (None, None) => unreachable!("within both"),
        })
        .collect()
}

/// The `steps` shapes between `a` and `b` (neither included), evenly
/// spaced: outlines, fills and strokes in between.
pub fn blend(a: &Shape, b: &Shape, steps: usize) -> Vec<Shape> {
    let pairs = matched_paths(&a.path, &b.path);
    let steps = steps.min(MAX_STEPS);
    (1..=steps)
        .map(|k| {
            let t = k as f32 / (steps + 1) as f32;
            let live = a.live.zip(b.live).and_then(|(x, y)| mix_live(&x, &y, t));
            let path = match live {
                Some(l) => l.path(),
                None => Path {
                    subpaths: pairs
                        .iter()
                        .map(|(x, y)| SubPath {
                            anchors: x
                                .anchors
                                .iter()
                                .zip(&y.anchors)
                                .map(|(p, q)| Anchor {
                                    p: p.p.lerp(q.p, t),
                                    before: p.before.lerp(q.before, t),
                                    after: p.after.lerp(q.after, t),
                                    smooth: p.smooth && q.smooth,
                                })
                                .collect(),
                            closed: if t < 0.5 { x.closed } else { y.closed },
                            op: if t < 0.5 { x.op } else { y.op },
                        })
                        .collect(),
                },
            };
            Shape {
                path,
                fill: mix_paint(&a.fill, &b.fill, t),
                stroke: mix_stroke(&a.stroke, &b.stroke, t),
                live,
            }
        })
        .collect()
}

/// A shape through `m`, its stroke scaled with it or not.
pub fn mapped(shape: &Shape, m: &Affine, strokes: bool) -> Shape {
    let mut s = shape.clone();
    let width = s.stroke.width;
    s.transform(m);
    if !strokes {
        s.stroke.width = width;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::Pt;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Shape {
        Shape::live(
            Live::new(ShapeKind::Rectangle, Bounds::of(pt(x0, y0), pt(x1, y1))),
            Paint::Color([255, 0, 0]),
            ShapeStroke::default(),
        )
    }

    fn near(a: Pt, b: Pt) -> bool {
        a.dist(b) < 1e-3
    }

    fn map(m: &Affine, p: Pt) -> Pt {
        p.map(m)
    }

    #[test]
    fn transform_each_works_about_each_own_center() {
        let e = Each {
            scale: [200.0, 50.0],
            ..Default::default()
        };
        // Two boxes: each scaled about its own center.
        for b in [
            Bounds::of(pt(0.0, 0.0), pt(10.0, 10.0)),
            Bounds::of(pt(100.0, 40.0), pt(120.0, 60.0)),
        ] {
            let m = each_map(b, &e, [1.0; 5]);
            let c = b.center();
            assert!(near(map(&m, c), c));
            assert!(near(
                map(&m, b.min),
                pt(c.x - b.width(), c.y - b.height() / 4.0)
            ));
        }
        // From the top left corner, turned 90° counterclockwise, moved.
        let e = Each {
            angle: 90.0,
            moved: [5.0, 7.0],
            reference: [0, 0],
            ..Default::default()
        };
        let b = Bounds::of(pt(10.0, 10.0), pt(30.0, 20.0));
        let m = each_map(b, &e, [1.0; 5]);
        assert!(near(map(&m, pt(10.0, 10.0)), pt(15.0, 17.0)));
        // The right edge goes up.
        assert!(near(map(&m, pt(30.0, 10.0)), pt(15.0, -3.0)));
        // Reflect Y: left and right swapped about the center.
        let e = Each {
            reflect: [false, true],
            ..Default::default()
        };
        let m = each_map(b, &e, [1.0; 5]);
        assert!(near(map(&m, pt(10.0, 10.0)), pt(30.0, 10.0)));
        // Random: part of each value.
        let e = Each {
            moved: [10.0, 0.0],
            random: true,
            ..Default::default()
        };
        let m = each_map(b, &e, [0.5; 5]);
        assert!(near(map(&m, pt(10.0, 10.0)), pt(15.0, 10.0)));
        // Not finite: left as it is.
        let e = Each {
            scale: [f32::NAN, 100.0],
            ..Default::default()
        };
        assert_eq!(each_map(b, &e, [1.0; 5]), IDENTITY);
    }

    #[test]
    fn a_shape_mapped_keeps_its_stroke_unless_asked() {
        let mut s = rect(0.0, 0.0, 10.0, 10.0);
        s.stroke.width = 4.0;
        let m = Affine([2.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
        assert_eq!(mapped(&s, &m, false).stroke.width, 4.0);
        assert_eq!(mapped(&s, &m, true).stroke.width, 8.0);
    }

    #[test]
    fn radial_instances_go_around_the_center() {
        let b = Bounds::of(pt(-5.0, -5.0), pt(5.0, 5.0));
        let maps = radial_maps(b, 4, 50.0);
        assert_eq!(maps.len(), 3);
        // The center 50 px below: the copies at the right, bottom, left.
        let c = pt(0.0, 0.0);
        assert!(
            near(map(&maps[0], c), pt(50.0, 50.0)),
            "{:?}",
            map(&maps[0], c)
        );
        assert!(near(map(&maps[1], c), pt(0.0, 100.0)));
        assert!(near(map(&maps[2], c), pt(-50.0, 50.0)));
        // Each turned with its place: the top of the first faces right.
        assert!(near(map(&maps[0], pt(0.0, -5.0)), pt(55.0, 50.0)));
        assert!(radial_maps(b, 1, 50.0).is_empty());
        assert!(radial_maps(b, 0, 50.0).is_empty());
    }

    #[test]
    fn grid_and_mirror_copies() {
        let b = Bounds::of(pt(0.0, 0.0), pt(10.0, 20.0));
        let maps = grid_maps(b, 3, 2, [5.0, 1.0]);
        assert_eq!(maps.len(), 5);
        assert!(near(map(&maps[0], b.min), pt(15.0, 0.0)));
        assert!(near(map(&maps[4], b.min), pt(30.0, 21.0)));
        assert!(grid_maps(b, 1, 1, [0.0; 2]).is_empty());
        let m = mirror_map(b, true, 4.0);
        assert!(near(map(&m, pt(10.0, 0.0)), pt(14.0, 0.0)));
        assert!(near(map(&m, pt(0.0, 5.0)), pt(24.0, 5.0)));
        let m = mirror_map(b, false, 0.0);
        assert!(near(map(&m, pt(0.0, 0.0)), pt(0.0, 40.0)));
    }

    #[test]
    fn blend_steps_mix_outlines_and_colors() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        let mut b = rect(100.0, 0.0, 130.0, 20.0);
        b.fill = Paint::Color([0, 0, 255]);
        b.stroke.width = 5.0;
        let mid = blend(&a, &b, 3);
        assert_eq!(mid.len(), 3);
        // Live rectangles stay live, halfway in the middle.
        let half = &mid[1];
        let r = half.live.unwrap().rect;
        assert!(
            near(r.min, pt(50.0, 0.0)) && near(r.max, pt(70.0, 15.0)),
            "{r:?}"
        );
        assert_eq!(half.fill, Paint::Color([128, 0, 128]));
        assert_eq!(half.stroke.width, 3.0);
        // A quarter of the way.
        assert!(near(mid[0].path.bounds().unwrap().min, pt(25.0, 0.0)));

        // Different anchor counts: a triangle to a square (as paths).
        let tri = Shape {
            path: Path {
                subpaths: vec![SubPath::polygon([
                    pt(0.0, 10.0),
                    pt(5.0, 0.0),
                    pt(10.0, 10.0),
                ])],
            },
            live: None,
            ..a.clone()
        };
        let mut sq = a.clone();
        sq.live = None;
        sq.path.translate(pt(100.0, 0.0));
        let mid = blend(&tri, &sq, 1);
        assert_eq!(mid[0].path.subpaths[0].anchors.len(), 4);
        let bb = mid[0].path.bounds().unwrap();
        assert!(bb.center().x > 50.0 && bb.center().x < 60.0, "{bb:?}");
        // A square and its counterpart drawn the other way round: no twist.
        let rev = Shape {
            path: Path {
                subpaths: vec![reversed(&sq.path.subpaths[0])],
            },
            ..sq.clone()
        };
        let mid = blend(&a, &rev, 1);
        let s = &mid[0].path.subpaths[0];
        assert!(signed_area(s).abs() > 99.0, "{}", signed_area(s));

        // Steps by spacing.
        assert_eq!(blend_steps(&a, &b, Spacing::Steps(7)), 7);
        assert_eq!(blend_steps(&a, &b, Spacing::Steps(0)), 1);
        let d = a
            .path
            .bounds()
            .unwrap()
            .center()
            .dist(b.path.bounds().unwrap().center());
        assert_eq!(blend_steps(&a, &b, Spacing::Distance(d / 10.0)), 9);
        assert_eq!(blend_steps(&a, &b, Spacing::Smooth), 255);
        let same = rect(40.0, 0.0, 50.0, 10.0);
        assert_eq!(blend_steps(&a, &same, Spacing::Smooth), 20);
    }

    #[test]
    fn blends_of_degenerate_shapes_stay_finite() {
        let empty = Shape {
            path: Path::default(),
            live: None,
            ..rect(0.0, 0.0, 1.0, 1.0)
        };
        let dot = Shape {
            path: Path {
                subpaths: vec![SubPath::new(vec![Anchor::corner(pt(3.0, 3.0))], false)],
            },
            ..empty.clone()
        };
        let a = rect(0.0, 0.0, 10.0, 10.0);
        for (x, y) in [(&empty, &a), (&a, &empty), (&dot, &a), (&empty, &empty)] {
            for s in blend(x, y, 4) {
                for sub in &s.path.subpaths {
                    assert!(
                        sub.anchors
                            .iter()
                            .all(|q| q.p.x.is_finite() && q.p.y.is_finite())
                    );
                }
            }
            let _ = blend_steps(x, y, Spacing::Smooth);
            let _ = blend_steps(x, y, Spacing::Distance(0.0));
        }
        assert_eq!(blend(&a, &a, 3000).len(), MAX_STEPS);
    }

    /// A closed outline of `n` anchors, round and a little wavy.
    fn wavy(n: usize) -> SubPath {
        SubPath::polygon((0..n).map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            let r = 200.0 + (i % 5) as f32;
            pt(300.0 + r * a.cos(), 300.0 + r * a.sin())
        }))
    }

    /// Seconds `f` takes (the best of three).
    fn timed(f: impl Fn()) -> f64 {
        (0..3)
            .map(|_| {
                let t = std::time::Instant::now();
                f();
                t.elapsed().as_secs_f64()
            })
            .fold(f64::MAX, f64::min)
    }

    #[test]
    fn matching_outlines_grows_linearly() {
        // Anchors added in one pass, along the outline: the same outline.
        let square = SubPath::polygon([pt(0.0, 0.0), pt(30.0, 0.0), pt(30.0, 10.0), pt(0.0, 10.0)]);
        let more = with_anchors(&square, 12);
        assert_eq!(more.anchors.len(), 12);
        assert!(more.anchors.iter().all(|a| {
            let on_x = (a.p.y == 0.0 || a.p.y == 10.0) && (0.0..=30.0).contains(&a.p.x);
            let on_y = (a.p.x == 0.0 || a.p.x == 30.0) && (0.0..=10.0).contains(&a.p.y);
            on_x || on_y
        }));
        // The long sides get more of them.
        let top = more.anchors.iter().filter(|a| a.p.y == 0.0).count();
        assert!(top >= 5, "{top}");
        // A rectangle blended with a large outline: linear, not quadratic
        // (geom M1, code M1: 16k anchors took 3.3 s).
        let blend_with = |n: usize| {
            let big = Shape {
                path: Path {
                    subpaths: vec![wavy(n)],
                },
                live: None,
                ..rect(0.0, 0.0, 1.0, 1.0)
            };
            let small = rect(10.0, 10.0, 50.0, 30.0);
            move || {
                let steps = blend(&small, &big, 1);
                assert_eq!(steps[0].path.subpaths[0].anchors.len(), n);
            }
        };
        let (small, large) = (timed(blend_with(2000)), timed(blend_with(20_000)));
        assert!(large < small * 40.0 + 0.05, "{small} s, then {large} s");
    }
}
