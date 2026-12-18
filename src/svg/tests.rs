//! SVG files made for the tests, and the reader and renderer on them:
//! sizes and units, .svgz, text, linked and embedded images, and crafted
//! files (entity expansion, `<use>` bombs, huge images, nesting, random
//! damage) that must neither crash nor hang.

use super::*;

/// An SVG of `w` × `h` (its attributes as they are) drawing `body`.
pub fn svg(w: &str, h: &str, body: &str) -> Vec<u8> {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" \
         xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{w}\" height=\"{h}\">{body}</svg>"
    )
    .into_bytes()
}

/// 200 × 100 with a red 50 × 50 square at (10, 20).
pub fn red_square() -> Vec<u8> {
    svg("200", "100", "<rect x=\"10\" y=\"20\" width=\"50\" height=\"50\" fill=\"#f00\"/>")
}

fn read(data: Vec<u8>) -> Source {
    Source::from_bytes(Arc::new(data), None).expect("an SVG")
}

#[test]
fn sizes_units_and_pixels() {
    let s = read(red_square());
    assert_eq!(s.size(), (200.0, 100.0));
    assert_eq!(s.pixels_at(72.0), (200, 100));
    assert_eq!(s.pixels_at(144.0), (400, 200));
    let image = s.render((200, 100), true, None, None).unwrap();
    assert_eq!(image.get_pixel(30, 40).0, [255, 0, 0, 255]);
    assert_eq!(image.get_pixel(100, 40)[3], 0, "transparent around it");
    // Edges on whole pixels: sharp.
    assert_eq!(image.get_pixel(10, 20).0, [255, 0, 0, 255]);
    assert_eq!(image.get_pixel(9, 20)[3], 0);
    // Physical units at 72 per inch: an inch is 72 points.
    let inch = read(svg("1in", "25.4mm", ""));
    let (w, h) = inch.size();
    assert!((w - 72.0).abs() < 0.01 && (h - 72.0).abs() < 0.01, "{w} {h}");
    // A viewBox scales the drawing to the size.
    let boxed = read(svg(
        "100",
        "100",
        "<svg viewBox=\"0 0 10 10\" width=\"100\" height=\"100\">\
         <rect width=\"5\" height=\"10\" fill=\"#00f\"/></svg>",
    ));
    let image = boxed.render((100, 100), true, None, None).unwrap();
    assert_eq!(image.get_pixel(40, 50).0, [0, 0, 255, 255]);
    assert_eq!(image.get_pixel(60, 50)[3], 0);
    // No size at all: the viewBox's.
    let bare = read(
        b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 30 20\"/>".to_vec(),
    );
    assert_eq!(bare.size(), (30.0, 20.0));
}

#[test]
fn aliased_rendering_has_no_soft_edges() {
    let s = read(svg("100", "100", "<circle cx=\"50\" cy=\"50\" r=\"30.3\" fill=\"#000\"/>"));
    let soft = |image: &RgbaImage| image.pixels().filter(|p| p[3] > 0 && p[3] < 255).count();
    let smooth = s.render((100, 100), true, None, None).unwrap();
    let crisp = s.render((100, 100), false, None, None).unwrap();
    assert!(soft(&smooth) > 50);
    assert_eq!(soft(&crisp), 0);
}

#[test]
fn tiles_and_maps_draw_the_same() {
    // Wider than a tile: put together from several.
    let s = read(svg(
        "300",
        "100",
        "<rect width=\"300\" height=\"100\" fill=\"#0f0\"/>\
         <circle cx=\"150\" cy=\"50\" r=\"40\" fill=\"#00f\"/>",
    ));
    let big = s.render((4500, 1500), true, None, None).unwrap();
    assert_eq!(big.dimensions(), (4500, 1500));
    assert_eq!(big.get_pixel(2250, 750).0, [0, 0, 255, 255]);
    assert_eq!(big.get_pixel(2048, 100).0, [0, 255, 0, 255]);
    assert_eq!(big.get_pixel(4499, 1499).0, [0, 255, 0, 255]);
    // Through a map: moved by (-100, 0), doubled.
    let mapped = s
        .render_mapped([2.0, 0.0, 0.0, 2.0, -100.0, 0.0], (400, 200), true, None, None)
        .unwrap();
    // Point (150, 50) of the drawing lands on (200, 100).
    assert_eq!(mapped.get_pixel(200, 100).0, [0, 0, 255, 255]);
    // Cancelled: nothing.
    let stop = AtomicBool::new(true);
    assert!(s.render((100, 100), true, Some(&stop), None).is_none());
    // Nothing to draw on, or a broken map.
    assert!(s.render((0, 10), true, None, None).is_none());
    let nan = [f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0];
    assert!(s.render_mapped(nan, (10, 10), true, None, None).is_none());
}

