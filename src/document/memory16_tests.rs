//! The history's memory: steps keep only the tiles they change, layers
//! keep only what they hold, and every state comes back exactly.

use image::{Rgba, RgbaImage};

use super::*;

fn noise(w: u32, h: u32, seed: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let v = x
            .wrapping_mul(2654435761)
            .wrapping_add(y.wrapping_mul(40503))
            .wrapping_add(seed.wrapping_mul(7919));
        Rgba([(v >> 3) as u8, (v >> 11) as u8, (v >> 19) as u8, 255])
    })
}

/// Every layer: id, place, size and pixels.
type Snapshot = Vec<(u64, (i64, i64), (u32, u32), Vec<u8>)>;

fn snapshot(doc: &Document) -> Snapshot {
    doc.layers
        .iter()
        .map(|l| {
            (
                l.id,
                l.offset,
                l.image().dimensions(),
                l.image().as_raw().clone(),
            )
        })
        .collect()
}

/// A dab of `color` at (x, y) of the canvas, as a brush paints it: the
/// layer enlarged, painted, cut back to what it holds.
fn dab(doc: &mut Document, (x, y): (i64, i64), size: u32, color: [u8; 4]) {
    doc.checkpoint("dab".into());
    assert!(doc.begin_paint());
    let layer = doc.active_layer_mut();
    let (ox, oy) = layer.offset;
    let pixels = layer.pixels_mut();
    for py in y..y + i64::from(size) {
        for px in x..x + i64::from(size) {
            let (lx, ly) = (px - ox, py - oy);
            if lx >= 0 && ly >= 0 && (lx as u32) < pixels.width() && (ly as u32) < pixels.height() {
                pixels.put_pixel(lx as u32, ly as u32, Rgba(color));
            }
        }
    }
    doc.end_paint();
}

/// 30 dabs of 40 px on a 6000 × 4000 picture: each step keeps a few tiles
/// (the picture once, in the first), so the budget holds far more than
/// 45 of them.
#[test]
fn small_dabs_keep_only_their_tiles() {
    let mut doc = Document::new(noise(6000, 4000, 1), None);
    let layer = 6000 * 4000 * 4;
    for i in 0..30 {
        dab(&mut doc, (300 + 150 * i, 300), 40, [255, 0, 0, 255]);
    }
    assert_eq!(doc.history().0.len(), 30);
    let bytes = doc.history_bytes();
    let per_step = (bytes - layer) / 29;
    // A 40 px dab covers at most 4 tiles of 128 px.
    assert!(per_step <= 4 * 128 * 128 * 4, "{per_step} bytes per dab");
    assert!(
        history_budget() / per_step.max(1) >= 45,
        "the budget holds {} dabs",
        history_budget() / per_step.max(1)
    );
    // The current layer was never copied for the history: its pixels are
    // its own.
    let before = doc.layers[0].image().as_raw().as_ptr();
    dab(&mut doc, (100, 100), 10, [0, 255, 0, 255]);
    assert_eq!(
        doc.layers[0].image().as_raw().as_ptr(),
        before,
        "painted in place"
    );
}

/// Steps on one layer of many keep nothing of the others: their pixels
/// stay shared with the current state.
#[test]
fn steps_keep_nothing_of_the_layers_they_leave() {
    let mut doc = Document::new(noise(2000, 1500, 1), None);
    for i in 0..8 {
        doc.add_layer(format!("l{i}"), noise(2000, 1500, i + 10), (0, 0));
    }
    assert_eq!(doc.history_bytes(), 0);
    for i in 0..5 {
        dab(&mut doc, (100 * i, 100), 40, [255, 255, 0, 255]);
    }
    let layer = 2000 * 1500 * 4;
    let bytes = doc.history_bytes();
    assert!(
        bytes < layer * 103 / 100 + 5 * 4 * 128 * 128 * 4,
        "{bytes} bytes"
    );
}

/// New layers with a dab each stay the size of the dab, in the document
/// and in its history.
#[test]
fn new_layers_keep_to_what_they_hold() {
    let mut doc = Document::new(noise(6000, 4000, 2), None);
    for i in 0..20 {
        doc.add_empty_layer();
        assert_eq!(
            doc.active_layer().image().dimensions(),
            (0, 0),
            "nothing yet"
        );
        dab(&mut doc, (200 + 100 * i, 500), 40, [0, 0, 255, 255]);
        let r = doc.active_layer().rect();
        assert_eq!((r.x, r.y, r.w, r.h), (200 + 100 * i, 500, 40, 40));
    }
    let pixels: usize = doc.layers[1..]
        .iter()
        .map(|l| l.image().as_raw().len())
        .sum();
    assert_eq!(pixels, 20 * 40 * 40 * 4);
    // The background once, and a few tiles per step.
    assert!(doc.history_bytes() < 6000 * 4000 * 4 + 40 * 4 * 128 * 128 * 4);
}

