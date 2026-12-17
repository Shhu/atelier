//! Image Trace: a picture turned into filled paths, one per color. Its
//! colors are reduced (black and white by a threshold, or a k-means seeded
//! by a median cut: deterministic), regions smaller than the noise merged
//! into their surroundings, each color's regions outlined (marching
//! squares, see [`super::trace`]) and fitted with cubic curves between the
//! corners found on the outlines (least squares, after Schneider). Off the
//! UI thread: it reports its progress and can be cancelled.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use image::{GrayImage, RgbaImage, imageops};
use rayon::prelude::*;

use super::geom::{Anchor, Cubic, Path, PathOp, Pt, SubPath, cubic_at, pt};
use super::raster::fill_coverage;
use super::trace::contours;
use crate::document::PixelRect;

/// Pixels traced at most: a larger image is reduced first.
pub const MAX_PIXELS: u64 = 4_000_000;
/// Most colors (or grays) a tracing may have.
pub const MAX_COLORS: u32 = 64;
/// Largest noise, in pixels.
pub const MAX_NOISE: u32 = 100;
/// No color: transparent, or white ignored.
const EMPTY: u16 = u16::MAX;
/// Pixels the colors are chosen from, at most.
const SAMPLE: usize = 120_000;

/// What the colors become.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Mode {
    Color,
    Grayscale,
    #[default]
    BlackWhite,
}

/// How the colors' paths meet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Method {
    /// Side by side, cut out of each other.
    #[default]
    Abutting,
    /// Stacked, each one under those above it: no gap between them.
    Overlapping,
}

/// The settings of a tracing, as the Image Trace panel shows them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    /// Colors (Color mode) or grays (Grayscale), 2 to [`MAX_COLORS`].
    pub colors: u32,
    /// Black and White: what is darker is black (0–255).
    pub threshold: u8,
    /// How closely the paths follow the pixels (0–100 %).
    pub paths: f32,
    /// How readily a turn becomes a corner (0–100 %).
    pub corners: f32,
    /// Regions smaller than this (pixels) are ignored.
    pub noise: u32,
    pub method: Method,
    pub ignore_white: bool,
}

impl Default for Settings {
    /// The Default preset: black and white, threshold 128, paths 50 %,
    /// corners 75 %, noise 25 px.
    fn default() -> Self {
        Self {
            mode: Mode::BlackWhite,
            colors: 6,
            threshold: 128,
            paths: 50.0,
            corners: 75.0,
            noise: 25,
            method: Method::Abutting,
            ignore_white: false,
        }
    }
}

impl Settings {
    /// Valid values.
    pub fn sanitized(mut self) -> Settings {
        self.colors = self.colors.clamp(2, MAX_COLORS);
        let pct = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 100.0)
            } else {
                50.0
            }
        };
        self.paths = pct(self.paths);
        self.corners = pct(self.corners);
        self.noise = self.noise.clamp(1, MAX_NOISE);
        self
    }

    /// Largest distance (px) a curve may stray from the outline.
    fn error(&self) -> f32 {
        let loose = 1.0 - self.paths / 100.0;
        0.25 + loose * loose * 2.75
    }

    /// Passes of smoothing over the outlines.
    fn smoothing(&self) -> usize {
        1 + ((1.0 - self.paths / 100.0) * 3.0).round() as usize
    }

    /// A turn sharper than this (radians, over a few pixels) is a corner.
    fn corner_turn(&self) -> f32 {
        0.5 + (1.0 - self.corners / 100.0) * 1.9
    }
}

/// The presets of the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Preset {
    #[default]
    Default,
    HighFidelityPhoto,
    LowFidelityPhoto,
    ThreeColors,
    SixColors,
    SixteenColors,
    ShadesOfGray,
    BlackWhiteLogo,
    SketchedArt,
    Silhouettes,
}

