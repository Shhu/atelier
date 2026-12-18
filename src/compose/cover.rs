//! The rendering of a shape drawn in one color, kept as its coverage in
//! tiles: those it leaves empty and those it covers whole take no
//! memory. Its pixels are that color with that opacity; the image is
//! made from it only for what needs one (see `Layer::image`).

use image::{GrayImage, RgbaImage};
use rayon::prelude::*;

/// Side of a tile, in pixels.
pub const SIDE: u32 = 32;
const AREA: usize = (SIDE * SIDE) as usize;

/// Tile marks: nothing covered, everything covered (else the index of
/// its pixels).
const EMPTY: u32 = u32::MAX;
const FULL: u32 = u32::MAX - 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    width: u32,
    height: u32,
    cols: u32,
    /// Row by row: [`EMPTY`], [`FULL`], or where its pixels start in
    /// `data`, in tiles.
    tiles: Vec<u32>,
    /// `SIDE × SIDE` bytes per tile kept, row by row (0 beyond the image).
    data: Vec<u8>,
    /// The paint (opaque, non-premultiplied).
    pub color: [u8; 3],
}

/// A run of pixels of a row (see [`Cover::row`]).
pub enum Span<'a> {
    Empty,
    Full,
    Pixels(&'a [u8]),
}

impl Cover {
    /// The coverage of each pixel of a `width × height` image, `at(x, y)`
    /// for each one (the rows of a tile in order, tiles in parallel).
    pub fn from_fn(
        width: u32,
        height: u32,
        color: [u8; 3],
        at: impl Fn(u32, u32) -> u8 + Sync,
    ) -> Cover {
        Self::from_tiles(width, height, color, |tx, ty, out| {
            let (x0, y0) = (tx * SIDE, ty * SIDE);
            let (w, h) = ((width - x0).min(SIDE), (height - y0).min(SIDE));
            for y in 0..h {
                let row = &mut out[(y * SIDE) as usize..][..w as usize];
                for (x, v) in row.iter_mut().enumerate() {
                    *v = at(x0 + x as u32, y0 + y);
                }
            }
        })
    }

    /// `coverage` as tiles.
    pub fn from_gray(coverage: &GrayImage, color: [u8; 3]) -> Cover {
        let (width, height) = coverage.dimensions();
        let raw = coverage.as_raw();
        Self::from_tiles(width, height, color, |tx, ty, out| {
            let (x0, y0) = (tx * SIDE, ty * SIDE);
            let (w, h) = ((width - x0).min(SIDE), (height - y0).min(SIDE));
            for y in 0..h {
                let from = ((y0 + y) * width + x0) as usize;
                out[(y * SIDE) as usize..][..w as usize].copy_from_slice(&raw[from..][..w as usize]);
            }
        })
    }

    /// `image`, if it is `color` with an opacity (transparent pixels
    /// whatever their color): its cover.
    pub fn from_rgba(image: &RgbaImage, color: [u8; 3]) -> Option<Cover> {
        let [r, g, b] = color;
        let fits = image
            .as_raw()
            .par_chunks(4 << 12)
            .all(|c| c.chunks_exact(4).all(|p| p[3] == 0 || p[..3] == [r, g, b]));
        let (w, h) = image.dimensions();
        fits.then(|| Self::from_fn(w, h, color, |x, y| image.get_pixel(x, y).0[3]))
    }

    /// `image`'s cover, if it gives back exactly the same pixels: those
    /// that show of one color (that of the first one), the others all zero.
    pub fn of_one_color(image: &RgbaImage) -> Option<Cover> {
        let first = image.pixels().find(|p| p.0[3] > 0).map(|p| [p.0[0], p.0[1], p.0[2]]);
        let [r, g, b] = first.unwrap_or([0; 3]);
        let fits = image.as_raw().par_chunks(4 << 12).all(|c| {
            c.chunks_exact(4).all(|p| p == [0; 4] || (p[..3] == [r, g, b] && p[3] > 0))
        });
        let (w, h) = image.dimensions();
        fits.then(|| Self::from_fn(w, h, [r, g, b], |x, y| image.get_pixel(x, y).0[3]))
    }

