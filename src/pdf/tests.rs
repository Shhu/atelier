//! PDF files made for the tests, and the reader and renderer on them.

use super::*;

/// A page of a test PDF: its media box, more entries of its dictionary
/// (boxes, /Rotate), its content stream.
pub struct TestPage<'a> {
    pub media: [f64; 4],
    pub extra: &'a str,
    pub content: &'a str,
}

impl TestPage<'_> {
    /// A `w` × `h` points page drawing `content`.
    pub fn new(w: f64, h: f64, content: &str) -> TestPage<'_> {
        TestPage {
            media: [0.0, 0.0, w, h],
            extra: "",
            content,
        }
    }
}

/// A PDF file of `pages`, with `trailer` added to its trailer.
pub fn pdf_with(pages: &[TestPage<'_>], trailer: &str) -> Vec<u8> {
    let mut objects: Vec<String> = Vec::new();
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + 2 * i))
        .collect();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages.len()
    ));
    for (i, p) in pages.iter().enumerate() {
        let [a, b, c, d] = p.media;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{a} {b} {c} {d}] {} /Contents {} 0 R >>",
            p.extra,
            4 + 2 * i
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            p.content.len(),
            p.content
        ));
    }
    let mut out = b"%PDF-1.6\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R {trailer} >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

