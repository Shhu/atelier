//! SVG files (.svg, and .svgz gzipped): read into a tree of vectors (by
//! `usvg`) and rendered at any size or through any affine map (by
//! `resvg`), in tiles, in parallel; and documents written as SVG
//! (see [`export`]). One SVG pixel is one point, as print and vector
//! apps take it: at 72 pixels per inch, a file opens at its size in
//! pixels. A crafted file never takes the application down: its size,
//! its XML nodes, the copies its `<use>` elements make, its embedded
//! images and nested SVGs are bounded before anything is built, and
//! every call into the parser and the renderer is guarded.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use cosmic_text::fontdb;
use image::RgbaImage;
use resvg::tiny_skia;
use usvg::roxmltree;

use crate::document::{Budget, FileError};

pub mod export;
mod fonts;

/// What Open and Place take as SVG.
pub const EXTENSIONS: &[&str] = &["svg", "svgz"];

/// Resolution an SVG opens at without the dialog (Batch) and Rasterize
/// SVG's default: one pixel per SVG pixel.
pub const DEFAULT_RESOLUTION: f64 = crate::pdf::POINTS;

/// Largest file read, and largest SVG once a .svgz is inflated.
const MAX_BYTES: u64 = 256 << 20;

/// Most XML nodes, and most elements once `<use>` copies are made.
const MAX_NODES: u64 = 4_000_000;

/// Most pixels of an image the file embeds or links (decoded whole by
/// the renderer).
const MAX_IMAGE_PIXELS: u64 = 1 << 28;

/// Most bytes of an image the file links to.
const MAX_LINKED_BYTES: u64 = 256 << 20;

/// Most SVGs within SVGs (as `<image>`).
const MAX_NESTING: u32 = 4;

/// Memory the tree may take, per byte of SVG (budget of the reading).
const TREE_RATIO: u64 = 8;

/// Side of the tiles rendered.
const TILE: u32 = 2048;

/// A file named .svg or .svgz.
pub fn is_svg(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Runs `f`, a panic of the parser or the renderer on a crafted file
/// giving `None`.
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

/// An SVG read: the file's bytes (as they are: kept to save the placed
/// file again), its tree, its size.
#[derive(Clone)]
pub struct Source {
    pub data: Arc<Vec<u8>>,
    /// Where the images it links to are looked for.
    dir: Option<PathBuf>,
    tree: Arc<usvg::Tree>,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("bytes", &self.data.len())
            .field("size", &self.size())
            .finish()
    }
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data) || self.data == other.data
    }
}

impl Source {
    /// Reads the SVG at `path`, its tree taken from `budget`.
    pub(crate) fn read(path: &Path, budget: &mut Budget) -> Result<Self, FileError> {
        let size = std::fs::metadata(path)?.len();
        if size > MAX_BYTES {
            return Err(FileError::Damaged);
        }
        budget.take_bytes(size.saturating_mul(TREE_RATIO))?;
        let data = std::fs::read(path)?;
        Self::from_bytes(Arc::new(data), path.parent().map(Path::to_path_buf))
    }

    /// [`Self::read`] for bytes in memory (`dir`: where linked images are
    /// looked for, none if `None`).
    pub fn from_bytes(data: Arc<Vec<u8>>, dir: Option<PathBuf>) -> Result<Self, FileError> {
        let tree = parse(&data, dir.as_deref(), false, 0)?;
        Ok(Self {
            data,
            dir,
            tree: Arc::new(tree),
        })
    }

    /// Size in points (SVG pixels).
    pub fn size(&self) -> (f64, f64) {
        let s = self.tree.size();
        (f64::from(s.width()), f64::from(s.height()))
    }

    /// Size in pixels at `ppi` pixels per inch.
    pub fn pixels_at(&self, ppi: f64) -> (u32, u32) {
        let (w, h) = self.size();
        let px = |v: f64| {
            (v * ppi / crate::pdf::POINTS)
                .round()
                .clamp(1.0, f64::from(u32::MAX)) as u32
        };
        (px(w), px(h))
    }

