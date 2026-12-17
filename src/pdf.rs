//! PDF files, and Illustrator files saved PDF-compatible (.ai: a PDF with
//! Illustrator's own data beside the page, which is what is read): their
//! pages and boxes, and a page rendered from its vectors at any size or
//! through any affine map (rendered by `hayro`, in tiles, in parallel).
//! A crafted file never takes the application down: every call into the
//! renderer is guarded, tiles are bounded, and nested content is limited
//! by the renderer itself.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::object::Rect;
use hayro::hayro_syntax::page::Rotation;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::kurbo::Affine;
use hayro::vello_cpu::color::palette::css::{TRANSPARENT, WHITE};
use hayro::vello_cpu::peniko::ImageAlphaType;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings};
use image::RgbaImage;
use serde::{Deserialize, Serialize};

use crate::document::FileError;

/// What Open and Place take as PDF.
pub const EXTENSIONS: &[&str] = &["pdf", "ai"];

/// Points per inch.
pub const POINTS: f64 = 72.0;

/// Resolution a PDF opens at without the dialog (Batch, Place's contents
/// beside the document's own), in pixels per inch.
pub const DEFAULT_RESOLUTION: f64 = 300.0;

/// Side of the tiles rendered (the renderer's sizes are 16-bit).
const TILE: u32 = 2048;

/// Longest side of the rendering the bounding box is found on.
const BOUNDS_SIDE: f64 = 2048.0;

/// A file named .pdf or .ai.
pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn is_illustrator(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ai"))
}

/// The page's area the document shows (Crop To).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CropTo {
    /// The smallest box around what the page draws.
    BoundingBox,
    Media,
    #[default]
    Crop,
    Bleed,
    Trim,
    Art,
}

impl CropTo {
    pub const ALL: [CropTo; 6] = [
        CropTo::BoundingBox,
        CropTo::Media,
        CropTo::Crop,
        CropTo::Bleed,
        CropTo::Trim,
        CropTo::Art,
    ];

    /// The box a file opens with: the artwork of an Illustrator file, the
    /// page as printed (its crop box) of a PDF.
    pub fn default_for(path: &Path) -> Self {
        if is_illustrator(path) {
            CropTo::Art
        } else {
            CropTo::Crop
        }
    }
}

/// A box of a page, in PDF points (y up): x0, y0, x1, y1.
pub type Area = [f64; 4];

/// A page: its boxes (each one resolved as the format says when it is
/// missing) and how it is turned.
#[derive(Clone, Debug, PartialEq)]
pub struct PageInfo {
    pub media: Area,
    pub crop: Area,
    pub bleed: Area,
    pub trim: Area,
    pub art: Area,
    /// Clockwise, a multiple of 90.
    pub rotation: u16,
}

/// A PDF file read: its bytes, its pages.
pub struct PdfFile {
    pub data: Arc<Vec<u8>>,
    pub pages: Vec<PageInfo>,
}

impl PdfFile {
    /// Reads the PDF at `path` (also an Illustrator file saved
    /// PDF-compatible), its bytes taken from `budget`. An Illustrator file
    /// without its PDF, a PDF that needs a password, or one that can't be
    /// read are refused, each saying why.
    pub(crate) fn read(
        path: &Path,
        budget: &mut crate::document::Budget,
    ) -> Result<Self, FileError> {
        let size = std::fs::metadata(path)?.len();
        budget.take_bytes(size)?;
        let data = std::fs::read(path)?;
        Self::from_bytes(Arc::new(data), is_illustrator(path))
    }

    /// [`Self::read`] for bytes in memory (`illustrator`: named .ai).
    pub fn from_bytes(data: Arc<Vec<u8>>, illustrator: bool) -> Result<Self, FileError> {
        let head = &data[..data.len().min(1024)];
        if !head.windows(5).any(|w| w == b"%PDF-") {
            return Err(match illustrator {
                true => FileError::NotPdfCompatible,
                false => FileError::Damaged,
            });
        }
        guarded(|| {
            let pdf = match Pdf::new(Arc::clone(&data)) {
                Ok(pdf) => pdf,
                Err(LoadPdfError::Decryption(_)) => return Err(FileError::PdfProtected),
                Err(LoadPdfError::Invalid) => return Err(FileError::Damaged),
            };
            let pages: Vec<PageInfo> = pdf.pages().iter().map(page_info).collect();
            if pages.is_empty() {
                return Err(FileError::Empty);
            }
            Ok(Self {
                data: Arc::clone(&data),
                pages,
            })
        })
        .unwrap_or(Err(FileError::Damaged))
    }

    /// The source of page `page` cropped to `crop` (the bounding box
    /// found by rendering it: slower).
    pub fn source(&self, page: usize, crop: CropTo) -> Option<Source> {
        let info = self.pages.get(page)?;
        let area = match crop {
            CropTo::BoundingBox => bounding_box(&self.data, page, info).unwrap_or(info.crop),
            CropTo::Media => info.media,
            CropTo::Crop => info.crop,
            CropTo::Bleed => info.bleed,
            CropTo::Trim => info.trim,
            CropTo::Art => info.art,
        };
        Some(Source {
            data: Arc::clone(&self.data),
            page,
            crop,
            area,
            rotation: info.rotation,
        })
    }
}

