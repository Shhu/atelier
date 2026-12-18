//! Hostile files (security audit): made here, each read and drawn on
//! threads with the stacks the app's own have, refused or bounded.

use std::time::{Duration, Instant};

use super::tests::svg;
use super::*;
use crate::vector_import::on_app_stacks;

/// `n` links, each `link(i)` pointing at the next, then `last`.
fn chain(n: usize, link: impl Fn(usize) -> String, last: &str) -> Vec<u8> {
    let body: String = (0..n).map(link).collect();
    svg("10", "10", &format!("{body}{last}"))
}

fn pattern(i: usize) -> String {
    format!(
        "<pattern id=\"p{i}\" width=\"5\" height=\"5\" patternUnits=\"userSpaceOnUse\">\
         <rect width=\"5\" height=\"5\" fill=\"url(#p{})\"/></pattern>",
        i + 1
    )
}

fn patterns(n: usize) -> Vec<u8> {
    chain(n, pattern, "<rect width=\"10\" height=\"10\" fill=\"url(#p0)\"/>")
}

/// `data` read, or refused as asking too much, on every app stack.
fn read_everywhere(name: &str, data: &[u8]) -> Vec<Option<Source>> {
    let read = std::sync::Mutex::new(Vec::new());
    on_app_stacks(|| {
        let started = Instant::now();
        let source = Source::from_bytes(Arc::new(data.to_vec()), None);
        assert!(started.elapsed() < Duration::from_secs(20), "{name}: {:?}", started.elapsed());
        let source = match source {
            Ok(s) => {
                // Drawn too, from the same thread.
                assert!(s.render((10, 10), true, None, None).is_some(), "{name}");
                Some(s)
            }
            Err(FileError::TooComplex) => None,
            Err(e) => panic!("{name}: {e:?}"),
        };
        read.lock().unwrap().push(source);
    });
    read.into_inner().unwrap()
}

/// Chains of references (each pattern, mask, clipping path or filter
/// drawing the next) are read by recursion: past a length no drawing
/// needs, refused before it starts; shorter ones drawn on any stack.
#[test]
fn reference_chains_never_overflow_the_stack() {
    let masks = chain(
        1000,
        |i| {
            format!(
                "<mask id=\"m{i}\"><rect width=\"10\" height=\"10\" fill=\"white\" \
                 mask=\"url(#m{})\"/></mask>",
                i + 1
            )
        },
        "<rect width=\"10\" height=\"10\" mask=\"url(#m0)\"/>",
    );
    let clips = chain(
        2000,
        |i| {
            format!(
                "<clipPath id=\"c{i}\" clip-path=\"url(#c{})\"><rect width=\"10\" \
                 height=\"10\"/></clipPath>",
                i + 1
            )
        },
        "<rect width=\"10\" height=\"10\" clip-path=\"url(#c0)\"/>",
    );
    let images = chain(
        1000,
        |i| {
            format!(
                "<filter id=\"f{i}\"><feImage href=\"#r{}\"/></filter>\
                 <rect id=\"r{i}\" width=\"10\" height=\"10\" filter=\"url(#f{})\"/>",
                i + 1,
                i + 1
            )
        },
        "",
    );
    // The same chain through a style sheet.
    let css: String = (0..2000).map(|i| format!("#r{i}{{fill:url(#p{})}}", i + 1)).collect();
    let styled = chain(
        2000,
        |i| {
            format!(
                "<pattern id=\"p{i}\" width=\"5\" height=\"5\" patternUnits=\"userSpaceOnUse\">\
                 <rect id=\"r{i}\" width=\"5\" height=\"5\"/></pattern>"
            )
        },
        &format!("<style>{css}</style><rect width=\"10\" height=\"10\" fill=\"url(#p0)\"/>"),
    );
    let cases = [
        ("patterns 450", patterns(450)),
        ("patterns 2000", patterns(2000)),
        ("masks 1000", masks),
        ("clipping paths 2000", clips),
        ("feImage 1000", images),
        ("style sheet 2000", styled),
    ];
    for (name, data) in &cases {
        let read = read_everywhere(name, data);
        assert!(read.iter().all(Option::is_none), "{name}: refused");
    }
    // A chain of 30: drawn.
    let read = read_everywhere("patterns 30", &patterns(30));
    assert!(read.iter().all(Option::is_some));
    // A thousand groups within groups, each with its opacity.
    let deep = svg(
        "10",
        "10",
        &format!(
            "{}<rect width=\"10\" height=\"10\" fill=\"#f00\"/>{}",
            "<g opacity=\"0.999\">".repeat(1000),
            "</g>".repeat(1000)
        ),
    );
    assert!(read_everywhere("groups 1000", &deep).iter().all(Option::is_some));
}

