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

    /// The same tiles, shared.
    fn clone_tiles(&self) -> Packed {
        Packed {
            size: self.size,
            anchor: self.anchor,
            cols: self.cols,
            rows: self.rows,
            tiles: self.tiles.clone(),
            rev: self.rev,
        }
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

/// Tasks that fill a layer's new tiles at most: copying is bound by the
/// memory, and a few tasks already reach it (the others stay free for
/// the frames). Their memory is asked for beforehand on one thread (see
/// [`pack`]).
const MAKING_TASKS: usize = 4;

/// Tasks that compare a layer's tiles at most (reading only).
const READING_TASKS: usize = 8;

/// The fewest items of `n` a task takes so that at most `tasks` share them.
fn per_task(n: usize, tasks: usize) -> usize {
    n.div_ceil(tasks).max(1)
}

/// A layer's pixels kept apart from the current state stay whole rather
/// than packed when more than this share of their bytes would go into
/// new tiles (a change of the whole layer): packing would only copy them.
const WHOLE_ABOVE: (usize, usize) = (3, 4);

/// The bytes past which packing `image` makes too many new tiles (see
/// [`WHOLE_ABOVE`]).
fn whole_above(image: &RgbaImage) -> usize {
    image.as_raw().len() / WHOLE_ABOVE.1 * WHOLE_ABOVE.0
}

/// A tile of a grid over an image: its corner in the image, and the part
/// of it inside the image (`x0..x1`, `y0..y1`).
#[derive(Clone, Copy)]
struct Spot {
    tx: i64,
    ty: i64,
    x0: i64,
    x1: i64,
    y0: i64,
    y1: i64,
}

impl Spot {
    /// Tile (`col`, `row`) of the grid anchored at `anchor` over an image
    /// of `size`.
    fn of(anchor: (i64, i64), col: i64, row: i64, size: (u32, u32)) -> Self {
        let t = TILE as i64;
        let (tx, ty) = (anchor.0 + col * t, anchor.1 + row * t);
        Self {
            tx,
            ty,
            x0: tx.max(0),
            x1: (tx + t).min(i64::from(size.0)),
            y0: ty.max(0),
            y1: (ty + t).min(i64::from(size.1)),
        }
    }

    /// Bytes of a line of the image in the tile.
    fn len(&self) -> usize {
        (self.x1 - self.x0).max(0) as usize * 4
    }

    /// Where line `y` of the image starts in the tile.
    fn at(&self, y: i64) -> usize {
        ((y - self.ty) as usize * TILE as usize + (self.x0 - self.tx) as usize) * 4
    }

    fn partial(&self) -> bool {
        let t = TILE as i64;
        self.x0 > self.tx || self.x1 < self.tx + t || self.y0 > self.ty || self.y1 < self.ty + t
    }

    /// Whether the lines of the image `line` gives (by `y`) are all
    /// transparent (zero bytes).
    fn empty<'a>(&self, line: impl Fn(i64) -> &'a [u8]) -> bool {
        (self.y0..self.y1).all(|y| line(y).iter().all(|&b| b == 0))
    }

    /// Whether `tile` holds exactly the lines `line` gives, and nothing
    /// outside the image.
    fn held_by<'a>(&self, tile: &[u8], line: impl Fn(i64) -> &'a [u8]) -> bool {
        let n = self.len();
        let same = (self.y0..self.y1).all(|y| {
            let at = self.at(y);
            tile[at..at + n] == *line(y)
        });
        if !same || !self.partial() {
            return same;
        }
        let left = ((self.x0 - self.tx).max(0) as usize * 4).min(TILE as usize * 4);
        let right = ((self.x1 - self.tx).max(0) as usize * 4).max(left);
        let zero = |b: &[u8]| b.iter().all(|&b| b == 0);
        tile.chunks_exact(TILE as usize * 4)
            .enumerate()
            .all(|(r, row)| {
                let y = self.ty + r as i64;
                if y < self.y0 || y >= self.y1 {
                    zero(row)
                } else {
                    zero(&row[..left]) && zero(&row[right..])
                }
            })
    }

    /// A tile holding the lines `line` gives (zeros outside the image).
    fn copied<'a>(&self, mut bytes: Vec<u8>, line: impl Fn(i64) -> &'a [u8]) -> Vec<u8> {
        bytes.clear();
        if !self.partial() {
            for y in self.y0..self.y1 {
                bytes.extend_from_slice(line(y));
            }
            return bytes;
        }
        bytes.resize(TILE_BYTES, 0);
        let n = self.len();
        for y in self.y0..self.y1 {
            let at = self.at(y);
            bytes[at..at + n].copy_from_slice(line(y));
        }
        bytes
    }
}