/// Runs `f`, a panic of the renderer on a crafted file giving `None`.
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

fn area(r: Rect) -> Option<Area> {
    let a = [
        r.x0.min(r.x1),
        r.y0.min(r.y1),
        r.x0.max(r.x1),
        r.y0.max(r.y1),
    ];
    (a.iter().all(|v| v.is_finite()) && a[2] - a[0] >= 1.0 && a[3] - a[1] >= 1.0).then_some(a)
}

fn intersect(a: Area, b: Area) -> Option<Area> {
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (r[2] - r[0] >= 1.0 && r[3] - r[1] >= 1.0).then_some(r)
}

/// US Letter, the media box of a page without a valid one.
const LETTER: Area = [0.0, 0.0, 612.0, 792.0];

fn page_info(page: &hayro::hayro_syntax::page::Page<'_>) -> PageInfo {
    use hayro::hayro_syntax::object::dict::keys::{ART_BOX, BLEED_BOX, TRIM_BOX};
    let media = area(page.media_box()).unwrap_or(LETTER);
    let crop = area(page.crop_box())
        .and_then(|c| intersect(c, media))
        .unwrap_or(media);
    // Bleed, trim and art boxes default to the crop box, and never reach
    // past the media box.
    let other = |key: &[u8]| {
        (page.raw().get::<Rect>(key))
            .and_then(area)
            .and_then(|b| intersect(b, media))
            .unwrap_or(crop)
    };
    let rotation = match page.rotation() {
        Rotation::None => 0,
        Rotation::Horizontal => 90,
        Rotation::Flipped => 180,
        Rotation::FlippedHorizontal => 270,
    };
    PageInfo {
        media,
        crop,
        bleed: other(BLEED_BOX),
        trim: other(TRIM_BOX),
        art: other(ART_BOX),
        rotation,
    }
}

/// How a page is rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// On white, else on transparency.
    pub white: bool,
    pub anti_aliased: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            white: false,
            anti_aliased: true,
        }
    }
}

/// A page's area, the vectors a document or a smart object is made of:
/// rendered at any size.
#[derive(Clone)]
pub struct Source {
    pub data: Arc<Vec<u8>>,
    pub page: usize,
    pub crop: CropTo,
    /// The area shown, in points (y up).
    pub area: Area,
    /// The page's rotation, clockwise.
    pub rotation: u16,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("bytes", &self.data.len())
            .field("page", &self.page)
            .field("crop", &self.crop)
            .field("area", &self.area)
            .field("rotation", &self.rotation)
            .finish()
    }
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        (Arc::ptr_eq(&self.data, &other.data) || self.data == other.data)
            && (self.page, self.crop, self.area, self.rotation)
                == (other.page, other.crop, other.area, other.rotation)
    }
}

impl Source {
    /// Size as shown (turned), in points.
    pub fn size(&self) -> (f64, f64) {
        let (w, h) = (self.area[2] - self.area[0], self.area[3] - self.area[1]);
        match self.rotation {
            90 | 270 => (h, w),
            _ => (w, h),
        }
    }

    /// Size in pixels at `ppi` pixels per inch.
    pub fn pixels_at(&self, ppi: f64) -> (u32, u32) {
        let (w, h) = self.size();
        let px = |v: f64| (v * ppi / POINTS).round().clamp(1.0, f64::from(u32::MAX)) as u32;
        (px(w), px(h))
    }

