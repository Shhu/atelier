//! Type on a path: the text's line laid along a path (the glyphs placed by
//! their middle, turned or slanted by the effect, the line raised or
//! lowered to the path by the alignment), between a start and an end on
//! it; flipped, on the other side and the other way.

use super::{Layout, TextAlign, TextData};
use crate::vector::{Bounds, Pt, SubPath, pt};

/// How the glyphs follow the path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PathEffect {
    /// Turned with the path.
    #[default]
    Rainbow,
    /// Upright, slanted to follow it.
    Skew,
    /// Horizontal edges kept horizontal, vertical ones across the path.
    Ribbon,
    /// Upright, each on the path like a step.
    StairStep,
    /// Upright toward the path's center.
    Gravity,
}

impl PathEffect {
    pub const ALL: [PathEffect; 5] = [
        PathEffect::Rainbow,
        PathEffect::Skew,
        PathEffect::Ribbon,
        PathEffect::StairStep,
        PathEffect::Gravity,
    ];
}

/// What part of the line lies on the path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PathAlign {
    #[default]
    Baseline,
    Ascender,
    Descender,
    Center,
}

impl PathAlign {
    pub const ALL: [PathAlign; 4] = [
        PathAlign::Baseline,
        PathAlign::Ascender,
        PathAlign::Descender,
        PathAlign::Center,
    ];
}

/// The path a text lies on, in the text's coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPath {
    pub path: SubPath,
    /// Where the text may lie along it: fractions (0..1) of its length,
    /// in its own direction.
    pub start: f32,
    pub end: f32,
    /// On the other side, the other way.
    pub flip: bool,
    pub effect: PathEffect,
    pub align: PathAlign,
}

impl TextPath {
    pub fn new(path: SubPath) -> TextPath {
        TextPath {
            path,
            start: 0.0,
            end: 1.0,
            flip: false,
            effect: PathEffect::Rainbow,
            align: PathAlign::Baseline,
        }
    }

    /// Valid values (damaged files).
    pub fn sanitize(&mut self) {
        let unit = |v: f32, d: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { d };
        self.start = unit(self.start, 0.0);
        self.end = unit(self.end, 1.0);
        if self.end < self.start {
            std::mem::swap(&mut self.start, &mut self.end);
        }
        for a in &mut self.path.anchors {
            for p in [&mut a.p, &mut a.before, &mut a.after] {
                if !(p.x.is_finite() && p.y.is_finite()) {
                    *p = pt(0.0, 0.0);
                }
            }
        }
    }

    /// Flipped: the same span seen from the other end.
    pub fn flipped(&self) -> TextPath {
        TextPath {
            flip: !self.flip,
            ..self.clone()
        }
    }
}

/// Flattening tolerance of the path (text units).
const TOLERANCE: f32 = 0.05;

/// A glyph's place: its point on the path and the directions its own x
/// and y (down) go.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub origin: Pt,
    pub ex: Pt,
    pub ey: Pt,
}

/// A path ready to place a laid out text on: flattened, measured.
#[derive(Clone, Debug)]
pub struct Placer {
    points: Vec<Pt>,
    /// Length along the path to each point.
    lengths: Vec<f32>,
    /// Direction of the path at each point (between its pieces').
    tangents: Vec<Pt>,
    total: f32,
    closed: bool,
    /// Where the text's x = 0 lies along the path.
    origin: f32,
    /// Span the glyphs show in.
    lo: f32,
    hi: f32,
    effect: PathEffect,
    /// Added to the text's y: the alignment.
    shift: f32,
    center: Pt,
}

impl Placer {
    /// For `data` laid out as `layout`; `None` if it isn't on a path, or
    /// the path has no length.
    pub fn of(data: &TextData, layout: &Layout) -> Option<Placer> {
        let tp = data.path.as_ref()?;
        let (ascent, descent) = layout.lines.first().map_or_else(
            || {
                let size = data.style_at(0).size;
                (size * 0.8, size * 0.2)
            },
            |l| (-l.top, l.bottom),
        );
        let align = data.paragraphs.first().map_or(TextAlign::Left, |p| p.align);
        Placer::new(tp, align, ascent, descent)
    }