    /// The whole drawing at `w` × `h` pixels, on transparency; `None` if
    /// the renderer failed or `cancel` was set.
    pub fn render(
        &self,
        (w, h): (u32, u32),
        anti_aliased: bool,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Option<RgbaImage> {
        let (sw, sh) = self.size();
        let to = [w as f64 / sw, 0.0, 0.0, h as f64 / sh, 0.0, 0.0];
        self.render_mapped(to, (w, h), anti_aliased, cancel, progress)
    }

    /// The drawing through `to` (an affine map, `[a, b, c, d, e, f]`: x' =
    /// a·x + c·y + e, y' = b·x + d·y + f, from its points, top left at
    /// (0, 0)) over the pixels (0, 0)–(`w`, `h`).
    pub fn render_mapped(
        &self,
        to: [f64; 6],
        (w, h): (u32, u32),
        anti_aliased: bool,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Option<RgbaImage> {
        if w == 0 || h == 0 || !to.iter().all(|v| v.is_finite()) {
            return None;
        }
        // Aliased: the same file read again, its shapes drawn crisp.
        let crisp;
        let tree = if anti_aliased {
            &self.tree
        } else {
            crisp = Arc::new(parse(&self.data, self.dir.as_deref(), true, 0).ok()?);
            &crisp
        };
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
                    let [a, b, c, d, e, f] = to;
                    let map = [a, b, c, d, e - x as f64, f - y as f64];
                    let tile = render_tile(tree, map, tw, th)?;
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
}

/// One tile (at most [`TILE`] wide and high), `map` taking the SVG's
/// points to its pixels.
fn render_tile(tree: &usvg::Tree, map: [f64; 6], w: u32, h: u32) -> Option<RgbaImage> {
    let [a, b, c, d, e, f] = map.map(|v| v as f32);
    if ![a, b, c, d, e, f].iter().all(|v| v.is_finite()) {
        return None;
    }
    guarded(|| {
        let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
        let transform = tiny_skia::Transform::from_row(a, b, c, d, e, f);
        resvg::render(tree, transform, &mut pixmap.as_mut());
        let mut out = RgbaImage::new(w, h);
        for (px, p) in out.pixels_mut().zip(pixmap.pixels()) {
            let c = p.demultiply();
            px.0 = [c.red(), c.green(), c.blue(), c.alpha()];
        }
        Some(out)
    })
    .flatten()
}

/// The tree of an SVG file (gzipped or not); `crisp`: shapes not
/// anti-aliased; `nesting`: SVGs it is within.
fn parse(data: &[u8], dir: Option<&Path>, crisp: bool, nesting: u32) -> Result<usvg::Tree, FileError> {
    if nesting > MAX_NESTING {
        return Err(FileError::Damaged);
    }
    let inflated;
    let data = if data.starts_with(&[0x1f, 0x8b]) {
        inflated = inflate(data)?;
        &inflated[..]
    } else {
        data
    };
    if data.len() as u64 > MAX_BYTES {
        return Err(FileError::Damaged);
    }
    let text = std::str::from_utf8(data).map_err(|_| FileError::Damaged)?;
    let dir = dir.map(Path::to_path_buf);
    guarded(move || {
        let xml = roxmltree::Document::parse_with_options(
            text,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                nodes_limit: MAX_NODES as u32,
                entity_resolver: None,
            },
        )
        .map_err(|_| FileError::Damaged)?;
        if expanded_size(&xml) > MAX_NODES {
            return Err(FileError::Damaged);
        }
        let options = usvg::Options {
            resources_dir: dir,
            // Physical units at 72 per inch: an SVG pixel is a point.
            dpi: crate::pdf::POINTS as f32,
            font_family: "sans-serif".into(),
            shape_rendering: if crisp {
                usvg::ShapeRendering::CrispEdges
            } else {
                usvg::ShapeRendering::default()
            },
            ..usvg::Options::default()
        };
        let resolvers = usvg::Resolvers {
            image_href: usvg::ImageHrefResolver {
                resolve_data: Box::new(move |mime, data, _, _| image_data(mime, data, crisp, nesting)),
                resolve_string: Box::new(move |href, opt, _| linked_image(href, opt, crisp, nesting)),
            },
            font: fonts::resolver(),
        };
        usvg::Tree::from_xmltree(&xml, &options, &resolvers).map_err(|_| FileError::Damaged)
    })
    .unwrap_or(Err(FileError::Damaged))
}

/// A .svgz inflated, at most [`MAX_BYTES`].
fn inflate(data: &[u8]) -> Result<Vec<u8>, FileError> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(data)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|_| FileError::Damaged)?;
    if out.len() as u64 > MAX_BYTES {
        return Err(FileError::Damaged);
    }
    Ok(out)
}

