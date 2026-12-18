//! The pixels the history keeps, in tiles shared between its states: a
//! step that changed a few pixels of a large layer keeps only the tiles
//! it changed. Whatever changed the pixels (a brush, a filter in a
//! selection, a fill, a transform), the tiles are compared, not traced:
//! each state gives back exactly the pixels it had.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// The bytes of a document's history tiles, kept up to date as tiles are
/// made and dropped (the history's memory without going over each tile).
pub(super) type TileBytes = Arc<AtomicUsize>;

/// The bytes of a tile, counted in its document's [`TileBytes`].
pub(super) struct Tile {
    bytes: Vec<u8>,
    count: TileBytes,
}

impl Tile {
    fn new(bytes: Vec<u8>, count: &TileBytes) -> Arc<Self> {
        count.fetch_add(bytes.len(), Ordering::Relaxed);
        Arc::new(Self {
            bytes,
            count: Arc::clone(count),
        })
    }
}

impl Drop for Tile {
    fn drop(&mut self) {
        self.count.fetch_sub(self.bytes.len(), Ordering::Relaxed);
    }
}

impl std::ops::Deref for Tile {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(test)]
thread_local! {
    /// Tiles gone over to count the history's memory (see [`Packed::buffers`]).
    pub(super) static TILES_COUNTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A layer's pixels as the history keeps them.
pub(super) struct Packed {
    size: (u32, u32),
    /// Where tile (0, 0) starts in the image: in (-TILE, 0].
    anchor: (i64, i64),
    cols: u32,
    rows: u32,
    /// Row by row; `None`: all transparent (zero bytes).
    tiles: Vec<Option<Arc<Tile>>>,
    /// Revision of the pixels held (see `Layer::rev`).
    rev: u64,
}

impl Packed {
    /// The tiles' buffers (address and size), for the history's budget.
    pub(super) fn buffers(&self, out: &mut Vec<(usize, usize)>) {
        #[cfg(test)]
        TILES_COUNTED.with(|c| c.set(c.get() + self.tiles.len()));
        for t in self.tiles.iter().flatten() {
            out.push((t.as_ptr() as usize, t.len()));
        }
    }

    fn tile(&self, col: i64, row: i64) -> Option<&Arc<Tile>> {
        if col < 0 || row < 0 || col >= self.cols as i64 || row >= self.rows as i64 {
            return None;
        }
        self.tiles[(row * self.cols as i64 + col) as usize].as_ref()
    }

    /// The pixels back.
    pub(super) fn unpack(&self) -> RgbaImage {
        let (w, h) = self.size;
        let mut image = RgbaImage::new(w, h);
        self.write_into(&mut image, false);
        image
    }

    /// Writes its pixels into `image` (of its size); `clear`: the
    /// transparent tiles too (`image` holds other pixels).
    fn write_into(&self, image: &mut RgbaImage, clear: bool) {
        let w = self.size.0;
        let row_bytes = w as usize * 4;
        if row_bytes == 0 {
            return;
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
                    let x0 = (ax + col * t).max(0);
                    let x1 = (ax + (col + 1) * t).min(w as i64);
                    if x1 <= x0 {
                        continue;
                    }
                    let n = (x1 - x0) as usize * 4;
                    let to = &mut line[x0 as usize * 4..x0 as usize * 4 + n];
                    match self.tile(col, row) {
                        Some(tile) => {
                            let from = (in_tile * TILE as usize + (x0 - ax - col * t) as usize) * 4;
                            to.copy_from_slice(&tile[from..from + n]);
                        }
                        None if clear => to.fill(0),
                        None => {}
                    }
                }
            });
    }

    /// A stand-in for these pixels, holding none of them: what a step
    /// holds while they are being swapped (see [`Document::swap_state`]).
    fn marker(&self) -> Arc<Packed> {
        Arc::new(Packed {
            size: self.size,
            anchor: self.anchor,
            cols: 0,
            rows: 0,
            tiles: Vec::new(),
            rev: self.rev,
        })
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
    count: &TileBytes,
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
                    _ => Some(Tile::new(buf.clone(), count)),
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

/// Writes the pixels `target` holds into `image` (other pixels of the
/// same layer, of the same size, revision `rev`), only in the tiles where
/// they differ, and returns those of `image` packed on the grid of
/// `target`: the tiles that hold the same bytes are shared, and those
/// only `target` holds take the pixels they give (nothing is allocated
/// for them). The work follows the change: a tile that differs from its
/// first line on costs one exchange of bytes.
fn swap_in(image: &mut RgbaImage, rev: u64, mut target: Packed, count: &TileBytes) -> Packed {
    let (w, h) = image.dimensions();
    debug_assert_eq!((w, h), target.size);
    let row_bytes = w as usize * 4;
    let t = TILE as i64;
    let (ax, ay) = target.anchor;
    let cols = (target.cols as usize).max(1);
    // The image in bands of a tile's height, one per row of tiles.
    let mut bands = Vec::with_capacity(target.rows as usize);
    let mut rest: &mut [u8] = image;
    for row in 0..target.rows as i64 {
        let y0 = (ay + row * t).max(0);
        let y1 = (ay + (row + 1) * t).min(h as i64);
        let n = (y1 - y0).max(0) as usize * row_bytes;
        let (band, after) = std::mem::take(&mut rest).split_at_mut(n);
        bands.push((row, y0, band));
        rest = after;
    }
    let rows: Vec<Vec<Option<Arc<Tile>>>> = target
        .tiles
        .par_chunks_mut(cols)
        .zip(bands)
        .map(|(tiles, (row, y0, band))| {
            let ty = ay + row * t;
            let lines = band.len() / row_bytes.max(1);
            tiles
                .iter_mut()
                .enumerate()
                .map(|(col, tile)| {
                    let tx = ax + col as i64 * t;
                    let (x0, x1) = (tx.max(0), (tx + t).min(w as i64));
                    let n = (x1 - x0).max(0) as usize * 4;
                    // Where line `r` of the band is, in the image and in the tile.
                    let at = |r: usize| r * row_bytes + x0 as usize * 4;
                    let from = |r: usize| {
                        ((y0 + r as i64 - ty) as usize * TILE as usize + (x0 - tx) as usize) * 4
                    };
                    let same = (0..lines).all(|r| {
                        let line = &band[at(r)..at(r) + n];
                        match tile {
                            Some(old) => *line == old[from(r)..from(r) + n],
                            None => line.iter().all(|&b| b == 0),
                        }
                    });
                    if same {
                        return tile.clone();
                    }
                    if let Some(own) = tile.as_mut().and_then(Arc::get_mut) {
                        // Only `target` holds it: the bytes change places.
                        for r in 0..lines {
                            band[at(r)..at(r) + n]
                                .swap_with_slice(&mut own.bytes[from(r)..from(r) + n]);
                        }
                        return tile.take().filter(|own| own.iter().any(|&b| b != 0));
                    }
                    let mut buf = vec![0u8; TILE_BYTES];
                    let mut empty = true;
                    for r in 0..lines {
                        let line = &mut band[at(r)..at(r) + n];
                        empty &= line.iter().all(|&b| b == 0);
                        buf[from(r)..from(r) + n].copy_from_slice(line);
                        match tile {
                            Some(old) => line.copy_from_slice(&old[from(r)..from(r) + n]),
                            None => line.fill(0),
                        }
                    }
                    (!empty).then(|| Tile::new(buf, count))
                })
                .collect()
        })
        .collect();
    Packed {
        size: target.size,
        anchor: target.anchor,
        cols: target.cols,
        rows: target.rows,
        tiles: rows.into_iter().flatten().collect(),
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

/// The pixels of `layers` that `p` packs, if one of them has them.
fn same_pixels(layers: &[Layer], p: &Packed) -> Option<Arc<RgbaImage>> {
    layers.iter().find_map(|l| match &l.pixels {
        Pixels::Image(i) if l.rev == p.rev && i.dimensions() == p.size => Some(Arc::clone(i)),
        _ => None,
    })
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
    pub(super) fn pack(&mut self, near: &Near, count: &TileBytes) {
        self.pack_where(near, count, |l, n| {
            n.is_some_and(|(rev, packed)| rev != l.rev || packed)
        });
    }

    /// Packs the layers `which` picks (given what `near` holds of them).
    pub(super) fn pack_where(
        &mut self,
        near: &Near,
        count: &TileBytes,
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
                    count,
                )),
            };
            layer.pixels = no_pixels();
            *slot = Some(packed);
        }
    }
}