    pub fn new(tp: &TextPath, align: TextAlign, ascent: f32, descent: f32) -> Option<Placer> {
        let mut points = tp.path.flatten(TOLERANCE);
        if points.len() < 2 {
            return None;
        }
        let closed = tp.path.closed;
        if closed {
            points.push(points[0]);
        }
        let (mut start, mut end) = (tp.start, tp.end);
        if tp.flip {
            points.reverse();
            (start, end) = (1.0 - end, 1.0 - start);
        }
        let mut lengths = Vec::with_capacity(points.len());
        let mut s = 0.0f32;
        lengths.push(0.0);
        for w in points.windows(2) {
            s += w[0].dist(w[1]);
            lengths.push(s);
        }
        if !(s.is_finite() && s > 1e-3) {
            return None;
        }
        let (lo, hi) = (start * s, end * s);
        let origin = match align {
            TextAlign::Left | TextAlign::Justify => lo,
            TextAlign::Center => (lo + hi) / 2.0,
            TextAlign::Right => hi,
        };
        let shift = match tp.align {
            PathAlign::Baseline => 0.0,
            PathAlign::Ascender => ascent,
            PathAlign::Descender => -descent,
            PathAlign::Center => (ascent - descent) / 2.0,
        };
        let n = points.len();
        let piece = |i: usize| {
            let d = points[i + 1] - points[i];
            let l = d.len();
            (l > 1e-9).then(|| d * (1.0 / l))
        };
        let pieces: Vec<Option<Pt>> = (0..n - 1).map(piece).collect();
        let tangents: Vec<Pt> = (0..n)
            .map(|i| {
                let before = if i > 0 {
                    pieces[i - 1]
                } else if closed {
                    pieces[n - 2]
                } else {
                    None
                };
                let after = if i < n - 1 {
                    pieces[i]
                } else if closed {
                    pieces[0]
                } else {
                    None
                };
                let d = match (before, after) {
                    (Some(a), Some(b)) => a + b,
                    (Some(a), None) | (None, Some(a)) => a,
                    (None, None) => pt(0.0, 0.0),
                };
                let l = d.len();
                if l > 1e-6 {
                    d * (1.0 / l)
                } else {
                    pt(0.0, 0.0)
                }
            })
            .collect();
        let bounds = points
            .iter()
            .fold(Bounds::of(points[0], points[0]), |b, p| b.add(*p));
        Some(Placer {
            points,
            lengths,
            tangents,
            total: s,
            closed,
            origin,
            lo,
            hi,
            effect: tp.effect,
            shift,
            center: bounds.center(),
        })
    }

    pub fn length(&self) -> f32 {
        self.total
    }

    /// Where the text may lie along the path: start and end.
    pub fn span(&self) -> (f32, f32) {
        (self.lo, self.hi)
    }