    /// Tiles filled by `fill(col, row, pixels)` (row stride [`SIDE`],
    /// zeros beyond the image), kept only when neither empty nor full.
    fn from_tiles(
        width: u32,
        height: u32,
        color: [u8; 3],
        fill: impl Fn(u32, u32, &mut [u8]) + Sync,
    ) -> Cover {
        let (cols, rows) = (width.div_ceil(SIDE), height.div_ceil(SIDE));
        let made: Vec<(u32, Option<Box<[u8]>>)> = (0..cols * rows)
            .into_par_iter()
            .with_min_len(16)
            .map(|i| {
                let (tx, ty) = (i % cols, i / cols);
                let mut px = vec![0u8; AREA].into_boxed_slice();
                fill(tx, ty, &mut px);
                let (w, h) = ((width - tx * SIDE).min(SIDE), (height - ty * SIDE).min(SIDE));
                let inside = || (0..h).flat_map(|y| px[(y * SIDE) as usize..][..w as usize].iter());
                if inside().all(|&v| v == 0) {
                    (EMPTY, None)
                } else if inside().all(|&v| v == 255) {
                    (FULL, None)
                } else {
                    (0, Some(px))
                }
            })
            .collect();
        let kept = made.iter().filter(|(_, p)| p.is_some()).count();
        let mut data = Vec::with_capacity(kept * AREA);
        let mut tiles = Vec::with_capacity(made.len());
        for (mark, px) in made {
            match px {
                Some(px) => {
                    tiles.push((data.len() / AREA) as u32);
                    data.extend_from_slice(&px);
                }
                None => tiles.push(mark),
            }
        }
        Cover {
            width,
            height,
            cols,
            tiles,
            data,
            color,
        }
    }

    /// The cover of a `width × height` coverage given a row at a time (see
    /// [`Rows`]): only a band of tiles is held besides what is kept.
    pub fn by_rows(width: u32, height: u32, color: [u8; 3]) -> Rows {
        let cols = width.div_ceil(SIDE);
        Rows {
            cover: Cover {
                width,
                height,
                cols,
                tiles: Vec::with_capacity((cols * height.div_ceil(SIDE)) as usize),
                data: Vec::new(),
                color,
            },
            band: vec![0; (cols * SIDE) as usize * SIDE as usize],
            y: 0,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The memory it takes.
    pub fn bytes(&self) -> usize {
        self.data.len() + self.tiles.len() * 4 + std::mem::size_of::<Self>()
    }

    /// Coverage of pixel (x, y), within the image.
    #[inline]
    pub fn get(&self, x: u32, y: u32) -> u8 {
        let t = self.tiles[((y / SIDE) * self.cols + x / SIDE) as usize];
        match t {
            EMPTY => 0,
            FULL => 255,
            k => self.data[k as usize * AREA + ((y % SIDE) * SIDE + x % SIDE) as usize],
        }
    }

    /// Runs `f(x, span)` on the runs of row `y` (within the image) between
    /// `x0` and `x1`, one per tile crossed.
    #[inline]
    pub fn row(&self, y: u32, x0: u32, x1: u32, mut f: impl FnMut(u32, u32, Span)) {
        let (ty, in_y) = (y / SIDE, (y % SIDE) as usize);
        let line = &self.tiles[(ty * self.cols) as usize..][..self.cols as usize];
        let mut x = x0;
        while x < x1 {
            let end = ((x / SIDE + 1) * SIDE).min(x1);
            let n = end - x;
            match line[(x / SIDE) as usize] {
                EMPTY => f(x, n, Span::Empty),
                FULL => f(x, n, Span::Full),
                k => {
                    let at = k as usize * AREA + in_y * SIDE as usize + (x % SIDE) as usize;
                    f(x, n, Span::Pixels(&self.data[at..at + n as usize]));
                }
            }
            x = end;
        }
    }

    /// The pixels as an image: the color, with the coverage as opacity
    /// (transparent pixels all zero).
    pub fn to_rgba(&self) -> RgbaImage {
        #[cfg(test)]
        made::note(self);
        let mut out = RgbaImage::new(self.width, self.height);
        let w = self.width as usize;
        if w == 0 || self.height == 0 {
            return out;
        }
        out.par_chunks_exact_mut(w * 4)
            .enumerate()
            .for_each(|(y, line)| self.rgba_row(y as u32, 0, line));
        out
    }

    /// Pixels `x0..` of row `y` (within the image) as RGBA, as many as
    /// `out` takes (4 bytes each; transparent pixels all zero).
    pub fn rgba_row(&self, y: u32, x0: u32, out: &mut [u8]) {
        let [r, g, b] = self.color;
        let x1 = x0 + (out.len() / 4) as u32;
        self.row(y, x0, x1, |x, n, span| {
            let px = &mut out[(x - x0) as usize * 4..(x - x0 + n) as usize * 4];
            match span {
                Span::Empty => px.fill(0),
                Span::Full => px.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[r, g, b, 255])),
                Span::Pixels(v) => {
                    for (p, &a) in px.chunks_exact_mut(4).zip(v) {
                        let c = if a > 0 { [r, g, b, a] } else { [0; 4] };
                        p.copy_from_slice(&c);
                    }
                }
            }
        });
    }