/// The same layer packed in other states, each at its place: their tiles
/// are shared by those that hold the same bytes.
pub(super) type Twins<'a> = [(&'a Packed, (i64, i64))];

/// A tile of `twins` holding exactly the lines `line` gives, `spot` being
/// at `corner` in the canvas. `seen`: room for the tiles tried.
fn twin<'a, 'b>(
    twins: &Twins<'a>,
    corner: (i64, i64),
    spot: &Spot,
    line: impl Fn(i64) -> &'b [u8] + Copy,
    seen: &mut Vec<usize>,
) -> Option<Arc<Tile>> {
    let t = TILE as i64;
    seen.clear();
    for (p, o) in twins {
        let (x, y) = (corner.0 - o.0 - p.anchor.0, corner.1 - o.1 - p.anchor.1);
        if x.rem_euclid(t) != 0 || y.rem_euclid(t) != 0 {
            continue;
        }
        let Some(tile) = p.tile(x.div_euclid(t), y.div_euclid(t)) else {
            continue;
        };
        let at = Arc::as_ptr(tile) as usize;
        if seen.contains(&at) {
            continue;
        }
        seen.push(at);
        if spot.held_by(tile, line) {
            return Some(Arc::clone(tile));
        }
    }
    None
}

/// What a tile of packed pixels needs.
enum Made {
    /// Nothing: all transparent.
    Empty,
    /// Another state's tile.
    Twin(Arc<Tile>),
    /// A tile of its own.
    New,
}

/// Packs `image` (at `offset` in the canvas, revision `rev`), sharing
/// with `twins` the tiles that hold the same bytes, on the grid of the
/// first of them. `None` if more than `most_new` bytes would go into new
/// tiles.
fn pack(
    image: &RgbaImage,
    offset: (i64, i64),
    rev: u64,
    twins: &Twins,
    count: &TileBytes,
    most_new: Option<usize>,
) -> Option<Packed> {
    let (w, h) = image.dimensions();
    // On the grid of the first twin when there is one, so that its tiles match.
    let grid = twins
        .first()
        .map_or((0, 0), |(p, o)| (o.0 + p.anchor.0, o.1 + p.anchor.1));
    let anchor = anchor_of(grid, offset);
    let cols = (w as u64 + anchor.0.unsigned_abs()).div_ceil(TILE as u64) as u32;
    let rows = (h as u64 + anchor.1.unsigned_abs()).div_ceil(TILE as u64) as u32;
    let raw = image.as_raw();
    let n = cols as usize * rows as usize;
    let spot = |i: usize| {
        Spot::of(
            anchor,
            (i % cols as usize) as i64,
            (i / cols as usize) as i64,
            (w, h),
        )
    };
    let line = move |s: Spot| {
        move |y: i64| {
            let from = (y as usize * w as usize + s.x0 as usize) * 4;
            &raw[from..from + s.len()]
        }
    };
    let made: Vec<Made> = (0..n)
        .into_par_iter()
        .with_min_len(per_task(n, READING_TASKS))
        .map_init(Vec::new, |seen, i| {
            let s = spot(i);
            if s.empty(line(s)) {
                return Made::Empty;
            }
            let corner = (offset.0 + s.tx, offset.1 + s.ty);
            match twin(twins, corner, &s, line(s), seen) {
                Some(tile) => Made::Twin(tile),
                None => Made::New,
            }
        })
        .collect();
    let new = made.iter().filter(|m| matches!(m, Made::New)).count();
    if most_new.is_some_and(|most| new * TILE_BYTES > most) {
        return None;
    }
    // The new tiles' memory, asked for on this thread: from several, the
    // allocator growing its heaps and the first writes to their pages
    // wait on one another (five to ten times slower).
    let made: Vec<(Made, Vec<u8>)> = made
        .into_iter()
        .map(|m| {
            let room = if matches!(m, Made::New) {
                Vec::with_capacity(TILE_BYTES)
            } else {
                Vec::new()
            };
            (m, room)
        })
        .collect();
    let tiles = made
        .into_par_iter()
        .with_min_len(per_task(n, MAKING_TASKS))
        .enumerate()
        .map(|(i, (m, room))| match m {
            Made::Empty => None,
            Made::Twin(tile) => Some(tile),
            Made::New => {
                let s = spot(i);
                Some(Tile::new(s.copied(room, line(s)), count))
            }
        })
        .collect();
    Some(Packed {
        size: (w, h),
        anchor,
        cols,
        rows,
        tiles,
        rev,
    })
}

