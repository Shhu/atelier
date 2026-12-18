//! The pixels the history keeps, in tiles shared between its states: a
//! step that changed a few pixels of a large layer keeps only the tiles
//! it changed. Whatever changed the pixels (a brush, a filter in a
//! selection, a fill, a transform), the tiles are compared, not traced:
//! each state gives back exactly the pixels it had.

use std::collections::HashMap;
use std::sync::Arc;

use image::RgbaImage;
use rayon::prelude::*;

use super::{Document, Layer, Pixels, State};

/// Side of a tile, in pixels. The tiles are aligned on a grid of the
/// canvas, so a layer whose frame changes (enlarged to be painted, cut to
/// its content) still shares them.
pub(super) const TILE: u32 = 128;

const TILE_BYTES: usize = (TILE * TILE * 4) as usize;

/// Below this size, the pixels stay whole (shared as they are).
const PACK_MIN_BYTES: usize = 4 * TILE_BYTES;

/// A layer's pixels as the history keeps them.
pub(super) struct Packed {
    size: (u32, u32),
    /// Where tile (0, 0) starts in the image: in (-TILE, 0].
    anchor: (i64, i64),
    cols: u32,
    rows: u32,
    /// Row by row; `None`: all transparent (zero bytes).
    tiles: Vec<Option<Arc<Vec<u8>>>>,
    /// Revision of the pixels held (see `Layer::rev`).
    rev: u64,
}

impl Packed {
    /// The tiles' buffers (address and size), for the history's budget.
    pub(super) fn buffers(&self, out: &mut Vec<(usize, usize)>) {
        for t in self.tiles.iter().flatten() {
            out.push((t.as_ptr() as usize, t.len()));
        }
    }

    fn tile(&self, col: i64, row: i64) -> Option<&Arc<Vec<u8>>> {
        if col < 0 || row < 0 || col >= self.cols as i64 || row >= self.rows as i64 {
            return None;
        }
        self.tiles[(row * self.cols as i64 + col) as usize].as_ref()
    }

    /// The pixels back.
    pub(super) fn unpack(&self) -> RgbaImage {
        let (w, h) = self.size;
        let mut image = RgbaImage::new(w, h);
        let row_bytes = w as usize * 4;
        if row_bytes == 0 {
            return image;
        }
        let (ax, ay) = self.anchor;
        let t = TILE as i64;
        image
            .par_chunks_exact_mut(row_bytes)
            .enumerate()
            .for_each(|(y, line)| {
                let ty = y as i64 - ay;
                let (row, in_tile) = (ty / t, (ty % t) as usize);
                for col in 0..self.cols as i64 {
                    let Some(tile) = self.tile(col, row) else {
                        continue;
                    };
                    let x0 = (ax + col * t).max(0);
                    let x1 = (ax + (col + 1) * t).min(w as i64);
                    if x1 <= x0 {
                        continue;
                    }
                    let from = (in_tile * TILE as usize + (x0 - ax - col * t) as usize) * 4;
                    let n = (x1 - x0) as usize * 4;
                    line[x0 as usize * 4..x0 as usize * 4 + n]
                        .copy_from_slice(&tile[from..from + n]);
                }
            });
        image
    }
}

/// The image's top-left corner in the grid's tile (0, 0): in (-TILE, 0],
/// the grid starting at `grid` in the canvas, the image at `offset`.
fn anchor_of(grid: (i64, i64), offset: (i64, i64)) -> (i64, i64) {
    let t = TILE as i64;
    let a = |g: i64, o: i64| match (g - o).rem_euclid(t) {
        0 => 0,
        r => r - t,
    };
    (a(grid.0, offset.0), a(grid.1, offset.1))
}

