//! Images of the layers at the scale they are composited: whole for the
//! export, reduced 2, 4, 8… times (box filter) for a zoomed-out view, so
//! the display only ever composites about as many pixels as the screen has.

use std::collections::HashMap;
use std::sync::Arc;

use image::{GrayImage, ImageBuffer, Luma, Pixel, Rgba, RgbaImage};

use super::Cover;

/// An image placed at `at`, in pixels of its level.
pub struct Src<P: Pixel> {
    pub image: Arc<ImageBuffer<P, Vec<u8>>>,
    pub at: (i64, i64),
}

impl<P: Pixel> Clone for Src<P> {
    fn clone(&self) -> Self {
        Self {
            image: Arc::clone(&self.image),
            at: self.at,
        }
    }
}

/// A shape's cover (see [`Cover`]) placed at `at`, in pixels of its level.
#[derive(Clone)]
pub struct CoverSrc {
    pub cover: Arc<Cover>,
    pub at: (i64, i64),
}

/// Which image of a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceKey {
    pub layer: u64,
    /// 0: pixels, 1: mask, 2…: styles.
    pub slot: u16,
}

/// Gives the images of the layers at a level.
pub trait Sources {
    /// Each pixel of the level covers 2^level × 2^level canvas pixels.
    fn level(&self) -> u32;
    /// `image`, whose top-left corner is at `at` in the canvas, at the
    /// level; `version` changes whenever its pixels do.
    fn rgba(
        &mut self,
        key: SourceKey,
        version: u64,
        image: &Arc<RgbaImage>,
        at: (i64, i64),
    ) -> Src<Rgba<u8>>;
    fn gray(
        &mut self,
        key: SourceKey,
        version: u64,
        image: &Arc<GrayImage>,
        at: (i64, i64),
    ) -> Src<Luma<u8>>;
    /// [`Self::rgba`] for the pixels of a shape of one color.
    fn cover(
        &mut self,
        key: SourceKey,
        version: u64,
        cover: &Arc<Cover>,
        at: (i64, i64),
    ) -> CoverSrc;
    /// [`Self::gray`], given `reduced`: `image` already at the level (made
    /// on a worker thread).
    fn gray_reduced(
        &mut self,
        key: SourceKey,
        version: u64,
        image: &Arc<GrayImage>,
        at: (i64, i64),
        _reduced: Arc<GrayImage>,
    ) -> Src<Luma<u8>> {
        self.gray(key, version, image, at)
    }

    /// A rough view (see [`Sampled`]): masks are feathered at the level,
    /// not at full size first.
    fn coarse(&self) -> bool {
        false
    }
}

/// The images as they are (level 0): export, flatten, merges.
pub struct FullSize;

impl Sources for FullSize {
    fn level(&self) -> u32 {
        0
    }

    fn rgba(
        &mut self,
        _: SourceKey,
        _: u64,
        image: &Arc<RgbaImage>,
        at: (i64, i64),
    ) -> Src<Rgba<u8>> {
        Src {
            image: Arc::clone(image),
            at,
        }
    }

    fn gray(
        &mut self,
        _: SourceKey,
        _: u64,
        image: &Arc<GrayImage>,
        at: (i64, i64),
    ) -> Src<Luma<u8>> {
        Src {
            image: Arc::clone(image),
            at,
        }
    }

    fn cover(&mut self, _: SourceKey, _: u64, cover: &Arc<Cover>, at: (i64, i64)) -> CoverSrc {
        CoverSrc {
            cover: Arc::clone(cover),
            at,
        }
    }
}

/// The images at a level, a pixel of each block taken (its center): about
/// as fast as the level has pixels, for a coarse view while the true
/// reductions are made.
pub struct Sampled(pub u32);

impl Sampled {
    fn sample<P: Pixel<Subpixel = u8>>(
        &self,
        image: &ImageBuffer<P, Vec<u8>>,
        at: (i64, i64),
    ) -> Src<P> {
        let b = 1u32 << self.0;
        let (w, h) = image.dimensions();
        let out = ImageBuffer::from_fn(w.div_ceil(b), h.div_ceil(b), |x, y| {
            *image.get_pixel((x * b + b / 2).min(w - 1), (y * b + b / 2).min(h - 1))
        });
        let b = i64::from(b);
        Src {
            image: Arc::new(out),
            at: (at.0.div_euclid(b), at.1.div_euclid(b)),
        }
    }
}