/// What becomes of a tile of the pixels shown when packed ones take their
/// place (see [`swap_in`]).
enum Left {
    /// The same bytes as the tile coming in: shared.
    Same,
    /// All transparent: no tile.
    Gone,
    /// Another state's tile holds them.
    Twin(Arc<Tile>),
    /// The tile coming in is held by nothing else: they change places.
    Own,
    /// A tile of their own.
    New,
}

/// What [`swap_in`] would do with each tile of `image` (at `offset`) to
/// take the pixels `target` packs, sharing with `twins` the tiles that
/// hold the same bytes, and the bytes of the new tiles it would make.
fn swap_plan(
    image: &RgbaImage,
    offset: (i64, i64),
    target: &Packed,
    twins: &Twins,
) -> (Vec<Left>, usize) {
    let (w, h) = image.dimensions();
    debug_assert_eq!((w, h), target.size);
    let raw = image.as_raw();
    let cols = target.cols as usize;
    let n = cols * target.rows as usize;
    let line = move |s: Spot| {
        move |y: i64| {
            let from = (y as usize * w as usize + s.x0 as usize) * 4;
            &raw[from..from + s.len()]
        }
    };
    let plan: Vec<Left> = (0..n)
        .into_par_iter()
        .with_min_len(per_task(n, READING_TASKS))
        .map_init(Vec::new, |seen, i| {
            let s = Spot::of(target.anchor, (i % cols) as i64, (i / cols) as i64, (w, h));
            let tile = target.tiles[i].as_ref();
            let same = match tile {
                Some(tile) => s.held_by(tile, line(s)),
                None => s.empty(line(s)),
            };
            if same {
                return Left::Same;
            }
            if s.empty(line(s)) {
                return Left::Gone;
            }
            let corner = (offset.0 + s.tx, offset.1 + s.ty);
            if let Some(tile) = twin(twins, corner, &s, line(s), seen) {
                return Left::Twin(tile);
            }
            match tile {
                Some(tile) if Arc::strong_count(tile) == 1 => Left::Own,
                _ => Left::New,
            }
        })
        .collect();
    let new = plan.iter().filter(|l| matches!(l, Left::New)).count();
    (plan, new * TILE_BYTES)
}