    /// Box of the covered pixels: `[x, y, w, h]` (see
    /// [`crate::pixel_ops::content_box`]).
    pub fn content_box(&self) -> Option<[u32; 4]> {
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for y in 0..self.height {
            let (mut left, mut right) = (None, None);
            self.row(y, 0, self.width, |x, n, span| {
                let (first, last) = match span {
                    Span::Empty => return,
                    Span::Full => (Some(0), Some(n - 1)),
                    Span::Pixels(v) => (
                        v.iter().position(|&a| a > 0).map(|i| i as u32),
                        v.iter().rposition(|&a| a > 0).map(|i| i as u32),
                    ),
                };
                if let (Some(a), Some(b)) = (first, last) {
                    left = left.or(Some(x + a));
                    right = Some(x + b);
                }
            });
            if let (Some(l), Some(r)) = (left, right) {
                (x0, x1) = (x0.min(l), x1.max(r));
                (y0, y1) = (y0.min(y), y);
            }
        }
        (x0 <= x1).then(|| [x0, y0, x1 - x0 + 1, y1 - y0 + 1])
    }

    /// Reduced `b` times, each pixel the average of a block (as
    /// [`super::levels::reduce_gray`] does, so as the image's reduction
    /// shows).
    pub fn reduce(&self, b: u32) -> Cover {
        let (w, h) = (self.width.div_ceil(b), self.height.div_ceil(b));
        let (iw, ih) = (self.width, self.height);
        // Blocks that divide a tile lie within one: summed from its bytes.
        let within = b <= SIDE && SIDE.is_multiple_of(b);
        let reduced = |x: u32, y: u32| {
            let (xs, ys) = (x * b..((x + 1) * b).min(iw), y * b..((y + 1) * b).min(ih));
            let n = (xs.len() * ys.len()).max(1) as u32;
            let mut sum = 0u32;
            if within {
                let t = self.tiles[((ys.start / SIDE) * self.cols + xs.start / SIDE) as usize];
                match t {
                    EMPTY => return 0,
                    FULL => return 255,
                    k => {
                        let tile = &self.data[k as usize * AREA..][..AREA];
                        for sy in ys {
                            let at = ((sy % SIDE) * SIDE + xs.start % SIDE) as usize;
                            sum += tile[at..at + xs.len()].iter().map(|&a| a as u32).sum::<u32>();
                        }
                    }
                }
                return ((sum + n / 2) / n) as u8;
            }
            for sy in ys {
                self.row(sy, xs.start, xs.end, |_, n, span| {
                    sum += match span {
                        Span::Empty => 0,
                        Span::Full => 255 * n,
                        Span::Pixels(v) => v.iter().map(|&a| a as u32).sum(),
                    }
                });
            }
            ((sum + n / 2) / n) as u8
        };
        self.made_from(w, h, b, reduced)
    }

    /// Reduced `b` times, a pixel of each block taken (its center): see
    /// `compose::Sampled`.
    pub fn sample(&self, b: u32) -> Cover {
        let (w, h) = (self.width.div_ceil(b), self.height.div_ceil(b));
        let (iw, ih) = (self.width, self.height);
        self.made_from(w, h, b, |x, y| {
            self.get((x * b + b / 2).min(iw - 1), (y * b + b / 2).min(ih - 1))
        })
    }

