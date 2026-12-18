//! PDF and Illustrator files opened (Import PDF): a page rendered from
//! its vectors as a one-layer document, cropped to one of its boxes, at
//! the size and resolution asked.

use std::sync::atomic::{AtomicBool, AtomicU32};

use super::*;
use crate::pdf::{CropTo, DEFAULT_RESOLUTION, Look, PdfFile};
use crate::vector_import::Halt;

/// What Import PDF opens: a page, cropped to a box, at a size.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfImport {
    pub page: usize,
    pub crop: CropTo,
    pub size: (u32, u32),
    /// Pixels per inch (the document's resolution).
    pub ppi: f64,
    pub look: Look,
}

impl PdfImport {
    /// What a file opens with when nothing is asked (Batch): its first
    /// page, in its default box, at 300 pixels per inch (less for a page
    /// too large for it).
    pub fn default_for(file: &PdfFile, path: &Path) -> Option<Self> {
        let crop = CropTo::default_for(path);
        let source = file.source(0, crop)?;
        let ppi = crate::vector_import::fitting_ppi(DEFAULT_RESOLUTION, source.size());
        Some(Self {
            page: 0,
            crop,
            size: source.pixels_at(ppi),
            ppi,
            look: Look::default(),
        })
    }
}

impl Document {
    /// The document's resolution, in pixels per inch (72 unless its file
    /// said otherwise).
    pub fn resolution(&self) -> f64 {
        (self.file_metadata.image.as_ref())
            .and_then(|m| m.density)
            .map(|(x, _)| x)
            .filter(|x| x.is_finite() && *x > 0.0)
            .unwrap_or(crate::pdf::POINTS)
    }