/// Writes the pixels `target` holds into `image` (other pixels of the
/// same layer, of the same size, revision `rev`), only in the tiles where
/// they differ, and returns those of `image` packed on the grid of
/// `target`, as `plan` says (see [`swap_plan`]): the tiles that hold the
/// same bytes as `target`'s or another state's are shared, and those only
/// `target` holds take the pixels they give (nothing is allocated for
/// them). The work follows the change: a tile that differs from its first
/// line on costs one exchange of bytes.
fn swap_in(
    image: &mut RgbaImage,
    rev: u64,
    mut target: Packed,
    plan: Vec<Left>,
    count: &TileBytes,
) -> Packed {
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
    // The new tiles' memory, asked for here (see `pack`).
    let mut plan = plan.into_iter().map(|left| {
        let room = if matches!(left, Left::New) {
            Vec::with_capacity(TILE_BYTES)
        } else {
            Vec::new()
        };
        (left, room)
    });
    let plans: Vec<Vec<(Left, Vec<u8>)>> = (0..target.rows)
        .map(|_| plan.by_ref().take(cols).collect())
        .collect();
    let rows = target.rows as usize;
    let rows: Vec<Vec<Option<Arc<Tile>>>> = target
        .tiles
        .par_chunks_mut(cols)
        .zip(bands)
        .zip(plans)
        .with_min_len(per_task(rows, MAKING_TASKS))
        .map(|((tiles, (row, y0, band)), plan)| {
            let lines = band.len() / row_bytes.max(1);
            tiles
                .iter_mut()
                .zip(plan)
                .enumerate()
                .map(|(col, (tile, (left, room)))| {
                    let s = Spot::of((ax, ay), col as i64, row, (w, h));
                    let n = s.len();
                    // Where line `r` of the band is, in the image and in the tile.
                    let at = |r: usize| r * row_bytes + s.x0 as usize * 4;
                    let from = |r: usize| s.at(y0 + r as i64);
                    // The bytes of `target` written in the band.
                    let take = |band: &mut [u8], tile: &Option<Arc<Tile>>| {
                        for r in 0..lines {
                            let line = &mut band[at(r)..at(r) + n];
                            match tile {
                                Some(old) => line.copy_from_slice(&old[from(r)..from(r) + n]),
                                None => line.fill(0),
                            }
                        }
                    };
                    match left {
                        Left::Same => return tile.clone(),
                        Left::Gone => {
                            take(band, tile);
                            return None;
                        }
                        Left::Twin(twin) => {
                            take(band, tile);
                            return Some(twin);
                        }
                        Left::Own | Left::New => {}
                    }
                    if let Some(own) = tile.as_mut().and_then(Arc::get_mut) {
                        // Only `target` holds it: the bytes change places.
                        for r in 0..lines {
                            band[at(r)..at(r) + n]
                                .swap_with_slice(&mut own.bytes[from(r)..from(r) + n]);
                        }
                        return tile.take();
                    }
                    let band_ro: &[u8] = band;
                    let room = if room.capacity() < TILE_BYTES {
                        Vec::with_capacity(TILE_BYTES)
                    } else {
                        room
                    };
                    let bytes = s.copied(room, |y| {
                        let r = (y - y0) as usize;
                        &band_ro[at(r)..at(r) + n]
                    });
                    take(band, tile);
                    Some(Tile::new(bytes, count))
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

/// What a state holds of a layer: the revision of its pixels, and their
/// tiles with the layer's place where they are packed (one state's, or
/// its neighbours').
#[derive(Clone, Default)]
pub(super) struct NearLayer {
    rev: u64,
    packed: Vec<(Arc<Packed>, (i64, i64))>,
}

impl NearLayer {
    fn twins(&self) -> Vec<(&Packed, (i64, i64))> {
        self.packed.iter().map(|(p, o)| (&**p, *o)).collect()
    }
}

/// What a state holds of each layer (by id), see [`NearLayer`].
pub(super) type Near = HashMap<u64, NearLayer>;

impl State {
    /// See [`Near`].
    pub(super) fn near(&self) -> Near {
        let packed = |i: usize| self.packed.get(i).cloned().flatten();
        self.layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let rev = packed(i).map_or(l.rev, |p| p.rev);
                let packed = packed(i).map(|p| (p, l.offset)).into_iter().collect();
                (l.id, NearLayer { rev, packed })
            })
            .collect()
    }

    /// Before a step: packs the pixels of the active layer (the one the
    /// step is likely to edit) if it was edited since `near` (the state
    /// before), sharing with it the tiles that hold the same bytes. Then
    /// the step changes the current pixels in place rather than copying
    /// them. The other layers stay shared with the current state (nothing
    /// to do), but those whose pixels `near` packed share its tiles.
    pub(super) fn pack(&mut self, near: &Near, count: &TileBytes) {
        let active = self.layers.get(self.active).map(|l| l.id);
        self.pack_where(near, count, false, |l, n| {
            Some(l.id) == active && n.is_some_and(|n| n.rev != l.rev || !n.packed.is_empty())
        });
    }

    /// Packs the layers `which` picks (given what `near` holds of them),
    /// or shares whole the tiles `near` holds of their pixels. `optional`:
    /// a layer whose pixels would mostly go into new tiles stays whole
    /// (see [`WHOLE_ABOVE`]).
    pub(super) fn pack_where(
        &mut self,
        near: &Near,
        count: &TileBytes,
        optional: bool,
        which: impl Fn(&Layer, Option<&NearLayer>) -> bool,
    ) {
        self.packed.resize(self.layers.len(), None);
        for (layer, slot) in self.layers.iter_mut().zip(&mut self.packed) {
            let Some(image) = image_of(layer).filter(|_| slot.is_none()) else {
                continue;
            };
            let n = near.get(&layer.id);
            let same = n.and_then(|n| {
                (n.packed.iter()).find(|(p, _)| p.rev == layer.rev && p.size == image.dimensions())
            });
            let packed = match same {
                Some((p, _)) => Arc::clone(p),
                None if which(layer, n) => {
                    let twins = n.map(NearLayer::twins).unwrap_or_default();
                    let most = optional.then(|| whole_above(image));
                    match pack(image, layer.offset, layer.rev, &twins, count, most) {
                        Some(p) => Arc::new(p),
                        None => continue,
                    }
                }
                None => continue,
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

    /// [`Self::history_states_mut`], to read.
    fn history_states(&self) -> impl Iterator<Item = &State> {
        let dropped = self.dropped_redo.iter().flat_map(|(_, s)| s.iter());
        let evicted = self.evicted.iter().map(|(_, s, _)| s);
        let steps = self.undo.iter().chain(self.redo.iter());
        steps.chain(dropped).chain(evicted).map(|s| &s.state)
    }

    /// Layer `id` packed in the states of the history (but `except`),
    /// each once, at its place: tiles to share.
    fn twins_of(&self, id: u64, except: Option<&Arc<Packed>>) -> Vec<(Arc<Packed>, (i64, i64))> {
        let mut twins: Vec<(Arc<Packed>, (i64, i64))> = Vec::new();
        for s in self.history_states() {
            for (l, slot) in s.layers.iter().zip(&s.packed) {
                if l.id == id
                    && let Some(p) = slot
                    && except.is_none_or(|e| !Arc::ptr_eq(e, p))
                    && !twins.iter().any(|(t, _)| Arc::ptr_eq(t, p))
                {
                    twins.push((Arc::clone(p), l.offset));
                }
            }
        }
        twins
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
    /// shown packed apart (a second copy): they share them, and `previous`
    /// shares the tiles of other steps that hold the same bytes.
    pub(super) fn swap_pixels(&mut self, packed: Vec<Option<Arc<Packed>>>, previous: &mut State) {
        let mut whole = Vec::new();
        for (i, slot) in packed.into_iter().enumerate() {
            let Some(p) = slot else {
                continue;
            };
            let image = match same_pixels(&previous.layers, &p) {
                Some(image) => image,
                None => self.swap_layer(i, p, previous, &mut whole),
            };
            self.layers[i].pixels = Pixels::Image(image);
        }
        self.share_live();
        self.pack_left(previous, &whole);
    }

    /// The pixels `p` packs for layer `i`, written in place of those of
    /// the same layer in `previous` when it can (see [`Self::swap_pixels`]).
    /// When the pixels shown are held elsewhere too (a layer clip), or
    /// would mostly go into new tiles (a change of the whole layer),
    /// `previous` keeps them whole instead (their index goes in `whole`),
    /// and those of `p` are unpacked apart.
    fn swap_layer(
        &mut self,
        i: usize,
        p: Arc<Packed>,
        previous: &mut State,
        whole: &mut Vec<usize>,
    ) -> Arc<RgbaImage> {
        let id = self.layers[i].id;
        let Some(j) = previous.layers.iter().position(|l| {
            l.id == id && matches!(&l.pixels, Pixels::Image(o) if o.dimensions() == p.size)
        }) else {
            return Arc::new(p.unpack());
        };
        previous.packed.resize(previous.layers.len(), None);
        if previous.packed[j].is_some() {
            return Arc::new(p.unpack());
        }
        let Pixels::Image(shown) = &previous.layers[j].pixels else {
            unreachable!("an image above");
        };
        let (rev, place) = (previous.layers[j].rev, previous.layers[j].offset);
        let out_ptr = Arc::as_ptr(shown);
        let holds =
            |l: &Layer| matches!(&l.pixels, Pixels::Image(img) if Arc::as_ptr(img) == out_ptr);
        let held = (self.history_states())
            .flat_map(|s| s.layers.iter().enumerate().map(move |(k, l)| (s, k, l)))
            .filter(|&(s, k, l)| s.packed.get(k).is_none_or(Option::is_none) && holds(l))
            .count();
        let twins = self.twins_of(id, Some(&p));
        let plan = (Arc::strong_count(shown) == 1 + held)
            .then(|| {
                let twins: Vec<_> = twins.iter().map(|(t, o)| (&**t, *o)).collect();
                swap_plan(shown, place, &p, &twins)
            })
            .filter(|(_, new)| *new <= whole_above(shown));
        drop(twins);
        let Some((plan, _)) = plan else {
            whole.push(j);
            return Arc::new(p.unpack());
        };
        let Pixels::Image(mut out) = std::mem::replace(&mut previous.layers[j].pixels, no_pixels())
        else {
            unreachable!("an image above");
        };
        // The steps holding the pixels shown, or those restored packed, let
        // go of them while they change places.
        let (out_mark, p_mark) = (p.marker(), p.marker());
        let p_ptr = Arc::as_ptr(&p);
        for s in self.history_states_mut() {
            for k in 0..s.layers.len() {
                let slot = s.packed.get(k).cloned().flatten();
                let held = holds(&s.layers[k]);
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
        // Its tiles held elsewhere too are copied, not taken.
        let target = Arc::try_unwrap(p).unwrap_or_else(|shared| shared.clone_tiles());
        let buffer = Arc::get_mut(&mut out).expect("held by no other");
        let kept = Arc::new(swap_in(buffer, rev, target, plan, &self.tile_bytes));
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
                    s.layers[k].pixels = Pixels::Image(Arc::clone(&out));
                }
            }
        }
        out
    }

    /// The pixels `previous` (the state left by an undo or a redo) alone
    /// keeps whole, but those of layers `whole`, packed sharing the tiles
    /// of the other steps that hold the same bytes, unless they would
    /// mostly go into new tiles: the history keeps no second copy of them.
    fn pack_left(&mut self, previous: &mut State, whole: &[usize]) {
        previous.packed.resize(previous.layers.len(), None);
        for k in 0..previous.layers.len() {
            let l = &previous.layers[k];
            let Some(image) = image_of(l) else {
                continue;
            };
            if previous.packed[k].is_some() || whole.contains(&k) || Arc::strong_count(image) > 1 {
                continue;
            }
            let twins = self.twins_of(l.id, None);
            if twins.is_empty() {
                continue;
            }
            let same = twins
                .iter()
                .find(|(p, _)| p.rev == l.rev && p.size == image.dimensions());
            let packed = match same {
                Some((p, _)) => Some(Arc::clone(p)),
                None => {
                    let refs: Vec<_> = twins.iter().map(|(t, o)| (&**t, *o)).collect();
                    let most = Some(whole_above(image));
                    pack(image, l.offset, l.rev, &refs, &self.tile_bytes, most).map(Arc::new)
                }
            };
            if let Some(packed) = packed {
                previous.layers[k].pixels = no_pixels();
                previous.packed[k] = Some(packed);
            }
        }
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
    /// current state (their layer was edited since), sharing their tiles
    /// with the neighbouring steps', unless they would mostly go into new
    /// tiles (a change of the whole layer: they stay whole). Pixels that
    /// several steps hold are packed once for all of them.
    pub(super) fn pack_unshared(&mut self) {
        let mut live: std::collections::HashSet<usize> =
            self.layers.iter().map(pixels_id).collect();
        if let Some(real) = &self.swapped {
            live.insert(pixels_id(real));
        }
        let steps = self.undo.make_contiguous();
        // The steps (and layer) holding each such buffer, from the newest:
        // a step finds its newer neighbour packed.
        let mut alone: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
        for k in (0..steps.len()).rev() {
            let s = &steps[k].state;
            for (i, l) in s.layers.iter().enumerate() {
                if s.packed.get(i).is_some_and(Option::is_some)
                    || image_of(l).is_none()
                    || live.contains(&pixels_id(l))
                {
                    continue;
                }
                let id = pixels_id(l);
                match alone.iter_mut().find(|(b, _)| *b == id) {
                    Some((_, holders)) => holders.push((k, i)),
                    None => alone.push((id, vec![(k, i)])),
                }
            }
        }
        for (_, holders) in alone {
            let (k, i) = holders[0];
            let layer = &steps[k].state.layers[i];
            let (id, rev, offset) = (layer.id, layer.rev, layer.offset);
            let image = Arc::clone(image_of(layer).expect("an image above"));
            let mut twins: Vec<(Arc<Packed>, (i64, i64))> = Vec::new();
            for &(k, _) in &holders {
                for s in [k.checked_sub(1), Some(k + 1)]
                    .into_iter()
                    .flatten()
                    .filter_map(|n| steps.get(n))
                {
                    let s = &s.state;
                    for (l, slot) in s.layers.iter().zip(&s.packed) {
                        if l.id == id
                            && let Some(p) = slot
                            && !twins.iter().any(|(t, _)| Arc::ptr_eq(t, p))
                        {
                            twins.push((Arc::clone(p), l.offset));
                        }
                    }
                }
            }
            let same = twins
                .iter()
                .find(|(p, _)| p.rev == rev && p.size == image.dimensions());
            let packed = match same {
                Some((p, _)) => Some(Arc::clone(p)),
                None => {
                    let refs: Vec<_> = twins.iter().map(|(t, o)| (&**t, *o)).collect();
                    let most = Some(whole_above(&image));
                    pack(&image, offset, rev, &refs, &self.tile_bytes, most).map(Arc::new)
                }
            };
            let Some(packed) = packed else {
                continue;
            };
            for (k, i) in holders {
                let s = &mut steps[k].state;
                s.packed.resize(s.layers.len(), None);
                s.packed[i] = Some(Arc::clone(&packed));
                s.layers[i].pixels = no_pixels();
            }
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
            let p = pack(&image, (ox, oy), 1, &[], &count, None).unwrap();
            assert_eq!(p.unpack().as_raw(), image.as_raw(), "{w}x{h} at {ox},{oy}");
        }
    }

    #[test]
    fn transparent_tiles_take_nothing() {
        let count = TileBytes::default();
        let mut image = RgbaImage::new(1000, 1000);
        image.put_pixel(500, 500, image::Rgba([1, 2, 3, 4]));
        let p = pack(&image, (0, 0), 1, &[], &count, None).unwrap();
        let mut buffers = Vec::new();
        p.buffers(&mut buffers);
        assert_eq!(buffers.len(), 1);
        assert_eq!(p.unpack().as_raw(), image.as_raw());
    }

    #[test]
    fn unchanged_tiles_are_shared_even_when_the_frame_moves() {
        let count = TileBytes::default();
        let before = noise(1000, 800, 3);
        let a = pack(&before, (10, 20), 1, &[], &count, None).unwrap();
        // A dab, then the frame enlarged by 300 px on the left and top.
        let mut after = RgbaImage::new(1300, 1100);
        image::imageops::replace(&mut after, &before, 300, 300);
        for y in 600..620 {
            for x in 600..620 {
                after.put_pixel(x, y, image::Rgba([9, 9, 9, 255]));
            }
        }
        let b = pack(
            &after,
            (10 - 300, 20 - 300),
            2,
            &[(&a, (10, 20))],
            &count,
            None,
        )
        .unwrap();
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
                let older = pack(&a, (ox, oy), 1, &[], &count, None).unwrap();
                let packed =
                    pack(target, (ox, oy), 2, &[(&older, (ox, oy))], &count, None).unwrap();
                let held = shared.then(|| packed.tiles.clone());
                // Where `older` had tiles `target` lacks, `a`'s bytes need new ones.
                let gone = packed.tiles.iter().zip(&older.tiles);
                let gone = gone.filter(|(p, o)| p.is_none() && o.is_some()).count();
                let unchanged: Vec<bool> = packed
                    .tiles
                    .iter()
                    .zip(&older.tiles)
                    .map(|(p, o)| match (p, o) {
                        (Some(p), Some(o)) => Arc::ptr_eq(p, o),
                        _ => false,
                    })
                    .collect();
                let before = bytes();
                let mut image = a.clone();
                let (plan, _) = swap_plan(&image, (ox, oy), &packed, &[]);
                let kept = swap_in(&mut image, 1, packed, plan, &count);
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