    /// A `w × h` cover, each pixel from a `b × b` block of this one by
    /// `at`: tiles over only empty (or full) ones of this one are so too.
    fn made_from(&self, w: u32, h: u32, b: u32, at: impl Fn(u32, u32) -> u8 + Sync) -> Cover {
        let span = SIDE * b;
        let uniform = |tx: u32, ty: u32| {
            let (c0, r0) = (tx * span / SIDE, ty * span / SIDE);
            let c1 = ((tx + 1) * span).min(self.width).div_ceil(SIDE);
            let r1 = ((ty + 1) * span).min(self.height).div_ceil(SIDE);
            let mut marks = (r0..r1).flat_map(|r| (c0..c1).map(move |c| (c, r)));
            let first = marks.next().map(|(c, r)| self.tiles[(r * self.cols + c) as usize])?;
            (matches!(first, EMPTY | FULL)
                && marks.all(|(c, r)| self.tiles[(r * self.cols + c) as usize] == first))
            .then_some(first)
        };
        Self::from_tiles(w, h, self.color, |tx, ty, out| {
            let (x0, y0) = (tx * SIDE, ty * SIDE);
            let (tw, th) = ((w - x0).min(SIDE), (h - y0).min(SIDE));
            match uniform(tx, ty) {
                Some(EMPTY) => {}
                Some(_) => {
                    for y in 0..th {
                        out[(y * SIDE) as usize..][..tw as usize].fill(255);
                    }
                }
                None => {
                    for y in 0..th {
                        for x in 0..tw {
                            out[(y * SIDE + x) as usize] = at(x0 + x, y0 + y);
                        }
                    }
                }
            }
        })
    }
}

/// A cover being made from its rows (see [`Cover::by_rows`]), top down:
/// each band of [`SIDE`] rows becomes tiles once whole.
pub struct Rows {
    cover: Cover,
    /// The band's rows, `cols × SIDE` wide (0 beyond the image).
    band: Vec<u8>,
    /// Rows given so far.
    y: u32,
}

impl Rows {
    /// The coverage of the next row (`width` bytes); ignored past the last.
    pub fn push(&mut self, coverage: &[u8]) {
        let c = &mut self.cover;
        if self.y >= c.height {
            return;
        }
        let stride = (c.cols * SIDE) as usize;
        let at = (self.y % SIDE) as usize * stride;
        let w = c.width as usize;
        self.band[at..at + w].copy_from_slice(&coverage[..w]);
        self.y += 1;
        if self.y.is_multiple_of(SIDE) || self.y == c.height {
            self.flush();
        }
    }

    /// The band's tiles, kept when neither empty nor full.
    fn flush(&mut self) {
        let c = &mut self.cover;
        let stride = (c.cols * SIDE) as usize;
        let h = (self.y - 1) % SIDE + 1;
        for tx in 0..c.cols {
            let x0 = (tx * SIDE) as usize;
            let w = (c.width - tx * SIDE).min(SIDE) as usize;
            let rows = || (0..h as usize).map(|y| &self.band[y * stride + x0..][..w]);
            if rows().all(|r| r.iter().all(|&v| v == 0)) {
                c.tiles.push(EMPTY);
            } else if rows().all(|r| r.iter().all(|&v| v == 255)) {
                c.tiles.push(FULL);
            } else {
                c.tiles.push((c.data.len() / AREA) as u32);
                for y in 0..SIDE as usize {
                    match y < h as usize {
                        true => {
                            c.data.extend_from_slice(&self.band[y * stride + x0..][..w]);
                            c.data.resize(c.data.len() + SIDE as usize - w, 0);
                        }
                        false => c.data.resize(c.data.len() + SIDE as usize, 0),
                    }
                }
            }
        }
        self.band.fill(0);
    }

    /// The cover, once every row is given.
    pub fn finish(mut self) -> Option<Cover> {
        if self.y < self.cover.height {
            return None;
        }
        self.cover.data.shrink_to_fit();
        Some(self.cover)
    }
}

/// The images made from covers (see [`Cover::to_rgba`]), counted by size
/// for the tests that check nothing makes one.
#[cfg(test)]
pub(crate) mod made {
    use std::collections::HashMap;
    use std::sync::Mutex;

    static MADE: Mutex<Option<HashMap<(u32, u32), usize>>> = Mutex::new(None);

    pub(super) fn note(c: &super::Cover) {
        let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        *made.get_or_insert_default().entry(c.dimensions()).or_default() += 1;
    }