impl Document {
    /// The states of the history (undone ones and those kept aside too).
    fn history_states_mut(&mut self) -> impl Iterator<Item = &mut State> {
        let dropped = self.dropped_redo.iter_mut().flat_map(|(_, s)| s.iter_mut());
        let evicted = self.evicted.iter_mut().map(|(_, s, _)| s);
        let steps = self.undo.iter_mut().chain(self.redo.iter_mut());
        steps.chain(dropped).chain(evicted).map(|s| &mut s.state)
    }

    /// Gives the layers just restored their pixels back (`packed`, by
    /// index), sharing those of `previous` (the state left) that are the
    /// same, unpacking the others.
    pub(super) fn unpack_restored(
        &mut self,
        packed: Vec<Option<Arc<Packed>>>,
        previous: &State,
    ) {
        for (i, slot) in packed.into_iter().enumerate() {
            let Some(p) = slot else {
                continue;
            };
            let image = same_pixels(&previous.layers, &p).unwrap_or_else(|| Arc::new(p.unpack()));
            self.layers[i].pixels = Pixels::Image(image);
        }
    }

    /// [`Self::unpack_restored`] for an undo or a redo: `previous` stays
    /// in the history. A layer packed there whose pixels were shown at
    /// the same size gets them in that buffer, only where they differ,
    /// and `previous` keeps the pixels it had packed in exchange: nothing
    /// as large as a layer is allocated nor copied. The other layers of
    /// `previous` stay as they are (a swap). Then no step keeps the pixels
    /// shown packed apart (a second copy): they share them.
    pub(super) fn swap_pixels(&mut self, packed: Vec<Option<Arc<Packed>>>, previous: &mut State) {
        for (i, slot) in packed.into_iter().enumerate() {
            let Some(p) = slot else {
                continue;
            };
            let image = match same_pixels(&previous.layers, &p) {
                Some(image) => image,
                None => self.swap_layer(i, p, previous),
            };
            self.layers[i].pixels = Pixels::Image(image);
        }
        self.share_live();
    }

