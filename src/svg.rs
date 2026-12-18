//! SVG files (.svg, and .svgz gzipped): read into a tree of vectors (by
//! `usvg`) and rendered at any size or through any affine map (by
//! `resvg`), in tiles (see [`crate::vector_import`]); and documents
//! written as SVG (see [`export`]). One SVG pixel is one point, as print
//! and vector apps take it: at 72 pixels per inch, a file opens at its
//! size in pixels. A crafted file never takes the application down: its
//! size, its XML nodes, the copies its `<use>` elements and markers make,
//! its chains of references, its text, its filters' work, its embedded
//! images and nested SVGs are bounded before anything is built (see
//! [`scan`]), the parser and the renderer run on threads with a large
//! stack, and every call into them is guarded.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32};

use image::RgbaImage;
use resvg::tiny_skia;
use usvg::roxmltree;

use crate::document::{Budget, FileError};
use crate::vector_import::{self, Halt, Tiling, guarded};

pub mod export;
mod fonts;
mod scan;

/// What Open and Place take as SVG.
pub const EXTENSIONS: &[&str] = &["svg", "svgz"];

/// Resolution an SVG opens at without the dialog (Batch) and Rasterize
/// SVG's default: one pixel per SVG pixel.
pub const DEFAULT_RESOLUTION: f64 = crate::pdf::POINTS;

/// Largest file read, and largest SVG once a .svgz is inflated (the
/// reading's budget bounds the memory: [`TREE_RATIO`] per byte).
pub(crate) const MAX_BYTES: u64 = 1 << 30;

/// Most XML nodes, and most elements once `<use>` copies and markers are
/// made.
const MAX_NODES: u64 = 4_000_000;

/// Deepest nesting of elements.
const MAX_DEPTH: u32 = 1024;

/// Most pixels of an image the file embeds or links (decoded whole by
/// the renderer).
const MAX_IMAGE_PIXELS: u64 = 1 << 28;

/// Most bytes of an image the file links to.
const MAX_LINKED_BYTES: u64 = 256 << 20;

/// Most SVGs within SVGs (as `<image>`).
const MAX_NESTING: u32 = 4;

/// Memory the tree may take, per byte of SVG (budget of the reading).
const TREE_RATIO: u64 = 8;

/// Memory the tree takes per element (budget of the reading).
const ELEMENT_BYTES: u64 = 512;

/// Side of the tiles rendered.
const TILE: u32 = 2048;