    /// How many images were made from covers of `size` so far (tests use
    /// sizes of their own).
    pub(crate) fn count(size: (u32, u32)) -> usize {
        let made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        made.as_ref().and_then(|m| m.get(&size).copied()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::levels::reduce_gray;

    fn disc(w: u32, h: u32, r: f32) -> GrayImage {
        GrayImage::from_fn(w, h, |x, y| {
            let d = ((x as f32 - 50.0 - r).hypot(y as f32 - 40.0 - r) - r).clamp(-1.0, 1.0);
            image::Luma([((0.5 - d / 2.0) * 255.0).round() as u8])
        })
    }

    #[test]
    fn a_cover_gives_back_its_coverage_and_keeps_only_edge_tiles() {
        for (w, h) in [(130, 97), (1, 1), (32, 64), (0, 0), (500, 400)] {
            let g = disc(w, h, 30.0);
            let c = Cover::from_gray(&g, [10, 20, 30]);
            for (x, y, p) in g.enumerate_pixels() {
                assert_eq!(c.get(x, y), p.0[0]);
            }
            let rgba = c.to_rgba();
            for (p, a) in rgba.pixels().zip(g.pixels()) {
                let want = if a.0[0] > 0 { [10, 20, 30, a.0[0]] } else { [0; 4] };
                assert_eq!(p.0, want);
            }
            assert_eq!(Cover::from_rgba(&rgba, [10, 20, 30]), Some(c.clone()));
            assert_eq!(
                c.content_box(),
                crate::pixel_ops::content_box(&rgba),
                "{w}×{h}"
            );
            for b in [2, 4, 8, 64] {
                let r = c.reduce(b);
                let want = reduce_gray(&g, b);
                assert_eq!(r.dimensions(), want.dimensions());
                for (x, y, p) in want.enumerate_pixels() {
                    assert_eq!(r.get(x, y), p.0[0], "{w}×{h} /{b} at {x},{y}");
                }
            }
        }
        // A disc of radius 60 in 500 × 400: most tiles empty, some full.
        let c = Cover::from_gray(&disc(500, 400, 60.0), [0; 3]);
        assert!(c.data.len() <= 24 * AREA, "{} tiles kept", c.data.len() / AREA);
        assert!(c.tiles.contains(&FULL));
        assert_eq!(Cover::from_rgba(&c.to_rgba(), [1, 0, 0]), None);
    }

    /// A cover made a row at a time is the one made whole.
    #[test]
    fn a_cover_made_by_rows_is_the_same() {
        for (w, h) in [(130, 97), (1, 1), (32, 64), (0, 0), (500, 400), (33, 31)] {
            for g in [disc(w, h, 30.0), GrayImage::from_pixel(w, h, image::Luma([255]))] {
                let mut rows = Cover::by_rows(w, h, [10, 20, 30]);
                for y in 0..h {
                    rows.push(&g.as_raw()[(y * w) as usize..][..w as usize]);
                }
                assert_eq!(rows.finish(), Some(Cover::from_gray(&g, [10, 20, 30])), "{w}×{h}");
            }
        }
        let mut cut = Cover::by_rows(4, 4, [0; 3]);
        cut.push(&[1; 4]);
        assert_eq!(cut.finish(), None);
    }

    /// Time of [`Cover::reduce`] at the display's levels (a shape layer's
    /// first frame): `cargo test --release reduce_time -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reduce_time() {
        let (w, h) = (6000, 4000);
        let c = Cover::from_fn(w, h, [1, 2, 3], |x, y| {
            let v = x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503).rotate_left(7);
            if (x / 40 + y / 30) % 3 == 0 { (v >> 13) as u8 } else { 0 }
        });
        for b in [2, 4, 8, 16] {
            let t = std::time::Instant::now();
            let r = c.reduce(b);
            eprintln!("reduce /{b}: {:?} ({} tiles kept)", t.elapsed(), r.data.len() / AREA);
        }
    }

    /// Transparent pixels of any color (a shape rendered before they were
    /// all zero) still make the shape's cover. An image of one color makes
    /// one only if it gives back the same bytes.
    #[test]
    fn transparent_pixels_of_any_color_make_a_cover() {
        let mut image = RgbaImage::from_pixel(40, 3, image::Rgba([10, 20, 30, 0]));
        image.put_pixel(5, 1, image::Rgba([10, 20, 30, 200]));
        let c = Cover::from_rgba(&image, [10, 20, 30]).unwrap();
        assert_eq!((c.get(5, 1), c.get(6, 1)), (200, 0));
        assert_eq!(Cover::of_one_color(&image), None);
        let mut row = vec![7; 8 * 4];
        c.rgba_row(1, 3, &mut row);
        assert_eq!(&row[8..12], &[10, 20, 30, 200]);
        assert!(row[..8].iter().chain(&row[12..]).all(|&v| v == 0));
        let exact = c.to_rgba();
        assert_eq!(Cover::of_one_color(&exact), Some(c));
        let mut two = exact.clone();
        two.put_pixel(7, 2, image::Rgba([10, 20, 31, 1]));
        assert_eq!(Cover::of_one_color(&two), None);
        let empty = RgbaImage::new(9, 9);
        assert_eq!(Cover::of_one_color(&empty).map(|c| c.to_rgba()), Some(empty));
    }
}