/// Packs `image` (at `offset` in the canvas, revision `rev`), sharing
/// with `prev` (the same layer in a neighbouring state, at its offset)
/// the tiles that hold the same bytes.
fn pack(
    image: &RgbaImage,
    offset: (i64, i64),
    rev: u64,
    prev: Option<(&Packed, (i64, i64))>,
) -> Packed {
    let (w, h) = image.dimensions();
    let t = TILE as i64;
    // On the grid of `prev` when there is one, so that its tiles match.
    let grid = prev.map_or((0, 0), |(p, o)| (o.0 + p.anchor.0, o.1 + p.anchor.1));
    let anchor = anchor_of(grid, offset);
    let cols = (w as u64 + anchor.0.unsigned_abs()).div_ceil(TILE as u64) as u32;
    let rows = (h as u64 + anchor.1.unsigned_abs()).div_ceil(TILE as u64) as u32;
    let raw = image.as_raw();
    let tiles = (0..cols as usize * rows as usize)
        .into_par_iter()
        .map_init(
            || vec![0u8; TILE_BYTES],
            |buf, i| {
                let (col, row) = ((i % cols as usize) as i64, (i / cols as usize) as i64);
                let (tx, ty) = (anchor.0 + col * t, anchor.1 + row * t);
                let (x0, x1) = (tx.max(0), (tx + t).min(w as i64));
                let (y0, y1) = (ty.max(0), (ty + t).min(h as i64));
                let partial = x0 > tx || x1 < tx + t || y0 > ty || y1 < ty + t;
                if partial {
                    buf.fill(0);
                }
                let mut empty = true;
                for y in y0..y1 {
                    let from = (y as usize * w as usize + x0 as usize) * 4;
                    let n = (x1 - x0) as usize * 4;
                    let line = &raw[from..from + n];
                    empty &= line.iter().all(|&b| b == 0);
                    let to = ((y - ty) as usize * TILE as usize + (x0 - tx) as usize) * 4;
                    buf[to..to + n].copy_from_slice(line);
                }
                if empty {
                    return None;
                }
                // The same tile of the canvas in `prev`.
                let shared = prev.and_then(|(p, o)| {
                    let (px, py) = (
                        offset.0 + tx - o.0 - p.anchor.0,
                        offset.1 + ty - o.1 - p.anchor.1,
                    );
                    p.tile(px.div_euclid(t), py.div_euclid(t))
                });
                match shared {
                    Some(s) if s[..] == buf[..] => Some(Arc::clone(s)),
                    _ => Some(Arc::new(buf.clone())),
                }
            },
        )
        .collect();
    Packed {
        size: (w, h),
        anchor,
        cols,
        rows,
        tiles,
        rev,
    }
}

/// An empty image, standing for the pixels of a packed layer.
fn no_pixels() -> Pixels {
    Pixels::Image(Arc::new(RgbaImage::new(0, 0)))
}

/// The image of a layer the history could pack: a shape's cover stays
/// shared whole between the states.
fn image_of(l: &Layer) -> Option<&Arc<RgbaImage>> {
    match &l.pixels {
        Pixels::Image(i) if i.as_raw().len() >= PACK_MIN_BYTES => Some(i),
        _ => None,
    }
}

/// Identifies the pixels of a layer (shared or not with another state).
fn pixels_id(l: &Layer) -> usize {
    match &l.pixels {
        Pixels::Image(i) => Arc::as_ptr(i) as usize,
        Pixels::Cover(c, _) => Arc::as_ptr(c) as usize,
    }
}

/// What a state holds of each layer (by id): the revision of its pixels,
/// and their tiles with the layer's place when they are packed.
pub(super) type Near = HashMap<u64, (u64, Option<(Arc<Packed>, (i64, i64))>)>;

impl State {
    /// See [`Near`].
    pub(super) fn near(&self) -> Near {
        let packed = |i: usize| self.packed.get(i).cloned().flatten();
        self.layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let rev = packed(i).map_or(l.rev, |p| p.rev);
                (l.id, (rev, packed(i).map(|p| (p, l.offset))))
            })
            .collect()
    }

    /// Packs the pixels of the layers edited since `near` (a neighbouring
    /// state: they are likely to be edited again, and the current ones
    /// then no longer need copying), sharing with it the tiles that hold
    /// the same bytes. A layer whose pixels are those `near` packed shares
    /// them whole; the others stay shared with the current state.
    pub(super) fn pack(&mut self, near: &Near) {
        self.pack_where(near, |l, n| {
            n.is_some_and(|(rev, packed)| rev != l.rev || packed)
        });
    }

    /// Packs the layers `which` picks (given what `near` holds of them).
    pub(super) fn pack_where(
        &mut self,
        near: &Near,
        which: impl Fn(&Layer, Option<(u64, bool)>) -> bool,
    ) {
        self.packed.resize(self.layers.len(), None);
        for (layer, slot) in self.layers.iter_mut().zip(&mut self.packed) {
            let Some(image) = image_of(layer).filter(|_| slot.is_none()) else {
                continue;
            };
            let n = near.get(&layer.id);
            if !which(layer, n.map(|(rev, p)| (*rev, p.is_some()))) {
                continue;
            }
            let prev = n.and_then(|(_, p)| p.as_ref());
            let packed = match prev {
                Some((p, _)) if p.rev == layer.rev && p.size == image.dimensions() => Arc::clone(p),
                _ => Arc::new(pack(
                    image,
                    layer.offset,
                    layer.rev,
                    prev.map(|(p, o)| (&**p, *o)),
                )),
            };
            layer.pixels = no_pixels();
            *slot = Some(packed);
        }
    }

    /// Gives its layers their pixels back, taking those of `live` (the
    /// layers shown now) that are the same rather than copies.
    pub(super) fn unpack(&mut self, live: &[Layer]) {
        if self.packed.iter().all(Option::is_none) {
            return;
        }
        let revs: HashMap<u64, &Arc<RgbaImage>> = live
            .iter()
            .filter_map(|l| match &l.pixels {
                Pixels::Image(i) => Some((l.rev, i)),
                Pixels::Cover(..) => None,
            })
            .collect();
        for (layer, slot) in self.layers.iter_mut().zip(&mut self.packed) {
            let Some(p) = slot.take() else {
                continue;
            };
            layer.pixels = Pixels::Image(match revs.get(&p.rev) {
                Some(&image) if image.dimensions() == p.size => Arc::clone(image),
                _ => Arc::new(p.unpack()),
            });
        }
        self.packed.clear();
    }
}