/// The placed copy of such a file inside an .atelier document, opened
/// on any app stack: the drawing left out, its pixels kept.
#[test]
fn a_document_placing_a_chain_opens() {
    let dir = crate::testing::test_dir("hostile-placed");
    let file = dir.join("chain.svg");
    std::fs::write(&file, patterns(30)).unwrap();
    let mut doc = crate::document::Document::new(RgbaImage::new(20, 20), None);
    doc.place_file(&file, false).unwrap();
    let saved = dir.join("placed.atelier");
    doc.save(&saved).unwrap();
    // The copy inside swapped for a chain of 2000.
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&saved).unwrap()).unwrap();
    let hostile = dir.join("hostile.atelier");
    let mut out = zip::ZipWriter::new(std::fs::File::create(&hostile).unwrap());
    let mut swapped = 0;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).unwrap();
        if entry.name().ends_with(".svg") {
            let name = entry.name().to_owned();
            drop(entry);
            out.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut out, &patterns(2000)).unwrap();
            swapped += 1;
        } else {
            out.raw_copy_file(entry).unwrap();
        }
    }
    out.finish().unwrap();
    assert_eq!(swapped, 1);
    on_app_stacks(|| {
        let doc = crate::document::Document::open(&hostile).unwrap().doc;
        let smart = doc.layers.iter().find_map(|l| l.smart.as_ref()).unwrap();
        assert!(smart.contents.svg().is_none());
    });
}

/// Work far past what any drawing needs: refused or bounded, quickly.
#[test]
fn work_bombs_are_bounded() {
    // 1000 shapes in a marker, on each of 50 000 vertices.
    let rects = "<rect width=\"0.1\" height=\"0.1\"/>".repeat(1000);
    let d = format!("M0 0{}", " L1 1".repeat(50_000));
    let markers = svg(
        "10",
        "10",
        &format!(
            "<defs><marker id=\"m\" markerWidth=\"1\" markerHeight=\"1\">{rects}</marker></defs>\
             <path d=\"{d}\" marker-mid=\"url(#m)\" stroke=\"black\"/>"
        ),
    );
    // One text of 200 000 letters (laid out in quadratic time).
    let text = svg("1000", "1000", &format!("<text y=\"500\">{}</text>", "W".repeat(200_000)));
    for (name, data) in [("markers", markers), ("text", text)] {
        let started = Instant::now();
        let read = Source::from_bytes(Arc::new(data), None);
        assert!(matches!(read, Err(FileError::TooComplex)), "{name}: {:?}", read.err());
        assert!(started.elapsed() < Duration::from_secs(10), "{name}: {:?}", started.elapsed());
    }
    // A marker of 10 shapes on 100 vertices, a paragraph: drawn.
    let fine = svg(
        "100",
        "100",
        &format!(
            "<defs><marker id=\"m\">{}</marker></defs><path d=\"M0 0{}\" marker-mid=\"url(#m)\"/>\
             <text y=\"50\">{}</text>",
            "<rect width=\"1\" height=\"1\"/>".repeat(10),
            " L1 1".repeat(100),
            "Word ".repeat(200)
        ),
    );
    assert!(Source::from_bytes(Arc::new(fine), None).is_ok());

    // Turbulence of a million octaves, a 300 × 300 convolution kernel:
    // clamped (ten octaves, as browsers do) and left out.
    let kernel = vec!["1"; 90_000].join(" ");
    let filters = svg(
        "4000",
        "4000",
        &format!(
            "<filter id=\"t\"><feTurbulence baseFrequency=\"0.05\" numOctaves=\"1000000\"/>\
             </filter><filter id=\"c\"><feConvolveMatrix order=\"300\" kernelMatrix=\"{kernel}\"/>\
             </filter><rect width=\"4000\" height=\"2000\" filter=\"url(#t)\"/>\
             <rect y=\"2000\" width=\"4000\" height=\"2000\" filter=\"url(#c)\"/>"
        ),
    );
    let s = Source::from_bytes(Arc::new(filters), None).unwrap();
    let mut seen = (None, None);
    let mut groups = vec![s.tree.root()];
    while let Some(g) = groups.pop() {
        for f in g.filters() {
            for node in f.nodes() {
                use usvg::filtra_types::Primitive as P;
                match &node.primitive {
                    P::Turbulence(t) => seen.0 = Some(t.num_octaves),
                    P::ConvolveMatrix(c) => seen.1 = Some((c.order_x, c.order_y)),
                    _ => {}
                }
            }
        }
        groups.extend(g.children().iter().filter_map(|n| match n {
            usvg::Node::Group(g) => Some(g.as_ref()),
            _ => None,
        }));
    }
    assert_eq!(seen.0, Some(10));
    assert_ne!(seen.1, Some((300, 300)));
}