    /// The area, turned as shown, its top left corner at (0, 0), in points
    /// (y down): PDF user space → that.
    fn shown(&self) -> Affine {
        let [x0, y0, x1, y1] = self.area;
        let (w, h) = (x1 - x0, y1 - y0);
        let flip = Affine::new([1.0, 0.0, 0.0, -1.0, -x0, y1]);
        let turn = match self.rotation {
            90 => Affine::new([0.0, 1.0, -1.0, 0.0, h, 0.0]),
            180 => Affine::new([-1.0, 0.0, 0.0, -1.0, w, h]),
            270 => Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, w]),
            _ => Affine::IDENTITY,
        };
        turn * flip
    }

    /// Where the box `other` (points, y up) shows in the area: its
    /// left, top, right and bottom as fractions of the area's size.
    pub fn locate(&self, other: Area) -> [f64; 4] {
        let m = self.shown();
        let [x0, y0, x1, y1] = other;
        let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            .map(|(x, y)| m * hayro::kurbo::Point::new(x, y));
        let (w, h) = self.size();
        let xs = corners.map(|p| p.x / w);
        let ys = corners.map(|p| p.y / h);
        let min = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
        let max = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
        [min(xs), min(ys), max(xs), max(ys)]
    }

    /// The whole area at `w` × `h` pixels; `None` if the renderer failed
    /// or `cancel` was set.
    pub fn render(
        &self,
        (w, h): (u32, u32),
        look: Look,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Option<RgbaImage> {
        let (sw, sh) = self.size();
        let to = [w as f64 / sw, 0.0, 0.0, h as f64 / sh, 0.0, 0.0];
        self.render_mapped(to, (w, h), look, cancel, progress)
    }

    /// The area through `to` (an affine map, `[a, b, c, d, e, f]`: x' =
    /// a·x + c·y + e, y' = b·x + d·y + f, from its points as shown, top
    /// left at (0, 0)) over the pixels (0, 0)–(`w`, `h`).
    pub fn render_mapped(
        &self,
        to: [f64; 6],
        (w, h): (u32, u32),
        look: Look,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Option<RgbaImage> {
        if w == 0 || h == 0 || !to.iter().all(|v| v.is_finite()) {
            return None;
        }
        let map = Affine::new(to) * self.shown();
        let tiles: Vec<(u32, u32, u32, u32)> = (0..h.div_ceil(TILE))
            .flat_map(|j| {
                (0..w.div_ceil(TILE)).map(move |i| {
                    let (x, y) = (i * TILE, j * TILE);
                    (x, y, TILE.min(w - x), TILE.min(h - y))
                })
            })
            .collect();
        let total = tiles.len() as u32;
        let done = AtomicU32::new(0);
        let stopped = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        let rendered: Option<Vec<(u32, u32, RgbaImage)>> = {
            use rayon::prelude::*;
            tiles
                .par_iter()
                .map(|&(x, y, tw, th)| {
                    if stopped() {
                        return None;
                    }
                    let shift = Affine::translate((-(x as f64), -(y as f64)));
                    let tile = self.render_tile(shift * map, tw, th, look)?;
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Some(p) = progress {
                        p.store(n * 1000 / total.max(1), Ordering::Relaxed);
                    }
                    Some((x, y, tile))
                })
                .collect()
        };
        let rendered = rendered.filter(|_| !stopped())?;
        if let [(_, _, _)] = rendered[..] {
            return rendered.into_iter().next().map(|(.., t)| t);
        }
        let mut out = RgbaImage::new(w, h);
        for (x, y, tile) in rendered {
            image::imageops::replace(&mut out, &tile, i64::from(x), i64::from(y));
        }
        Some(out)
    }

    /// One tile (at most [`TILE`] wide and high), `map` taking PDF user
    /// space to its pixels.
    fn render_tile(&self, map: Affine, w: u32, h: u32, look: Look) -> Option<RgbaImage> {
        let (w16, h16) = (u16::try_from(w).ok()?, u16::try_from(h).ok()?);
        guarded(|| {
            let pdf = Pdf::new(Arc::clone(&self.data)).ok()?;
            let page = pdf.pages().get(self.page)?;
            let cache = RenderCache::new();
            let settings = RenderSettings {
                aliasing_threshold: (!look.anti_aliased).then_some(128),
                ..RenderSettings::default()
            };
            let mut ctx = RenderContext::new(w16, h16);
            hayro::render_into(
                page,
                &cache,
                &InterpreterSettings::default(),
                &settings,
                &mut ctx,
                map,
            );
            ctx.flush();
            let mut pixmap = Pixmap::new(w16, h16);
            let background = if look.white { WHITE } else { TRANSPARENT };
            ctx.render_with(
                &mut pixmap,
                &mut Resources::default(),
                RasterizerSettings {
                    target_init: TargetInit::Clear(background),
                    ..Default::default()
                },
            );
            RgbaImage::from_raw(w, h, pixmap.take_rgba8(ImageAlphaType::Alpha))
        })
        .flatten()
    }
}

/// The box around what page `page` draws within its crop box (found on a
/// rendering of it), in points; `None` if it draws nothing.
fn bounding_box(data: &Arc<Vec<u8>>, page: usize, info: &PageInfo) -> Option<Area> {
    // Unturned: the box is in the page's own space.
    let source = Source {
        data: Arc::clone(data),
        page,
        crop: CropTo::Crop,
        area: info.crop,
        rotation: 0,
    };
    let (w, h) = source.size();
    let k = BOUNDS_SIDE / w.max(h);
    let size = (
        (w * k).ceil().max(1.0) as u32,
        (h * k).ceil().max(1.0) as u32,
    );
    let image = source.render(size, Look::default(), None, None)?;
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in image.enumerate_pixels() {
        if p[3] > 0 {
            (x0, y0) = (x0.min(x), y0.min(y));
            (x1, y1) = (x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x0 >= x1 {
        return None;
    }
    // Whole rendered pixels, back in points (y up).
    let (kx, ky) = (w / size.0 as f64, h / size.1 as f64);
    let [cx0, _, _, cy1] = info.crop;
    let b = [
        cx0 + x0 as f64 * kx,
        cy1 - y1 as f64 * ky,
        cx0 + x1 as f64 * kx,
        cy1 - y0 as f64 * ky,
    ];
    intersect(b, info.crop)
}

#[cfg(test)]
pub mod tests;