    /// The pixels `p` packs for layer `i`, written in place of those of
    /// the same layer in `previous` when it can (see [`Self::swap_pixels`]).
    fn swap_layer(&mut self, i: usize, p: Arc<Packed>, previous: &mut State) -> Arc<RgbaImage> {
        let id = self.layers[i].id;
        let offset = self.layers[i].offset;
        let Some(j) = previous.layers.iter().position(|l| {
            l.id == id && matches!(&l.pixels, Pixels::Image(o) if o.dimensions() == p.size)
        }) else {
            return Arc::new(p.unpack());
        };
        previous.packed.resize(previous.layers.len(), None);
        if previous.packed[j].is_some() {
            return Arc::new(p.unpack());
        }
        let Pixels::Image(mut out) = std::mem::replace(&mut previous.layers[j].pixels, no_pixels())
        else {
            unreachable!("an image above");
        };
        let (rev, place) = (previous.layers[j].rev, previous.layers[j].offset);
        // The steps holding the pixels shown, or those restored packed, let
        // go of them while they change places.
        let (out_mark, p_mark) = (p.marker(), p.marker());
        let (out_ptr, p_ptr) = (Arc::as_ptr(&out), Arc::as_ptr(&p));
        for s in self.history_states_mut() {
            for k in 0..s.layers.len() {
                let slot = s.packed.get(k).cloned().flatten();
                let held = matches!(&s.layers[k].pixels, Pixels::Image(img) if Arc::as_ptr(img) == out_ptr);
                let mark = match slot {
                    Some(q) if Arc::as_ptr(&q) == p_ptr => &p_mark,
                    None if held => {
                        s.layers[k].pixels = no_pixels();
                        &out_mark
                    }
                    _ => continue,
                };
                s.packed.resize(s.layers.len(), None);
                s.packed[k] = Some(Arc::clone(mark));
            }
        }
        let (kept, image) = if Arc::get_mut(&mut out).is_some() {
            // Its tiles held elsewhere too are copied, not taken.
            let target = Arc::try_unwrap(p).unwrap_or_else(|shared| Packed {
                size: shared.size,
                anchor: shared.anchor,
                cols: shared.cols,
                rows: shared.rows,
                tiles: shared.tiles.clone(),
                rev: shared.rev,
            });
            let buffer = Arc::get_mut(&mut out).expect("checked above");
            let kept = swap_in(buffer, rev, target, &self.tile_bytes);
            (Arc::new(kept), out)
        } else {
            // Held elsewhere too: unpacked apart.
            let kept = pack(&out, place, rev, Some((&p, offset)), &self.tile_bytes);
            (Arc::new(kept), Arc::new(p.unpack()))
        };
        previous.packed[j] = Some(Arc::clone(&kept));
        let (out_mark, p_mark) = (Arc::as_ptr(&out_mark), Arc::as_ptr(&p_mark));
        for s in self.history_states_mut() {
            for k in 0..s.packed.len() {
                let Some(q) = &s.packed[k] else {
                    continue;
                };
                if Arc::as_ptr(q) == out_mark {
                    s.packed[k] = Some(Arc::clone(&kept));
                } else if Arc::as_ptr(q) == p_mark {
                    s.packed[k] = None;
                    s.layers[k].pixels = Pixels::Image(Arc::clone(&image));
                }
            }
        }
        image
    }