impl Sources for Sampled {
    fn level(&self) -> u32 {
        self.0
    }

    fn coarse(&self) -> bool {
        true
    }

    fn rgba(
        &mut self,
        _: SourceKey,
        _: u64,
        image: &Arc<RgbaImage>,
        at: (i64, i64),
    ) -> Src<Rgba<u8>> {
        self.sample(image, at)
    }

    fn gray(
        &mut self,
        _: SourceKey,
        _: u64,
        image: &Arc<GrayImage>,
        at: (i64, i64),
    ) -> Src<Luma<u8>> {
        self.sample(image, at)
    }

    fn cover(&mut self, _: SourceKey, _: u64, cover: &Arc<Cover>, at: (i64, i64)) -> CoverSrc {
        let b = 1i64 << self.0;
        CoverSrc {
            cover: Arc::new(cover.sample(1 << self.0)),
            at: (at.0.div_euclid(b), at.1.div_euclid(b)),
        }
    }
}

/// Canvas area where the pixels and mask of a layer changed since the last
/// frame (brush stroke), to reduce only that part again.
#[derive(Clone, Copy, Debug)]
pub struct Hint {
    pub layer: u64,
    pub rect: crate::document::PixelRect,
    /// Versions of the pixels and mask (see `compose::source_versions`)
    /// the change started from, if known, and led to: a reduction is
    /// redone in part only from a version the hints go on from.
    pub from: Option<[u64; 2]>,
    pub to: [u64; 2],
}

/// Hints kept per layer; older ones are merged beyond this.
const MAX_HINTS: usize = 32;

#[derive(Clone)]
enum Reduced {
    Rgba(Arc<RgbaImage>),
    Gray(Arc<GrayImage>),
    Cover(Arc<Cover>),
}

/// A reduced image: version, canvas origin and size of its source.
#[derive(Clone)]
struct Entry {
    version: u64,
    at: (i64, i64),
    size: (u32, u32),
    image: Reduced,
}

/// Reduced images of one level, kept from frame to frame (a copy shares
/// them).
#[derive(Clone)]
pub struct LevelCache {
    level: u32,
    entries: HashMap<SourceKey, Entry>,
    /// Per layer, the changes since its reductions were last made, in
    /// order, each going on from the one before.
    hints: HashMap<u64, Vec<Hint>>,
    /// Keys asked for since the last [`Self::retain_used`].
    used: std::collections::HashSet<SourceKey>,
}

impl LevelCache {
    pub fn new(level: u32) -> Self {
        Self {
            level,
            entries: HashMap::new(),
            hints: HashMap::new(),
            used: Default::default(),
        }
    }

    /// The images of the next level (twice as reduced), made from these
    /// rather than from the full-size ones: four times fewer pixels to
    /// read when zooming out.
    pub fn coarser(&self) -> Self {
        let mut next = Self::new(self.level + 1);
        next.hints = self.hints.clone();
        if self.level == 0 {
            return next;
        }
        for (key, e) in &self.entries {
            let image = match &e.image {
                Reduced::Rgba(i) => Reduced::Rgba(Arc::new(reduce_rgba(i, 2))),
                Reduced::Gray(i) => Reduced::Gray(Arc::new(reduce_gray(i, 2))),
                Reduced::Cover(c) => Reduced::Cover(Arc::new(c.reduce(2))),
            };
            next.entries.insert(*key, Entry { image, ..e.clone() });
        }
        next
    }

    /// Some pixels of a layer changed, only there (see [`Hint`]). Kept
    /// until the next [`Self::retain_used`], however many frames later.
    pub fn hint(&mut self, hint: Hint) {
        let chain = self.hints.entry(hint.layer).or_default();
        // Something else changed the layer in between: the earlier hints
        // no longer lead to its pixels.
        if chain.last().is_some_and(|last| Some(last.to) != hint.from) {
            chain.clear();
        }
        chain.push(hint);
        if chain.len() > MAX_HINTS {
            let second = chain.remove(1);
            let first = &mut chain[0];
            first.rect = first.rect.union(second.rect);
            first.to = second.to;
        }
    }