    /// Point and direction (unit) at `s` along the path: around again on a
    /// closed one, straight on past the ends of an open one.
    pub fn at(&self, s: f32) -> (Pt, Pt) {
        let s = if self.closed {
            s.rem_euclid(self.total)
        } else {
            s
        };
        let n = self.points.len();
        let i = self.lengths.partition_point(|&l| l <= s).clamp(1, n - 1);
        let (a, b) = (self.points[i - 1], self.points[i]);
        let d = b - a;
        let len = d.len();
        let dir = if len > 1e-9 {
            d * (1.0 / len)
        } else {
            self.direction_near(i)
        };
        let t = s - self.lengths[i - 1];
        // Turning smoothly from one piece to the next.
        let k = if len > 1e-9 {
            (t / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (u, v) = (self.tangents[i - 1], self.tangents[i]);
        let blend = u * (1.0 - k) + v * k;
        let smooth = if u.len() > 0.5 && v.len() > 0.5 && blend.len() > 0.5 {
            blend * (1.0 / blend.len())
        } else {
            dir
        };
        (a + dir * t, smooth)
    }

    /// A direction near point `i` when its piece has no length.
    fn direction_near(&self, i: usize) -> Pt {
        let ahead = self.points[i..]
            .iter()
            .find(|p| p.dist(self.points[i - 1]) > 1e-9);
        let behind = self.points[..i]
            .iter()
            .rev()
            .find(|p| p.dist(self.points[i]) > 1e-9);
        let d = match (ahead, behind) {
            (Some(p), _) => *p - self.points[i - 1],
            (None, Some(p)) => self.points[i] - *p,
            _ => pt(1.0, 0.0),
        };
        d * (1.0 / d.len().max(1e-9))
    }

    /// Whether a glyph whose middle is at `x` (text units) shows: within
    /// the span (anywhere around a closed path whose span is all of it).
    pub fn shows(&self, x: f32) -> bool {
        let s = self.origin + x;
        let whole = self.closed && self.hi - self.lo >= self.total - 1e-3;
        whole || (s >= self.lo - 1e-3 && s <= self.hi + 1e-3)
    }

    /// Where a glyph whose middle is at `x` goes, by the effect.
    pub fn frame(&self, x: f32) -> Frame {
        let (p, t) = self.at(self.origin + x);
        let normal = pt(-t.y, t.x);
        // Which way along x the path goes.
        let sign = if t.x >= 0.0 { 1.0 } else { -1.0 };
        let (ex, ey) = match self.effect {
            PathEffect::Rainbow => (t, normal),
            // Verticals stay vertical, the base follows the path (seen
            // edge on where the path goes straight down).
            PathEffect::Skew => (t, pt(0.0, sign)),
            // Horizontals stay horizontal, verticals go across the path.
            PathEffect::Ribbon => (pt(t.x, 0.0), normal),
            PathEffect::StairStep => (pt(1.0, 0.0), pt(0.0, 1.0)),
            // Its foot toward the path's center (on the side of the
            // path's own "down").
            PathEffect::Gravity => {
                let to_center = self.center - p;
                let l = to_center.len();
                let mut ey = if l > 1e-6 {
                    to_center * (1.0 / l)
                } else {
                    normal
                };
                if ey.dot(normal) < 0.0 {
                    ey = -ey;
                }
                let mut ex = pt(ey.y, -ey.x);
                if ex.dot(t) < 0.0 {
                    ex = -ex;
                }
                (ex, ey)
            }
        };
        Frame { origin: p, ex, ey }
    }

    /// A glyph's point: (`x`, `y`) of the text, the glyph's middle at `mid`.
    pub fn glyph_point(&self, f: &Frame, mid: f32, x: f32, y: f32) -> Pt {
        f.origin + f.ex * (x - mid) + f.ey * (y + self.shift)
    }

    /// Any point of the text's line (caret, selection, underlines): along
    /// the path by its x, off it by its y.
    pub fn warp(&self, x: f32, y: f32) -> Pt {
        let (p, t) = self.at(self.origin + x);
        p + pt(-t.y, t.x) * (y + self.shift)
    }

    /// The text's (x, y) of a point near the path (the inverse of
    /// [`Self::warp`]).
    pub fn unwarp(&self, q: Pt) -> (f32, f32) {
        let mut best = (f32::MAX, 0.0f32, 0.0f32);
        for (i, w) in self.points.windows(2).enumerate() {
            let d = w[1] - w[0];
            let l2 = d.dot(d);
            let t = if l2 > 0.0 {
                ((q - w[0]).dot(d) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let foot = w[0] + d * t;
            let dist = q.dist(foot);
            if dist < best.0 {
                let cross = d.x * (q.y - w[0].y) - d.y * (q.x - w[0].x);
                let side = if cross >= 0.0 { dist } else { -dist };
                best = (dist, self.lengths[i] + t * l2.sqrt(), side);
            }
        }
        (best.1 - self.origin, best.2 - self.shift)
    }

    /// Points of the start, the middle and the end of the span.
    pub fn brackets(&self) -> [(Pt, Pt); 3] {
        [
            self.at(self.lo),
            self.at((self.lo + self.hi) / 2.0),
            self.at(self.hi),
        ]
    }

    /// Length along the path of the point nearest `q`, and its distance
    /// (positive on the right of the path's way, on screen).
    pub fn nearest(&self, q: Pt) -> (f32, f32) {
        let (x, y) = self.unwarp(q);
        (x + self.origin, y + self.shift)
    }

    /// The flattened path, as laid (for drawing it).
    pub fn points(&self) -> &[Pt] {
        &self.points
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::Anchor;

    fn line(a: Pt, b: Pt) -> SubPath {
        SubPath::new(vec![Anchor::corner(a), Anchor::corner(b)], false)
    }

    fn circle(c: Pt, r: f32) -> SubPath {
        crate::vector::shape::ellipse(Bounds::of(c - pt(r, r), c + pt(r, r)))
    }

    #[test]
    fn a_straight_path_places_the_text_along_it() {
        // Down the page: text going down, its "down" to the left.
        let tp = TextPath::new(line(pt(0.0, 0.0), pt(0.0, 100.0)));
        let p = Placer::new(&tp, TextAlign::Left, 8.0, 2.0).unwrap();
        assert!((p.length() - 100.0).abs() < 1e-3);
        let q = p.warp(30.0, 5.0);
        assert!(
            (q.x + 5.0).abs() < 1e-3 && (q.y - 30.0).abs() < 1e-3,
            "{q:?}"
        );
        let (x, y) = p.unwarp(q);
        assert!((x - 30.0).abs() < 1e-3 && (y - 5.0).abs() < 1e-3);
        assert!(p.shows(50.0) && !p.shows(120.0) && !p.shows(-1.0));
        // Flipped: from the other end, on the other side.
        let f = Placer::new(&tp.flipped(), TextAlign::Left, 8.0, 2.0).unwrap();
        let q = f.warp(30.0, 5.0);
        assert!(
            (q.x - 5.0).abs() < 1e-3 && (q.y - 70.0).abs() < 1e-3,
            "{q:?}"
        );
        // Centered between the start and the end.
        let span = TextPath {
            start: 0.2,
            end: 0.6,
            ..tp.clone()
        };
        let c = Placer::new(&span, TextAlign::Center, 8.0, 2.0).unwrap();
        assert!((c.warp(0.0, 0.0).y - 40.0).abs() < 1e-3);
        assert!(c.shows(19.0) && !c.shows(21.0));
        let r = Placer::new(&span, TextAlign::Right, 8.0, 2.0).unwrap();
        assert!((r.warp(0.0, 0.0).y - 60.0).abs() < 1e-3);
    }

    #[test]
    fn alignment_raises_or_lowers_the_line() {
        let base = TextPath::new(line(pt(0.0, 50.0), pt(100.0, 50.0)));
        let y = |align| {
            let tp = TextPath {
                align,
                ..base.clone()
            };
            Placer::new(&tp, TextAlign::Left, 8.0, 2.0)
                .unwrap()
                .warp(10.0, 0.0)
                .y
        };
        assert_eq!(y(PathAlign::Baseline), 50.0);
        // The ascender on the path: the baseline 8 below.
        assert_eq!(y(PathAlign::Ascender), 58.0);
        assert_eq!(y(PathAlign::Descender), 48.0);
        assert_eq!(y(PathAlign::Center), 53.0);
    }

    #[test]
    fn effects_turn_or_keep_the_glyphs_upright() {
        // On top of a circle, going clockwise: a quarter further, at the
        // right, the path goes down.
        let tp = TextPath::new(circle(pt(0.0, 0.0), 100.0));
        let p = Placer::new(&tp, TextAlign::Left, 8.0, 2.0).unwrap();
        let quarter = p.length() / 4.0;
        let frame = |effect| {
            let tp = TextPath {
                effect,
                ..tp.clone()
            };
            Placer::new(&tp, TextAlign::Left, 8.0, 2.0)
                .unwrap()
                .frame(quarter)
        };
        let near = |a: Pt, b: Pt| a.dist(b) < 0.02;
        let r = frame(PathEffect::Rainbow);
        assert!(near(r.origin, pt(100.0, 0.0)), "{:?}", r.origin);
        assert!(
            near(r.ex, pt(0.0, 1.0)) && near(r.ey, pt(-1.0, 0.0)),
            "{r:?}"
        );
        let s = frame(PathEffect::StairStep);
        assert!(near(s.ex, pt(1.0, 0.0)) && near(s.ey, pt(0.0, 1.0)));
        let g = frame(PathEffect::Gravity);
        assert!(near(g.ey, pt(-1.0, 0.0)), "{:?}", g.ey);
        // Half way to the right: skewed, upright.
        let k = {
            let tp = TextPath {
                effect: PathEffect::Skew,
                ..tp.clone()
            };
            Placer::new(&tp, TextAlign::Left, 8.0, 2.0)
                .unwrap()
                .frame(quarter / 2.0)
        };
        assert!(near(k.ey, pt(0.0, 1.0)));
        assert!(near(k.ex, pt(0.707, 0.707)), "{:?}", k.ex);
        let rib = frame(PathEffect::Ribbon);
        assert!(rib.ex.y.abs() < 1e-6 && near(rib.ey, pt(-1.0, 0.0)));
        // A closed path: around again, everything shows.
        assert!(p.shows(p.length() * 1.5));
        let (a, _) = p.at(p.length() + 10.0);
        assert!(a.dist(p.at(10.0).0) < 1e-2);
    }

    #[test]
    fn degenerate_paths_place_nothing() {
        for sub in [
            SubPath::default(),
            SubPath::new(vec![Anchor::corner(pt(3.0, 3.0))], false),
            line(pt(3.0, 3.0), pt(3.0, 3.0)),
        ] {
            assert!(Placer::new(&TextPath::new(sub), TextAlign::Left, 8.0, 2.0).is_none());
        }
        // Repeated points: still a direction.
        let sub = SubPath::new(
            vec![
                Anchor::corner(pt(0.0, 0.0)),
                Anchor::corner(pt(0.0, 0.0)),
                Anchor::corner(pt(10.0, 0.0)),
            ],
            false,
        );
        let p = Placer::new(&TextPath::new(sub), TextAlign::Left, 8.0, 2.0).unwrap();
        let (_, d) = p.at(0.0);
        assert!(d.x.is_finite() && (d.len() - 1.0).abs() < 1e-3);
        let mut odd = TextPath::new(line(pt(0.0, f32::NAN), pt(1e30, 5.0)));
        (odd.start, odd.end) = (f32::NAN, -3.0);
        odd.sanitize();
        assert!(odd.start <= odd.end && odd.end <= 1.0);
        let _ = Placer::new(&odd, TextAlign::Center, 8.0, 2.0);
    }
}
