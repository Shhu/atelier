//! SVG files opened (Rasterize SVG): the drawing rendered from its
//! vectors as a one-layer document on transparency, at the size and
//! resolution asked.

use std::sync::atomic::{AtomicBool, AtomicU32};

use super::*;
use crate::svg::{DEFAULT_RESOLUTION, Source};
use crate::vector_import::Halt;

/// What Rasterize SVG opens: the drawing at a size.
#[derive(Clone, Debug, PartialEq)]
pub struct SvgImport {
    pub size: (u32, u32),
    /// Pixels per inch (the document's resolution).
    pub ppi: f64,
    pub anti_aliased: bool,
}

impl SvgImport {
    /// What a file opens with when nothing is asked (Batch): its size in
    /// pixels, at 72 pixels per inch (less for a drawing too large for
    /// it).
    pub fn default_for(source: &Source) -> Self {
        let ppi = crate::vector_import::fitting_ppi(DEFAULT_RESOLUTION, source.size());
        Self {
            size: source.pixels_at(ppi),
            ppi,
            anti_aliased: true,
        }
    }
}

impl Document {
    /// The SVG `source` (the file at `path`) as a new document, its pixels
    /// taken from `budget`; rendered here, on any thread. `None` once
    /// `cancel` is set.
    pub fn from_svg(
        source: &Source,
        path: &Path,
        import: &SvgImport,
        budget: &mut Budget,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Result<Option<Self>, FileError> {
        let (w, h) = import.size;
        file_io::check_size(w, h)?;
        // The image, and the tiles it is put together from.
        budget.take(w, h, 8)?;
        let image = match source.render_checked((w, h), import.anti_aliased, cancel, progress) {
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

    /// An SVG opened without asking (see [`SvgImport::default_for`]).
    pub(super) fn open_svg(path: &Path, memory: MemoryUse) -> Result<Opened, FileError> {
        let budget = &mut memory.budget();
        let source = Source::read(path, budget)?;
        let import = SvgImport::default_for(&source);
        let doc = Self::from_svg(&source, path, &import, budget, None, None)?;
        Ok(Opened {
            doc: doc.ok_or(FileError::Damaged)?,
            animated: false,
            notes: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::svg::tests::red_square;
    use crate::xform::{Homography, Map};

    fn folder(name: &str) -> PathBuf {
        crate::testing::test_dir(&format!("svg-doc-{name}"))
    }

    /// Batch, and whatever opens without asking: at its size, 72 ppi.
    #[test]
    fn opened_without_asking_at_its_size() {
        let dir = folder("open");
        let path = dir.join("logo.svg");
        std::fs::write(&path, red_square()).unwrap();
        let opened = Document::open(&path).unwrap();
        let doc = &opened.doc;
        assert_eq!((doc.width(), doc.height(), doc.resolution()), (200, 100, 72.0));
        assert!(opened.notes.is_empty());
        assert_eq!(doc.flatten().get_pixel(30, 40).0, [255, 0, 0, 255]);
        assert_eq!(doc.flatten().get_pixel(150, 40)[3], 0);
        assert_eq!(crate::document::file_size(&path), Some((200, 100)));
        let thumb = crate::document::file_thumbnail(&path, 60, 60).unwrap();
        assert_eq!(thumb.dimensions(), (60, 30));
        // Not an SVG.
        let bad = dir.join("bad.svgz");
        std::fs::write(&bad, b"not gzip, not xml").unwrap();
        assert!(Document::open(&bad).is_err());
        // Larger than the memory given: refused before rendering.
        let mut budget = Budget::of(1000);
        let source = Source::read(&path, &mut Budget::new()).unwrap();
        let import = SvgImport::default_for(&source);
        assert!(matches!(
            Document::from_svg(&source, &path, &import, &mut budget, None, None),
            Err(FileError::OutOfMemory(_))
        ));
    }

    /// Placed: drawn from its vectors when scaled, saved with its file.
    #[test]
    fn placed_svgs_stay_sharp_and_are_saved_with_them() {
        let dir = folder("place");
        let path = dir.join("logo.svg");
        std::fs::write(&path, red_square()).unwrap();
        let mut doc = Document::new(RgbaImage::from_pixel(800, 600, Rgba([255; 4])), None);
        assert!(!doc.place_file(&path, false).unwrap());
        let s = doc.active_layer().smart.as_deref().unwrap();
        assert_eq!(s.contents.size(), (200, 100), "72 ppi");
        assert!(s.contents.svg().is_some());
        assert_eq!(s.contents.pdf_resolution(), Some(72.0));
        // Scaled 4 times, its top left corner at (0, 0).
        let (x, y) = doc.active_layer().offset;
        let map = Map::Projective(Homography::affine([4.0, 0.0, -(x as f64), 0.0, 4.0, -(y as f64)]));
        let active = doc.active;
        assert!(doc.edit_smart(active, "Transform".into(), |s| s.map = map));
        let layer = doc.active_layer().clone();
        let at = |x: i64, y: i64| layer.pixel_at(x, y).unwrap_or([0; 4]);
        // The square's left edge at 40: sharp, no blurred pixels.
        let row: Vec<u8> = (30..50).map(|x| at(x, 150)[3]).collect();
        assert!(row.iter().all(|&a| a == 0 || a == 255), "{row:?}");
        assert_eq!(at(45, 150), [255, 0, 0, 255]);
        // Saved and read back: still the SVG.
        let file = dir.join("placed.atelier");
        doc.save(&file).unwrap();
        let back = Document::open(&file).unwrap().doc;
        let s = back.active_layer().smart.as_deref().unwrap();
        assert_eq!(s.contents.svg().unwrap().data.as_slice(), red_square().as_slice());
        assert_eq!(back.flatten(), doc.flatten());
        // Its colors converted: pixels from then on.
        let mut gray = back;
        let active = gray.active;
        gray.edit_smart(active, "Gray".into(), |s| s.recolor(&mut |_| {}, None));
        let s = gray.active_layer().smart.as_deref().unwrap();
        assert!(s.contents.svg().is_none());
    }
}