    /// Takes on the hints of `other`, after its own (a level made on a
    /// worker thread meanwhile).
    pub fn hints_from(&mut self, other: &mut Self) {
        for chain in std::mem::take(&mut other.hints).into_values() {
            for hint in chain {
                self.hint(hint);
            }
        }
    }

    /// Forgets the images not asked for since the last call, and the hints.
    pub fn retain_used(&mut self) {
        let used = std::mem::take(&mut self.used);
        self.entries.retain(|k, _| used.contains(k));
        self.hints.clear();
    }

    /// `reduced`, the pixels of version `version` of source `key` (of
    /// `size`, at `at` in the canvas) reduced to this level elsewhere (on
    /// the worker that made them): what they will be asked for finds them.
    pub fn seed_rgba(
        &mut self,
        key: SourceKey,
        version: u64,
        at: (i64, i64),
        size: (u32, u32),
        reduced: Arc<RgbaImage>,
    ) {
        let b = self.block();
        if self.level == 0 || reduced.dimensions() != (size.0.div_ceil(b), size.1.div_ceil(b)) {
            return;
        }
        self.used.insert(key);
        let image = Reduced::Rgba(reduced);
        let entry = Entry {
            version,
            at,
            size,
            image,
        };
        self.entries.insert(key, entry);
    }

    /// Memory its reduced images take.
    pub fn bytes(&self) -> usize {
        self.entries
            .values()
            .map(|e| match &e.image {
                Reduced::Rgba(i) => i.as_raw().len(),
                Reduced::Gray(i) => i.as_raw().len(),
                Reduced::Cover(c) => c.bytes(),
            })
            .sum()
    }

    fn block(&self) -> u32 {
        1 << self.level
    }

    fn place(&self, at: (i64, i64)) -> (i64, i64) {
        let b = self.block() as i64;
        (at.0.div_euclid(b), at.1.div_euclid(b))
    }

    /// The blocks of a reduced image to redo, when a hint covers the change
    /// of a source that kept its place and size (pixels and masks only: the
    /// styles spread), or whose pixels grew around it by whole blocks (see
    /// [`Redo::Grown`]).
    fn partial(
        &self,
        key: SourceKey,
        version: u64,
        at: (i64, i64),
        size: (u32, u32),
    ) -> Option<Redo> {
        let e = self.entries.get(&key)?;
        if key.slot > 1 {
            return None;
        }
        let b = self.block();
        let bi = i64::from(b);
        let grown = e.at != at || e.size != size;
        let (dx, dy) = (e.at.0 - at.0, e.at.1 - at.1);
        let inside = dx >= 0
            && dy >= 0
            && dx + i64::from(e.size.0) <= i64::from(size.0)
            && dy + i64::from(e.size.1) <= i64::from(size.1);
        if grown && (key.slot != 0 || !inside || dx % bi != 0 || dy % bi != 0) {
            return None;
        }
        // The hints from the version reduced to the one asked for.
        let slot = key.slot as usize;
        let chain = self.hints.get(&key.layer)?;
        let start = chain
            .iter()
            .position(|h| h.from.is_some_and(|f| f[slot] == e.version))?;
        if chain.last()?.to[slot] != version {
            return None;
        }
        let r = chain[start..]
            .iter()
            .map(|h| h.rect)
            .reduce(crate::document::PixelRect::union)?;
        let own = crate::document::PixelRect {
            x: at.0,
            y: at.1,
            w: size.0,
            h: size.1,
        };
        let (lw, lh) = (size.0.div_ceil(b), size.1.div_ceil(b));
        let mut areas = Vec::new();
        if let Some(r) = crate::document::intersect(r, own) {
            let (x, y) = ((r.x - at.0) as u32, (r.y - at.1) as u32);
            let (x0, y0) = ((x / b).min(lw), (y / b).min(lh));
            let (x1, y1) = ((x + r.w).div_ceil(b).min(lw), (y + r.h).div_ceil(b).min(lh));
            areas.push([x0, y0, x1 - x0, y1 - y0]);
        }
        if !grown {
            return Some(Redo::Area(areas.pop().unwrap_or([0; 4])));
        }
        // Its last column and row of blocks, if partial, now hold more
        // pixels (transparent).
        let by = ((dx / bi) as u32, (dy / bi) as u32);
        let (ow, oh) = (e.size.0.div_ceil(b), e.size.1.div_ceil(b));
        if e.size.0 % b != 0 && oh > 0 {
            areas.push([by.0 + ow - 1, by.1, 1, oh]);
        }
        if e.size.1 % b != 0 && ow > 0 {
            areas.push([by.0, by.1 + oh - 1, ow, 1]);
        }
        Some(Redo::Grown { by, areas })
    }
}

