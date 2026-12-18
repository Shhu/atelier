//! Paths and shape layers in the manifest: anchors with their handles,
//! components and their operations, fill and stroke, live shape settings.

use serde::{Deserialize, Serialize};

use zip::ZipArchive;

use super::{Claims, GradientFillEntry, finite_or, gradient_fill_entry, gradient_fill_of};
use crate::document::SavedPath;
use crate::document::file_io::{Budget, FileError};
use crate::vector::{
    Align, Anchor, Bounds, Cap, Custom, Join, Live, Paint, Path, PathOp, Shape, ShapeKind,
    ShapeStroke, StrokeGradient, SubPath, pt,
};

/// A path: its components from the bottom up, here or (a long path) in
/// an entry of its own, `data` (see [`encode`]), `subpaths` then empty.
#[derive(Serialize, Deserialize)]
pub(super) struct PathEntry {
    #[serde(default)]
    subpaths: Vec<SubPathEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct SubPathEntry {
    closed: bool,
    #[serde(default)]
    op: OpEntry,
    anchors: Vec<AnchorEntry>,
}

/// An anchor point and its handles (in, out), canvas or layer coordinates.
#[derive(Serialize, Deserialize)]
struct AnchorEntry {
    point: [f32; 2],
    before: [f32; 2],
    after: [f32; 2],
    #[serde(default)]
    smooth: bool,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum OpEntry {
    #[default]
    Combine,
    Subtract,
    Intersect,
    Exclude,
}

/// A path of the Paths panel.
#[derive(Serialize, Deserialize)]
pub(super) struct SavedPathEntry {
    name: String,
    path: PathEntry,
}

/// A shape layer's content, in the layer's coordinates (its pixels are
/// the rendering of it).
#[derive(Serialize, Deserialize)]
pub(super) struct ShapeEntry {
    path: PathEntry,
    fill: PaintEntry,
    stroke: StrokeEntry,
    #[serde(default)]
    live: Option<LiveEntry>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum PaintEntry {
    None,
    Color { color: [u8; 3] },
    Gradient(GradientFillEntry),
}

#[derive(Serialize, Deserialize)]
struct StrokeEntry {
    paint: PaintEntry,
    width: f32,
    align: AlignEntry,
    cap: CapEntry,
    join: JoinEntry,
    /// Dash and gap, in stroke widths.
    #[serde(default)]
    dash: Option<[f32; 2]>,
    /// How a gradient lies on it.
    #[serde(default, skip_serializing_if = "is_within")]
    gradient: StrokeGradientEntry,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum StrokeGradientEntry {
    #[default]
    Within,
    Along,
    Across,
}

fn is_within(g: &StrokeGradientEntry) -> bool {
    *g == StrokeGradientEntry::Within
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum AlignEntry {
    Inside,
    Center,
    Outside,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum CapEntry {
    Butt,
    Round,
    Square,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum JoinEntry {
    Miter,
    Round,
    Bevel,
}

/// The settings of a live shape; `rect`: x0, y0, x1, y1 (a line: from,
/// to).
#[derive(Serialize, Deserialize)]
struct LiveEntry {
    kind: LiveKindEntry,
    rect: [f32; 4],
    radii: [f32; 4],
    sides: u32,
    star: f32,
    weight: f32,
    arrows: [bool; 2],
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum LiveKindEntry {
    Rectangle,
    Ellipse,
    Triangle,
    Polygon,
    Line,
    Arrow,
    Heart,
    Star,
    Check,
    Bubble,
    Bolt,
}

const OPS: [(PathOp, OpEntry); 4] = [
    (PathOp::Combine, OpEntry::Combine),
    (PathOp::Subtract, OpEntry::Subtract),
    (PathOp::Intersect, OpEntry::Intersect),
    (PathOp::Exclude, OpEntry::Exclude),
];

const KINDS: [(ShapeKind, LiveKindEntry); 11] = [
    (ShapeKind::Rectangle, LiveKindEntry::Rectangle),
    (ShapeKind::Ellipse, LiveKindEntry::Ellipse),
    (ShapeKind::Triangle, LiveKindEntry::Triangle),
    (ShapeKind::Polygon, LiveKindEntry::Polygon),
    (ShapeKind::Line, LiveKindEntry::Line),
    (ShapeKind::Custom(Custom::Arrow), LiveKindEntry::Arrow),
    (ShapeKind::Custom(Custom::Heart), LiveKindEntry::Heart),
    (ShapeKind::Custom(Custom::Star), LiveKindEntry::Star),
    (ShapeKind::Custom(Custom::Check), LiveKindEntry::Check),
    (ShapeKind::Custom(Custom::Bubble), LiveKindEntry::Bubble),
    (ShapeKind::Custom(Custom::Bolt), LiveKindEntry::Bolt),
];

pub(super) fn path_entry(p: &Path) -> PathEntry {
    let xy = |p: crate::vector::Pt| [p.x, p.y];
    PathEntry {
        data: None,
        subpaths: p
            .subpaths
            .iter()
            .map(|s| SubPathEntry {
                closed: s.closed,
                op: OPS
                    .iter()
                    .find(|(o, _)| *o == s.op)
                    .map_or(OpEntry::Combine, |(_, e)| *e),
                anchors: s
                    .anchors
                    .iter()
                    .map(|a| AnchorEntry {
                        point: xy(a.p),
                        before: xy(a.before),
                        after: xy(a.after),
                        smooth: a.smooth,
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// The path of `e`, from the manifest only (an entry's path is empty).
pub(super) fn path_of(e: &PathEntry) -> Path {
    let p = |[x, y]: [f32; 2]| pt(finite_or(x, 0.0), finite_or(y, 0.0));
    Path {
        subpaths: e
            .subpaths
            .iter()
            .filter(|s| !s.anchors.is_empty())
            .map(|s| SubPath {
                anchors: s
                    .anchors
                    .iter()
                    .map(|a| Anchor {
                        p: p(a.point),
                        before: p(a.before),
                        after: p(a.after),
                        smooth: a.smooth,
                    })
                    .collect(),
                closed: s.closed && s.anchors.len() > 1,
                op: OPS
                    .iter()
                    .find(|(_, o)| *o == s.op)
                    .map_or(PathOp::Combine, |(o, _)| *o),
            })
            .collect(),
    }
}

/// Anchors the manifest holds at most, all its paths together: longer
/// paths (a trace's) go to entries of their own, in binary, where they
/// take ~10-25 bytes an anchor instead of ~400 (the manifest is read
/// whole, within [`super::MAX_SMALL_ENTRY`]). As many as keep the
/// manifest well within that: Atelier 0.5.5, which reads only the
/// manifest, keeps every path up to there (past it, it opens a shape as
/// pixels and a path empty).
const INLINE_ANCHORS: usize = 100_000;

/// Most anchors of a path in an entry of its own (bytes of the entry
/// inflated: [`MAX_PATH_BYTES`]).
const MAX_PATH_ANCHORS: u64 = 64_000_000;
pub(super) const MAX_PATH_BYTES: u64 = 8 + MAX_PATH_ANCHORS * ANCHOR_BYTES;
/// Most bytes an anchor takes in an entry: flags, point, two handles.
const ANCHOR_BYTES: u64 = 1 + 6 * 4;
/// Most bytes a component takes in an entry beside its anchors.
const SUBPATH_BYTES: u64 = 1 + 4;
const MAGIC: &[u8; 4] = b"APTH";

/// The paths of a document being written: in the manifest while it has
/// room, else in entries `paths/<n>.bin` (made by [`PathWriter::encode`]).
pub(super) struct PathWriter<'a> {
    inline: usize,
    pending: Vec<(String, &'a Path)>,
}

impl<'a> PathWriter<'a> {
    pub(super) fn new() -> Self {
        Self {
            inline: INLINE_ANCHORS,
            pending: Vec::new(),
        }
    }

    pub(super) fn entry(&mut self, p: &'a Path) -> Result<PathEntry, FileError> {
        let anchors: usize = p.subpaths.iter().map(|s| s.anchors.len()).sum();
        if anchors <= self.inline {
            self.inline -= anchors;
            return Ok(path_entry(p));
        }
        // Never an entry the reader would refuse.
        if encoded_size(p) > MAX_PATH_BYTES {
            return Err(FileError::FileTooLarge(MAX_PATH_BYTES));
        }
        let name = format!("paths/{}.bin", self.pending.len());
        self.pending.push((name.clone(), p));
        Ok(PathEntry {
            subpaths: Vec::new(),
            data: Some(name),
        })
    }

    /// A shape and whether its path is in an entry of its own.
    pub(super) fn shape(&mut self, s: &'a Shape) -> Result<(ShapeEntry, bool), FileError> {
        let path = self.entry(&s.path)?;
        let own = path.data.is_some();
        Ok((shape_entry(s, path), own))
    }

    pub(super) fn saved(&mut self, p: &'a SavedPath) -> Result<SavedPathEntry, FileError> {
        Ok(SavedPathEntry {
            name: p.name.clone(),
            path: self.entry(&p.path)?,
        })
    }

    /// The entries of the long paths, encoded on all cores.
    pub(super) fn encode(self) -> Vec<(String, Vec<u8>)> {
        let (data, ()) = super::par_map(&self.pending, |(_, p)| encode(p), || ());
        self.pending
            .into_iter()
            .map(|(name, _)| name)
            .zip(data)
            .collect()
    }
}

/// Bytes of `p` in an entry, inflated.
fn encoded_size(p: &Path) -> u64 {
    let anchors = p.subpaths.iter().map(|s| s.anchors.len() as u64);
    4 + anchors.map(|n| SUBPATH_BYTES + n * ANCHOR_BYTES).sum::<u64>()
}

/// A path in binary, little-endian: "APTH", the length of the data once
/// inflated (u64), then the data deflated (zlib). The data: the
/// number of components (u32), then each: flags (u8: 1 closed, 2 × op
/// index), the number of anchors (u32), then each anchor: flags (u8: 1
/// smooth, 2 handle in apart from the point, 4 handle out apart), the
/// point (2 × f32), the handles apart from it (2 × f32 each).
fn encode(p: &Path) -> Vec<u8> {
    use std::io::Write;
    let mut raw = Vec::with_capacity(encoded_size(p) as usize);
    raw.extend_from_slice(&(p.subpaths.len() as u32).to_le_bytes());
    let same = |a: crate::vector::Pt, b: crate::vector::Pt| {
        a.x.to_bits() == b.x.to_bits() && a.y.to_bits() == b.y.to_bits()
    };
    for s in &p.subpaths {
        let op = OPS.iter().position(|(o, _)| *o == s.op).unwrap_or(0) as u8;
        raw.push(u8::from(s.closed) | op << 1);
        raw.extend_from_slice(&(s.anchors.len() as u32).to_le_bytes());
        for a in &s.anchors {
            let (before, after) = (!same(a.before, a.p), !same(a.after, a.p));
            raw.push(u8::from(a.smooth) | u8::from(before) << 1 | u8::from(after) << 2);
            let handles = [(true, a.p), (before, a.before), (after, a.after)];
            for (_, q) in handles.iter().filter(|(k, _)| *k) {
                raw.extend_from_slice(&q.x.to_le_bytes());
                raw.extend_from_slice(&q.y.to_le_bytes());
            }
        }
    }
    let mut out = Vec::with_capacity(raw.len() / 2 + 16);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(raw.len() as u64).to_le_bytes());
    let mut z = flate2::write::ZlibEncoder::new(out, flate2::Compression::fast());
    // Writing to memory can't fail.
    let _ = z.write_all(&raw);
    z.finish().unwrap_or_default()
}

/// [`encode`]'s path back from `data` (inflated within `budget`).
fn decode(data: &[u8], budget: &mut Budget) -> Result<Path, FileError> {
    use std::io::Read;
    let damaged = || FileError::Damaged;
    let (magic, rest) = data.split_at_checked(4).ok_or_else(damaged)?;
    let (len, z) = rest.split_at_checked(8).ok_or_else(damaged)?;
    let len = u64::from_le_bytes(len.try_into().map_err(|_| damaged())?);
    // Deflate shrinks data about 1032 times at most.
    if magic != MAGIC || len > MAX_PATH_BYTES || (z.len() as u64 + 64) * 1100 < len {
        return Err(damaged());
    }
    // The bytes, then the anchors made of them (up to 28 for 9).
    budget.take_bytes(len + len / 9 * std::mem::size_of::<Anchor>() as u64)?;
    let mut raw = Vec::with_capacity(len as usize);
    flate2::read::ZlibDecoder::new(z)
        .take(len + 1)
        .read_to_end(&mut raw)
        .map_err(|_| damaged())?;
    if raw.len() as u64 != len {
        return Err(damaged());
    }
    let mut r = &raw[..];
    let mut take = |n: usize| -> Result<&[u8], FileError> {
        let (head, tail) = r.split_at_checked(n).ok_or_else(damaged)?;
        r = tail;
        Ok(head)
    };
    let u32_of = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let count = u32_of(take(4)?) as usize;
    let mut subpaths = Vec::with_capacity(count.min(raw.len() / SUBPATH_BYTES as usize));
    for _ in 0..count {
        let flags = take(1)?[0];
        let n = u32_of(take(4)?) as usize;
        let mut anchors = Vec::with_capacity(n.min(raw.len() / 9));
        for _ in 0..n {
            let f = take(1)?[0];
            let mut point = || -> Result<crate::vector::Pt, FileError> {
                let b = take(8)?;
                let v = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
                Ok(pt(finite_or(v(0), 0.0), finite_or(v(4), 0.0)))
            };
            let p = point()?;
            let before = if f & 2 != 0 { point()? } else { p };
            let after = if f & 4 != 0 { point()? } else { p };
            anchors.push(Anchor {
                p,
                before,
                after,
                smooth: f & 1 != 0,
            });
        }
        if anchors.is_empty() {
            continue;
        }
        subpaths.push(SubPath {
            closed: flags & 1 != 0 && anchors.len() > 1,
            op: OPS.get(usize::from(flags >> 1)).map_or(PathOp::Combine, |(o, _)| *o),
            anchors,
        });
    }
    Ok(Path { subpaths })
}

/// Reads the paths of a document, those in entries of their own once
/// each, within the reading's budget.
pub(super) fn path_read(
    e: &PathEntry,
    zip: &mut ZipArchive<impl std::io::Read + std::io::Seek>,
    claims: &mut Claims,
) -> Result<Path, FileError> {
    match &e.data {
        None => Ok(path_of(e)),
        Some(name) => {
            let data = claims.bytes(zip, name, MAX_PATH_BYTES + (1 << 20), 1100)?;
            decode(&data, claims.budget)
        }
    }
}

pub(super) fn saved_path_read(
    e: &SavedPathEntry,
    zip: &mut ZipArchive<impl std::io::Read + std::io::Seek>,
    claims: &mut Claims,
) -> Result<SavedPath, FileError> {
    Ok(SavedPath {
        name: e.name.clone(),
        path: path_read(&e.path, zip, claims)?,
    })
}

pub(super) fn shape_read(
    e: &ShapeEntry,
    zip: &mut ZipArchive<impl std::io::Read + std::io::Seek>,
    claims: &mut Claims,
) -> Result<Shape, FileError> {
    Ok(shape_of(e, path_read(&e.path, zip, claims)?))
}

fn paint_entry(p: &Paint) -> PaintEntry {
    match p {
        Paint::None => PaintEntry::None,
        Paint::Color(color) => PaintEntry::Color { color: *color },
        Paint::Gradient(g) => PaintEntry::Gradient(gradient_fill_entry(g)),
    }
}

fn paint_of(e: &PaintEntry) -> Paint {
    match e {
        PaintEntry::None => Paint::None,
        PaintEntry::Color { color } => Paint::Color(*color),
        PaintEntry::Gradient(g) => Paint::Gradient(gradient_fill_of(g)),
    }
}

fn shape_entry(s: &Shape, path: PathEntry) -> ShapeEntry {
    let k = &s.stroke;
    ShapeEntry {
        path,
        fill: paint_entry(&s.fill),
        stroke: StrokeEntry {
            paint: paint_entry(&k.paint),
            width: k.width,
            align: match k.align {
                Align::Inside => AlignEntry::Inside,
                Align::Center => AlignEntry::Center,
                Align::Outside => AlignEntry::Outside,
            },
            cap: match k.cap {
                Cap::Butt => CapEntry::Butt,
                Cap::Round => CapEntry::Round,
                Cap::Square => CapEntry::Square,
            },
            join: match k.join {
                Join::Miter => JoinEntry::Miter,
                Join::Round => JoinEntry::Round,
                Join::Bevel => JoinEntry::Bevel,
            },
            dash: k.dash,
            gradient: match k.gradient {
                StrokeGradient::Within => StrokeGradientEntry::Within,
                StrokeGradient::Along => StrokeGradientEntry::Along,
                StrokeGradient::Across => StrokeGradientEntry::Across,
            },
        },
        live: s.live.map(|l| LiveEntry {
            kind: KINDS
                .iter()
                .find(|(k, _)| *k == l.kind)
                .map_or(LiveKindEntry::Rectangle, |(_, e)| *e),
            rect: [l.rect.min.x, l.rect.min.y, l.rect.max.x, l.rect.max.y],
            radii: l.radii,
            sides: l.sides,
            star: l.star,
            weight: l.weight,
            arrows: l.arrows,
        }),
    }
}

fn shape_of(e: &ShapeEntry, path: Path) -> Shape {
    let k = &e.stroke;
    let live = e.live.as_ref().map(|l| {
        let [x0, y0, x1, y1] = l.rect.map(|v| finite_or(v, 0.0));
        let kind = KINDS
            .iter()
            .find(|(_, k)| *k == l.kind)
            .map_or(ShapeKind::Rectangle, |(k, _)| *k);
        Live {
            radii: l.radii.map(|r| finite_or(r, 0.0).max(0.0)),
            sides: l.sides.clamp(3, 100),
            star: finite_or(l.star, 1.0).clamp(0.01, 1.0),
            weight: finite_or(l.weight, 1.0).max(0.0),
            arrows: l.arrows,
            ..Live::new(
                kind,
                Bounds {
                    min: pt(x0, y0),
                    max: pt(x1, y1),
                },
            )
        }
    });
    Shape {
        path,
        fill: paint_of(&e.fill),
        stroke: ShapeStroke {
            paint: paint_of(&k.paint),
            width: finite_or(k.width, 1.0).clamp(0.0, 1000.0),
            align: match k.align {
                AlignEntry::Inside => Align::Inside,
                AlignEntry::Center => Align::Center,
                AlignEntry::Outside => Align::Outside,
            },
            cap: match k.cap {
                CapEntry::Butt => Cap::Butt,
                CapEntry::Round => Cap::Round,
                CapEntry::Square => Cap::Square,
            },
            join: match k.join {
                JoinEntry::Miter => Join::Miter,
                JoinEntry::Round => Join::Round,
                JoinEntry::Bevel => Join::Bevel,
            },
            dash: k
                .dash
                .filter(|d| d.iter().all(|v| v.is_finite() && *v >= 0.0)),
            gradient: match k.gradient {
                StrokeGradientEntry::Within => StrokeGradient::Within,
                StrokeGradientEntry::Along => StrokeGradient::Along,
                StrokeGradientEntry::Across => StrokeGradient::Across,
            },
        },
        live,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::gradient::GradientFill;
    use crate::document::{Document, PathRef};
    use image::{Rgba, RgbaImage};

    #[test]
    fn paths_and_shapes_survive_a_round_trip() {
        let dir = crate::testing::test_dir("native-vectors");
        let file = dir.join("doc.atelier");

        let mut doc = Document::new(RgbaImage::from_pixel(60, 40, Rgba([255; 4])), None);
        let mut live = Live::new(ShapeKind::Polygon, Bounds::of(pt(5.0, 5.0), pt(35.0, 30.0)));
        (live.sides, live.star, live.radii) = (6, 0.5, [2.0; 4]);
        let stroke = ShapeStroke {
            paint: Paint::Gradient(GradientFill::default()),
            width: 3.0,
            align: Align::Outside,
            cap: Cap::Round,
            join: Join::Bevel,
            dash: Some([2.0, 1.0]),
            gradient: StrokeGradient::Along,
        };
        doc.add_shape_layer(
            "Polygon".into(),
            "Polygon",
            Shape::live(live, Paint::Color([10, 20, 30]), stroke),
        );
        // A pen path with a curve and a subtracted component, kept as is.
        let mut path = Path::default();
        path.subpaths.push(SubPath::new(
            vec![
                Anchor::smooth(pt(1.0, 2.0), pt(5.0, 2.5)),
                Anchor::corner(pt(20.0, 20.0)),
            ],
            false,
        ));
        let mut hole = SubPath::polygon([pt(3.0, 3.0), pt(9.0, 3.0), pt(6.0, 8.0)]);
        hole.op = PathOp::Subtract;
        path.subpaths.push(hole);
        doc.work_path = Some(path.clone());
        doc.paths.push(SavedPath {
            name: "Outline".into(),
            path: path.clone(),
        });
        doc.save(&file).unwrap();

        let back = Document::open(&file).unwrap().doc;
        assert_eq!(back.work_path, Some(path.clone()));
        assert_eq!(back.paths, doc.paths);
        let (a, b) = (doc.active_layer(), back.active_layer());
        assert_eq!(b.shape, a.shape);
        assert_eq!(b.offset, a.offset);
        assert!(b.image() == a.image());
        let id = b.id;
        assert_eq!(
            back.path(PathRef::Layer(id)),
            doc.path(PathRef::Layer(a.id))
        );
    }

    /// A path of `n` anchors over a 60 × 40 canvas: curves and corners,
    /// in two components.
    fn long_path(n: usize) -> Path {
        let anchor = |i: usize| {
            let t = i as f32 / n as f32;
            let p = pt(30.0 + 25.0 * (t * 40.0).cos(), 20.0 + 15.0 * (t * 37.0).sin());
            match i % 3 {
                0 => Anchor::corner(p),
                1 => Anchor::smooth(p, pt(p.x + 0.25, p.y - 0.125)),
                _ => Anchor {
                    p,
                    before: pt(p.x - 1.0, p.y),
                    after: pt(p.x, p.y + 1.0 / 3.0),
                    smooth: false,
                },
            }
        };
        let mut path = Path::default();
        path.subpaths.push(SubPath::new((0..n / 2).map(anchor).collect(), true));
        let mut hole = SubPath::new((n / 2..n).map(anchor).collect(), false);
        hole.op = PathOp::Exclude;
        path.subpaths.push(hole);
        path
    }

    fn manifest(file: &std::path::Path) -> (u64, serde_json::Value) {
        let mut zip = ZipArchive::new(std::fs::File::open(file).unwrap()).unwrap();
        let size = zip.by_name(super::super::MANIFEST).unwrap().size();
        let data = super::super::read_entry(&mut zip, super::super::MANIFEST, 1 << 30).unwrap();
        (size, serde_json::from_slice(&data).unwrap())
    }

    /// A trace's paths (hundreds of thousands of anchors) leave the
    /// manifest small, in entries of their own read back exactly: before,
    /// ~400 bytes an anchor took the manifest past what is read, and the
    /// saved document was "not an Atelier document". An Atelier reading
    /// only the manifest finds the layer as pixels and the paths empty.
    #[test]
    fn long_paths_are_kept_apart_and_read_back() {
        let dir = crate::testing::test_dir("native-long-paths");
        let file = dir.join("doc.atelier");
        let mut doc = Document::new(RgbaImage::from_pixel(60, 40, Rgba([255; 4])), None);
        let shape = Shape {
            path: long_path(200_000),
            fill: Paint::Color([200, 30, 30]),
            stroke: ShapeStroke::default(),
            live: None,
        };
        doc.add_shape_layer("Trace".into(), "Trace", shape);
        // A small one stays in the manifest.
        let small = long_path(30);
        doc.add_shape_layer(
            "Small".into(),
            "Small",
            Shape {
                path: small.clone(),
                fill: Paint::Color([0, 0, 200]),
                stroke: ShapeStroke::default(),
                live: None,
            },
        );
        doc.work_path = Some(long_path(150_000));
        doc.paths.push(SavedPath {
            name: "Outline".into(),
            path: small.clone(),
        });
        doc.save(&file).unwrap();

        let (size, json) = manifest(&file);
        assert!(size < 1 << 20, "manifest of {size} bytes");
        let layers = json["layers"].as_array().unwrap();
        let (trace, kept) = (&layers[1], &layers[2]);
        assert!(trace["shape"].is_null());
        assert_eq!(trace["long_shape"]["path"]["subpaths"], serde_json::json!([]));
        assert!(trace["long_shape"]["path"]["data"].is_string());
        assert!(kept["long_shape"].is_null());
        assert_eq!(kept["shape"]["path"]["subpaths"].as_array().unwrap().len(), 2);
        assert_eq!(json["work_path"]["subpaths"], serde_json::json!([]));
        assert!(json["work_path"]["data"].is_string());
        // Each anchor in at most 25 bytes, inflated.
        let file_size = std::fs::metadata(&file).unwrap().len();
        assert!(file_size < 350_000 * 25, "{file_size} bytes");

        let back = Document::open(&file).unwrap().doc;
        // (Compared with `==`: a failure would print every anchor.)
        let path = |d: &Document| d.layers[1].shape.as_ref().unwrap().path.clone();
        assert_eq!(path(&back).subpaths[1].anchors.len(), 100_000);
        assert!(path(&back) == path(&doc));
        assert!(back.layers[1].shape == doc.layers[1].shape);
        assert!(back.layers[2].shape == doc.layers[2].shape);
        assert!(back.work_path == doc.work_path);
        assert!(back.paths == doc.paths);
        assert!(back.layers[1].cover().is_some());
    }

    /// Mid-size traces (tens of thousands of anchors) stay in the
    /// manifest, where Atelier 0.5.5 reads them (it lost them before, with
    /// no word: the shape opened as pixels, the paths empty); all the
    /// manifest holds keeps it well within what 0.5.5 reads.
    #[test]
    fn mid_size_paths_stay_where_older_versions_read_them() {
        let dir = crate::testing::test_dir("native-mid-paths");
        let file = dir.join("doc.atelier");
        let mut doc = Document::new(RgbaImage::from_pixel(60, 40, Rgba([255; 4])), None);
        let shape = Shape {
            path: long_path(INLINE_ANCHORS - 30_000),
            fill: Paint::Color([200, 30, 30]),
            stroke: ShapeStroke::default(),
            live: None,
        };
        doc.add_shape_layer("Trace".into(), "Trace", shape);
        doc.work_path = Some(long_path(30_000));
        doc.save(&file).unwrap();
        let (size, json) = manifest(&file);
        assert!(size < super::super::MAX_SMALL_ENTRY * 3 / 4, "manifest of {size} bytes");
        let trace = &json["layers"][1];
        assert!(trace["long_shape"].is_null());
        assert_eq!(trace["shape"]["path"]["subpaths"].as_array().unwrap().len(), 2);
        assert!(json["work_path"]["data"].is_null());
        assert_eq!(json["work_path"]["subpaths"].as_array().unwrap().len(), 2);
        let back = Document::open(&file).unwrap().doc;
        assert!(back.layers[1].shape == doc.layers[1].shape);
        assert!(back.work_path == doc.work_path);
    }

    /// A document Atelier 0.5.5 saved with its trace in the manifest (past
    /// what is written now) still opens, within the reading's memory.
    #[test]
    fn manifests_with_long_paths_inside_still_open() {
        use std::io::Write;
        let dir = crate::testing::test_dir("native-old-long-paths");
        let file = dir.join("doc.atelier");
        let mut doc = Document::new(RgbaImage::from_pixel(60, 40, Rgba([255; 4])), None);
        let traced = long_path(260_000);
        doc.work_path = Some(traced.clone());
        doc.save(&file).unwrap();
        // The manifest as 0.5.5 wrote it: the path inline, pretty.
        let (_, mut json) = manifest(&file);
        json["work_path"] = serde_json::to_value(path_entry(&traced)).unwrap();
        let pretty = serde_json::to_vec_pretty(&json).unwrap();
        assert!(pretty.len() as u64 > super::super::MAX_SMALL_ENTRY);
        let old = dir.join("old.atelier");
        let mut zip = ZipArchive::new(std::fs::File::open(&file).unwrap()).unwrap();
        let mut out = zip::ZipWriter::new(std::fs::File::create(&old).unwrap());
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for i in 0..zip.len() {
            let mut e = zip.by_index(i).unwrap();
            let name = e.name().to_string();
            if name.starts_with("paths/") {
                continue;
            }
            out.start_file(&name, deflated).unwrap();
            if name == super::super::MANIFEST {
                out.write_all(&pretty).unwrap();
            } else {
                std::io::copy(&mut e, &mut out).unwrap();
            }
        }
        out.finish().unwrap();
        let back = Document::open(&old).unwrap().doc;
        assert!(back.work_path == Some(traced));
        // Not within less memory than its manifest takes.
        crate::document::set_test_free_memory(Some(32 << 20));
        let low = Document::open(&old);
        crate::document::set_test_free_memory(None);
        assert!(
            matches!(low, Err(FileError::LowMemory(_))),
            "{:?}",
            low.err()
        );
    }

    /// A path entry inflating past its declared length, or declaring more
    /// than its bytes hold, is damage; a short one too.
    #[test]
    fn damaged_path_entries_are_refused() {
        let mut budget = Budget::new();
        let good = encode(&long_path(100));
        assert_eq!(decode(&good, &mut budget).unwrap(), long_path(100));
        let mut cut = good.clone();
        cut.truncate(good.len() - 4);
        assert!(decode(&cut, &mut budget).is_err());
        let mut lying = good.clone();
        lying[4..12].copy_from_slice(&(1u64 << 40).to_le_bytes());
        assert!(matches!(decode(&lying, &mut budget), Err(FileError::Damaged)));
        assert!(decode(b"APTH", &mut budget).is_err());
    }
}