/// Steps on several layers (dabs, moves, a layer added, one deleted, a
/// filter in a selection, a transform) undone then redone: each state
/// comes back exactly, frames included.
#[test]
fn undo_and_redo_give_back_every_state_exactly() {
    let mut doc = Document::new(noise(1500, 1000, 3), None);
    doc.add_layer("b".into(), noise(700, 500, 4), (-100, 300));
    let mut states = vec![snapshot(&doc)];
    let step = |doc: &mut Document, i: usize| match i % 7 {
        0 => dab(doc, (50 * i as i64, 40), 30, [i as u8, 9, 9, 255]),
        1 => {
            doc.checkpoint("move".into());
            doc.active_layer_mut().translate(13, -7);
        }
        2 => doc.add_empty_layer(),
        3 => dab(doc, (900, 20 * i as i64), 60, [9, i as u8, 9, 128]),
        4 => {
            // A filter in a selection: inverted red in a band.
            doc.checkpoint("filter".into());
            let layer = doc.active_layer_mut();
            let (ox, oy) = layer.offset;
            let target = layer.pixels_mut();
            for cy in 200..260 {
                for cx in 100..1000 {
                    let (lx, ly) = (cx - ox, cy - oy);
                    if lx >= 0
                        && ly >= 0
                        && (lx as u32) < target.width()
                        && (ly as u32) < target.height()
                    {
                        let p = target.get_pixel_mut(lx as u32, ly as u32);
                        p.0[0] = 255 - p.0[0];
                    }
                }
            }
        }
        5 => {
            doc.active = (doc.active + 1) % doc.layers.len();
            dab(doc, (700, 700), 50, [1, 2, 3, 255]);
        }
        _ => {
            if doc.layers.len() > 3 {
                let last = doc.layers.len() - 1;
                assert!(doc.delete_layers(&[last]));
            } else {
                doc.checkpoint("move".into());
                doc.active_layer_mut().translate(-200, 0);
            }
        }
    };
    for i in 0..28 {
        step(&mut doc, i);
        states.push(snapshot(&doc));
    }
    // The steps after the second layer's.
    let n = doc.history().0.len() - 1;
    assert_eq!(n, 28);
    let last = states.len() - 1;
    for j in 1..=n {
        assert!(doc.undo());
        assert!(snapshot(&doc) == states[last - j], "{j} undone");
    }
    for j in (0..n).rev() {
        assert!(doc.redo());
        assert!(
            snapshot(&doc) == states[last - j],
            "redone to {j} from the end"
        );
    }
    // Halfway back, then a step: the states before it are still exact.
    for _ in 0..n / 2 {
        doc.undo();
    }
    let at = snapshot(&doc);
    dab(&mut doc, (5, 5), 20, [7, 7, 7, 255]);
    assert!(doc.undo());
    assert!(snapshot(&doc) == at);
}