/// A file named .svg or .svgz.
pub fn is_svg(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// An SVG read: the file's bytes (as they are: kept to save the placed
/// file again), its tree, its size.
#[derive(Clone)]
pub struct Source {
    pub data: Arc<Vec<u8>>,
    /// Where the images it links to are looked for.
    dir: Option<PathBuf>,
    tree: Arc<usvg::Tree>,
    /// Groups with filters (whose layers reach past the tile drawn).
    filtered: u32,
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

/// A tree parsed, and its groups with filters.
struct Parsed {
    tree: usvg::Tree,
    filtered: u32,
}

impl Source {
    /// Reads the SVG at `path`, its tree taken from `budget`.
    pub(crate) fn read(path: &Path, budget: &mut Budget) -> Result<Self, FileError> {
        let size = std::fs::metadata(path)?.len();
        if size > MAX_BYTES {
            return Err(FileError::FileTooLarge(MAX_BYTES));
        }
        budget.take_bytes(size.saturating_mul(TREE_RATIO))?;
        let data = std::fs::read(path)?;
        Self::within(Arc::new(data), path.parent().map(Path::to_path_buf), budget)
    }

    /// [`Self::read`] for a file placed: the images it links to in its
    /// folder put in it (see [`with_linked_images`]), so that the copy a
    /// document keeps draws them, saved and opened again anywhere.
    pub(crate) fn read_placed(path: &Path, budget: &mut Budget) -> Result<Self, FileError> {
        let size = std::fs::metadata(path)?.len();
        if size > MAX_BYTES {
            return Err(FileError::FileTooLarge(MAX_BYTES));
        }
        budget.take_bytes(size.saturating_mul(TREE_RATIO))?;
        let data = std::fs::read(path)?;
        let data = match path.parent() {
            Some(dir) => with_linked_images(&data, dir).unwrap_or(data),
            None => data,
        };
        Self::within(Arc::new(data), None, budget)
    }

    /// [`Self::read`] for bytes in memory (`dir`: where linked images are
    /// looked for, none if `None`), within a share of the free memory.
    pub fn from_bytes(data: Arc<Vec<u8>>, dir: Option<PathBuf>) -> Result<Self, FileError> {
        Self::within(data, dir, &mut Budget::new())
    }

    fn within(data: Arc<Vec<u8>>, dir: Option<PathBuf>, budget: &mut Budget) -> Result<Self, FileError> {
        let parsed = parse(&data, dir.as_deref(), false, 0, budget)?;
        Ok(Self {
            data,
            dir,
            tree: Arc::new(parsed.tree),
            filtered: parsed.filtered,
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
        size: (u32, u32),
        anti_aliased: bool,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Option<RgbaImage> {
        self.render_checked(size, anti_aliased, cancel, progress).ok()
    }

    /// [`Self::render`], saying why it gave nothing.
    pub fn render_checked(
        &self,
        (w, h): (u32, u32),
        anti_aliased: bool,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Result<RgbaImage, Halt> {
        let (sw, sh) = self.size();
        let to = [w as f64 / sw, 0.0, 0.0, h as f64 / sh, 0.0, 0.0];
        self.render_mapped_checked(to, (w, h), anti_aliased, cancel, progress)
    }

    /// The drawing through `to` (an affine map, `[a, b, c, d, e, f]`: x' =
    /// a·x + c·y + e, y' = b·x + d·y + f, from its points, top left at
    /// (0, 0)) over the pixels (0, 0)–(`w`, `h`).
    pub fn render_mapped(
        &self,
        to: [f64; 6],
        size: (u32, u32),
        anti_aliased: bool,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Option<RgbaImage> {
        (self.render_mapped_checked(to, size, anti_aliased, cancel, progress)).ok()
    }

    fn render_mapped_checked(
        &self,
        to: [f64; 6],
        (w, h): (u32, u32),
        anti_aliased: bool,
        cancel: Option<&AtomicBool>,
        progress: Option<&AtomicU32>,
    ) -> Result<RgbaImage, Halt> {
        if w == 0 || h == 0 || !to.iter().all(|v| v.is_finite()) {
            return Err(Halt::Failed);
        }
        let tiling = self.tiling((w, h), vector_import::room())?;
        // Aliased: the same file read again, its shapes drawn crisp.
        let crisp;
        let tree = if anti_aliased {
            &self.tree
        } else {
            let budget = &mut Budget::new();
            let parsed = parse(&self.data, self.dir.as_deref(), true, 0, budget);
            crisp = Arc::new(parsed.map_err(|_| Halt::Failed)?.tree);
            &crisp
        };
        let [a, b, c, d, e, f] = to;
        vector_import::render_tiles((w, h), tiling, cancel, progress, |x, y, tw, th| {
            render_tile(tree, [a, b, c, d, e - x as f64, f - y as f64], tw, th)
        })
    }

    /// How a `w` × `h` rendering is cut so that its tiles fit in `room`
    /// bytes. A filter's layer reaches two tiles around the one drawn
    /// (the renderer's own bound), each with the buffers the filter
    /// works in: with filters, full-width bands, low enough to fit.
    fn tiling(&self, (w, h): (u32, u32), room: u64) -> Result<Tiling, Halt> {
        let px = |w: u32, h: u32| u64::from(w) * u64::from(h);
        if self.filtered == 0 {
            let sizes = [TILE, 1024, 512, 256].map(|s| (s, s));
            return Tiling::fitting(&sizes, room, |w, h| px(w, h) * 8);
        }
        // Layers nested within layers, and the buffers of a filter.
        let layers = u64::from(self.filtered.min(4));
        // Bands for every thread, for the progress and the cancel.
        let most = h.div_ceil(2 * vector_import::threads() as u32).next_power_of_two();
        let sizes = [2048, 1024, 512, 256, 128, 64, 32].map(|b: u32| (w, b.min(most).min(h).max(1)));
        Tiling::fitting(&sizes, room, |w, b| px(w, b) * 8 + px(w, 5 * b) * 16 * layers)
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

/// The tree of an SVG file (gzipped or not), taken from `budget`;
/// `crisp`: shapes not anti-aliased; `nesting`: SVGs it is within. Parsed
/// on a thread with a large stack.
fn parse(
    data: &[u8],
    dir: Option<&Path>,
    crisp: bool,
    nesting: u32,
    budget: &mut Budget,
) -> Result<Parsed, FileError> {
    if nesting > MAX_NESTING {
        return Err(FileError::Damaged);
    }
    let inflated;
    let data = if data.starts_with(&[0x1f, 0x8b]) {
        inflated = inflate(data, budget)?;
        &inflated[..]
    } else {
        data
    };
    if data.len() as u64 > MAX_BYTES {
        return Err(FileError::FileTooLarge(MAX_BYTES));
    }
    let text = std::str::from_utf8(data).map_err(|_| FileError::Damaged)?;
    let dir = dir.map(Path::to_path_buf);
    vector_import::big_stack(move || {
        let xml = xml(text).ok_or(FileError::Damaged)?;
        let found = scan::scan(&xml)?;
        budget.take_bytes(found.elements.saturating_mul(ELEMENT_BYTES))?;
        // Values past what is drawn differently, bounded in a copy.
        let patched;
        let xml = if found.patches.is_empty() {
            xml
        } else {
            patched = scan::patched(text, &found.patches);
            self::xml(&patched).ok_or(FileError::Damaged)?
        };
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
            max_depth: MAX_DEPTH,
            ..usvg::Options::default()
        };
        let resolvers = usvg::Resolvers {
            image_href: usvg::ImageHrefResolver {
                resolve_data: Box::new(move |mime, data, _, _| image_data(mime, data, crisp, nesting)),
                resolve_string: Box::new(move |href, opt, _| linked_image(href, opt, crisp, nesting)),
            },
            font: fonts::resolver(),
        };
        let tree = usvg::Tree::from_xmltree(&xml, &options, &resolvers)
            .map_err(|_| FileError::Damaged)?;
        let filtered = filtered_groups(tree.root());
        Ok(Parsed { tree, filtered })
    })
    .unwrap_or(Err(FileError::Damaged))
}

/// The XML of an SVG, its entities expanded (within the nodes' limit).
fn xml(text: &str) -> Option<roxmltree::Document<'_>> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: MAX_NODES as u32,
        entity_resolver: None,
    };
    roxmltree::Document::parse_with_options(text, options).ok()
}

/// Groups with filters within `root` (depth first, without recursion).
fn filtered_groups(root: &usvg::Group) -> u32 {
    let mut count = 0u32;
    let mut stack = vec![root];
    while let Some(g) = stack.pop() {
        count = count.saturating_add(u32::from(!g.filters().is_empty()));
        for node in g.children() {
            match node {
                usvg::Node::Group(g) => stack.push(g),
                usvg::Node::Text(t) => stack.push(t.flattened()),
                usvg::Node::Path(_) | usvg::Node::Image(_) => {}
            }
        }
    }
    count
}

/// A .svgz inflated, at most [`MAX_BYTES`], its bytes taken from
/// `budget` before they are (a small file may inflate to hundreds of
/// megabytes).
fn inflate(data: &[u8], budget: &mut Budget) -> Result<Vec<u8>, FileError> {
    let most = MAX_BYTES.min(budget.left() / TREE_RATIO);
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(data)
        .take(most + 1)
        .read_to_end(&mut out)
        .map_err(|_| FileError::Damaged)?;
    if out.len() as u64 > MAX_BYTES {
        return Err(FileError::FileTooLarge(MAX_BYTES));
    }
    budget.take_bytes((out.len() as u64).saturating_mul(TREE_RATIO))?;
    Ok(out)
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
        let parsed = parse(&data, None, crisp, nesting + 1, &mut Budget::new()).ok()?;
        return Some(usvg::ImageKind::SVG(parsed.tree));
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

/// An image the file links to (see [`linked_path`]), as large as it may
/// be.
fn linked_image(
    href: &str,
    opt: &usvg::Options,
    crisp: bool,
    nesting: u32,
) -> Option<usvg::ImageKind> {
    let (path, data) = linked_file(href, opt.resources_dir.as_deref()?)?;
    let mime = if is_svg(&path) { "image/svg+xml" } else { "" };
    image_data(mime, Arc::new(data), crisp, nesting)
}

/// The file `href` links to and its bytes: a file (never a device or a
/// pipe) in the SVG's folder `dir` or below, as large as it may be.
fn linked_file(href: &str, dir: &Path) -> Option<(PathBuf, Vec<u8>)> {
    let path = linked_path(href, dir)?;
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
    Some((path, data))
}

/// Where `href` (a relative path, an absolute one, or a `file:` URL,
/// percent-encoded or not) leads from the SVG's folder `dir`: only within
/// it and its subfolders, as browsers keep a file to its own (a crafted
/// file could otherwise show any image of the disk, or have Windows
/// connect to a network host by naming it). Nothing else is fetched.
fn linked_path(href: &str, dir: &Path) -> Option<PathBuf> {
    let href = href.trim();
    let href = match href.get(..7) {
        Some(scheme) if scheme.eq_ignore_ascii_case("file://") => {
            // file:///C:/x (Windows), file:///x, file://localhost/x.
            let rest = &href[7..];
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            let b = rest.as_bytes();
            match b {
                [b'/', d, b':', ..] if d.is_ascii_alphabetic() => &rest[1..],
                [b'/', ..] => rest,
                // file://host/share: another machine.
                _ => return None,
            }
        }
        _ => href,
    };
    let href = percent_decoded(href)?;
    // Another scheme (http:, data: is not a path): nothing is fetched.
    let b = href.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    if href.contains(':') && !drive {
        return None;
    }
    let path = Path::new(&href);
    if crate::document::remote(path) {
        return None;
    }
    let path = lexically_within(&dir.join(path), dir)?;
    // Links that lead out of it (symbolic links) as well.
    let (real, root) = (path.canonicalize().ok()?, dir.canonicalize().ok()?);
    real.starts_with(&root).then_some(real)
}

/// `path` with its `.` and `..` resolved by name, if it stays within
/// `dir` (nothing on disk looked at).
fn lexically_within(path: &Path, dir: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            c => out.push(c),
        }
    }
    (out.starts_with(dir) && out != dir).then_some(out)
}

/// `text` with its `%XX` escapes decoded (`None`: not UTF-8 then).
fn percent_decoded(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The SVG `data` (read from `dir`) with the images it links to in its
/// folder put in it (as `data:` URLs): a copy kept without its folder
/// (placed and saved in a document) still draws them. The same bytes if
/// it links to none; `None` if they could not be put in.
pub fn with_linked_images(data: &[u8], dir: &Path) -> Option<Vec<u8>> {
    if data.starts_with(&[0x1f, 0x8b]) {
        // A .svgz: its text inflated (taken from a fresh budget).
        let inflated = inflate(data, &mut Budget::new()).ok()?;
        return with_linked_images(&inflated, dir);
    }
    let text = std::str::from_utf8(data).ok()?;
    let patches = vector_import::big_stack(|| {
        let xml = xml(text)?;
        let mut patches = Vec::new();
        for n in xml.descendants().filter(|n| n.has_tag_name("image")) {
            let attr = n
                .attribute_node(("http://www.w3.org/1999/xlink", "href"))
                .or_else(|| n.attribute_node("href"));
            let Some(attr) = attr.filter(|a| !a.value().trim_start().starts_with("data:")) else {
                continue;
            };
            let Some((path, bytes)) = linked_file(attr.value(), dir) else {
                continue;
            };
            let mime = match image::guess_format(&bytes) {
                _ if is_svg(&path) => "image/svg+xml",
                Ok(image::ImageFormat::Png) => "image/png",
                Ok(image::ImageFormat::Jpeg) => "image/jpeg",
                Ok(image::ImageFormat::Gif) => "image/gif",
                Ok(image::ImageFormat::WebP) => "image/webp",
                _ => continue,
            };
            let url = format!("data:{mime};base64,{}", {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD.encode(&bytes)
            });
            patches.push((attr.range_value(), url));
        }
        Some(patches)
    })
    .flatten()?;
    if patches.is_empty() {
        return Some(data.to_vec());
    }
    Some(scan::patched(text, &patches).into_bytes())
}

#[cfg(test)]
mod hostile;
#[cfg(test)]
pub mod tests;