impl Preset {
    pub const ALL: [Preset; 10] = [
        Preset::Default,
        Preset::HighFidelityPhoto,
        Preset::LowFidelityPhoto,
        Preset::ThreeColors,
        Preset::SixColors,
        Preset::SixteenColors,
        Preset::ShadesOfGray,
        Preset::BlackWhiteLogo,
        Preset::SketchedArt,
        Preset::Silhouettes,
    ];

    pub fn settings(self) -> Settings {
        let base = Settings::default();
        let color = |colors, paths, corners, noise| Settings {
            mode: Mode::Color,
            colors,
            paths,
            corners,
            noise,
            ..base
        };
        match self {
            Preset::Default => base,
            Preset::HighFidelityPhoto => Settings {
                method: Method::Overlapping,
                ..color(48, 90.0, 25.0, 4)
            },
            Preset::LowFidelityPhoto => Settings {
                method: Method::Overlapping,
                ..color(16, 75.0, 25.0, 10)
            },
            Preset::ThreeColors => color(3, 50.0, 75.0, 25),
            Preset::SixColors => color(6, 50.0, 75.0, 25),
            Preset::SixteenColors => color(16, 60.0, 75.0, 15),
            Preset::ShadesOfGray => Settings {
                mode: Mode::Grayscale,
                colors: 8,
                method: Method::Overlapping,
                noise: 10,
                ..base
            },
            Preset::BlackWhiteLogo => Settings {
                paths: 95.0,
                corners: 90.0,
                noise: 5,
                ignore_white: true,
                ..base
            },
            Preset::SketchedArt => Settings {
                threshold: 160,
                paths: 40.0,
                corners: 60.0,
                noise: 40,
                ignore_white: true,
                ..base
            },
            Preset::Silhouettes => Settings {
                threshold: 220,
                paths: 40.0,
                corners: 50.0,
                noise: 60,
                ignore_white: true,
                ..base
            },
        }
    }
}

/// One color's paths.
#[derive(Clone, Debug, PartialEq)]
pub struct TracedColor {
    pub color: [u8; 3],
    /// In the traced image's pixels.
    pub path: Path,
}

/// A traced image: its colors from the bottom up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Traced {
    pub colors: Vec<TracedColor>,
    /// The image's size.
    pub size: (u32, u32),
    /// The size it was reduced to for the tracing, if it was.
    pub reduced: Option<(u32, u32)>,
}

impl Traced {
    pub fn path_count(&self) -> usize {
        self.colors.iter().map(|c| c.path.subpaths.len()).sum()
    }

    pub fn anchor_count(&self) -> usize {
        self.colors
            .iter()
            .flat_map(|c| &c.path.subpaths)
            .map(|s| s.anchors.len())
            .sum()
    }

    /// The colors' fills over the image's box, scaled by `scale`.
    pub fn render(&self, scale: f32) -> RgbaImage {
        let w = ((self.size.0 as f32 * scale).round() as u32).max(1);
        let h = ((self.size.1 as f32 * scale).round() as u32).max(1);
        let window = PixelRect { x: 0, y: 0, w, h };
        let mut out = RgbaImage::new(w, h);
        for c in &self.colors {
            let mut path = c.path.clone();
            path.map(|p| p * scale);
            let cov = fill_coverage(&path, window);
            for (px, a) in out.pixels_mut().zip(cov.as_raw()) {
                if *a == 0 {
                    continue;
                }
                let a = *a as f32 / 255.0;
                let below = px.0[3] as f32 / 255.0;
                let alpha = a + below * (1.0 - a);
                for i in 0..3 {
                    let v = (c.color[i] as f32 * a + px.0[i] as f32 * below * (1.0 - a)) / alpha;
                    px.0[i] = v.round() as u8;
                }
                px.0[3] = (alpha * 255.0).round() as u8;
            }
        }
        out
    }
}

/// Progress (in thousandths) and cancellation of a tracing.
#[derive(Default)]
pub struct Job {
    pub progress: AtomicU32,
    pub cancel: AtomicBool,
}