/// How a reduced image is brought up to date (see [`LevelCache::partial`]).
enum Redo {
    /// Blocks `[x, y, w, h]` of it.
    Area([u32; 4]),
    /// Its source grew around it, by whole blocks, the new pixels
    /// transparent but where hints say (a layer painted, see
    /// `Document::grow_to_paint`): it moves `by` blocks into a new one,
    /// where the blocks of `areas` are made again.
    Grown { by: (u32, u32), areas: Vec<[u32; 4]> },
}

impl Sources for LevelCache {
    fn level(&self) -> u32 {
        self.level
    }

    fn rgba(
        &mut self,
        key: SourceKey,
        version: u64,
        image: &Arc<RgbaImage>,
        at: (i64, i64),
    ) -> Src<Rgba<u8>> {
        if self.level == 0 {
            return FullSize.rgba(key, version, image, at);
        }
        self.used.insert(key);
        let b = self.block();
        let placed = self.place(at);
        if let Some(Entry {
            version: v,
            image: Reduced::Rgba(cached),
            ..
        }) = self.entries.get(&key)
            && *v == version
        {
            return Src {
                image: Arc::clone(cached),
                at: placed,
            };
        }
        let size = image.dimensions();
        let partial = self.partial(key, version, at, size);
        let reduced = match (partial, self.entries.remove(&key)) {
            (
                Some(Redo::Area(area)),
                Some(Entry {
                    image: Reduced::Rgba(mut cached),
                    ..
                }),
            ) => {
                reduce_rgba_into(Arc::make_mut(&mut cached), image, b, area);
                cached
            }
            (
                Some(Redo::Grown { by, areas }),
                Some(Entry {
                    image: Reduced::Rgba(cached),
                    ..
                }),
            ) => {
                let fits = (size.0.div_ceil(b), size.1.div_ceil(b));
                let mut out = crate::pixel_ops::placed_in(&cached, by, fits);
                for area in areas {
                    reduce_rgba_into(&mut out, image, b, area);
                }
                Arc::new(out)
            }
            _ => Arc::new(reduce_rgba(image, b)),
        };
        let image = Reduced::Rgba(Arc::clone(&reduced));
        self.entries.insert(
            key,
            Entry {
                version,
                at,
                size,
                image,
            },
        );
        Src {
            image: reduced,
            at: placed,
        }
    }

    fn gray(
        &mut self,
        key: SourceKey,
        version: u64,
        image: &Arc<GrayImage>,
        at: (i64, i64),
    ) -> Src<Luma<u8>> {
        if self.level == 0 {
            return FullSize.gray(key, version, image, at);
        }
        self.used.insert(key);
        let b = self.block();
        let placed = self.place(at);
        if let Some(Entry {
            version: v,
            image: Reduced::Gray(cached),
            ..
        }) = self.entries.get(&key)
            && *v == version
        {
            return Src {
                image: Arc::clone(cached),
                at: placed,
            };
        }
        let size = image.dimensions();
        let partial = self.partial(key, version, at, size);
        let reduced = match (partial, self.entries.remove(&key)) {
            (
                Some(Redo::Area(area)),
                Some(Entry {
                    image: Reduced::Gray(mut cached),
                    ..
                }),
            ) => {
                reduce_gray_into(Arc::make_mut(&mut cached), image, b, area);
                cached
            }
            _ => Arc::new(reduce_gray(image, b)),
        };
        let image = Reduced::Gray(Arc::clone(&reduced));
        self.entries.insert(
            key,
            Entry {
                version,
                at,
                size,
                image,
            },
        );
        Src {
            image: reduced,
            at: placed,
        }
    }

