//! The history under random edits, undos, redos, jumps and trims: every
//! state comes back exactly, and its memory is what it holds. Jumps keep
//! no tile twice; a step packs only the layer it edits; an undo right
//! after Copy (the layer clip holding the pixels shown) makes no tiles.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use image::{Rgba, RgbaImage};

use super::*;
use crate::selection::Selection;

/// Xorshift: the same edits for a seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn noise(w: u32, h: u32, seed: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let v = x
            .wrapping_mul(2654435761)
            .wrapping_add(y.wrapping_mul(40503))
            .wrapping_add(seed.wrapping_mul(7919));
        Rgba([(v >> 3) as u8, (v >> 11) as u8, (v >> 19) as u8, 255])
    })
}

/// Every layer: id, place, pixels and mask.
type Snapshot = (
    (u32, u32),
    Vec<(u64, (i64, i64), (u32, u32), Vec<u8>, Option<Vec<u8>>)>,
);

fn snapshot(doc: &Document) -> Snapshot {
    let layers = doc
        .layers
        .iter()
        .map(|l| {
            let mask = l.mask.as_ref().map(|m| m.image().as_raw().clone());
            let image = l.flat_image();
            (
                l.id,
                l.offset,
                image.dimensions(),
                image.as_raw().clone(),
                mask,
            )
        })
        .collect();
    (doc.canvas, layers)
}

fn tile_bytes(doc: &Document) -> usize {
    doc.tile_bytes.load(Ordering::Relaxed)
}

/// A square of `color` at (x, y) on the active layer as it is.
fn dab(doc: &mut Document, (x, y): (i64, i64), size: u32, color: [u8; 4]) {
    doc.checkpoint("dab".into());
    if !doc.begin_paint() {
        doc.discard_step();
        return;
    }
    paint(doc, (x, y), size, color);
    doc.end_paint();
}

fn paint(doc: &mut Document, (x, y): (i64, i64), size: u32, color: [u8; 4]) {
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
}