impl Job {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn report(&self, fraction: f32) {
        let v = (fraction.clamp(0.0, 1.0) * 1000.0) as u32;
        self.progress.fetch_max(v, Ordering::Relaxed);
    }
}

/// Traces `image` (non-premultiplied; pixels under half opacity are
/// empty). `None` if cancelled.
pub fn trace_image(image: &RgbaImage, settings: &Settings, job: &Job) -> Option<Traced> {
    let s = settings.sanitized();
    let size = image.dimensions();
    let mut traced = Traced {
        size,
        ..Traced::default()
    };
    if size.0 == 0 || size.1 == 0 {
        return Some(traced);
    }
    let reduced = reduced_size(size);
    let small;
    let src = match reduced {
        Some((w, h)) => {
            small = imageops::resize(image, w, h, imageops::FilterType::Triangle);
            &small
        }
        None => image,
    };
    traced.reduced = reduced;
    let (w, h) = src.dimensions();
    let (sx, sy) = (size.0 as f32 / w as f32, size.1 as f32 / h as f32);
    let (palette, mut labels) = quantize(src, &s);
    job.report(0.1);
    if job.cancelled() {
        return None;
    }
    // Noise is counted in the image's pixels.
    let noise = (s.noise as f32 / (sx * sy)).round().max(1.0) as usize;
    despeckle(&mut labels, w as usize, h as usize, noise);
    job.report(0.2);
    if job.cancelled() {
        return None;
    }
    // Largest colors at the bottom.
    let mut area = vec![0usize; palette.len()];
    for &l in &labels {
        if l != EMPTY {
            area[l as usize] += 1;
        }
    }
    let mut order: Vec<usize> = (0..palette.len()).filter(|&i| area[i] > 0).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(area[i]), i));
    // Rank of each color in that order.
    let mut rank = vec![usize::MAX; palette.len()];
    for (k, &i) in order.iter().enumerate() {
        rank[i] = k;
    }
    let fit = Fit {
        error: s.error(),
        corner: s.corner_turn(),
        smoothing: s.smoothing(),
    };
    let done = AtomicU32::new(0);
    let total = order.len().max(1) as f32;
    let colors: Vec<Option<TracedColor>> = order
        .par_iter()
        .enumerate()
        .map(|(k, &i)| {
            if job.cancelled() {
                return None;
            }
            // Its pixels; stacked: those of the colors above it too.
            let inside = |l: u16| {
                l != EMPTY
                    && match s.method {
                        Method::Abutting => l as usize == i,
                        Method::Overlapping => rank[l as usize] >= k,
                    }
            };
            let mut path = outline(&labels, w, h, inside, &fit);
            path.map(|p| pt(p.x * sx, p.y * sy));
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            job.report(0.2 + 0.8 * n as f32 / total);
            Some(TracedColor {
                color: palette[i],
                path,
            })
        })
        .collect();
    if job.cancelled() {
        return None;
    }
    traced.colors = colors
        .into_iter()
        .flatten()
        .filter(|c| !c.path.is_empty())
        .collect();
    Some(traced)
}

/// The size an image is traced at, when it has to be reduced.
pub fn reduced_size((w, h): (u32, u32)) -> Option<(u32, u32)> {
    let n = w as u64 * h as u64;
    if n <= MAX_PIXELS {
        return None;
    }
    let k = (MAX_PIXELS as f64 / n as f64).sqrt();
    Some((
        ((w as f64 * k).floor() as u32).max(1),
        ((h as f64 * k).floor() as u32).max(1),
    ))
}

fn luminance([r, g, b]: [u8; 3]) -> f32 {
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32
}

/// Color distance, weighted for the eye.
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    2.0 * d[0] * d[0] + 4.0 * d[1] * d[1] + 3.0 * d[2] * d[2]
}