#[test]
fn svgz_files_are_inflated() {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&red_square()).unwrap();
    let s = read(gz.finish().unwrap());
    assert_eq!(s.size(), (200.0, 100.0));
    // A gzip that inflates past the limit is refused, quickly.
    let mut bomb = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let zeros = vec![b' '; 1 << 20];
    for _ in 0..(MAX_BYTES >> 20) + 2 {
        bomb.write_all(&zeros).unwrap();
    }
    let bomb = bomb.finish().unwrap();
    assert!(bomb.len() < 1 << 20);
    assert!(Source::from_bytes(Arc::new(bomb), None).is_err());
    // A damaged one.
    let mut cut = gz_bytes();
    cut.truncate(20);
    assert!(Source::from_bytes(Arc::new(cut), None).is_err());
}

fn gz_bytes() -> Vec<u8> {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&red_square()).unwrap();
    gz.finish().unwrap()
}

#[test]
fn text_is_drawn_with_the_fonts_at_hand() {
    // The font Atelier ships, by name and as the default sans-serif.
    for family in ["Inter", "sans-serif", "No Such Font"] {
        let body = format!(
            "<text x=\"10\" y=\"60\" font-family=\"{family}\" font-size=\"48\" \
             fill=\"#000\">Hi</text>"
        );
        let s = read(svg("200", "100", &body));
        let image = s.render((200, 100), true, None, None).unwrap();
        let inked = image.pixels().filter(|p| p[3] > 128).count();
        assert!(inked > 200, "{family}: {inked}");
    }
}

#[test]
fn linked_images_beside_the_file_only() {
    let dir = crate::testing::test_dir("svg-linked");
    let png = dir.join("dot.png");
    RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 255, 255]))
        .save(&png)
        .unwrap();
    let body = "<image x=\"0\" y=\"0\" width=\"10\" height=\"10\" xlink:href=\"dot.png\"/>\
                <image x=\"10\" y=\"0\" width=\"10\" height=\"10\" xlink:href=\"/dev/zero\"/>\
                <image x=\"20\" y=\"0\" width=\"10\" height=\"10\" \
                 xlink:href=\"https://example.com/a.png\"/>";
    let file = dir.join("linked.svg");
    std::fs::write(&file, svg("30", "10", body)).unwrap();
    let s = Source::read(&file, &mut crate::document::Budget::new()).unwrap();
    let image = s.render((30, 10), true, None, None).unwrap();
    assert_eq!(image.get_pixel(5, 5).0, [0, 0, 255, 255]);
    // A device and a URL: nothing read, nothing drawn.
    assert_eq!(image.get_pixel(15, 5)[3], 0);
    assert_eq!(image.get_pixel(25, 5)[3], 0);
    // In memory, without a folder: no linked file at all.
    let s = read(svg("30", "10", body));
    let image = s.render((30, 10), true, None, None).unwrap();
    assert_eq!(image.get_pixel(5, 5)[3], 0);
}

/// `data:` URL of a PNG `w` × `h` header (its pixels never decoded).
fn png_header(w: u32, h: u32) -> String {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(w.to_be_bytes());
    png.extend(h.to_be_bytes());
    png.extend([8, 6, 0, 0, 0]);
    png.extend(crc(&png[12..]).to_be_bytes());
    format!("data:image/png;base64,{}", export_base64(&png))
}

