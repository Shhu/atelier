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
    assert_eq!(s.filtered, 1);
    let size = (16000, 16000);
    let px = |w: u32, h: u32| u64::from(w) * u64::from(h);
    for room in [8u64 << 30, 2 << 30, 512 << 20] {
        let t = s.tiling(size, room).unwrap();
        assert_eq!(t.w, 16000);
        // The band, and the filter's layer five bands high.
        let cost = px(t.w, t.h) * 8 + px(t.w, 5 * t.h) * 16;
        assert!(t.at_once as u64 * cost <= room, "{room}: {t:?}");
        assert!(t.tiles(size).len() >= 2 * crate::vector_import::threads().min(8));
    }
    assert!(matches!(s.tiling(size, 16 << 20), Err(Halt::Memory)));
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
    assert!(done > 0 && done < 1000, "{done}");
    // Stopped within a band or so of the Cancel.
    let after = cancelled_at.elapsed();
    assert!(after < started.elapsed() / 2 + Duration::from_secs(2), "{after:?}");
}