/// The palette, and each pixel's color in it (or [`EMPTY`]).
fn quantize(src: &RgbaImage, s: &Settings) -> (Vec<[u8; 3]>, Vec<u16>) {
    let pixels: Vec<Option<[u8; 3]>> = src
        .pixels()
        .map(|p| (p.0[3] >= 128).then_some([p.0[0], p.0[1], p.0[2]]))
        .collect();
    let (palette, mut labels): (Vec<[u8; 3]>, Vec<u16>) = match s.mode {
        Mode::BlackWhite => {
            let t = s.threshold as f32;
            let labels = pixels
                .par_iter()
                .map(|p| match p {
                    None => EMPTY,
                    Some(c) if luminance(*c) < t => 0,
                    Some(_) => 1,
                })
                .collect();
            (vec![[0, 0, 0], [255, 255, 255]], labels)
        }
        Mode::Grayscale | Mode::Color => {
            let gray = s.mode == Mode::Grayscale;
            let point = |c: [u8; 3]| -> [f32; 3] {
                if gray {
                    [luminance(c); 3]
                } else {
                    c.map(f32::from)
                }
            };
            let present: Vec<[f32; 3]> = pixels.iter().flatten().map(|&c| point(c)).collect();
            let step = present.len().div_ceil(SAMPLE).max(1);
            let sample: Vec<[f32; 3]> = present.iter().step_by(step).copied().collect();
            let centers = kmeans(&sample, s.colors as usize);
            let labels = pixels
                .par_iter()
                .map(|p| match p {
                    None => EMPTY,
                    Some(c) => nearest(&centers, point(*c)) as u16,
                })
                .collect();
            let palette = centers
                .iter()
                .map(|c| c.map(|v| v.round().clamp(0.0, 255.0) as u8))
                .collect();
            (palette, labels)
        }
    };
    if s.ignore_white {
        let white: Vec<bool> = palette
            .iter()
            .map(|c| c.iter().all(|&v| v >= 240))
            .collect();
        for l in &mut labels {
            if *l != EMPTY && white[*l as usize] {
                *l = EMPTY;
            }
        }
    }
    (palette, labels)
}

fn nearest(centers: &[[f32; 3]], p: [f32; 3]) -> usize {
    let mut best = (0, f32::MAX);
    for (i, c) in centers.iter().enumerate() {
        let d = distance(*c, p);
        if d < best.1 {
            best = (i, d);
        }
    }
    best.0
}

/// At most `k` colors for the points: boxes split at the median of their
/// widest channel, then refined by Lloyd's iterations.
fn kmeans(points: &[[f32; 3]], k: usize) -> Vec<[f32; 3]> {
    if points.is_empty() {
        return vec![[0.0; 3]];
    }
    let mean = |set: &[[f32; 3]]| -> [f32; 3] {
        let mut m = [0.0f64; 3];
        for p in set {
            for i in 0..3 {
                m[i] += p[i] as f64;
            }
        }
        m.map(|v| (v / set.len().max(1) as f64) as f32)
    };
    // Median cut.
    let mut boxes: Vec<Vec<[f32; 3]>> = vec![points.to_vec()];
    while boxes.len() < k {
        // The box of the widest spread (times its size).
        let spread = |b: &Vec<[f32; 3]>| -> (f32, usize) {
            let mut best = (0.0, 0);
            for c in 0..3 {
                let (lo, hi) = b.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
                    (lo.min(p[c]), hi.max(p[c]))
                });
                if hi - lo > best.0 {
                    best = (hi - lo, c);
                }
            }
            best
        };
        let Some((i, (_, channel))) = boxes
            .iter()
            .map(spread)
            .enumerate()
            .filter(|(_, (r, _))| *r > 0.0)
            .max_by(|a, b| {
                let wa = a.1.0 * (boxes[a.0].len() as f32).sqrt();
                let wb = b.1.0 * (boxes[b.0].len() as f32).sqrt();
                wa.total_cmp(&wb).then(b.0.cmp(&a.0))
            })
        else {
            break;
        };
        let mut b = boxes.swap_remove(i);
        b.sort_by(|p, q| p[channel].total_cmp(&q[channel]));
        let upper = b.split_off(b.len() / 2);
        boxes.push(b);
        boxes.push(upper);
    }
    let mut centers: Vec<[f32; 3]> = boxes.iter().map(|b| mean(b)).collect();
    // Lloyd's iterations.
    for _ in 0..12 {
        let mut sums = vec![[0.0f64; 4]; centers.len()];
        for p in points {
            let s = &mut sums[nearest(&centers, *p)];
            for i in 0..3 {
                s[i] += p[i] as f64;
            }
            s[3] += 1.0;
        }
        let mut moved = 0.0f32;
        for (c, s) in centers.iter_mut().zip(&sums) {
            if s[3] > 0.0 {
                let new = [0, 1, 2].map(|i| (s[i] / s[3]) as f32);
                moved = moved.max(distance(*c, new));
                *c = new;
            }
        }
        // Empty clusters go.
        let keep: Vec<bool> = sums.iter().map(|s| s[3] > 0.0).collect();
        let mut it = keep.iter();
        centers.retain(|_| *it.next().unwrap_or(&true));
        if moved < 0.01 {
            break;
        }
    }
    centers
}

