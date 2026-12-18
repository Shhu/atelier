//! Hostile files (security audit): made here, each read and drawn on
//! threads with the stacks the app's own have, refused or bounded.

use std::time::{Duration, Instant};

use super::*;
use crate::vector_import::on_app_stacks;

/// A one-page PDF: `page` the page's dictionary entries (MediaBox,
/// Resources…), `contents` its stream, `more` further objects (6 0 obj
/// on), each a dictionary and its stream's bytes.
fn raw_pdf(page: &str, contents: (&str, &[u8]), more: &[(String, Vec<u8>)]) -> Vec<u8> {
    listing(page, "4 0 R", contents, more)
}

/// [`raw_pdf`] whose page lists its contents as `list` says.
fn listing(page: &str, list: &str, contents: (&str, &[u8]), more: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut objects: Vec<(String, Option<Vec<u8>>)> = vec![
        ("<< /Type /Catalog /Pages 2 0 R >>".into(), None),
        ("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(), None),
        (format!("<< /Type /Page /Parent 2 0 R {page} /Contents {list} >>"), None),
    ];
    let (dict, data) = contents;
    objects.push((format!("<< /Length {} {dict} >>", data.len()), Some(data.to_vec())));
    objects.push(("<< >>".into(), None));
    for (dict, data) in more {
        objects.push((format!("<< /Length {} {dict} >>", data.len()), Some(data.clone())));
    }
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, (dict, stream)) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{dict}\n", i + 1).bytes());
        if let Some(data) = stream {
            out.extend(b"stream\n");
            out.extend(data);
            out.extend(b"\nendstream\n");
        }
        out.extend(b"endobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    let n = objects.len() + 1;
    out.extend(format!("trailer\n<< /Size {n} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").bytes());
    out
}

/// A form drawing the next one `fanout` times, `levels` deep, the last
/// a red square: `fanout`^`levels` squares.
fn fanout(fanout: usize, levels: usize) -> Vec<u8> {
    let calls = "/X Do ".repeat(fanout);
    let forms: Vec<(String, Vec<u8>)> = (0..levels)
        .map(|i| {
            let next = match i + 1 < levels {
                true => format!("/Resources << /XObject << /X {} 0 R >> >>", 7 + i),
                false => String::new(),
            };
            let body = match i + 1 < levels {
                true => calls.clone().into_bytes(),
                false => b"1 0 0 rg 0 0 100 100 re f".to_vec(),
            };
            (format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {next}"), body)
        })
        .collect();
    raw_pdf(
        "/MediaBox [0 0 100 100] /Resources << /XObject << /X 6 0 R >> >>",
        ("", b"/X Do"),
        &forms,
    )
}

fn source(data: Vec<u8>) -> Source {
    let file = PdfFile::from_bytes(Arc::new(data), false).unwrap();
    file.source(0, CropTo::Crop).unwrap()
}

/// A page drawing a form drawing a form… ten times each, nine levels
/// deep (a billion squares from 2.6 KB): refused quickly, on any stack.
#[test]
fn form_fanouts_are_refused() {
    let bomb = source(fanout(10, 9));
    on_app_stacks(|| {
        let started = Instant::now();
        let drawn = bomb.render_checked((100, 100), Look::default(), None, None);
        assert!(matches!(drawn, Err(Halt::TooComplex)), "{:?}", drawn.err());
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
    });
    // A thousand: drawn.
    let fine = source(fanout(10, 3));
    let image = fine.render_checked((100, 100), Look::default(), None, None).unwrap();
    assert_eq!(image.get_pixel(50, 50).0, [255, 0, 0, 255]);
}

/// 50 000 fills of a 2000-point page (4 KB compressed), placed at 300
/// pixels per inch: each tile keeps every shape's coverage until it is
/// drawn, so tiles are made small enough, and drawn few at a time, for
/// all of them to fit in the memory free.
#[test]
fn tiles_fit_the_memory_free() {
    let fills = "1 0 0 rg 0 0 2000 2000 re f\n".repeat(50_000);
    let page = source(raw_pdf("/MediaBox [0 0 2000 2000]", ("", fills.as_bytes()), &[]));
    let size = page.pixels_at(300.0);
    assert_eq!(size, (8333, 8333));
    let map = Affine::new([300.0 / 72.0, 0.0, 0.0, 300.0 / 72.0, 0.0, 0.0]) * page.shown();
    let pdf = Pdf::new(Arc::clone(&page.data)).unwrap();
    let census = census::Census::of(pdf.pages().first().unwrap(), map, size, None).unwrap();
    let cost = |s: u32| census.tile_cost(s) + u64::from(s) * u64::from(s) * 12;
    // At the full size, one tile would take over 10 GB.
    assert!(cost(2048) > 10 << 30, "{}", cost(2048));
    for room in [16u64 << 30, 4 << 30, 1 << 30] {
        match page.tiling(map, size, room, None) {
            Ok(t) => {
                assert!(t.at_once as u64 * cost(t.w) <= room, "{room}: {t:?}");
                assert!(t.at_once >= 1);
            }
            Err(e) => assert!(matches!(e, Halt::Memory), "{room}: {e:?}"),
        }
    }
    // Not even one tile of the smallest: refused (asked to free memory).
    assert!(matches!(page.tiling(map, size, 64 << 20, None), Err(Halt::Memory)));
    // Small, it is drawn.
    let image = page.render_checked((200, 200), Look::default(), None, None).unwrap();
    assert_eq!(image.get_pixel(100, 100).0, [255, 0, 0, 255]);
}

/// A content stream inflating to gigabytes from a small file: its size
/// counted before anything is inflated, refused past what a stream may
/// be, taken from the memory free otherwise.
#[test]
fn compressed_streams_are_counted_first() {
    use std::io::Write;
    let deflated = |mb: usize| {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        let spaces = vec![b' '; 1 << 20];
        for _ in 0..mb {
            z.write_all(&spaces).unwrap();
        }
        z.write_all(b"1 0 0 rg 0 0 10 10 re f").unwrap();
        z.finish().unwrap()
    };
    let file = |data: &[u8]| raw_pdf("/MediaBox [0 0 10 10]", ("/Filter /FlateDecode", data), &[]);
    let bomb = file(&deflated(300));
    assert!(bomb.len() < 1 << 20);
    let started = Instant::now();
    let read = PdfFile::from_bytes(Arc::new(bomb), false);
    assert!(matches!(read, Err(FileError::TooLargeUnpacked)), "{:?}", read.err());
    assert!(started.elapsed() < Duration::from_secs(20));
    // 64 MB inflated with 80 MB free: asked first.
    let big = file(&deflated(64));
    crate::document::set_test_free_memory(Some(80 << 20));
    let read = PdfFile::from_bytes(Arc::new(big.clone()), false);
    crate::document::set_test_free_memory(None);
    assert!(matches!(read, Err(FileError::LowMemory(_))), "{:?}", read.err());
    crate::document::set_test_free_memory(Some(8 << 30));
    let read = PdfFile::from_bytes(Arc::new(big), false);
    crate::document::set_test_free_memory(None);
    assert!(read.is_ok());
}


fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}

/// A 2048-point page drawing `content` (deflated), with `more` objects.
fn page_2048(content: &[u8], resources: &str, more: &[(String, Vec<u8>)]) -> Source {
    let page = format!("/MediaBox [0 0 2048 2048] {resources}");
    source(raw_pdf(&page, ("/Filter /FlateDecode", &deflate(content)), more))
}

/// The census of `page` over `side`² pixels.
fn census_at(page: &Source, side: u32) -> census::Census {
    let map = Affine::scale(f64::from(side) / 2048.0) * page.shown();
    let pdf = Pdf::new(Arc::clone(&page.data)).unwrap();
    census::Census::of(pdf.pages().first().unwrap(), map, (side, side), None).unwrap()
}

/// Its tiles, `at_once`, fitting `room` (or refused).
fn fits(page: &Source, side: u32, room: u64) {
    let map = Affine::scale(f64::from(side) / 2048.0) * page.shown();
    let census = census_at(page, side);
    match page.tiling(map, (side, side), room, None) {
        Ok(t) => assert!(t.at_once as u64 * census.tile_cost(t.w) <= room, "{t:?}"),
        Err(e) => assert!(matches!(e, Halt::Memory | Halt::TooComplex), "{e:?}"),
    }
}

/// Nested clips that are not rectangles: each holds a row of the tile
/// per level (100 000 of them took 3.3 GB in a 2048 tile from 7.8 KB,
/// and aborted at 8192 pixels): counted.
#[test]
fn nested_clips_are_counted() {
    let clips = b"0 0 m 2048 0 l 0 2048 l h W n ".repeat(100_000);
    let page = page_2048(&[&clips[..], b"1 0 0 rg 0 0 2048 2048 re f"].concat(), "", &[]);
    assert!(census_at(&page, 2048).tile_cost(2048) > 3 << 30);
    fits(&page, 8192, 4800 << 20);
    // Rectangles only narrow what is drawn: cheap.
    let rects = b"0 0 2048 2048 re W n ".repeat(100_000);
    let page = page_2048(&[&rects[..], b"1 0 0 rg 0 0 2048 2048 re f"].concat(), "", &[]);
    assert!(census_at(&page, 2048).tile_cost(2048) < 256 << 20);
}

/// One stroke of 200 000 segments across the page is one operation but
/// keeps every crossing of its edges, and is flattened whole by each tile
/// (1 000 000 took 6.2 GB in one tile): counted by its segments and their
/// length.
#[test]
fn long_paths_are_counted() {
    let mut seed = 1u64;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % 2048
    };
    let mut path = b"5 w 0 0 m ".to_vec();
    for _ in 0..200_000 {
        path.extend(format!("{} {} l ", next(), next()).bytes());
    }
    path.extend(b"S");
    let page = page_2048(&path, "", &[]);
    let census = census_at(&page, 2048);
    assert!(census.tile_cost(2048) > 1_240 << 20, "{}", census.tile_cost(2048));
    assert!(census.calls > 200_000 / 16);
    // Flattened whole by every tile it crosses, however small.
    assert!(census_at(&page, 4096).tile_cost(256) > 200 << 20);
    fits(&page, 4096, 4800 << 20);
}