    /// Page `import.page` of `file` (the file at `path`) as a new
    /// document, its pixels taken from `budget`; rendered here, on any
    /// thread. `None` once `cancel` is set.
    pub fn from_pdf(
        file: &PdfFile,
        path: &Path,
        import: &PdfImport,
        budget: &mut Budget,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Result<Option<Self>, FileError> {
        let source = (file.source(import.page, import.crop)).ok_or(FileError::Damaged)?;
        let (w, h) = import.size;
        file_io::check_size(w, h)?;
        // The image, and the tiles it is put together from.
        budget.take(w, h, 8)?;
        let image = match source.render_checked((w, h), import.look, cancel, progress) {
            Ok(image) => image,
            Err(Halt::Cancelled) => return Ok(None),
            Err(e) => return Err(e.file_error()),
        };
        let mut doc = Self::new(image, Some(path.to_path_buf()));
        let ppi = import.ppi.clamp(1.0, f64::from(MAX_RESOLUTION));
        let meta = doc.file_metadata.image.get_or_insert_default();
        Arc::make_mut(meta).density = Some((ppi, ppi));
        Ok(Some(doc))
    }

    /// A PDF opened without asking (see [`PdfImport::default_for`]).
    pub(super) fn open_pdf(path: &Path, memory: MemoryUse) -> Result<Opened, FileError> {
        let budget = &mut memory.budget();
        let file = PdfFile::read(path, budget)?;
        let import = PdfImport::default_for(&file, path).ok_or(FileError::Damaged)?;
        let doc = Self::from_pdf(&file, path, &import, budget, None, None)?;
        let notes: Vec<String> = (file.pages.len() > 1)
            .then(|| t!("files4-note-pages"))
            .into_iter()
            .collect();
        let mut doc = doc.ok_or(FileError::Damaged)?;
        doc.file_notes = notes.clone();
        Ok(Opened {
            doc,
            animated: false,
            notes,
        })
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::pdf::tests::{TestPage, pdf, red_square};
    use crate::xform::{Homography, Map, Warp};

    fn folder(name: &str) -> PathBuf {
        crate::testing::test_dir(&format!("pdf-doc-{name}"))
    }

    /// The active smart object shown through `map` (contents → canvas).
    fn render_with(doc: &mut Document, map: Map) -> impl Fn(i64, i64) -> [u8; 4] + use<> {
        let (x, y) = doc.active_layer().offset;
        let (x, y) = (x as f64, y as f64);
        let map = match map {
            Map::Projective(h) => {
                Map::Projective(h.then(&Homography::affine([1.0, 0.0, -x, 0.0, 1.0, -y])))
            }
            Map::Warp(w) => Map::Warp(w.mapped(|[a, b]| [a - x, b - y])),
        };
        let active = doc.active;
        assert!(doc.edit_smart(active, "Transform".into(), |s| s.map = map));
        let layer = doc.active_layer().clone();
        move |x, y| layer.pixel_at(x, y).unwrap_or([0; 4])
    }

    /// Two pages: 2 × 1 inches with a red half-inch square at its bottom
    /// left, then a blank one.
    fn two_pages(dir: &Path, name: &str) -> PathBuf {
        let square = red_square(0.0, 0.0, 36.0);
        let path = dir.join(name);
        let pages = [
            TestPage::new(144.0, 72.0, &square),
            TestPage::new(72.0, 72.0, ""),
        ];
        std::fs::write(&path, pdf(&pages)).unwrap();
        path
    }

    /// A page too large at 300 ppi (200 inches): opened or placed without
    /// asking at the most a document may be, not refused.
    #[test]
    fn large_pages_open_at_the_most_they_can() {
        let dir = folder("large");
        let path = dir.join("large.pdf");
        std::fs::write(&path, pdf(&[TestPage::new(14400.0, 7200.0, "")])).unwrap();
        let file = PdfFile::read(&path, &mut Budget::new()).unwrap();
        let import = PdfImport::default_for(&file, &path).unwrap();
        assert_eq!(import.size, (MAX_DIMENSION, MAX_DIMENSION / 2));
        assert_eq!(import.ppi, 150.0);
        let small = dir.join("small.pdf");
        std::fs::write(&small, pdf(&[TestPage::new(144.0, 72.0, "")])).unwrap();
        let file = PdfFile::read(&small, &mut Budget::new()).unwrap();
        assert_eq!(PdfImport::default_for(&file, &small).unwrap().ppi, 300.0);
        // Placed at 300 ppi: the same.
        assert_eq!(crate::vector_import::fitting_ppi(300.0, (14400.0, 7200.0)), 150.0);
    }

    /// Batch, and whatever opens without asking: the first page at 300
    /// ppi, the other pages said to be left out.
    #[test]
    fn opened_without_asking_the_first_page_at_300_ppi() {
        let dir = folder("open");
        let path = two_pages(&dir, "two.pdf");
        let opened = Document::open(&path).unwrap();
        let doc = &opened.doc;
        assert_eq!(
            (doc.width(), doc.height(), doc.resolution()),
            (600, 300, 300.0)
        );
        assert_eq!(opened.notes, [t!("files4-note-pages")]);
        assert_eq!(doc.flatten().get_pixel(10, 290).0, [255, 0, 0, 255]);
        assert_eq!(
            crate::document::file_size(&path),
            Some((600, 300)),
            "Open Recent's size"
        );
        let thumb = crate::document::file_thumbnail(&path, 60, 60).unwrap();
        assert_eq!(thumb.dimensions(), (60, 30));
        // An Illustrator file saved without PDF compatibility.
        let old = dir.join("old.ai");
        std::fs::write(&old, b"%!PS-Adobe-3.0 EPSF-3.0\n").unwrap();
        assert!(matches!(
            Document::open(&old),
            Err(FileError::NotPdfCompatible)
        ));
    }

    /// Placed: the page at the document's resolution, drawn from its
    /// vectors through every transform; saved with its file, the
    /// contents it shows come back.
    #[test]
    fn placed_pdfs_are_drawn_from_their_vectors_and_saved_with_them() {
        let dir = folder("place");
        let path = two_pages(&dir, "logo.pdf");
        let mut doc = Document::new(RgbaImage::from_pixel(400, 300, Rgba([255; 4])), None);
        assert!(!doc.place_file(&path, false).unwrap());
        let s = doc.active_layer().smart.as_deref().unwrap();
        assert_eq!(s.contents.size(), (144, 72), "72 ppi");
        assert_eq!(s.contents.pdf_resolution(), Some(72.0));
        // Scaled 5 times: edges as sharp as the page's.
        let scaled = Map::Projective(Homography::affine([5.0, 0.0, 0.0, 0.0, 5.0, 0.0]));
        let at = render_with(&mut doc, scaled);
        let row: Vec<u8> = (170..190).map(|x| at(x, 300)[3]).collect();
        assert!(row.iter().all(|&a| a == 0 || a == 255), "{row:?}");
        assert_eq!(at(170, 300), [255, 0, 0, 255]);
        // Through a perspective and a warp too (drawn as large, then mapped).
        let h = Homography::rect_to_quad(
            [0.0, 0.0, 144.0, 72.0],
            [[0.0, 0.0], [720.0, 0.0], [700.0, 360.0], [20.0, 360.0]],
        )
        .unwrap();
        let at = render_with(&mut doc, Map::Projective(h));
        let soft = (100..250).filter(|&x| {
            let a = at(x, 300)[3];
            a > 0 && a < 255
        });
        assert!(soft.count() <= 2);
        assert_eq!(at(150, 300), [255, 0, 0, 255]);
        // Over the unit square.
        let warp = Warp::from_map(&Homography::affine([720.0, 0.0, 0.0, 0.0, 360.0, 0.0])).unwrap();
        let at = render_with(&mut doc, Map::Warp(warp));
        assert_eq!(at(50, 330), [255, 0, 0, 255]);
        let soft = (100..250).filter(|&x| {
            let a = at(x, 300)[3];
            a > 0 && a < 255
        });
        assert!(soft.count() <= 2);
        // Saved and read back: still the page.
        let file = dir.join("placed.atelier");
        doc.save(&file).unwrap();
        let back = Document::open(&file).unwrap().doc;
        let s = back.active_layer().smart.as_deref().unwrap();
        let p = s.contents.pdf().expect("the page kept");
        assert_eq!(
            (p.page, p.crop, p.area),
            (0, CropTo::Crop, [0.0, 0.0, 144.0, 72.0])
        );
        assert_eq!(back.flatten(), doc.flatten());
        // Its colors converted: pixels from then on.
        let mut gray = back;
        let active = gray.active;
        gray.edit_smart(active, "Gray".into(), |s| s.recolor(&mut |_| {}, None));
        assert!(
            gray.active_layer()
                .smart
                .as_deref()
                .unwrap()
                .contents
                .pdf()
                .is_none()
        );
    }

    /// Placed linked: the file changed is read again at the same
    /// resolution, still as vectors.
    #[test]
    fn a_linked_pdf_follows_its_file() {
        let dir = folder("linked");
        let path = two_pages(&dir, "logo.ai");
        let mut doc = Document::new(RgbaImage::from_pixel(400, 300, Rgba([255; 4])), None);
        let meta = doc.file_metadata.image.get_or_insert_default();
        Arc::make_mut(meta).density = Some((144.0, 144.0));
        assert!(!doc.place_file(&path, true).unwrap());
        let s = doc.active_layer().smart.as_deref().unwrap();
        assert_eq!(s.contents.size(), (288, 144), "144 ppi");
        let stamp = s.link.as_ref().unwrap().modified;
        std::thread::sleep(std::time::Duration::from_millis(20));
        let blue = "0 0 1 rg 0 0 144 72 re f";
        std::fs::write(&path, pdf(&[TestPage::new(144.0, 72.0, blue)])).unwrap();
        let changed = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if changed != stamp {
            let report = doc.update_links();
            assert_eq!(report.updated, vec!["logo".to_string()]);
            let s = doc.active_layer().smart.as_deref().unwrap();
            assert_eq!(s.contents.size(), (288, 144));
            assert!(s.contents.pdf().is_some());
            assert_eq!(doc.flatten().get_pixel(200, 150).0, [0, 0, 255, 255]);
        }
    }
}