/// A brush stroke through `points`, the layer growing where it paints.
fn stroke(doc: &mut Document, points: &[(i64, i64)], size: u32, color: [u8; 4]) {
    doc.checkpoint("stroke".into());
    if !doc.begin_stroke() {
        doc.discard_step();
        return;
    }
    for &(x, y) in points {
        doc.grow_to_paint(PixelRect {
            x,
            y,
            w: size,
            h: size,
        });
        paint(doc, (x, y), size, color);
    }
    doc.end_paint();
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

fn area(x: i64, y: i64, w: u32, h: u32) -> Selection {
    Selection {
        rect: PixelRect { x, y, w, h },
        mask: None,
        inverted: false,
    }
}

/// A random edit.
fn edit(doc: &mut Document, r: &mut Rng, clip: &mut Option<LayerClip>) {
    let (cw, ch) = doc.canvas;
    let x = |r: &mut Rng| r.below(u64::from(cw) + 200) as i64 - 100;
    let y = |r: &mut Rng| r.below(u64::from(ch) + 200) as i64 - 100;
    let color = [
        r.below(256) as u8,
        r.below(256) as u8,
        r.below(256) as u8,
        255 - r.below(3) as u8 * 100,
    ];
    match r.below(17) {
        0 => {
            let at = (x(r), y(r));
            dab(doc, at, 1 + r.below(300) as u32, color);
        }
        1 | 2 => {
            let points: Vec<_> = (0..1 + r.below(6)).map(|_| (x(r), y(r))).collect();
            stroke(doc, &points, 1 + r.below(200) as u32, color);
        }
        3 => {
            let (w, h) = doc.active_layer().size();
            if doc.active_layer().paintable() && w > 0 {
                doc.put_processed_active("whole".into(), noise(w, h, r.below(1000) as u32));
            }
        }
        4 => {
            let (at, w, h) = (
                (x(r), y(r)),
                1 + r.below(u64::from(cw)),
                1 + r.below(u64::from(ch)),
            );
            doc.clear_region(&area(at.0, at.1, w as u32, h as u32));
        }
        5 => doc.add_empty_layer(),
        6 => {
            let (w, h) = (1 + r.below(900) as u32, 1 + r.below(700) as u32);
            let image = noise(w, h, r.below(99) as u32);
            let at = (x(r), y(r));
            doc.add_layer("n".into(), image, at);
        }
        7 => {
            if doc.layers.len() > 1 {
                let i = r.below(doc.layers.len() as u64) as usize;
                doc.delete_layers(&[i]);
            }
        }
        8 => {
            doc.checkpoint("move".into());
            let (dx, dy) = (r.below(301) as i64 - 150, r.below(301) as i64 - 150);
            doc.active_layer_mut().translate(dx, dy);
        }
        9 => {
            let x = r.below(u64::from(cw) / 3) as i64;
            let y = r.below(u64::from(ch) / 3) as i64;
            let w = cw - x as u32 - r.below(u64::from(cw) / 4) as u32;
            let h = ch - y as u32 - r.below(u64::from(ch) / 4) as u32;
            doc.crop(PixelRect { x, y, w, h });
        }
        10 => {
            doc.rotate_canvas(90.0);
        }
        11 => {
            let size = ((cw * 9 / 10).max(64), (ch * 11 / 10).max(64));
            doc.resize_image(size.0, size.1, image::imageops::FilterType::Triangle);
        }
        12 => {
            if doc.active_layer().mask.is_none() && doc.active_layer().paintable() {
                doc.add_mask(NewMask::RevealAll, None);
                let at = (x(r), y(r));
                dab(doc, at, 1 + r.below(200) as u32, [0, 0, 0, 255]);
                doc.target_mask(false);
            }
        }
        13 => doc.duplicate_active(),
        14 => {
            let _ = doc.merge_down();
        }
        15 => {
            if r.below(2) == 0 {
                *clip = doc.copy_layers(&[doc.active]).map(|(c, _)| c);
            } else if let Some(c) = clip.as_ref() {
                doc.paste_layers("paste".into(), c, (r.below(41) as i64 - 20, 0));
            }
        }
        _ => {
            doc.active = r.below(doc.layers.len() as u64) as usize;
            let at = (x(r), y(r));
            stroke(doc, &[at], 1 + r.below(64) as u32, color);
        }
    }
}

/// `ops` random edits, undos, redos, jumps and trims (to `budget`) on a
/// picture of `size`: every state seen again is the same, the memory
/// counted as tiles come and go is the one found going over them, and no
/// tile is left once the document and the clip are gone.
fn random_history(seed: u64, size: (u32, u32), ops: usize, budget: Option<usize>) {
    let mut r = Rng(seed);
    let mut doc = Document::new(noise(size.0, size.1, seed as u32), None);
    let count = Arc::clone(&doc.tile_bytes);
    let mut seen: HashMap<u64, Snapshot> = HashMap::new();
    seen.insert(doc.state_id(), snapshot(&doc));
    let mut clip = None;
    for i in 0..ops {
        match r.below(10) {
            0..=4 => edit(&mut doc, &mut r, &mut clip),
            5 | 6 => {
                doc.undo();
            }
            7 => {
                doc.redo();
            }
            8 => {
                let n = doc.history().0.len();
                doc.go_to_step(r.below(n as u64 + 1) as usize);
            }
            _ => match budget {
                Some(budget) => doc.trim_history(budget),
                None => {
                    doc.undo();
                    doc.undo();
                }
            },
        }
        let now = snapshot(&doc);
        match seen.get(&doc.state_id()) {
            Some(before) => assert!(*before == now, "seed {seed}, step {i}: another state"),
            None => {
                seen.insert(doc.state_id(), now);
            }
        }
        assert_eq!(
            doc.history_bytes(),
            doc.history_walk(true),
            "seed {seed}, step {i}"
        );
    }
    drop(doc);
    drop(clip);
    assert_eq!(count.load(Ordering::Relaxed), 0, "seed {seed}: tiles left");
}

#[test]
fn random_histories_give_back_every_state() {
    for seed in 1..=12u64 {
        let size = [(700, 500), (1100, 900), (513, 1291)][(seed % 3) as usize];
        let budget = (seed % 2 == 0).then_some(((seed as usize * 7919) % 30 + 2) << 20);
        random_history(
            seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            size,
            100,
            budget,
        );
    }
}

/// 14 steps changing the whole layer or a few pixels of it, then 40
/// jumps here and there in the History panel: each state comes back, and
/// once back at the last one the history holds what it held (QA19 M1:
/// jumps made new tiles holding the bytes of others).
#[test]
fn jumps_keep_no_tile_twice() {
    let (w, h) = (1100, 800);
    let mut doc = Document::new(noise(w, h, 1), None);
    let mut states = vec![snapshot(&doc)];
    for i in 0..14u32 {
        if i % 2 == 0 {
            whole(&mut doc, 20 + i);
        } else {
            dab(&mut doc, (70 * i64::from(i), 100), 40, [1, 1, 1, 255]);
        }
        states.push(snapshot(&doc));
    }
    let bytes = doc.history_bytes();
    let mut r = Rng(77);
    for _ in 0..40 {
        let to = r.below(15) as usize;
        doc.go_to_step(to);
        assert!(snapshot(&doc) == states[to], "at {to}");
        assert_eq!(doc.history_bytes(), doc.history_walk(true), "at {to}");
        // Never more than the layer shown besides.
        assert!(
            doc.history_bytes() <= bytes + (w * h * 4) as usize,
            "at {to}"
        );
    }
    doc.go_to_step(14);
    assert!(snapshot(&doc) == states[14]);
    assert!(
        doc.history_bytes() <= bytes,
        "{} > {bytes}",
        doc.history_bytes()
    );
}

/// The bytes of a layer of `w` × `h` in tiles.
fn tiled(w: u32, h: u32) -> usize {
    let t = history_tiles::TILE;
    (w.div_ceil(t) * t * h.div_ceil(t) * t * 4) as usize
}

/// A step after a change of a whole layer packs that layer once (the
/// pixels it changes next), not the step before it as well; a step on
/// another layer packs nothing (QA19 react Major 1).
#[test]
fn a_step_packs_only_the_layer_it_edits() {
    let (w, h) = (2000, 1500);
    let mut doc = Document::new(noise(w, h, 1), None);
    doc.add_layer("paint".into(), noise(300, 200, 2), (100, 100));
    doc.active = 0;
    whole(&mut doc, 3);
    let before = tile_bytes(&doc);
    whole(&mut doc, 4);
    let made = tile_bytes(&doc) - before;
    assert!(
        made <= tiled(w, h),
        "{made} bytes of tiles for a second change"
    );
    let after = snapshot(&doc);
    assert!(doc.undo() && doc.redo());
    assert!(snapshot(&doc) == after);
    // A dab on the other layer: the background stays as it is.
    doc.active = 1;
    let before = tile_bytes(&doc);
    dab(&mut doc, (150, 150), 10, [9, 9, 9, 255]);
    assert_eq!(
        tile_bytes(&doc),
        before,
        "tiles made for a step on another layer"
    );
}

/// An undo right after Copy (the layer clip holding the pixels shown)
/// makes no tile, and the clip keeps its pixels (QA19 mem m3).
#[test]
fn undo_after_copying_layers_makes_no_tiles() {
    let mut doc = Document::new(noise(2000, 1500, 1), None);
    for i in 0..3 {
        dab(&mut doc, (100 * i, 50), 30, [9, 9, i as u8, 255]);
    }
    let before = snapshot(&doc);
    dab(&mut doc, (900, 900), 40, [200, 9, 9, 255]);
    let after = snapshot(&doc);
    let (clip, _) = doc.copy_layers(&[0]).expect("a layer");
    let tiles = tile_bytes(&doc);
    assert!(doc.undo());
    assert!(snapshot(&doc) == before);
    assert!(tile_bytes(&doc) <= tiles, "{} > {tiles}", tile_bytes(&doc));
    assert!(doc.redo());
    assert!(snapshot(&doc) == after);
    assert!(doc.undo());
    assert!(snapshot(&doc) == before);
    assert_eq!(doc.history_bytes(), doc.history_walk(true));
    doc.paste_layers("paste".into(), &clip, (0, 0));
    let pasted = doc.active_layer().flat_image().as_raw().clone();
    assert!(pasted == after.1[0].3, "the clip keeps the pixels copied");
}

/// Times at 6000 × 4000 (run by hand with `--ignored --nocapture`).
#[test]
#[ignore = "timings of a 24 MP picture, by hand"]
fn history_times_at_24_mp() {
    use std::time::Instant;
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let mb = |b: usize| b >> 20;
    let (w, h) = (6000, 4000);
    let mut doc = Document::new(noise(w, h, 1), None);
    doc.add_layer("paint".into(), RgbaImage::new(w, h), (0, 0));
    doc.active = 0;
    whole(&mut doc, 2);
    let n = noise(w, h, 3);
    let t = Instant::now();
    doc.checkpoint("whole".into());
    doc.active_layer_mut()
        .pixels_mut()
        .copy_from_slice(n.as_raw());
    println!(
        "second whole change {:6.1} ms, history {} MB",
        ms(t),
        mb(doc.history_bytes())
    );
    let t = Instant::now();
    doc.undo();
    println!("undo {:6.1} ms", ms(t));
    let t = Instant::now();
    doc.redo();
    println!("redo {:6.1} ms", ms(t));
    doc.undo();
    doc.redo();
    doc.active = 1;
    let t = Instant::now();
    doc.checkpoint("dab".into());
    println!("step on another layer {:6.1} ms", ms(t));
    for case in ["first change", "changed before", "dab"] {
        let mut doc = Document::new(noise(w, h, 1), None);
        if case != "first change" {
            whole(&mut doc, 2);
            dab(&mut doc, (10, 10), 20, [1, 2, 3, 255]);
        }
        let t = Instant::now();
        match case {
            "dab" => dab(&mut doc, (3000, 2000), 40, [9, 9, 9, 255]),
            _ => whole(&mut doc, 3),
        }
        let mut line = format!(
            "{case:15} step {:6.1} ms, history {} MB |",
            ms(t),
            mb(doc.history_bytes())
        );
        for _ in 0..3 {
            let t = Instant::now();
            doc.undo();
            let undo = ms(t);
            let t = Instant::now();
            doc.redo();
            line += &format!(" undo {undo:5.1} redo {:5.1}", ms(t));
        }
        let t = Instant::now();
        doc.checkpoint("x".into());
        line += &format!(
            " | next step {:5.1} ms, history {} MB",
            ms(t),
            mb(doc.history_bytes())
        );
        println!("{line}");
    }
    let mut doc = Document::new(noise(w, h, 1), None);
    for i in 0..3 {
        dab(&mut doc, (100 * i, 50), 30, [9, 9, i as u8, 255]);
    }
    let clip = doc.copy_layers(&[0]);
    let (tiles, t) = (tile_bytes(&doc), Instant::now());
    doc.undo();
    let undo = ms(t);
    let made = mb(tile_bytes(&doc).saturating_sub(tiles));
    println!("undo after Copy {undo:5.1} ms, {made} MB of tiles made");
    drop(clip);
    let mut doc = Document::new(noise(w, h, 1), None);
    for i in 0..14u32 {
        if i % 2 == 0 {
            whole(&mut doc, 20 + i);
        } else {
            dab(&mut doc, (100 * i64::from(i), 100), 40, [1, 1, 1, 255]);
        }
    }
    let bytes = mb(doc.history_bytes());
    let mut r = Rng(5);
    let t = Instant::now();
    for _ in 0..40 {
        doc.go_to_step(r.below(15) as usize);
    }
    let jumps = ms(t) / 40.0;
    doc.go_to_step(14);
    println!(
        "14 steps: history {bytes} MB; 40 jumps ({jumps:5.1} ms each) then back: {} MB",
        mb(doc.history_bytes())
    );
}