/// Regions smaller than `noise` pixels take the color most of their
/// neighbors have.
fn despeckle(labels: &mut [u16], w: usize, h: usize, noise: usize) {
    if noise <= 1 {
        return;
    }
    for _ in 0..3 {
        let comp = components(labels, w, h);
        let mut size: HashMap<u32, usize> = HashMap::new();
        for &c in &comp {
            *size.entry(c).or_default() += 1;
        }
        let small = |c: u32| size[&c] < noise;
        // Neighbor colors of each small region, counted along its edge.
        let mut around: HashMap<u32, HashMap<u16, usize>> = HashMap::new();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let c = comp[i];
                if !small(c) {
                    continue;
                }
                let n = [
                    (x > 0).then(|| i - 1),
                    (x + 1 < w).then(|| i + 1),
                    (y > 0).then(|| i - w),
                    (y + 1 < h).then(|| i + w),
                ];
                for j in n.into_iter().flatten() {
                    if comp[j] != c {
                        // Large neighbors count more than other specks.
                        let weight = if small(comp[j]) { 1 } else { 4 };
                        *around.entry(c).or_default().entry(labels[j]).or_default() += weight;
                    }
                }
            }
        }
        if around.is_empty() {
            return;
        }
        let new: HashMap<u32, u16> = around
            .into_iter()
            .filter_map(|(c, counts)| {
                let best = counts
                    .into_iter()
                    .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))?;
                Some((c, best.0))
            })
            .collect();
        let mut changed = false;
        for (l, c) in labels.iter_mut().zip(&comp) {
            if let Some(&n) = new.get(c)
                && *l != n
            {
                *l = n;
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

/// 4-connected regions of one color: each pixel's region (its root).
fn components(labels: &[u16], w: usize, h: usize) -> Vec<u32> {
    let mut parent: Vec<u32> = (0..labels.len() as u32).collect();
    fn find(parent: &mut [u32], mut i: u32) -> u32 {
        while parent[i as usize] != i {
            let up = parent[parent[i as usize] as usize];
            parent[i as usize] = up;
            i = up;
        }
        i
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut join = |j: usize| {
                if labels[j] == labels[i] {
                    let (a, b) = (find(&mut parent, i as u32), find(&mut parent, j as u32));
                    if a != b {
                        parent[a.max(b) as usize] = a.min(b);
                    }
                }
            };
            if x > 0 {
                join(i - 1);
            }
            if y > 0 {
                join(i - w);
            }
        }
    }
    (0..labels.len() as u32)
        .map(|i| find(&mut parent, i))
        .collect()
}

/// How outlines become curves.
struct Fit {
    error: f32,
    corner: f32,
    smoothing: usize,
}

/// The fitted outline of the pixels `inside` says are in.
fn outline(labels: &[u16], w: u32, h: u32, inside: impl Fn(u16) -> bool, fit: &Fit) -> Path {
    // Only the box of those pixels is outlined.
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if inside(labels[(y * w + x) as usize]) {
                (x0, y0) = (x0.min(x), y0.min(y));
                (x1, y1) = (x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    if x0 >= x1 {
        return Path::default();
    }
    let mask = GrayImage::from_fn(x1 - x0, y1 - y0, |x, y| {
        let l = labels[((y + y0) * w + x + x0) as usize];
        image::Luma([if inside(l) { 255 } else { 0 }])
    });
    let origin = pt(x0 as f32, y0 as f32);
    let mut parts: Vec<(f32, SubPath)> = contours(&mask)
        .iter()
        .filter_map(|points| {
            let area = signed_area(points);
            if area.abs() < 0.75 {
                return None;
            }
            let mut sub = fit_loop(points, fit)?;
            sub.map(&|p| p + origin);
            // Outlines run counterclockwise on screen, holes the other way.
            sub.op = if area < 0.0 {
                PathOp::Combine
            } else {
                PathOp::Subtract
            };
            let b = sub.bounds()?;
            Some((b.width() * b.height(), sub))
        })
        .collect();
    // An enclosing outline before what it encloses: a hole cuts only what
    // is below it, and the islands in it come after.
    parts.sort_by(|a, b| b.0.total_cmp(&a.0));
    Path {
        subpaths: parts.into_iter().map(|(_, s)| s).collect(),
    }
}

/// Shoelace area: negative for a counterclockwise loop on screen (y down).
fn signed_area(points: &[Pt]) -> f32 {
    let n = points.len();
    let mut a = 0.0;
    for i in 0..n {
        let (p, q) = (points[i], points[(i + 1) % n]);
        a += p.x * q.y - q.x * p.y;
    }
    a / 2.0
}

fn normalized(v: Pt) -> Pt {
    let l = v.len();
    if l > 1e-9 {
        v * (1.0 / l)
    } else {
        pt(1.0, 0.0)
    }
}

/// Turn at each point of a closed outline, over `k` points on each side.
fn turns(p: &[Pt], k: usize) -> Vec<f32> {
    let n = p.len();
    (0..n)
        .map(|i| {
            let (a, b, c) = (p[(i + n - k) % n], p[i], p[(i + k) % n]);
            let (u, v) = (b - a, c - b);
            (u.x * v.y - u.y * v.x).atan2(u.dot(v)).abs()
        })
        .collect()
}

/// A closed outline (dense points) as curves: corners where it turns
/// sharply, smooth curves between them.
fn fit_loop(raw: &[Pt], fit: &Fit) -> Option<SubPath> {
    let mut points: Vec<Pt> = Vec::with_capacity(raw.len());
    for &p in raw {
        if points.last().is_none_or(|q: &Pt| q.dist(p) > 1e-4) {
            points.push(p);
        }
    }
    while points.len() > 1 && points[0].dist(points[points.len() - 1]) <= 1e-4 {
        points.pop();
    }
    let n = points.len();
    if n < 3 {
        return None;
    }
    if n < 6 {
        return Some(SubPath::polygon(points));
    }
    let k = 3.min(n / 3).max(1);
    let turn = turns(&points, k);
    let mut corner = vec![false; n];
    for i in 0..n {
        if turn[i] <= fit.corner {
            continue;
        }
        // The sharpest point of its neighborhood (the first of equals).
        let best = (1..=k).all(|d| {
            let (before, after) = (turn[(i + n - d) % n], turn[(i + d) % n]);
            turn[i] >= after && turn[i] > before
        });
        corner[i] = best;
    }
    // Smoothing (corners stay).
    for _ in 0..fit.smoothing {
        let prev = points.clone();
        for i in 0..n {
            if !corner[i] {
                let (a, b, c) = (prev[(i + n - 1) % n], prev[i], prev[(i + 1) % n]);
                points[i] = (a + b * 2.0 + c) * 0.25;
            }
        }
    }
    let corners: Vec<usize> = (0..n).filter(|&i| corner[i]).collect();
    let mut anchors: Vec<Anchor> = Vec::new();
    let mut push = |cubics: &[Cubic], first_corner: bool| {
        for (j, c) in cubics.iter().enumerate() {
            anchors.push(Anchor {
                p: c[0],
                before: c[0],
                after: c[1],
                smooth: !(j == 0 && first_corner),
            });
            // Its end, merged with the next start (see `merge`).
            anchors.push(Anchor {
                p: c[3],
                before: c[2],
                after: c[3],
                smooth: true,
            });
        }
    };
    if corners.is_empty() {
        let mut run = points.clone();
        run.push(points[0]);
        let t = normalized(points[1] - points[n - 1]);
        let mut cubics = Vec::new();
        fit_cubic(&run, t, -t, fit.error, &mut cubics, 0);
        push(&cubics, false);
    } else {
        for (j, &a) in corners.iter().enumerate() {
            let b = corners[(j + 1) % corners.len()];
            let len = if b > a { b - a } else { b + n - a };
            let run: Vec<Pt> = (0..=len).map(|d| points[(a + d) % n]).collect();
            let m = run.len();
            let reach = 2.min(m - 1);
            let t1 = normalized(run[reach] - run[0]);
            let t2 = normalized(run[m - 1 - reach] - run[m - 1]);
            let mut cubics = Vec::new();
            fit_cubic(&run, t1, t2, fit.error, &mut cubics, 0);
            push(&cubics, true);
        }
    }
    Some(SubPath::new(merge(anchors), true))
}

/// Anchors pushed in pairs (start, end of each cubic) merged where one
/// cubic ends and the next starts; the last end is the first start.
fn merge(pairs: Vec<Anchor>) -> Vec<Anchor> {
    let mut out: Vec<Anchor> = Vec::with_capacity(pairs.len() / 2);
    for pair in pairs.chunks_exact(2) {
        let (start, end) = (pair[0], pair[1]);
        match out.last_mut() {
            Some(last) => {
                last.after = start.after;
                last.smooth = start.smooth;
            }
            None => out.push(start),
        }
        out.push(Anchor {
            after: end.p,
            ..end
        });
    }
    // Closed: the last end is the first anchor.
    if out.len() >= 2 {
        let last = out.pop().expect("two anchors");
        out[0].before = last.before;
    }
    // Smooth only where both handles stick out.
    for a in &mut out {
        if a.before.dist(a.p) < 1e-4 || a.after.dist(a.p) < 1e-4 {
            a.smooth = false;
        }
    }
    out
}

/// Distance from `p` to the segment `a`–`b`.
fn to_segment(p: Pt, a: Pt, b: Pt) -> f32 {
    let d = b - a;
    let l = d.dot(d);
    let t = if l > 0.0 {
        ((p - a).dot(d) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.dist(a + d * t)
}

/// Cubics through the points `d` within `error`, leaving along `t1` and
/// arriving back along `t2` (unit vectors).
fn fit_cubic(d: &[Pt], t1: Pt, t2: Pt, error: f32, out: &mut Vec<Cubic>, depth: u32) {
    let n = d.len();
    let (first, last) = (d[0], d[n - 1]);
    let chord = first.dist(last);
    if n == 2 || depth > 20 {
        let k = chord / 3.0;
        out.push([first, first + t1 * k, last + t2 * k, last]);
        return;
    }
    // Straight enough: a line.
    let off = d[1..n - 1]
        .iter()
        .map(|p| to_segment(*p, first, last))
        .fold(0.0f32, f32::max);
    if off <= error * 0.5 && chord > 0.0 {
        out.push([first, first, last, last]);
        return;
    }
    let mut u = chord_params(d);
    let mut bez = generate(d, &u, t1, t2);
    let (mut worst, mut split) = max_error(d, &bez, &u);
    if worst < error {
        out.push(bez);
        return;
    }
    if worst < error * 4.0 {
        for _ in 0..4 {
            u = reparameterize(d, &u, &bez);
            bez = generate(d, &u, t1, t2);
            (worst, split) = max_error(d, &bez, &u);
            if worst < error {
                out.push(bez);
                return;
            }
        }
    }
    let split = split.clamp(1, n - 2);
    let center = normalized(d[split - 1] - d[split + 1]);
    fit_cubic(&d[..=split], t1, center, error, out, depth + 1);
    fit_cubic(&d[split..], -center, t2, error, out, depth + 1);
}

/// Parameters of the points by their distance along them.
fn chord_params(d: &[Pt]) -> Vec<f32> {
    let mut u = Vec::with_capacity(d.len());
    let mut s = 0.0;
    u.push(0.0);
    for w in d.windows(2) {
        s += w[0].dist(w[1]);
        u.push(s);
    }
    let total = s.max(1e-9);
    u.iter_mut().for_each(|v| *v /= total);
    u
}

/// The cubic (least squares) through the points at parameters `u`.
fn generate(d: &[Pt], u: &[f32], t1: Pt, t2: Pt) -> Cubic {
    let (first, last) = (d[0], d[d.len() - 1]);
    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0f32, 0.0, 0.0, 0.0, 0.0);
    for (p, &t) in d.iter().zip(u) {
        let s = 1.0 - t;
        let (b0, b1, b2, b3) = (s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t);
        let (a0, a1) = (t1 * b1, t2 * b2);
        c00 += a0.dot(a0);
        c01 += a0.dot(a1);
        c11 += a1.dot(a1);
        let rest = *p - (first * (b0 + b1) + last * (b2 + b3));
        x0 += a0.dot(rest);
        x1 += a1.dot(rest);
    }
    let det = c00 * c11 - c01 * c01;
    let (mut al, mut ar) = if det.abs() > 1e-12 {
        ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det)
    } else {
        (0.0, 0.0)
    };
    let chord = first.dist(last);
    let eps = 1e-6 * chord;
    if al < eps || ar < eps || al > chord * 2.0 || ar > chord * 2.0 {
        al = chord / 3.0;
        ar = chord / 3.0;
    }
    [first, first + t1 * al, last + t2 * ar, last]
}

/// Largest squared distance of the points to the cubic, and where.
fn max_error(d: &[Pt], bez: &Cubic, u: &[f32]) -> (f32, usize) {
    let mut worst = (0.0f32, d.len() / 2);
    for i in 1..d.len() - 1 {
        let e = cubic_at(bez, u[i]).dist(d[i]);
        if e > worst.0 {
            worst = (e, i);
        }
    }
    worst
}

/// Parameters moved by a Newton step toward the nearest points.
fn reparameterize(d: &[Pt], u: &[f32], bez: &Cubic) -> Vec<f32> {
    let [p0, p1, p2, p3] = *bez;
    let q1 = [(p1 - p0) * 3.0, (p2 - p1) * 3.0, (p3 - p2) * 3.0];
    let q2 = [(q1[1] - q1[0]) * 2.0, (q1[2] - q1[1]) * 2.0];
    d.iter()
        .zip(u)
        .map(|(p, &t)| {
            let s = 1.0 - t;
            let q = cubic_at(bez, t);
            let d1 = q1[0] * (s * s) + q1[1] * (2.0 * s * t) + q1[2] * (t * t);
            let d2 = q2[0] * s + q2[1] * t;
            let diff = q - *p;
            let num = diff.dot(d1);
            let den = d1.dot(d1) + diff.dot(d2);
            if den.abs() < 1e-12 {
                t
            } else {
                (t - num / den).clamp(0.0, 1.0)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