/// A .svgz inflating far past the memory free: refused before it is
/// inflated whole (`Budget`), not after reading 256 MB.
#[test]
fn compressed_bombs_take_from_the_budget() {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">")
        .unwrap();
    let spaces = vec![b' '; 1 << 20];
    for _ in 0..64 {
        gz.write_all(&spaces).unwrap();
    }
    gz.write_all(b"</svg>").unwrap();
    let data = gz.finish().unwrap();
    assert!(data.len() < 200_000);
    // 200 MB free: a share of it, the tree eight times the text.
    crate::document::set_test_free_memory(Some(200 << 20));
    let read = Source::from_bytes(Arc::new(data.clone()), None);
    crate::document::set_test_free_memory(None);
    assert!(matches!(read, Err(FileError::LowMemory(_))), "{:?}", read.err());
    // With room: read.
    crate::document::set_test_free_memory(Some(8 << 30));
    let read = Source::from_bytes(Arc::new(data), None);
    crate::document::set_test_free_memory(None);
    assert!(read.is_ok());
}

/// An image linked by an SVG is read only from the SVG's folder and the
/// ones within it: never above it, by an absolute path or file: URL
/// elsewhere, nor from another machine.
#[test]
fn linked_images_stay_in_the_files_folder() {
    let root = crate::testing::test_dir("hostile-links");
    let (doc, secret) = (root.join("doc"), root.join("secret"));
    std::fs::create_dir_all(doc.join("sub dir")).unwrap();
    std::fs::create_dir_all(&secret).unwrap();
    let blue = RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 255, 255]));
    blue.save(doc.join("sub dir/in.png")).unwrap();
    blue.save(secret.join("out.png")).unwrap();
    let out = secret.join("out.png");
    let hrefs = [
        ("sub%20dir/in.png", true),
        ("./sub dir/../sub dir/in.png", true),
        ("../secret/out.png", false),
        ("sub dir/../../secret/out.png", false),
        (&*out.to_string_lossy(), false),
        (&*format!("file://{}", out.display()), false),
        (&*format!("file://localhost{}", out.display()), false),
        ("file://host/share/out.png", false),
        ("file:///C:/secret/out.png", false),
        (r"\\host\share\out.png", false),
        ("//host/share/out.png", false),
        ("https://example.com/out.png", false),
    ];
    let body: String = hrefs
        .iter()
        .enumerate()
        .map(|(i, (href, _))| {
            let href = href.replace('&', "&amp;").replace('"', "&quot;");
            format!("<image x=\"{}\" width=\"10\" height=\"10\" xlink:href=\"{href}\"/>", i * 10)
        })
        .collect();
    let file = doc.join("links.svg");
    let n = hrefs.len() as u32;
    std::fs::write(&file, svg(&(n * 10).to_string(), "10", &body)).unwrap();
    let s = Source::read(&file, &mut crate::document::Budget::new()).unwrap();
    let image = s.render((n * 10, 10), true, None, None).unwrap();
    for (i, (href, drawn)) in hrefs.iter().enumerate() {
        let alpha = image.get_pixel(i as u32 * 10 + 5, 5)[3];
        assert_eq!(alpha == 255, *drawn, "{href}");
    }
    // A symbolic link out of the folder: not followed.
    #[cfg(unix)]
    {
        let link = doc.join("escape.png");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&out, &link).unwrap();
        assert_eq!(linked_path("escape.png", &doc), None);
        assert!(linked_path("sub dir/in.png", &doc).is_some());
    }
}

/// Placed, an SVG keeps the images it links to (from its folder) inside
/// its copy: saved, opened elsewhere, drawn again at another size.
#[test]
fn placed_svgs_keep_their_linked_images() {
    let dir = crate::testing::test_dir("placed-linked");
    RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 255, 255]))
        .save(dir.join("dot.png"))
        .unwrap();
    let file = dir.join("logo.svg");
    let body = "<image width=\"10\" height=\"10\" xlink:href=\"dot.png\"/>";
    std::fs::write(&file, svg("10", "10", body)).unwrap();
    let mut doc = crate::document::Document::new(RgbaImage::new(10, 10), None);
    doc.place_file(&file, false).unwrap();
    let saved = dir.join("placed.atelier");
    doc.save(&saved).unwrap();
    std::fs::remove_file(dir.join("dot.png")).unwrap();
    let mut doc = crate::document::Document::open(&saved).unwrap().doc;
    let i = doc.layers.len() - 1;
    let smart = doc.layers[i].smart.as_ref().unwrap();
    let svg = smart.contents.svg().expect("the drawing kept");
    let image = svg.render((40, 40), true, None, None).unwrap();
    assert_eq!(image.get_pixel(20, 20).0, [0, 0, 255, 255]);
    doc.active = i;
    assert!(doc.flatten().get_pixel(5, 5)[2] > 200);
}