impl Document {
    /// Packs the pixels the steps keep alone, no longer shared with the
    /// current state (their layer was edited since), each sharing its
    /// tiles with a neighbouring step's.
    pub(super) fn pack_unshared(&mut self) {
        let mut live: HashMap<u64, usize> = self.layers.iter().map(|l| (l.id, pixels_id(l))).collect();
        if let Some(real) = &self.swapped {
            live.insert(real.id, pixels_id(real));
        }
        let unshared = |l: &Layer, _: Option<(u64, bool)>| live.get(&l.id) != Some(&pixels_id(l));
        let steps = self.undo.make_contiguous();
        // From the newest: a step finds its newer neighbour packed.
        for k in (0..steps.len()).rev() {
            let alone = |s: &State| {
                s.layers.iter().enumerate().any(|(i, l)| {
                    s.packed.get(i).is_none_or(Option::is_none)
                        && image_of(l).is_some()
                        && unshared(l, None)
                })
            };
            if !alone(&steps[k].state) {
                continue;
            }
            let mut near = match k.checked_sub(1) {
                Some(older) => steps[older].state.near(),
                None => Near::new(),
            };
            if let Some(newer) = steps.get(k + 1) {
                for (id, entry) in newer.state.near() {
                    if entry.1.is_some() || !near.contains_key(&id) {
                        near.insert(id, entry);
                    }
                }
            }
            steps[k].state.pack_where(&near, unshared);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: u32, h: u32, seed: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503) ^ seed).rotate_left(5);
            image::Rgba([
                v as u8,
                (v >> 8) as u8,
                (v >> 16) as u8,
                (v >> 24) as u8 | 1,
            ])
        })
    }

    #[test]
    fn packing_gives_the_same_bytes_back_at_any_offset() {
        for &(w, h, ox, oy) in &[
            (300, 200, 0, 0),
            (257, 129, -37, 300),
            (1, 700, 129, -1),
            (0, 0, 5, 5),
        ] {
            let image = noise(w, h, 7);
            let p = pack(&image, (ox, oy), 1, None);
            assert_eq!(p.unpack().as_raw(), image.as_raw(), "{w}x{h} at {ox},{oy}");
        }
    }

    #[test]
    fn transparent_tiles_take_nothing() {
        let mut image = RgbaImage::new(1000, 1000);
        image.put_pixel(500, 500, image::Rgba([1, 2, 3, 4]));
        let p = pack(&image, (0, 0), 1, None);
        let mut buffers = Vec::new();
        p.buffers(&mut buffers);
        assert_eq!(buffers.len(), 1);
        assert_eq!(p.unpack().as_raw(), image.as_raw());
    }

    #[test]
    fn unchanged_tiles_are_shared_even_when_the_frame_moves() {
        let before = noise(1000, 800, 3);
        let a = pack(&before, (10, 20), 1, None);
        // A dab, then the frame enlarged by 300 px on the left and top.
        let mut after = RgbaImage::new(1300, 1100);
        image::imageops::replace(&mut after, &before, 300, 300);
        for y in 600..620 {
            for x in 600..620 {
                after.put_pixel(x, y, image::Rgba([9, 9, 9, 255]));
            }
        }
        let b = pack(&after, (10 - 300, 20 - 300), 2, Some((&a, (10, 20))));
        assert_eq!(b.unpack().as_raw(), after.as_raw());
        let (mut ta, mut tb) = (Vec::new(), Vec::new());
        a.buffers(&mut ta);
        b.buffers(&mut tb);
        let new = tb.iter().filter(|t| !ta.contains(t)).count();
        assert!(new <= 4, "{new} tiles copied for a 20 px dab");
    }
}