/// Cut to what it holds, a layer keeps its place on the canvas, with its
/// linked mask, its styles' pattern, and in the files it is saved to.
#[test]
fn a_layer_cut_to_its_content_shows_the_same() {
    let mut doc = Document::new(noise(1200, 900, 5), None);
    doc.add_empty_layer();
    dab(&mut doc, (400, 300), 80, [200, 10, 10, 255]);
    let all = doc.full_rect();
    let shown = doc.composite(all, None);
    assert!(doc.add_mask(NewMask::RevealAll, None));
    doc.target_mask(false);
    let origin = doc
        .active_layer()
        .mask
        .as_ref()
        .unwrap()
        .origin(doc.active_layer().offset);
    // Painted again far away: enlarged, then cut back.
    dab(&mut doc, (1000, 800), 20, [10, 200, 10, 255]);
    let r = doc.active_layer().rect();
    assert_eq!((r.x, r.y, r.w, r.h), (400, 300, 620, 520));
    let mask = doc.active_layer().mask.as_ref().unwrap();
    assert_eq!(
        mask.origin(doc.active_layer().offset),
        origin,
        "the mask stays"
    );
    let shown = {
        let mut s = shown;
        for y in 800..820 {
            for x in 1000..1020 {
                s.put_pixel(x, y, Rgba([10, 200, 10, 255]));
            }
        }
        s
    };
    assert!(doc.composite(all, None) == shown);
    // Saved and opened again, as a document and as a Photoshop one, with
    // an empty new layer too.
    doc.add_empty_layer();
    let dir = std::env::temp_dir().join(format!("atelier-memory16-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["cut.atelier", "cut.psd"] {
        let path = dir.join(name);
        doc.save(&path).unwrap();
        let opened = Document::open(&path).unwrap().doc;
        assert!(
            opened.composite(opened.full_rect(), None) == shown,
            "{name}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The budgets follow the computer's memory.
#[test]
fn the_history_budget_follows_the_memory() {
    let gib = 1u64 << 30;
    assert_eq!(history_budgets(2 * gib), (500_000_000, 1_000_000_000));
    // Round in decimal units: "4.2 GB" and "6.4 GB", as shown.
    assert_eq!(history_budgets(16 * gib), (4_200_000_000, 6_400_000_000));
    let (one, all) = history_budgets(file_io::ram());
    assert!(one >= 500_000_000 && all >= one);
    assert_eq!(one % 100_000_000, 0);
}

/// A change of every pixel of the active layer, as a filter makes it.
fn whole(doc: &mut Document, seed: u32) {
    doc.checkpoint("whole".into());
    let (w, h) = doc.active_layer().size();
    let n = noise(w, h, seed);
    doc.active_layer_mut()
        .pixels_mut()
        .copy_from_slice(n.as_raw());
}

/// Where the active layer's pixels are.
fn buffer(doc: &Document) -> usize {
    doc.active_layer().image().as_raw().as_ptr() as usize
}

fn tile_bytes(doc: &Document) -> usize {
    doc.tile_bytes.load(std::sync::atomic::Ordering::Relaxed)
}

/// Undoing a change of a whole layer then redoing it, again and again,
/// makes no tile: the buffer shown moves to the history and back, and
/// the pixels before it are moved too when kept whole (the layer's first
/// change). When packed (it was changed before), they share their tiles
/// with the step before theirs: unpacked again at each undo, never kept
/// twice.
#[test]
fn undo_and_redo_of_a_whole_layer_change_copy_nothing() {
    let layer = 2000 * 1500 * 4;
    for changed_before in [false, true] {
        let mut doc = Document::new(noise(2000, 1500, 1), None);
        if changed_before {
            whole(&mut doc, 2);
            dab(&mut doc, (10, 10), 20, [1, 2, 3, 255]);
        }
        let before = snapshot(&doc);
        whole(&mut doc, 3);
        let after = snapshot(&doc);
        let shown = buffer(&doc);
        // The state left is kept: packed the first time if it must be.
        let (mut tiles, mut bytes) = (None, None);
        for round in 0..3 {
            assert!(doc.undo());
            assert!(snapshot(&doc) == before, "{changed_before} {round}");
            let undone = buffer(&doc);
            assert!(doc.redo());
            assert!(snapshot(&doc) == after, "{changed_before} {round}");
            // The very buffer shown before: nothing unpacked.
            assert_eq!(buffer(&doc), shown, "{changed_before} {round}");
            assert!(doc.undo());
            assert!(snapshot(&doc) == before, "{changed_before} {round}");
            if !changed_before {
                assert_eq!(buffer(&doc), undone, "{changed_before} {round}");
            }
            assert!(doc.redo());
            // Then no tile made, none copied: the history keeps what it kept.
            let now = (tile_bytes(&doc), doc.history_bytes());
            assert_eq!(*tiles.get_or_insert(now.0), now.0, "{changed_before} {round}");
            assert_eq!(*bytes.get_or_insert(now.1), now.1, "{changed_before} {round}");
        }
        // The states before the change, and the one changed.
        let kept = if changed_before { 3 } else { 1 };
        assert!(doc.history_bytes() <= kept * tiled(2000, 1500) + layer / 8);
    }
}

/// The bytes of a layer of `w` × `h` in tiles.
fn tiled(w: u32, h: u32) -> usize {
    let t = history_tiles::TILE;
    (w.div_ceil(t) * t * h.div_ceil(t) * t * 4) as usize
}

/// Undoing a dab on a large layer packed before writes back only the
/// tiles it changed, in the buffer shown: no layer is allocated.
#[test]
fn undoing_a_dab_writes_back_only_its_tiles() {
    let mut doc = Document::new(noise(3000, 2000, 1), None);
    for i in 0..4 {
        dab(&mut doc, (100 * i, 50), 30, [9, 9, i as u8, 255]);
    }
    let states: Vec<Snapshot> = {
        let mut s = vec![snapshot(&doc)];
        for i in 0..3 {
            dab(&mut doc, (1000 + 200 * i, 900), 40, [200, i as u8, 9, 255]);
            s.push(snapshot(&doc));
        }
        s
    };
    let tiles = tile_bytes(&doc);
    // Each step: a few tiles at most (a 40 px dab touches up to 4).
    let few = 3 * 4 * (history_tiles::TILE * history_tiles::TILE * 4) as usize;
    let shown = buffer(&doc);
    for j in (0..3).rev() {
        assert!(doc.undo());
        assert!(snapshot(&doc) == states[j], "undone to {j}");
    }
    for (j, state) in states.iter().enumerate().skip(1) {
        assert!(doc.redo());
        assert!(snapshot(&doc) == *state, "redone to {j}");
    }
    // Some undo found its state packed: written in the same buffer.
    assert!(doc.undo() && doc.undo());
    assert!(snapshot(&doc) == states[1]);
    assert!(doc.go_to_step(doc.history().0.len()));
    assert!(snapshot(&doc) == states[3]);
    assert_eq!(buffer(&doc), shown, "the layer was never copied");
    assert!(tile_bytes(&doc) <= tiles + few, "{} > {} + {few}", tile_bytes(&doc), tiles);
}

/// After undo, redo and jumps, the history keeps each state it holds
/// once, and no second copy of the pixels shown (QA17).
#[test]
fn the_history_keeps_no_second_copy_of_the_pixels_shown() {
    // A little more than the two states besides the one shown.
    let bound = 2 * tiled(2000, 1500) + 2000 * 1500 * 4 / 16;
    for extra_steps in [0usize, 3] {
        let mut doc = Document::new(noise(2000, 1500, 1), None);
        // Steps that keep the first pixels (a selection, say).
        for _ in 0..extra_steps {
            doc.checkpoint("select".into());
            doc.selection = None;
        }
        whole(&mut doc, 2);
        whole(&mut doc, 3);
        let n = doc.history().0.len();
        let check = |doc: &Document, what: &str| {
            // A step packs the pixels shown, to be changed in place: then
            // the history holds three states.
            let bound = if what == "a step" { bound + tiled(2000, 1500) } else { bound };
            let bytes = doc.history_bytes();
            assert!(bytes <= bound, "{extra_steps} {what}: {bytes} > {bound}");
            assert_eq!(bytes, doc.history_walk(true), "{extra_steps} {what}");
        };
        check(&doc, "2 changes");
        type Move = fn(&mut Document, usize) -> bool;
        let moves: [(&str, Move); 6] = [
            ("undo", |d, _| d.undo()),
            ("undo 2", |d, _| d.undo()),
            ("redo", |d, _| d.redo()),
            ("redo 2", |d, _| d.redo()),
            ("go to 0", |d, _| d.go_to_step(0)),
            ("go to last", |d, n| d.go_to_step(n)),
        ];
        for (what, step) in moves {
            assert!(step(&mut doc, n), "{what}");
            check(&doc, what);
        }
        doc.checkpoint("x".into());
        check(&doc, "a step");
    }
}

/// Jumps in the History panel give back each state exactly, whatever
/// the distance and the direction.
#[test]
fn jumps_give_back_every_state_exactly() {
    let mut doc = Document::new(noise(1500, 1000, 3), None);
    let mut states = vec![snapshot(&doc)];
    for i in 0..10u32 {
        match i % 3 {
            0 => whole(&mut doc, 10 + i),
            1 => dab(&mut doc, (40 * i as i64, 300), 50, [i as u8, 1, 2, 255]),
            _ => {
                doc.checkpoint("move".into());
                doc.active_layer_mut().translate(7, 3);
            }
        }
        states.push(snapshot(&doc));
    }
    for &to in &[3usize, 9, 0, 10, 5, 6, 1, 10, 2] {
        assert!(doc.go_to_step(to));
        assert!(snapshot(&doc) == states[to], "at {to}");
        assert_eq!(doc.history().1, to);
        assert_eq!(doc.history_bytes(), doc.history_walk(true), "at {to}");
    }
}

/// The history's memory is known without going over its tiles while
/// under its budget, and is the same as counted over every buffer.
#[test]
fn the_history_memory_is_known_without_counting_tiles() {
    let mut doc = Document::new(noise(3000, 2000, 1), None);
    for i in 0..12 {
        dab(&mut doc, (200 * i, 100 * i), 40, [i as u8, 3, 3, 255]);
    }
    let counted = || history_tiles::TILES_COUNTED.with(std::cell::Cell::get);
    let before = counted();
    let bytes = doc.history_bytes();
    dab(&mut doc, (5, 5), 40, [1, 1, 1, 255]);
    doc.trim_history(history_budget());
    assert_eq!(counted(), before, "tiles gone over");
    assert!(bytes > 0);
    assert_eq!(doc.history_bytes(), doc.history_walk(true));
    doc.undo();
    doc.undo();
    assert_eq!(doc.history_bytes(), doc.history_walk(true));
}