/// A filtered drawing rendered large (a blur over 16 000 pixels): its
/// layers reach around each tile, so tiles are full-width bands few
/// enough at once for their buffers to fit, the progress moves band by
/// band, and Cancel stops it at the next one.
#[test]
fn filtered_drawings_render_in_bands_that_fit() {
    let blur = svg(
        "16000",
        "16000",
        "<filter id=\"b\"><feGaussianBlur stdDeviation=\"4\"/></filter>\
         <rect width=\"16000\" height=\"16000\" fill=\"#f00\" filter=\"url(#b)\"/>",
    );
    let s = Source::from_bytes(Arc::new(blur), None).unwrap();
    let size = (16000, 16000);
    let px = |w: u32, h: u32| u64::from(w) * u64::from(h);
    let map = tiny_skia::Transform::identity();
    for room in [8u64 << 30, 2 << 30, 512 << 20] {
        let t = s.tiling(map, size, room).unwrap();
        assert_eq!(t.w, 16000);
        // The band, and the filter's layer five bands high.
        let cost = px(t.w, t.h) * 8 + px(t.w, 5 * t.h) * 16;
        assert!(t.at_once as u64 * cost <= room, "{room}: {t:?}");
        assert!(t.tiles(size).len() >= 2 * crate::vector_import::threads().min(8));
    }
    assert!(matches!(s.tiling(map, size, 16 << 20), Err(Halt::Memory)));
    // 4000 × 4000: cancelled once the progress moved.
    let (cancel, progress) = (AtomicBool::new(false), AtomicU32::new(0));
    let started = Instant::now();
    let (drawn, cancelled_at) = std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            while progress.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            Instant::now()
        });
        let drawn = s.render_checked((4000, 4000), true, Some(&cancel), Some(&progress));
        (drawn, watcher.join().unwrap())
    });
    assert!(matches!(drawn, Err(Halt::Cancelled)), "{:?}", drawn.as_ref().err());
    let done = progress.load(std::sync::atomic::Ordering::Relaxed);
    // (Elements off a band are not drawn: it may be done by then.)
    assert!(done > 0, "{done}");
    // Stopped within a band or so of the Cancel.
    let after = cancelled_at.elapsed();
    assert!(after < started.elapsed() / 2 + Duration::from_secs(2), "{after:?}");
}

/// An id borne by several elements: the parser follows a `<use>` to the
/// first and other references to the last, so each is counted. A decoy
/// before each link of a chain, or before a marker, hides nothing.
#[test]
fn duplicate_ids_hide_no_chain() {
    let decoyed = chain(
        2000,
        |i| format!("<g id=\"p{i}\"/>{}", pattern(i)),
        "<rect width=\"10\" height=\"10\" fill=\"url(#p0)\"/>",
    );
    let read = read_everywhere("decoyed patterns 2000", &decoyed);
    assert!(read.iter().all(Option::is_none));
    // 1000 shapes in a marker on 50 000 vertices, behind a decoy.
    let rects = "<rect width=\"0.1\" height=\"0.1\"/>".repeat(1000);
    let d = format!("M0 0{}", " L1 1".repeat(50_000));
    let markers = svg(
        "10",
        "10",
        &format!(
            "<g id=\"m\"/><defs><marker id=\"m\" markerWidth=\"1\" markerHeight=\"1\">{rects}\
             </marker></defs><path d=\"{d}\" marker-mid=\"url(#m)\" stroke=\"black\"/>"
        ),
    );
    let started = Instant::now();
    let read = Source::from_bytes(Arc::new(markers), None);
    assert!(matches!(read, Err(FileError::TooComplex)), "{:?}", read.err());
    assert!(started.elapsed() < Duration::from_secs(10));
    // Two drawings put together, each with its gradient "a": drawn.
    let twice = svg(
        "20",
        "10",
        "<linearGradient id=\"a\"><stop stop-color=\"#f00\"/></linearGradient>\
         <rect width=\"10\" height=\"10\" fill=\"url(#a)\"/>\
         <linearGradient id=\"a\"><stop stop-color=\"#00f\"/></linearGradient>\
         <rect x=\"10\" width=\"10\" height=\"10\" fill=\"url(#a)\"/>",
    );
    let s = Source::from_bytes(Arc::new(twice), None).unwrap();
    assert_eq!(s.render((20, 10), true, None, None).unwrap().get_pixel(15, 5)[3], 255);
}

/// An SVG linking to itself `n` times (in `dir`).
fn self_linked(dir: &Path, n: usize) -> PathBuf {
    let file = dir.join(format!("self-{n}.svg"));
    let body = format!("<image href=\"self-{n}.svg\" width=\"10\" height=\"10\"/>").repeat(n);
    std::fs::write(&file, svg("10", "10", &body)).unwrap();
    file
}

