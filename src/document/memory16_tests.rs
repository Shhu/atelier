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
    assert_eq!(history_budgets(2 * gib), (512 << 20, 1 << 30));
    assert_eq!(history_budgets(16 * gib), (4 << 30, 6 << 30));
    let (one, all) = history_budgets(file_io::ram());
    assert!(one >= 512 << 20 && all >= one);
}