/// A 1-bit image decodes to a byte or more per pixel, in every tile it
/// touches (40 000² of them, 195 KB, aborted at 8192 pixels): counted
/// by its size, not its place on the page.
#[test]
fn images_are_counted_by_their_pixels() {
    let side = 16_000;
    let image = deflate(&vec![0u8; side / 8 * side]);
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace /DeviceGray \
         /BitsPerComponent 1 /Filter /FlateDecode"
    );
    let page = page_2048(
        b"2048 0 0 2048 0 0 cm /I Do",
        "/Resources << /XObject << /I 6 0 R >> >>",
        &[(dict, image)],
    );
    // Each tile, whatever its size.
    let census = census_at(&page, 4096);
    for s in [2048, 256] {
        assert!(census.tile_cost(s) >= (side * side) as u64 * 4, "{s}");
    }
    fits(&page, 4096, 1 << 30);
}

/// A stream listed again and again in a page's contents is decoded as
/// many times, joined (100 × 200 MB from 205 KB aborted): counted so.
#[test]
fn contents_are_counted_as_listed() {
    let content = deflate(&[&vec![b' '; 4 << 20][..], b"1 0 0 rg 0 0 10 10 re f"].concat());
    let file = |n: usize| {
        let list = format!("[{}]", "4 0 R ".repeat(n));
        listing("/MediaBox [0 0 10 10]", &list, ("/Filter /FlateDecode", &content), &[])
    };
    let read = PdfFile::from_bytes(Arc::new(file(100)), false);
    assert!(matches!(read, Err(FileError::TooLargeUnpacked)), "{:?}", read.err());
    // Ten times: 40 MB, taken from the memory free.
    crate::document::set_test_free_memory(Some(60 << 20));
    let read = PdfFile::from_bytes(Arc::new(file(10)), false);
    crate::document::set_test_free_memory(None);
    assert!(matches!(read, Err(FileError::LowMemory(_))), "{:?}", read.err());
    let page = source(file(10));
    let image = page.render_checked((10, 10), Look::default(), None, None).unwrap();
    assert_eq!(image.get_pixel(5, 5).0, [255, 0, 0, 255]);
}