/// The images a file links to are read once each, however many
/// elements link to them, and what they take is taken from the budget:
/// placed (put in the copy), and opened (each copy of an SVG's tree).
#[test]
fn linked_images_are_read_once_within_the_budget() {
    let dir = crate::testing::test_dir("hostile-self-links");
    // Placed: 5000 copies of itself would make gigabytes of text.
    let started = Instant::now();
    let placed = Source::read_placed(&self_linked(&dir, 5000), &mut Budget::new());
    assert!(matches!(placed, Err(FileError::TooComplex)), "{:?}", placed.err());
    // 1000 copies, about 80 MB: within 8 GB, not within 200 MB.
    let thousand = self_linked(&dir, 1000);
    crate::document::set_test_free_memory(Some(200 << 20));
    let placed = Source::read_placed(&thousand, &mut Budget::new());
    crate::document::set_test_free_memory(Some(8 << 30));
    assert!(matches!(placed, Err(FileError::LowMemory(_))), "{:?}", placed.err());
    let placed = Source::read_placed(&thousand, &mut Budget::new());
    assert!(placed.is_ok(), "{:?}", placed.err());
    // Opened: the linked file parsed once (it was 1000 times), its tree
    // copied for each element from the budget.
    let opened = Source::read(&thousand, &mut Budget::new());
    assert!(opened.is_ok(), "{:?}", opened.err());
    crate::document::set_test_free_memory(Some(100 << 20));
    let opened = Source::read(&thousand, &mut Budget::new());
    crate::document::set_test_free_memory(None);
    assert!(matches!(opened, Err(FileError::LowMemory(_))), "{:?}", opened.err());
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

/// SVGs within an SVG (as `data:` images) take their trees from the
/// budget of the file holding them, not each from a budget of its own.
#[test]
fn nested_svgs_share_the_budget() {
    use base64::Engine as _;
    // 100 000 elements once copies are made: 50 MB of tree.
    let uses: String = (0..5)
        .map(|i| format!("<g id=\"l{}\">{}</g>", i + 1, format!("<use href=\"#l{i}\"/>").repeat(10)))
        .collect();
    let inner = svg(
        "10",
        "10",
        &format!("<defs><g id=\"l0\"><rect width=\"1\" height=\"1\"/></g>{uses}</defs><use href=\"#l5\"/>"),
    );
    let url = base64::engine::general_purpose::STANDARD.encode(&inner);
    let body = format!("<image href=\"data:image/svg+xml;base64,{url}\" width=\"10\" height=\"10\"/>").repeat(8);
    let outer = svg("10", "10", &body);
    crate::document::set_test_free_memory(Some(400 << 20));
    let read = Source::from_bytes(Arc::new(outer.clone()), None);
    crate::document::set_test_free_memory(Some(8 << 30));
    assert!(matches!(read, Err(FileError::LowMemory(_))), "{:?}", read.err());
    let read = Source::from_bytes(Arc::new(outer), None);
    crate::document::set_test_free_memory(None);
    assert!(read.is_ok(), "{:?}", read.err());
}

/// `n` levels of groups, each with `open` as its start tag, around a
/// rectangle far larger than the drawing.
fn nested(n: usize, defs: &str, open: &str) -> Source {
    let body = format!(
        "{defs}{}<rect x=\"-1e5\" y=\"-1e5\" width=\"1e6\" height=\"1e6\" fill=\"#f00\"/>{}",
        open.repeat(n),
        "</g>".repeat(n)
    );
    Source::from_bytes(Arc::new(svg("2048", "2048", &body)), None).unwrap()
}

/// Each level of isolated groups (opacity, filter, mask) holds a layer of
/// the tile while the ones within are drawn: the tiles are cut small
/// enough for all of them to fit, and they are refused when even the
/// smallest would not.
#[test]
fn nested_layers_are_in_the_tiles_cost() {
    let map = tiny_skia::Transform::identity();
    let size = (2048, 2048);
    let px = |t: &Tiling| u64::from(t.w) * u64::from(t.h);
    let opacity = nested(256, "", "<g opacity=\"0.99\">");
    let t = opacity.tiling(map, size, 1 << 30).unwrap();
    // A layer of four bytes a pixel for each level.
    assert!(t.at_once as u64 * px(&t) * (8 + 4 * 256) <= 1 << 30, "{t:?}");
    let filter = "<filter id=\"f\"><feOffset dx=\"1\"/></filter>";
    let filters = nested(16, filter, "<g filter=\"url(#f)\">");
    let t = filters.tiling(map, size, 4 << 30).unwrap();
    // Each filter's layer and buffers, five bands high (and five times
    // as wide: the region reaches past the drawing).
    assert!(t.at_once as u64 * px(&t) * 16 * 25 * 16 <= 4 << 30, "{t:?}");
    assert_eq!(filters.tiling(map, size, 64 << 20).err(), Some(Halt::Memory));
    // 256 levels over all of it: minutes of work, refused.
    let filters = nested(256, filter, "<g filter=\"url(#f)\">");
    assert_eq!(filters.tiling(map, size, 1 << 40).err(), Some(Halt::TooComplex));
    let masks = nested(
        64,
        "<mask id=\"m\" maskUnits=\"userSpaceOnUse\" x=\"-1e5\" y=\"-1e5\" width=\"1e6\" \
         height=\"1e6\"><rect x=\"-1e5\" y=\"-1e5\" width=\"1e6\" height=\"1e6\" fill=\"#fff\"/></mask>",
        "<g mask=\"url(#m)\">",
    );
    let t = masks.tiling(map, size, 1 << 30).unwrap();
    assert!(t.at_once as u64 * px(&t) * 64 * 13 <= 1 << 30, "{t:?}");
    // Drawn small, as they should.
    for s in [&opacity, &masks] {
        let image = s.render_checked((64, 64), true, None, None).unwrap();
        assert_eq!(image.get_pixel(32, 32)[0], 255);
    }
}

/// `n` copies (by `<use>`, ten by ten) of `shape`.
fn copies(n: u32, shape: &str) -> Source {
    let levels = n.ilog10() as usize;
    let uses: String = (0..levels)
        .map(|i| format!("<g id=\"l{}\">{}</g>", i + 1, format!("<use href=\"#l{i}\"/>").repeat(10)))
        .collect();
    let body = format!("<defs><g id=\"l0\">{shape}</g>{uses}</defs><use href=\"#l{levels}\"/>");
    Source::from_bytes(Arc::new(svg("2048", "2048", &body)), None).unwrap()
}

/// The work of drawing is counted copy by copy: ten thousand copies of
/// a half-transparent rectangle over the whole drawing are refused at
/// 2048 × 2048 (minutes of work), drawn small; and Cancel stops it
/// between two copies, not at the end of the tile.
#[test]
fn render_work_is_counted_and_cancelled_between_elements() {
    let fills = copies(10_000, "<rect width=\"2048\" height=\"2048\" fill=\"#f00\" fill-opacity=\"0.5\"/>");
    assert_eq!(fills.render_checked((2048, 2048), true, None, None).err(), Some(Halt::TooComplex));
    let small = fills.render_checked((32, 32), true, None, None).unwrap();
    assert_eq!(small.get_pixel(16, 16)[0], 255);
    // 1024 × 1024: tens of seconds of work, cancelled a quarter second in.
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let drawn = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(250));
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        fills.render_checked((1024, 1024), true, Some(&cancel), None)
    });
    assert_eq!(drawn.err(), Some(Halt::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    // Copies of a 19 000-letter text: each laid out.
    let text = format!("<text id=\"t\" y=\"50\">{}</text>", "W".repeat(19_000));
    let uses = svg("100", "100", &format!("<defs>{text}</defs>{}", "<use href=\"#t\"/>".repeat(100)));
    let read = Source::from_bytes(Arc::new(uses), None);
    assert!(matches!(read, Err(FileError::TooComplex)), "{:?}", read.err());
    // A style sheet matching `rect g g g` over a thousand nested groups
    // (the matcher tries every three of them), refused at once.
    let css = svg(
        "10",
        "10",
        &format!("<style>rect g g g{{fill:red}}</style>{}<rect/>{}", "<g>".repeat(1000), "</g>".repeat(1000)),
    );
    let started = Instant::now();
    let read = Source::from_bytes(Arc::new(css), None);
    assert!(matches!(read, Err(FileError::TooComplex)), "{:?}", read.err());
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// Three thousand blurred shapes drawn large: bands low enough for the
/// progress to move soon and Cancel to land quickly.
#[test]
fn many_filters_render_in_short_bands() {
    let body: String = (0..3000)
        .map(|i| {
            format!(
                "<circle cx=\"{}\" cy=\"{}\" r=\"40\" fill=\"#00f\" filter=\"url(#b)\"/>",
                (i * 97) % 6000,
                (i * 89) % 6000
            )
        })
        .collect();
    let data = svg("6000", "6000", &format!("<filter id=\"b\"><feGaussianBlur stdDeviation=\"8\"/></filter>{body}"));
    let s = Source::from_bytes(Arc::new(data), None).unwrap();
    let size = (6000, 6000);
    let t = s.tiling(tiny_skia::Transform::identity(), size, 8 << 30).unwrap();
    assert_eq!(t.w, 6000);
    let census = census::Census::of(&s.tree, tiny_skia::Transform::identity(), size);
    assert!(census.tile_work(t.w, t.h) <= census::TILE_WORK, "{t:?}");
    let (cancel, progress) = (AtomicBool::new(false), AtomicU32::new(0));
    let started = Instant::now();
    let (drawn, first, cancelled_at) = std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            while progress.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            let first = started.elapsed();
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            (first, Instant::now())
        });
        let drawn = s.render_checked(size, true, Some(&cancel), Some(&progress));
        let (first, at) = watcher.join().unwrap();
        (drawn, first, at)
    });
    assert_eq!(drawn.err(), Some(Halt::Cancelled));
    assert!(first < Duration::from_secs(2), "{first:?}");
    assert!(cancelled_at.elapsed() < Duration::from_secs(1), "{:?}", cancelled_at.elapsed());
}