pub fn pdf(pages: &[TestPage<'_>]) -> Vec<u8> {
    pdf_with(pages, "")
}

/// A red square of `side` points, its bottom left corner at (`x`, `y`).
pub fn red_square(x: f64, y: f64, side: f64) -> String {
    format!("1 0 0 rg {x} {y} {side} {side} re f")
}

fn read(data: Vec<u8>) -> PdfFile {
    PdfFile::from_bytes(Arc::new(data), false).expect("a PDF")
}

fn red(p: &image::Rgba<u8>) -> bool {
    p[0] > 200 && p[1] < 50 && p[2] < 50 && p[3] > 200
}

#[test]
fn boxes_default_to_the_crop_box_within_the_media_box() {
    let square = red_square(10.0, 10.0, 20.0);
    let page = TestPage {
        media: [0.0, 0.0, 200.0, 100.0],
        extra: "/CropBox [10 10 300 90] /ArtBox [20 20 60 60] /Rotate 90",
        content: &square,
    };
    let file = read(pdf(&[page, TestPage::new(50.0, 40.0, "")]));
    assert_eq!(file.pages.len(), 2);
    let p = &file.pages[0];
    assert_eq!(p.media, [0.0, 0.0, 200.0, 100.0]);
    assert_eq!(p.crop, [10.0, 10.0, 200.0, 90.0]);
    assert_eq!((p.bleed, p.trim), (p.crop, p.crop));
    assert_eq!(p.art, [20.0, 20.0, 60.0, 60.0]);
    assert_eq!(p.rotation, 90);
    // Turned a quarter: the art box shows 40 wide, 40 high; the crop
    // box 80 wide, 190 high.
    assert_eq!(file.source(0, CropTo::Crop).unwrap().size(), (80.0, 190.0));
    assert_eq!(file.pages[1].crop, [0.0, 0.0, 50.0, 40.0]);
}

#[test]
fn a_page_renders_the_right_way_up_at_any_resolution() {
    // A square at the bottom left of a 100 × 50 page.
    let square = red_square(0.0, 0.0, 25.0);
    let file = read(pdf(&[TestPage::new(100.0, 50.0, &square)]));
    let source = file.source(0, CropTo::Crop).unwrap();
    assert_eq!(source.pixels_at(144.0), (200, 100));
    let image = source
        .render((200, 100), Look::default(), None, None)
        .unwrap();
    assert!(red(image.get_pixel(5, 95)));
    assert!(red(image.get_pixel(45, 55)));
    // Sharp: its edge at pixel 50 exactly, transparent beyond.
    assert_eq!(image.get_pixel(50, 95)[3], 0);
    assert_eq!(image.get_pixel(5, 45)[3], 0);
    // On white.
    let white = Look {
        white: true,
        ..Look::default()
    };
    let image = source.render((200, 100), white, None, None).unwrap();
    assert_eq!(image.get_pixel(150, 20).0, [255, 255, 255, 255]);
}

#[test]
fn turned_pages_and_boxes_show_as_printed() {
    // A square at the bottom left, the page turned a quarter clockwise:
    // it shows at the top left.
    let square = red_square(0.0, 0.0, 25.0);
    let page = TestPage {
        extra: "/Rotate 90",
        ..TestPage::new(100.0, 50.0, &square)
    };
    let file = read(pdf(&[page]));
    let source = file.source(0, CropTo::Crop).unwrap();
    assert_eq!(source.pixels_at(72.0), (50, 100));
    let image = source
        .render((50, 100), Look::default(), None, None)
        .unwrap();
    assert!(red(image.get_pixel(2, 2)));
    assert_eq!(image.get_pixel(2, 30)[3], 0);
    assert_eq!(image.get_pixel(30, 2)[3], 0);
}

#[test]
fn the_bounding_box_is_what_the_page_draws() {
    let square = red_square(30.0, 20.0, 10.0);
    let file = read(pdf(&[TestPage::new(100.0, 50.0, &square)]));
    let b = file.source(0, CropTo::BoundingBox).unwrap();
    let [x0, y0, x1, y1] = b.area;
    let near = |a: f64, b: f64| (a - b).abs() < 0.1;
    assert!(near(x0, 30.0) && near(y0, 20.0) && near(x1, 40.0) && near(y1, 30.0));
    // A blank page: the crop box.
    let file = read(pdf(&[TestPage::new(100.0, 50.0, "")]));
    let b = file.source(0, CropTo::BoundingBox).unwrap();
    assert_eq!(b.area, [0.0, 0.0, 100.0, 50.0]);
}

#[test]
fn large_renderings_join_their_tiles() {
    // A band across the page, rendered over several tiles.
    let band = "0 0 1 rg 0 0 1000 10 re f";
    let file = read(pdf(&[TestPage::new(1000.0, 20.0, band)]));
    let source = file.source(0, CropTo::Crop).unwrap();
    let image = source
        .render((5000, 100), Look::default(), None, None)
        .unwrap();
    let tile = TILES[0];
    for x in [0, tile - 1, tile, 2 * tile + 7, 4999] {
        assert_eq!(image.get_pixel(x, 75).0, [0, 0, 255, 255], "at {x}");
        assert_eq!(image.get_pixel(x, 25)[3], 0, "at {x}");
    }
    // Cancelled: nothing.
    let cancel = AtomicBool::new(true);
    assert!(
        source
            .render((5000, 100), Look::default(), Some(&cancel), None)
            .is_none()
    );
}

#[test]
fn not_pdfs_and_protected_pdfs_say_why() {
    let old_ai = b"%!PS-Adobe-2.0 EPSF-1.2\n%%Creator:Adobe Illustrator(TM) 1.0\n".to_vec();
    assert!(matches!(
        PdfFile::from_bytes(Arc::new(old_ai.clone()), true),
        Err(FileError::NotPdfCompatible)
    ));
    assert!(matches!(
        PdfFile::from_bytes(Arc::new(old_ai), false),
        Err(FileError::Damaged)
    ));
    let garbage = b"%PDF-1.4\nnothing here".to_vec();
    assert!(PdfFile::from_bytes(Arc::new(garbage), false).is_err());
    // A user password (the standard security handler, RC4 40 bits): its
    // check fails with the empty password.
    let o = "<".to_owned() + &"11".repeat(32) + ">";
    let u = "<".to_owned() + &"22".repeat(32) + ">";
    let trailer = format!(
        "/Encrypt << /Filter /Standard /V 1 /R 2 /O {o} /U {u} /P -4 >> \
         /ID [<0123456789abcdef0123456789abcdef> <0123456789abcdef0123456789abcdef>]"
    );
    let square = red_square(0.0, 0.0, 10.0);
    let data = pdf_with(&[TestPage::new(50.0, 50.0, &square)], &trailer);
    assert!(matches!(
        PdfFile::from_bytes(Arc::new(data), false),
        Err(FileError::PdfProtected)
    ));
}

/// Damaged copies of small PDFs (bytes changed, cut, repeated): read and
/// rendered, none panics past the guard or hangs.
#[test]
fn damaged_pdfs_never_take_the_application_down() {
    let square = red_square(5.0, 5.0, 20.0);
    let text = "BT /F1 12 Tf 5 5 Td (Hello) Tj ET 0 0 1 RG 2 w 0 0 m 40 40 l S";
    let page = TestPage {
        extra: "/Resources << /Font << /F1 << /Type /Font /Subtype /Type1 \
                /BaseFont /Helvetica >> >> >> /ArtBox [1 1 30 30]",
        ..TestPage::new(50.0, 50.0, text)
    };
    let seeds = [
        pdf(&[TestPage::new(50.0, 50.0, &square)]),
        pdf(&[page, TestPage::new(20.0, 20.0, &square)]),
    ];
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n.max(1) as u64) as usize
    };
    let n = if cfg!(debug_assertions) { 300 } else { 1500 };
    for i in 0..n {
        let mut data = seeds[i % seeds.len()].clone();
        match next(4) {
            0 => {
                for _ in 0..1 + next(8) {
                    let k = next(data.len());
                    data[k] = next(256) as u8;
                }
            }
            1 => data.truncate(next(data.len())),
            2 => {
                let k = next(data.len());
                let piece = data[k..(k + next(64)).min(data.len())].to_vec();
                let at = next(data.len());
                data.splice(at..at, piece);
            }
            _ => {
                // Numbers made huge.
                let k = next(data.len());
                data.splice(k..k, b"99999999999".iter().copied());
            }
        }
        let Ok(file) = PdfFile::from_bytes(Arc::new(data), i % 2 == 0) else {
            continue;
        };
        for crop in CropTo::ALL {
            if let Some(source) = file.source(0, crop) {
                let _ = source.render((64, 64), Look::default(), None, None);
            }
        }
    }
}