    /// The steps that keep packed the pixels a layer shows share them
    /// instead: the history holds no second copy of them.
    fn share_live(&mut self) {
        let live: HashMap<u64, Arc<RgbaImage>> = self
            .layers
            .iter()
            .filter_map(|l| image_of(l).map(|i| (l.rev, Arc::clone(i))))
            .collect();
        if live.is_empty() {
            return;
        }
        for s in self.history_states_mut() {
            for (layer, slot) in s.layers.iter_mut().zip(&mut s.packed) {
                if let Some(p) = slot
                    && let Some(image) = live.get(&p.rev)
                    && image.dimensions() == p.size
                {
                    layer.pixels = Pixels::Image(Arc::clone(image));
                    *slot = None;
                }
            }
        }
    }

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
            steps[k].state.pack_where(&near, &self.tile_bytes, unshared);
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
        let count = TileBytes::default();
        for &(w, h, ox, oy) in &[
            (300, 200, 0, 0),
            (257, 129, -37, 300),
            (1, 700, 129, -1),
            (0, 0, 5, 5),
        ] {
            let image = noise(w, h, 7);
            let p = pack(&image, (ox, oy), 1, None, &count);
            assert_eq!(p.unpack().as_raw(), image.as_raw(), "{w}x{h} at {ox},{oy}");
        }
    }

    #[test]
    fn transparent_tiles_take_nothing() {
        let count = TileBytes::default();
        let mut image = RgbaImage::new(1000, 1000);
        image.put_pixel(500, 500, image::Rgba([1, 2, 3, 4]));
        let p = pack(&image, (0, 0), 1, None, &count);
        let mut buffers = Vec::new();
        p.buffers(&mut buffers);
        assert_eq!(buffers.len(), 1);
        assert_eq!(p.unpack().as_raw(), image.as_raw());
    }

    #[test]
    fn unchanged_tiles_are_shared_even_when_the_frame_moves() {
        let count = TileBytes::default();
        let before = noise(1000, 800, 3);
        let a = pack(&before, (10, 20), 1, None, &count);
        // A dab, then the frame enlarged by 300 px on the left and top.
        let mut after = RgbaImage::new(1300, 1100);
        image::imageops::replace(&mut after, &before, 300, 300);
        for y in 600..620 {
            for x in 600..620 {
                after.put_pixel(x, y, image::Rgba([9, 9, 9, 255]));
            }
        }
        let b = pack(&after, (10 - 300, 20 - 300), 2, Some((&a, (10, 20))), &count);
        assert_eq!(b.unpack().as_raw(), after.as_raw());
        let (mut ta, mut tb) = (Vec::new(), Vec::new());
        a.buffers(&mut ta);
        b.buffers(&mut tb);
        let new = tb.iter().filter(|t| !ta.contains(t)).count();
        assert!(new <= 4, "{new} tiles copied for a 20 px dab");
    }

    /// Swapped in, packed pixels go into the buffer of others and take
    /// theirs: both exact, the unchanged tiles shared, the changed ones
    /// taken over (none made) unless held elsewhere too.
    #[test]
    fn swapping_in_exchanges_only_the_tiles_that_differ() {
        let count = TileBytes::default();
        let bytes = || count.load(Ordering::Relaxed);
        for &(w, h, ox, oy) in &[(1000, 700, 0, 0), (777, 513, -37, 61)] {
            let a = noise(w, h, 1);
            let mut b = a.clone();
            // A dab, a transparent band, and a band of new pixels.
            for y in 100..140 {
                for x in 200..240 {
                    b.put_pixel(x, y, image::Rgba([1, 2, 3, 4]));
                }
            }
            for y in 300..420 {
                for x in 0..w {
                    b.put_pixel(x, y, image::Rgba([0; 4]));
                }
            }
            let c = noise(w, h, 2);
            for (target, shared) in [(&b, false), (&c, false), (&c, true)] {
                let older = pack(&a, (ox, oy), 1, None, &count);
                let packed = pack(target, (ox, oy), 2, Some((&older, (ox, oy))), &count);
                let held = shared.then(|| packed.tiles.clone());
                // Where `older` had tiles `target` lacks, `a`'s bytes need new ones.
                let gone = packed.tiles.iter().zip(&older.tiles);
                let gone = gone.filter(|(p, o)| p.is_none() && o.is_some()).count();
                let unchanged: Vec<bool> = packed.tiles.iter().zip(&older.tiles).map(|(p, o)| match (p, o) {
                    (Some(p), Some(o)) => Arc::ptr_eq(p, o),
                    _ => false,
                }).collect();
                let before = bytes();
                let mut image = a.clone();
                let kept = swap_in(&mut image, 1, packed, &count);
                assert!(image.as_raw() == target.as_raw(), "{w}x{h}");
                assert!(kept.unpack().as_raw() == a.as_raw(), "{w}x{h}");
                for (i, &u) in unchanged.iter().enumerate() {
                    if u {
                        let (k, o) = (kept.tiles[i].as_ref(), older.tiles[i].as_ref());
                        assert!(Arc::ptr_eq(k.unwrap(), o.unwrap()), "tile {i} shared");
                    }
                }
                if !shared {
                    let bound = before + gone * TILE_BYTES;
                    assert!(bytes() <= bound, "{} > {bound}", bytes());
                }
                drop(held);
            }
        }
        assert_eq!(bytes(), 0, "every tile counted out");
    }
}