    fn cover(
        &mut self,
        key: SourceKey,
        version: u64,
        cover: &Arc<Cover>,
        at: (i64, i64),
    ) -> CoverSrc {
        if self.level == 0 {
            return FullSize.cover(key, version, cover, at);
        }
        self.used.insert(key);
        let placed = self.place(at);
        if let Some(Entry {
            version: v,
            image: Reduced::Cover(cached),
            ..
        }) = self.entries.get(&key)
            && *v == version
        {
            return CoverSrc {
                cover: Arc::clone(cached),
                at: placed,
            };
        }
        let reduced = Arc::new(cover.reduce(self.block()));
        let entry = Entry {
            version,
            at,
            size: cover.dimensions(),
            image: Reduced::Cover(Arc::clone(&reduced)),
        };
        self.entries.insert(key, entry);
        CoverSrc {
            cover: reduced,
            at: placed,
        }
    }

    fn gray_reduced(
        &mut self,
        key: SourceKey,
        version: u64,
        image: &Arc<GrayImage>,
        at: (i64, i64),
        reduced: Arc<GrayImage>,
    ) -> Src<Luma<u8>> {
        let b = self.block();
        let size = image.dimensions();
        let fits = reduced.dimensions() == (size.0.div_ceil(b), size.1.div_ceil(b));
        let cached = matches!(self.entries.get(&key), Some(e) if e.version == version);
        if self.level == 0 || !fits || cached {
            return self.gray(key, version, image, at);
        }
        self.used.insert(key);
        self.entries.insert(
            key,
            Entry {
                version,
                at,
                size,
                image: Reduced::Gray(Arc::clone(&reduced)),
            },
        );
        Src {
            image: reduced,
            at: self.place(at),
        }
    }
}

/// `image` reduced `b` times: each pixel is the average of a block (in
/// premultiplied colors, so hidden colors don't bleed).
pub fn reduce_rgba(image: &RgbaImage, b: u32) -> RgbaImage {
    let (w, h) = (image.width().div_ceil(b), image.height().div_ceil(b));
    let mut out = RgbaImage::new(w, h);
    reduce_rgba_into(&mut out, image, b, [0, 0, w, h]);
    out
}

/// Recomputes area `[x, y, w, h]` (in pixels of `out`) of a reduction.
fn reduce_rgba_into(out: &mut RgbaImage, image: &RgbaImage, b: u32, [x, y, w, h]: [u32; 4]) {
    if out.width() == 0 || out.height() == 0 {
        return;
    }
    let (iw, ih) = image.dimensions();
    let (ow, raw) = (out.width() as usize, image.as_raw());
    let stride = iw as usize * 4;
    let rows = out
        .as_mut()
        .chunks_exact_mut(ow * 4)
        .skip(y as usize)
        .take(h as usize);
    let rows: Vec<(usize, &mut [u8])> =
        rows.enumerate().map(|(i, r)| (y as usize + i, r)).collect();
    parallel_rows(rows, |ly, row| {
        let ys = ly as u32 * b..((ly as u32 + 1) * b).min(ih);
        for lx in x..x + w {
            let xs = lx * b..((lx + 1) * b).min(iw);
            let mut sum = [0u32; 4];
            for sy in ys.clone() {
                let line = &raw[sy as usize * stride..];
                for sx in xs.clone() {
                    let p = &line[sx as usize * 4..][..4];
                    let a = p[3] as u32;
                    sum[0] += p[0] as u32 * a;
                    sum[1] += p[1] as u32 * a;
                    sum[2] += p[2] as u32 * a;
                    sum[3] += a;
                }
            }
            let n = (ys.len() * xs.len()).max(1) as u32;
            let px = &mut row[lx as usize * 4..][..4];
            for c in 0..3 {
                px[c] = (sum[c] + sum[3] / 2).checked_div(sum[3]).unwrap_or(0) as u8;
            }
            px[3] = ((sum[3] + n / 2) / n) as u8;
        }
    });
}

pub fn reduce_gray(image: &GrayImage, b: u32) -> GrayImage {
    let (w, h) = (image.width().div_ceil(b), image.height().div_ceil(b));
    let mut out = GrayImage::new(w, h);
    reduce_gray_into(&mut out, image, b, [0, 0, w, h]);
    out
}