fn crc(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn export_base64(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// Within `secs` seconds, or the test fails (instead of hanging).
fn quickly<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(std::time::Duration::from_secs(secs))
        .expect("finished in time")
}

#[test]
fn crafted_files_are_refused_or_bounded() {
    // Billion laughs: entities expanding to gigabytes.
    let mut laughs = String::from("<?xml version=\"1.0\"?><!DOCTYPE svg [<!ENTITY a0 \"lol\">");
    for i in 1..10 {
        let p = format!("&a{};", i - 1);
        laughs += &format!("<!ENTITY a{i} \"{}\">", p.repeat(10));
    }
    laughs += "]><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">\
               <text y=\"5\">&a9;</text></svg>";
    let r = quickly(30, move || Source::from_bytes(Arc::new(laughs.into_bytes()), None).is_ok());
    assert!(!r, "billion laughs refused");
    // A <use> bomb: each level ten copies of the one below.
    let mut uses = String::from("<defs><rect id=\"l0\" width=\"1\" height=\"1\"/>");
    for i in 1..10 {
        uses += &format!("<g id=\"l{i}\">");
        for _ in 0..10 {
            uses += &format!("<use xlink:href=\"#l{}\"/>", i - 1);
        }
        uses += "</g>";
    }
    uses += "</defs><use xlink:href=\"#l9\"/>";
    let bomb = svg("10", "10", &uses);
    let r = quickly(30, move || Source::from_bytes(Arc::new(bomb), None).is_ok());
    assert!(!r, "use bomb refused");
    // A <use> of itself, and of its parent: drawn once.
    let cycle = svg(
        "10",
        "10",
        "<g id=\"g\"><use id=\"u\" xlink:href=\"#u\"/><use xlink:href=\"#g\"/>\
         <rect width=\"10\" height=\"10\"/></g>",
    );
    let s = quickly(30, move || Source::from_bytes(Arc::new(cycle), None).ok());
    assert!(s.is_some());
    // An image claiming 100 000 × 100 000 pixels: left out, not decoded.
    let huge = format!(
        "<image width=\"10\" height=\"10\" xlink:href=\"{}\"/><rect x=\"5\" width=\"5\" \
         height=\"5\" fill=\"#f00\"/>",
        png_header(100_000, 100_000)
    );
    let data = svg("10", "10", &huge);
    let image = quickly(30, move || {
        let s = Source::from_bytes(Arc::new(data), None).unwrap();
        s.render((10, 10), true, None, None)
    });
    assert_eq!(image.unwrap().get_pixel(7, 2).0, [255, 0, 0, 255]);
    // SVGs within SVGs within SVGs…: read down to the limit only.
    let mut nested = String::from_utf8(red_square()).unwrap();
    for _ in 0..12 {
        let url = format!("data:image/svg+xml;base64,{}", export_base64(nested.as_bytes()));
        nested = String::from_utf8(svg(
            "200",
            "100",
            &format!("<image width=\"200\" height=\"100\" xlink:href=\"{url}\"/>"),
        ))
        .unwrap();
    }
    let data = nested.into_bytes();
    let s = quickly(60, move || Source::from_bytes(Arc::new(data), None).ok());
    assert!(s.is_some());
    // Deep nesting.
    let deep = svg("10", "10", &format!("{}{}", "<g>".repeat(5000), "</g>".repeat(5000)));
    let _ = quickly(30, move || Source::from_bytes(Arc::new(deep), None).is_ok());
    // Not UTF-8, not XML, empty, no root svg.
    for bad in [&b"\xff\xfe\x00<"[..], b"hello", b"", b"<html/>", b"<svg"] {
        assert!(Source::from_bytes(Arc::new(bad.to_vec()), None).is_err());
    }
    // Zero size.
    assert!(Source::from_bytes(Arc::new(svg("0", "0", "")), None).is_err());
}

/// Random damage to real-looking files: every result is an error or a
/// drawing, never a crash, each in bounded time.
#[test]
fn damaged_files_never_crash() {
    let seeds: Vec<Vec<u8>> = vec![
        red_square(),
        svg(
            "120",
            "80",
            "<defs><linearGradient id=\"g\"><stop offset=\"0\" stop-color=\"#f00\"/>\
             <stop offset=\"1\" stop-color=\"#00f\"/></linearGradient>\
             <clipPath id=\"c\"><circle cx=\"60\" cy=\"40\" r=\"30\"/></clipPath>\
             <filter id=\"f\"><feGaussianBlur stdDeviation=\"3\"/></filter>\
             <mask id=\"m\"><rect width=\"120\" height=\"80\" fill=\"#fff\"/></mask></defs>\
             <g clip-path=\"url(#c)\" mask=\"url(#m)\"><rect width=\"120\" height=\"80\" \
             fill=\"url(#g)\" filter=\"url(#f)\"/></g>\
             <path d=\"M10 10 C 20 0 40 0 50 10 S 80 20 90 10 Q 100 0 110 10 A 5 5 0 0 1 \
             110 20 Z\" stroke=\"#000\" stroke-dasharray=\"4 2\" fill=\"none\"/>\
             <text x=\"10\" y=\"70\" font-size=\"12\">Text</text>\
             <use xlink:href=\"#c\" transform=\"rotate(10)\"/>\
             <pattern id=\"p\" width=\"4\" height=\"4\" patternUnits=\"userSpaceOnUse\">\
             <rect width=\"2\" height=\"2\"/></pattern><rect y=\"40\" width=\"40\" \
             height=\"40\" fill=\"url(#p)\"/>",
        ),
    ];
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let tokens: [&[u8]; 8] = [b"<", b">", b"\"", b"-1e30", b"99999999", b"url(#", b"&", b"/>"];
    let mut cases = Vec::new();
    for seed in &seeds {
        for _ in 0..150 {
            let mut data = seed.clone();
            for _ in 0..1 + next() % 6 {
                if data.is_empty() {
                    break;
                }
                let at = (next() as usize) % data.len().max(1);
                match next() % 4 {
                    0 => data[at] = next() as u8,
                    1 => {
                        data.remove(at.min(data.len() - 1));
                    }
                    2 => {
                        let t = tokens[(next() % tokens.len() as u64) as usize];
                        data.splice(at..at, t.iter().copied());
                    }
                    _ => data.truncate(at),
                }
            }
            cases.push(data);
        }
    }
    quickly(240, move || {
        for data in cases {
            if let Ok(s) = Source::from_bytes(Arc::new(data), None) {
                let (w, h) = s.size();
                let k = 64.0 / w.max(h).max(1.0);
                let size = (((w * k) as u32).max(1), ((h * k) as u32).max(1));
                let _ = s.render(size, true, None, None);
            }
        }
    });
}

/// A file past what is read is too large, not damaged (a 100 MP document
/// exported as SVG takes ~400 MB, which is read).
#[test]
fn files_past_the_limit_are_too_large() {
    let path = crate::testing::test_dir("svg-too-large").join("big.svg");
    std::fs::File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
    let read = Source::read(&path, &mut Budget::new());
    assert!(matches!(read, Err(FileError::FileTooLarge(MAX_BYTES))), "{:?}", read.err());
    const { assert!(MAX_BYTES >= 400_000_000) };
    let _ = std::fs::remove_file(&path);
}
