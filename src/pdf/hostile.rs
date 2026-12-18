//! Hostile files (security audit): made here, each read and drawn on
//! threads with the stacks the app's own have, refused or bounded.

use std::time::{Duration, Instant};

use super::*;
use crate::vector_import::on_app_stacks;

/// A one-page PDF: `page` the page's dictionary entries (MediaBox,
/// Resources…), `contents` its stream, `more` further objects (6 0 obj
/// on), each a dictionary and its stream's bytes.
fn raw_pdf(page: &str, contents: (&str, &[u8]), more: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut objects: Vec<(String, Option<Vec<u8>>)> = vec![
        ("<< /Type /Catalog /Pages 2 0 R >>".into(), None),
        ("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(), None),
        (format!("<< /Type /Page /Parent 2 0 R {page} /Contents 4 0 R >>"), None),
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