/// Drawn element by element (to cancel between them), a drawing looks
/// as the renderer draws it whole.
#[test]
fn elements_drawn_one_by_one_look_the_same() {
    let data = svg(
        "300",
        "200",
        "<defs><linearGradient id=\"g\"><stop stop-color=\"#f00\"/><stop offset=\"1\" stop-color=\"#00f\"/>\
         </linearGradient><pattern id=\"p\" width=\"7\" height=\"7\" patternUnits=\"userSpaceOnUse\">\
         <circle cx=\"3\" cy=\"3\" r=\"2\" fill=\"#0a0\"/></pattern>\
         <filter id=\"b\"><feGaussianBlur stdDeviation=\"3\"/></filter>\
         <clipPath id=\"c\"><circle cx=\"200\" cy=\"100\" r=\"60\"/></clipPath></defs>\
         <g transform=\"translate(10 5) rotate(3)\"><rect width=\"120\" height=\"80\" fill=\"url(#g)\"/>\
         <g transform=\"scale(1.5)\"><ellipse cx=\"50\" cy=\"90\" rx=\"30\" ry=\"10\" fill=\"url(#p)\" \
         stroke=\"#000\" stroke-width=\"2.5\"/></g></g>\
         <g opacity=\"0.6\"><rect x=\"100\" y=\"40\" width=\"150\" height=\"100\" fill=\"#fc0\"/></g>\
         <rect x=\"180\" y=\"20\" width=\"90\" height=\"170\" fill=\"#09f\" clip-path=\"url(#c)\"/>\
         <circle cx=\"60\" cy=\"150\" r=\"30\" fill=\"#f0f\" filter=\"url(#b)\"/>\
         <text x=\"20\" y=\"190\" font-size=\"20\">Atelier</text>",
    );
    let s = Source::from_bytes(Arc::new(data), None).unwrap();
    for (scale, x, y) in [(1.0, 0.0, 0.0), (2.5, -100.0, -37.5)] {
        let to = [scale, 0.0, 0.0, scale, x, y];
        let ours = s.render_mapped(to, (300, 200), true, None, None).unwrap();
        // The renderer on the same tiles.
        let ts = tiny_skia::Transform::from_row(scale as f32, 0.0, 0.0, scale as f32, x as f32, y as f32);
        let tiling = s.tiling(ts, (300, 200), 1 << 30).unwrap();
        let mut differing = 0;
        for (tx, ty, tw, th) in tiling.tiles((300, 200)) {
            let mut pixmap = tiny_skia::Pixmap::new(tw, th).unwrap();
            resvg::render(&s.tree, ts.post_translate(-(tx as f32), -(ty as f32)), &mut pixmap.as_mut());
            for (i, b) in pixmap.pixels().iter().enumerate() {
                let a = ours.get_pixel(tx + i as u32 % tw, ty + i as u32 / tw);
                let b = b.demultiply();
                // The same but for a few edge pixels (the transform
                // rounded otherwise).
                let far = (a.0.iter().zip([b.red(), b.green(), b.blue(), b.alpha()])).any(|(u, v)| u.abs_diff(v) > 2);
                differing += usize::from(far);
            }
        }
        assert!(differing <= 30, "{scale}: {differing}");
    }
}