/// A function shading is computed at every pixel, its PostScript
/// function as long as it likes (50 000 operations: 21.7 s at 512²,
/// a cancel unseen): refused when one tile would take long, drawn in
/// tiles short enough otherwise.
#[test]
fn function_shadings_are_bounded() {
    let shading = |ops: usize| {
        let code = format!("{{ {}}}", "1 pop ".repeat(ops));
        let function = "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1] /Filter /FlateDecode";
        page_2048(
            b"/Sh sh",
            "/Resources << /Shading << /Sh << /ShadingType 1 /ColorSpace /DeviceRGB \
             /Domain [0 1 0 1] /Matrix [2048 0 0 2048 0 0] /Function 6 0 R >> >> >>",
            &[(function.into(), deflate(code.as_bytes()))],
        )
    };
    let started = Instant::now();
    let slow = shading(50_000).render_checked((512, 512), Look::default(), None, None);
    assert!(matches!(slow, Err(Halt::TooComplex)), "{:?}", slow.err());
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    // 1000 operations at 2048²: in tiles of less than a second.
    let page = shading(1000);
    let map = page.shown();
    let tiling = page.tiling(map, (2048, 2048), 4 << 30, None).unwrap();
    let census = census_at(&page, 2048);
    assert!(census.shaded(tiling.w).0 * 1016.0 <= census::MAX_TILE_SHADING, "{tiling:?}");
    assert!(tiling.w < 2048);
}