fn reduce_gray_into(out: &mut GrayImage, image: &GrayImage, b: u32, [x, y, w, h]: [u32; 4]) {
    let (iw, ih) = image.dimensions();
    let (ow, raw) = (out.width() as usize, image.as_raw());
    let rows = out
        .as_mut()
        .chunks_exact_mut(ow.max(1))
        .skip(y as usize)
        .take(h as usize);
    let rows: Vec<(usize, &mut [u8])> =
        rows.enumerate().map(|(i, r)| (y as usize + i, r)).collect();
    parallel_rows(rows, |ly, row| {
        let ys = ly as u32 * b..((ly as u32 + 1) * b).min(ih);
        for lx in x..x + w {
            let xs = lx * b..((lx + 1) * b).min(iw);
            let mut sum = 0u32;
            for sy in ys.clone() {
                let line = &raw[sy as usize * iw as usize..];
                sum += xs.clone().map(|sx| line[sx as usize] as u32).sum::<u32>();
            }
            let n = (ys.len() * xs.len()).max(1) as u32;
            row[lx as usize] = ((sum + n / 2) / n) as u8;
        }
    });
}

/// Runs `f` on each (index, row), spread over the cores when there are many.
fn parallel_rows(rows: Vec<(usize, &mut [u8])>, f: impl Fn(usize, &mut [u8]) + Sync) {
    let total: usize = rows.iter().map(|(_, r)| r.len()).sum();
    if total < 1 << 16 || crate::mask_ops::in_pool() {
        for (i, row) in rows {
            f(i, row);
        }
        return;
    }
    use rayon::prelude::*;
    let chunk = rows.len().div_ceil(rayon::current_num_threads()).max(1);
    rows.into_par_iter()
        .with_min_len(chunk)
        .for_each(|(i, row)| f(i, row));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A layer painted grows around its pixels by whole blocks: its
    /// reduction moves into the new one, made again only where painted and
    /// in its partial last blocks, the same as made whole.
    #[test]
    fn a_reduction_follows_its_source_growing() {
        let old = RgbaImage::from_fn(37, 21, |x, y| Rgba([x as u8 * 6, y as u8 * 9, 7, 200]));
        let mut cache = LevelCache::new(2);
        let key = SourceKey { layer: 4, slot: 0 };
        cache.rgba(key, 1, &Arc::new(old.clone()), (100, 50));
        // Grown 8 left, 4 up (whole blocks of 4), to 70 × 40, and painted.
        let mut grown = crate::pixel_ops::placed_in(&old, (8, 4), (70, 40));
        for y in 30..36 {
            for x in 50..60 {
                grown.put_pixel(x, y, Rgba([255, 0, 0, 255]));
            }
        }
        let rect = crate::document::PixelRect { x: 92 + 50, y: 46 + 30, w: 10, h: 6 };
        cache.hint(Hint { layer: 4, rect, from: Some([1, 0]), to: [2, 0] });
        let grown = Arc::new(grown);
        let made = cache.rgba(key, 2, &grown, (92, 46));
        assert_eq!(made.at, (23, 11));
        assert!(*made.image == reduce_rgba(&grown, 4));
        // Not by whole blocks: made whole again, the same.
        let mut cache2 = LevelCache::new(2);
        cache2.rgba(key, 1, &Arc::new(old.clone()), (101, 50));
        cache2.hint(Hint { layer: 4, rect, from: Some([1, 0]), to: [2, 0] });
        assert!(*cache2.rgba(key, 2, &grown, (92, 46)).image == reduce_rgba(&grown, 4));
    }

    #[test]
    fn reductions_average_blocks_and_follow_partial_changes() {
        let mut image = RgbaImage::from_pixel(5, 3, Rgba([255, 0, 0, 255]));
        image.put_pixel(0, 0, Rgba([0, 0, 255, 0]));
        let r = reduce_rgba(&image, 2);
        assert_eq!(r.dimensions(), (3, 2));
        // Transparent pixels don't bring their color.
        assert_eq!(r.get_pixel(0, 0).0, [255, 0, 0, 191]);
        assert_eq!(r.get_pixel(2, 1).0, [255, 0, 0, 255]);

        let mut cache = LevelCache::new(1);
        let key = SourceKey { layer: 1, slot: 0 };
        let shared = Arc::new(image.clone());
        let first = cache.rgba(key, 1, &shared, (3, -1));
        assert_eq!(first.at, (1, -1));
        // The same version: the same image.
        let again = cache.rgba(key, 1, &shared, (3, -1));
        assert!(Arc::ptr_eq(&first.image, &again.image));
        drop((first, again));
        // A stroke at (4, 2) of the image: only that block is redone.
        image.put_pixel(4, 2, Rgba([0, 255, 0, 255]));
        cache.hint(Hint {
            layer: 1,
            rect: crate::document::PixelRect {
                x: 7,
                y: 1,
                w: 1,
                h: 1,
            },
            from: Some([1, 0]),
            to: [2, 0],
        });
        let next = cache.rgba(key, 2, &Arc::new(image.clone()), (3, -1));
        assert_eq!(next.image.get_pixel(2, 1).0, [0, 255, 0, 255]);
        assert_eq!(*next.image, reduce_rgba(&image, 2));
        let gray = reduce_gray(&GrayImage::from_raw(2, 1, vec![0, 255]).unwrap(), 2);
        assert_eq!(gray.get_pixel(0, 0).0, [128]);
    }

    /// Hints given over frames where nothing was reduced all apply; a
    /// change they don't lead from makes it reduce everything again.
    #[test]
    fn hints_left_over_from_earlier_frames_still_apply() {
        let px = |x, y| crate::document::PixelRect { x, y, w: 1, h: 1 };
        let hint = |rect, from, to| Hint {
            layer: 1,
            rect,
            from: Some([from, 0]),
            to: [to, 0],
        };
        let key = SourceKey { layer: 1, slot: 0 };
        let mut image = RgbaImage::from_pixel(8, 8, Rgba([255, 255, 255, 255]));
        let mut cache = LevelCache::new(1);
        let _ = cache.rgba(key, 1, &Arc::new(image.clone()), (0, 0));
        // Two frames painted without a composite in between (outside the
        // view, or while a level was made), then one more.
        for (k, (x, y)) in [(0, 0), (6, 6), (3, 4)].into_iter().enumerate() {
            image.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            cache.hint(hint(px(x as i64, y as i64), k as u64 + 1, k as u64 + 2));
        }
        let next = cache.rgba(key, 4, &Arc::new(image.clone()), (0, 0));
        assert_eq!(*next.image, reduce_rgba(&image, 2));
        cache.retain_used();

        // A change without a hint (a filter), then a stroke.
        image = RgbaImage::from_pixel(8, 8, Rgba([0, 255, 0, 255]));
        image.put_pixel(1, 1, Rgba([0, 0, 255, 255]));
        cache.hint(hint(px(1, 1), 5, 6));
        let next = cache.rgba(key, 6, &Arc::new(image.clone()), (0, 0));
        assert_eq!(*next.image, reduce_rgba(&image, 2));

        // Hints merged beyond the limit still cover every change.
        cache.retain_used();
        for k in 0..(MAX_HINTS as u64 + 5) {
            let (x, y) = ((k % 8) as u32, (k / 8 % 8) as u32);
            image.put_pixel(x, y, Rgba([k as u8, 0, 0, 255]));
            cache.hint(hint(px(x as i64, y as i64), 6 + k, 7 + k));
        }
        let last = 7 + MAX_HINTS as u64 + 4;
        let next = cache.rgba(key, last, &Arc::new(image.clone()), (0, 0));
        assert_eq!(*next.image, reduce_rgba(&image, 2));
    }

    /// The next level made from this one (zooming out) is the reduction of
    /// the full-size image, to rounding.
    #[test]
    fn coarser_levels_come_from_finer_ones() {
        let image = Arc::new(RgbaImage::from_fn(64, 48, |x, y| {
            Rgba([(x * 4) as u8, (y * 5) as u8, 90, (128 + x * y % 128) as u8])
        }));
        let key = SourceKey { layer: 1, slot: 0 };
        let mut fine = LevelCache::new(1);
        let _ = fine.rgba(key, 7, &image, (0, 0));
        let mut coarse = fine.coarser();
        assert_eq!(coarse.level(), 2);
        let derived = coarse.rgba(key, 7, &image, (0, 0));
        let direct = reduce_rgba(&image, 4);
        assert_eq!(derived.image.dimensions(), direct.dimensions());
        for (a, b) in derived.image.pixels().zip(direct.pixels()) {
            assert!(
                a.0.iter().zip(b.0).all(|(a, b)| a.abs_diff(b) <= 2),
                "{a:?} {b:?}"
            );
        }
    }
}