/// A PNG's header only, saying `w` × `h` (all the reader looks at; the
/// renderer, failing to decode it, draws nothing).
fn png_header(w: u32, h: u32) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend(kind);
        out.extend(data);
        out.extend(crc.sum().to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = [w.to_be_bytes(), h.to_be_bytes()].concat();
    ihdr.extend([8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn base64(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// A 1000-unit drawing with `defs` and `body`, `{img}` in them an
/// embedded `side`² PNG.
fn with_image(side: u32, defs: &str, body: &str) -> Source {
    let img = format!("data:image/png;base64,{}", base64(&png_header(side, side)));
    let data = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1000\" height=\"1000\" viewBox=\"0 0 1000 1000\">\
         <defs>{}</defs>{body}</svg>",
        defs.replace("{img}", &img)
    );
    Source::from_bytes(Arc::new(data.into_bytes()), None).unwrap()
}

/// Sixteen cells over the drawing, `cell(x, y)` each.
fn sixteen(cell: impl Fn(u32, u32) -> String) -> String {
    (0..16).map(|i| cell(i % 4 * 250, i / 4 * 250)).collect()
}

/// A raster image within a pattern, a mask or an SVG image is decoded
/// whole however small it is drawn: each tile rendered at once has room
/// for it (the security audit's files aborted allocating a gigabyte per
/// tile, eight at once). And drawn large, it is not charged by the area
/// it covers: an honest mask holding a photo renders at 8192 pixels.
#[test]
fn images_within_resources_are_charged_their_decoding() {
    let room = 2457 << 20;
    let decoded = 16384u64 * 16384 * 8;
    let at = |px: f32| tiny_skia::Transform::from_scale(px / 1000.0, px / 1000.0);
    let pattern = with_image(
        16384,
        "<pattern id=\"p\" width=\"100\" height=\"100\" patternUnits=\"userSpaceOnUse\" \
         patternTransform=\"scale(0.05)\"><image width=\"100\" height=\"100\" href=\"{img}\"/></pattern>",
        &sixteen(|x, y| format!("<rect x=\"{x}\" y=\"{y}\" width=\"5\" height=\"5\" fill=\"url(#p)\"/>")),
    );
    let mask = with_image(
        16384,
        "<mask id=\"m\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"100\" height=\"100\">\
         <image width=\"100\" height=\"100\" href=\"{img}\"/></mask>",
        &sixteen(|x, y| {
            format!(
                "<g transform=\"translate({x} {y}) scale(0.05)\">\
                 <rect width=\"100\" height=\"100\" mask=\"url(#m)\"/></g>"
            )
        }),
    );
    // One SVG holding the image, used sixteen times two units wide.
    let inner = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16384\" height=\"16384\"><image width=\"16384\" \
         height=\"16384\" href=\"data:image/png;base64,{}\"/></svg>",
        base64(&png_header(16384, 16384))
    );
    let nested = with_image(
        1,
        &format!(
            "<image id=\"i\" width=\"2\" height=\"2\" href=\"data:image/svg+xml;base64,{}\"/>",
            base64(inner.as_bytes())
        ),
        &sixteen(|x, y| format!("<use x=\"{x}\" y=\"{y}\" href=\"#i\"/>")),
    );
    for (name, s) in [("pattern", &pattern), ("mask", &mask), ("nested", &nested)] {
        let census = census::Census::of(&s.tree, at(2048.0), (2048, 2048));
        assert!(census.decoded >= decoded as f64, "{name}: {census:?}");
        let t = s.tiling(at(2048.0), (2048, 2048), room).unwrap();
        assert_eq!(t.at_once, 1, "{name}: {t:?}");
        // Less room than one decoding: refused, not aborted.
        assert_eq!(s.tiling(at(2048.0), (2048, 2048), decoded / 2).err(), Some(Halt::Memory), "{name}");
    }
    // A photo of 4000² in a mask over a 1000-unit drawing, at 8192
    // pixels: its decoding (128 MB) beside the tiles, not scaled up.
    let photo = with_image(
        4000,
        "<mask id=\"m\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"1000\" height=\"1000\">\
         <image width=\"1000\" height=\"1000\" href=\"{img}\"/></mask>",
        "<rect width=\"1000\" height=\"1000\" fill=\"#08f\" mask=\"url(#m)\"/>",
    );
    let census = census::Census::of(&photo.tree, at(8192.0), (8192, 8192));
    assert!(census.memory + census.decoded < 1e9, "{census:?}");
    let t = photo.tiling(at(8192.0), (8192, 8192), room).unwrap();
    assert!(t.at_once >= 2, "{t:?}");
}

/// Style sheets are costed by the declarations they write and the
/// attribute values they read, not only by their combinators (the
/// security audit's files took minutes to parse): one `*` rule of 100 000
/// declarations on 10 000 elements (the parser reads it in quadratic
/// time), 2000 `[d~=…]` rules on long paths, refused at once. A style sheet as drawing programs write them (a class
/// a style, each element of one class) reads.
#[test]
fn style_work_is_bounded() {
    let rects = |n: usize| "<rect width=\"1\" height=\"1\"/>".repeat(n);
    let decls = svg(
        "10",
        "10",
        &format!("<style>* {{ {} }}</style>{}", "fill:red;".repeat(100_000), rects(10_000)),
    );
    let rules: String = (0..2000).map(|i| format!("[d~=z{i}]{{fill:url(#g)}}")).collect();
    let d = format!("M0 0 {}", "L1 1 ".repeat(20_000));
    let attrs = svg(
        "10",
        "10",
        &format!("<style>{rules}</style><linearGradient id=\"g\"/>{}", format!("<path d=\"{d}\"/>").repeat(100)),
    );
    // Short enough to read, too many written.
    let writes = svg(
        "10",
        "10",
        &format!("<style>* {{ {} }}</style>{}", "fill:red;".repeat(2000), rects(10_000)),
    );
    for (name, data) in [("declarations", decls), ("attributes", attrs), ("writes", writes)] {
        let started = Instant::now();
        let read = Source::from_bytes(Arc::new(data), None);
        assert!(matches!(read, Err(FileError::TooComplex)), "{name}: {:?}", read.err());
        assert!(started.elapsed() < Duration::from_secs(5), "{name}: {:?}", started.elapsed());
    }
    let classes: String = (0..500)
        .map(|i| format!(".st{i}{{fill:#{:06x};stroke:none;opacity:0.9}}", i * 997))
        .collect();
    let shapes: String = (0..20_000)
        .map(|i| format!("<rect class=\"st{}\" x=\"{}\" width=\"1\" height=\"1\"/>", i % 500, i % 100))
        .collect();
    let honest = svg("100", "100", &format!("<style>{classes}</style>{shapes}"));
    let s = Source::from_bytes(Arc::new(honest), None).unwrap();
    assert_eq!(s.tree.root().children().len(), 20_000);
}