/// Elements the tree would hold once every `<use>` is replaced by a copy
/// of what it refers to (saturating; a `<use>` within what it refers to
/// counts once). Depth first without recursion: files nest deeply.
fn expanded_size(xml: &roxmltree::Document) -> u64 {
    use std::collections::HashSet;
    let ids: HashMap<&str, roxmltree::Node> = xml
        .descendants()
        .filter_map(|n| Some((n.attribute("id")?, n)))
        .collect();
    let target = |n: &roxmltree::Node| {
        if n.tag_name().name() != "use" {
            return None;
        }
        n.attribute(("http://www.w3.org/1999/xlink", "href"))
            .or_else(|| n.attribute("href"))
            .and_then(|h| h.strip_prefix('#'))
            .and_then(|id| ids.get(id).copied())
    };
    let deps = |n: &roxmltree::Node| -> Vec<roxmltree::NodeId> {
        let children = n.children().filter(|c| c.is_element());
        children.chain(target(n)).map(|d| d.id()).collect()
    };
    let mut size: HashMap<roxmltree::NodeId, u64> = HashMap::new();
    let mut open: HashSet<roxmltree::NodeId> = HashSet::new();
    let root = xml.root_element();
    let mut stack = vec![(root, false)];
    while let Some((n, ready)) = stack.pop() {
        if size.contains_key(&n.id()) {
            continue;
        }
        if !ready {
            if !open.insert(n.id()) {
                continue;
            }
            stack.push((n, true));
            for d in deps(&n) {
                if !size.contains_key(&d) && !open.contains(&d) {
                    stack.push((xml.get_node(d).unwrap_or(n), false));
                }
            }
            continue;
        }
        // A dependency still open is an ancestor: a cycle, counted once.
        let total = deps(&n).iter().fold(1u64, |t, d| {
            t.saturating_add(size.get(d).copied().unwrap_or(1))
        });
        size.insert(n.id(), total);
        open.remove(&n.id());
    }
    size.get(&root.id()).copied().unwrap_or(0)
}

/// An image embedded in the file: decoded by the renderer, so its size
/// is checked first; an SVG within it is read with the same limits.
fn image_data(
    mime: &str,
    data: Arc<Vec<u8>>,
    crisp: bool,
    nesting: u32,
) -> Option<usvg::ImageKind> {
    use image::ImageFormat as F;
    let format = match mime {
        "image/jpg" | "image/jpeg" => Some(F::Jpeg),
        "image/png" => Some(F::Png),
        "image/gif" => Some(F::Gif),
        "image/webp" => Some(F::WebP),
        "image/svg+xml" => None,
        _ => image::guess_format(&data).ok(),
    };
    // An SVG as an image loads nothing of its own (as browsers do).
    let Some(format) = format else {
        return (parse(&data, None, crisp, nesting + 1).ok()).map(usvg::ImageKind::SVG);
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&data[..]));
    reader.set_format(format);
    let (w, h) = reader.into_dimensions().ok()?;
    if u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
        return None;
    }
    match format {
        F::Jpeg => Some(usvg::ImageKind::JPEG(data)),
        F::Png => Some(usvg::ImageKind::PNG(data)),
        F::Gif => Some(usvg::ImageKind::GIF(data)),
        F::WebP => Some(usvg::ImageKind::WEBP(data)),
        _ => None,
    }
}

/// An image the file links to: a file beside it (never a device or a
/// pipe), as large as it may be.
fn linked_image(
    href: &str,
    opt: &usvg::Options,
    crisp: bool,
    nesting: u32,
) -> Option<usvg::ImageKind> {
    let dir = opt.resources_dir.as_deref()?;
    let href = href.strip_prefix("file://").unwrap_or(href);
    if href.contains(':') && !Path::new(href).is_absolute() {
        // A URL: nothing is fetched.
        return None;
    }
    let path = dir.join(href);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_LINKED_BYTES {
        return None;
    }
    let mut data = Vec::new();
    std::fs::File::open(&path)
        .ok()?
        .take(MAX_LINKED_BYTES)
        .read_to_end(&mut data)
        .ok()?;
    let mime = if is_svg(&path) { "image/svg+xml" } else { "" };
    image_data(mime, Arc::new(data), crisp, nesting)
}

/// The fonts text in SVG files is drawn with: the system's, as the type
/// layers use them, and the one Atelier ships.
fn font_database() -> &'static Arc<fontdb::Database> {
    static FONTS: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db.load_font_data(include_bytes!("../assets/fonts/Inter-Variable.ttf").to_vec());
        Arc::new(db)
    })
}

#[cfg(test)]
pub mod tests;
