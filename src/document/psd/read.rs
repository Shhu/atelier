//! Reading: the file's sections, the channels of each layer decoded to 8
//! bits, then the Atelier document built from them.

use std::io::Read as _;
use std::path::Path;
use std::sync::Arc;

use image::{GrayImage, RgbaImage};

use super::bytes::{Reader, Result, unpack_row};
use super::descriptor::Descriptor;
use super::{Imported, adjust, artboard, blend_of, effects, vector};
use crate::document::file_io::{Budget, check_size, layer_fits};
use crate::document::native::par_map_on;
use crate::document::{BlendMode, Channel, Document, FileError, Fill, LayerKind, Mask, PsdResource};
use crate::guides::{Guide, Orientation};
use crate::i18n::t;

/// Color modes.
const BITMAP: u16 = 0;
const GRAYSCALE: u16 = 1;
const INDEXED: u16 = 2;
const RGB: u16 = 3;
const CMYK: u16 = 4;
const MULTICHANNEL: u16 = 7;
const DUOTONE: u16 = 8;
const LAB: u16 = 9;

struct Header {
    /// PSB (version 2): larger lengths in places.
    big: bool,
    channels: u16,
    width: u32,
    height: u32,
    depth: u16,
    mode: u16,
    /// Color profile (from the resources), the CMYK and gray pixels'.
    icc: Option<Vec<u8>>,
}

fn header(r: &mut Reader) -> Result<Header> {
    if r.bytes(4)? != b"8BPS" {
        return Err(FileError::NotPsd);
    }
    let big = match r.u16()? {
        1 => false,
        2 => true,
        _ => return Err(FileError::Damaged),
    };
    r.skip(6)?;
    let channels = r.u16()?;
    let height = r.u32()?;
    let width = r.u32()?;
    let depth = r.u16()?;
    let mode = r.u16()?;
    // Photoshop's limit is 56 channels.
    if channels == 0 || channels > 56 || ![1, 8, 16, 32].contains(&depth) {
        return Err(FileError::Damaged);
    }
    Ok(Header {
        big,
        channels,
        width,
        height,
        depth,
        mode,
        icc: None,
    })
}

/// Color channels of a mode (before the alpha channels).
fn color_channels(mode: u16) -> usize {
    match mode {
        RGB | LAB => 3,
        CMYK => 4,
        _ => 1,
    }
}

/// Image resources Atelier uses.
#[derive(Default)]
struct Resources {
    icc: Option<Vec<u8>>,
    alpha_names: Vec<String>,
    /// Identifiers of the alpha channels.
    alpha_ids: Vec<u32>,
    /// Index of the active layer's record.
    target_layer: Option<usize>,
    /// The link group of each record (0: none).
    link_groups: Vec<u16>,
    guides: Vec<Guide>,
    /// The Color Sampler blocks (read once the canvas is known).
    sampler_blocks: Vec<(u16, Vec<u8>)>,
    global_angle: Option<f64>,
    /// JPEG preview.
    thumbnail: Option<Vec<u8>>,
    /// The Paths panel's saved paths (name, records) and Work Path.
    paths: Vec<(String, Vec<u8>)>,
    work_path: Option<Vec<u8>>,
    /// Resources written back as they are (see [`KEPT`]).
    kept: Vec<PsdResource>,
    /// Layer comps, which name layers by identifiers saving changes.
    comps: bool,
    /// What saving would lose besides (see [`resources`]).
    animation: bool,
    spot: bool,
    variables: bool,
    /// Resources not known, by id.
    other: Vec<u16>,
}

/// Image resources that describe the document rather than its layers,
/// written back unchanged: caption, background color, resolution, print
/// settings, halftone and transfer functions, IPTC, copyright flag and
/// URL, global light, spot halftone, document ids, slices, URL list, EXIF,
/// caption digest, XMP, print scale, pixel aspect ratio, HDR toning,
/// color samplers, measurement scale, Count tool, print style, clipping
/// path, Lightroom workflow, print flags; border, the halftoning and
/// transfer functions of the other modes, dot range, EPS options, JPEG
/// quality, watermark, workflow URL, jump to XPEP.
const KEPT: [u16; 45] = [
    1005, 1008, 1010, 1011, 1013, 1016, 1028, 1034, 1035, 1037, 1042, 1043, 1044, 1049, 1050, 1054,
    1058, 1059, 1060, 1061, 1062, 1064, 1070, 1071, 1074, 1080, 1082, 1083, 1084, 1085, 2999,
    3000, 8000, 10000, 1009, 1012, 1014, 1015, 1017, 1019, 1021, 1030, 1040, 1051, 1052,
];

/// Image resources Atelier writes its own of, or that only describe the
/// file as it was (its thumbnail, version, quick mask, layer and channel
/// bookkeeping, the duotone colors of a mode converted, obsolete ones):
/// left out without loss.
const REWRITTEN: [u16; 26] = [
    1000, 1001, 1002, 1003, 1004, 1022, 1026, 1033, 1036, 1041, 1046, 1047, 1057, 1066, 1069, 1072,
    1076, 1078, 1086, 1087, 1088, 1018, 1020, 1023, 1027, 1029,
];

/// The resolution resource (1005, ResolutionInfo): horizontal and vertical
/// resolutions in 16.16 fixed point, each followed by the units it shows in
/// (display only: the value is in pixels per inch whatever they are).
fn resolution_info(raw: &[u8]) -> Option<(f64, f64)> {
    let mut d = Reader::new(raw);
    let fixed = |d: &mut Reader| -> Option<f64> {
        let v = f64::from(d.u32().ok()?) / 65536.0;
        (v.is_finite() && v > 0.0).then_some(v)
    };
    let x = fixed(&mut d)?;
    d.u32().ok()?;
    let y = fixed(&mut d)?;
    Some((x, y))
}

/// The color samplers resource (1038, or 1073 since CS3, which wins). A
/// header (version 1 to 3, count), then for each point its vertical and
/// horizontal positions (the order of Photoshop's files according to ag-psd,
/// taken from samples: the specification says "horizontal and vertical"), its
/// color space, then a depth (version 2). Version 3 starts each point with
/// its own version (32 bits), which says how the position reads and, in
/// ag-psd only, is always followed by a depth: the size of the block tells.
/// Points off a `canvas` the size of the file's are left out: they would be
/// out of reach.
fn color_samplers(raw: &[u8], canvas: (u32, u32)) -> Result<Vec<crate::document::ColorSampler>> {
    let mut d = Reader::new(raw);
    let version = d.u32()?;
    if !(1..=3).contains(&version) {
        return Ok(Vec::new());
    }
    let n = d.u32()? as usize;
    if n == 0 {
        return Ok(Vec::new());
    }
    let depth = match version {
        1 => false,
        2 => true,
        _ => d.remaining() / n >= 16,
    };
    let mut fixed = Vec::new();
    let mut floats = Vec::new();
    for _ in 0..n.min(crate::document::MAX_SAMPLERS) {
        let own = if version == 3 { d.u32()? } else { version };
        let (v, h) = (d.i32()?, d.i32()?);
        d.i16()?;
        if depth {
            d.u16()?;
        }
        match own {
            1 => fixed.push((h, v)),
            2 => floats.push((f32::from_bits(h as u32), f32::from_bits(v as u32))),
            _ => return Ok(Vec::new()),
        }
    }
    let inside = |&(x, y): &(f32, f32)| {
        (0.0..canvas.0 as f32).contains(&x) && (0.0..canvas.1 as f32).contains(&y)
    };
    let scaled = |by: f32| -> Vec<(f32, f32)> {
        let at = |&(h, v): &(i32, i32)| (h as f32 / by, v as f32 / by);
        fixed.iter().map(at).collect()
    };
    // A fixed position counts in 1/16 of a pixel in Photoshop's files (ag-psd,
    // from samples). The specification only says "fixed": 16.16 for others,
    // which then land far off the canvas in 1/16, or, near the top left,
    // fall on 1/16 of a pixel in 16.16 (on multiples of 256 px in 1/16).
    let sixteenths = scaled(16.0);
    let coarse = fixed.iter().all(|&(h, v)| h % 4096 == 0 && v % 4096 == 0)
        && fixed.iter().any(|&p| p != (0, 0));
    let mut points = sixteenths;
    if !points.iter().all(inside) || coarse {
        points = scaled(65536.0);
    }
    points.extend(floats);
    Ok(points
        .into_iter()
        .filter(inside)
        .map(|(x, y)| crate::document::ColorSampler { x, y })
        .collect())
}

/// The frames of a frame animation (plug-in resource "mani", block
/// "AnDs": its descriptor's list "FrIn"), when it can be read.
fn animation_frames(data: &[u8]) -> Option<usize> {
    let at = data.windows(4).position(|w| w == b"AnDs")? + 4;
    let mut r = Reader::new(data.get(at..)?);
    r.skip(8).ok()?;
    let d = Descriptor::read(&mut r).ok()?;
    Some(d.list(b"FrIn").map_or(1, <[_]>::len))
}

/// DisplayInfo (1077, or 1007 in old files) says a channel is a spot
/// color's (kind 2).
fn has_spot(id: u16, data: &[u8]) -> bool {
    let (start, stride) = if id == 1077 { (4, 13) } else { (0, 14) };
    data.get(start..)
        .is_some_and(|d| d.chunks_exact(stride).any(|c| c[12] == 2))
}

/// Signatures of image resources (Photoshop's and other applications'),
/// as ag-psd and psd-tools accept them.
const RESOURCE_SIGNATURES: [&[u8]; 5] = [b"8BIM", b"MeSa", b"AgHg", b"PHUT", b"DCSR"];

fn resources(r: &mut Reader) -> Result<Resources> {
    let mut out = Resources::default();
    let mut ascii_names = Vec::new();
    while r.remaining() >= 12 {
        let sig = r.bytes(4)?;
        if !RESOURCE_SIGNATURES.contains(&sig) {
            break;
        }
        let id = r.u16()?;
        let name = r.pascal(2)?;
        let len = r.u32()? as usize;
        let raw = r.bytes(len)?;
        let mut d = Reader::new(raw);
        r.skip(len % 2)?;
        // Another application's (ImageReady's variables are "MeSa"): said,
        // never written back as Photoshop's.
        if sig != b"8BIM" {
            match id {
                7000 | 7001 | 7003 => out.variables = true,
                _ if out.other.contains(&id) => {}
                _ => out.other.push(id),
            }
            continue;
        }
        let kept = || PsdResource {
            id,
            name: name.to_vec(),
            data: raw.to_vec(),
        };
        match id {
            1039 => out.icc = Some(d.bytes(len)?.to_vec()),
            1006 => {
                while d.remaining() > 0 {
                    ascii_names.push(mac_roman(d.pascal(1)?));
                }
            }
            1045 => {
                while d.remaining() >= 4 {
                    out.alpha_names.push(d.unicode()?);
                }
            }
            1053 => {
                while d.remaining() >= 4 {
                    out.alpha_ids.push(d.u32()?);
                }
            }
            1024 => out.target_layer = Some(d.u16()? as usize),
            1026 => {
                while d.remaining() >= 2 {
                    out.link_groups.push(d.u16()?);
                }
            }
            1032 => {
                d.skip(12)?;
                let n = d.u32()? as usize;
                for _ in 0..n.min(d.remaining() / 5) {
                    let at = d.i32()? as f32 / 32.0;
                    let orientation = match d.u8()? {
                        0 => Orientation::Vertical,
                        _ => Orientation::Horizontal,
                    };
                    out.guides.push(Guide::new(orientation, at));
                }
            }
            // Damaged or of a later version: no points, not a damaged file.
            1038 | 1073 => out.sampler_blocks.push((id, raw.to_vec())),
            1037 => {
                out.global_angle = Some(d.i32()? as f64);
                out.kept.push(kept());
            }
            1025 => out.work_path = Some(d.bytes(len)?.to_vec()),
            2000..=2997 => out.paths.push((mac_roman(name), d.bytes(len)?.to_vec())),
            // Format (1: JPEG), sizes…, then the JFIF data.
            1036 if len > 28 && d.u32()? == 1 => {
                d.skip(24)?;
                out.thumbnail = Some(d.bytes(len - 28)?.to_vec());
            }
            1065 => out.comps = true,
            1007 => out.spot |= has_spot(id, raw),
            // The alpha channels' display settings, given back to them.
            1077 => {
                out.spot |= has_spot(id, raw);
                out.kept.push(kept());
            }
            // Alternate spot colors: version, count, then the colors
            // (Photoshop writes it empty too).
            1067 => out.spot |= raw.get(2..4).is_none_or(|n| n != [0u8, 0]),
            // A frame animation (and its timeline) names its layers.
            1075 => out.animation = true,
            // Photoshop's animation data: one frame is just the layers.
            4000..=4999 if raw.windows(4).any(|w| w == b"mani") => {
                out.animation |= animation_frames(raw).is_none_or(|n| n > 1);
            }
            4000..=4999 => out.kept.push(kept()),
            7000 | 7001 | 7003 => out.variables = true,
            _ if KEPT.contains(&id) => out.kept.push(kept()),
            _ if REWRITTEN.contains(&id) => {}
            // Never silently: what isn't known is a loss.
            _ if out.other.contains(&id) => {}
            _ => out.other.push(id),
        }
    }
    if out.alpha_names.is_empty() {
        out.alpha_names = ascii_names;
    }
    Ok(out)
}

/// Text in the Mac OS Roman encoding (Pascal strings).
pub(super) fn mac_roman(bytes: &[u8]) -> String {
    const HIGH: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø\
                        ¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}\
                        ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";
    let high: Vec<char> = HIGH.chars().collect();
    bytes
        .iter()
        .map(|&b| match b {
            0..=127 => b as char,
            _ => high.get(b as usize - 128).copied().unwrap_or('?'),
        })
        .collect()
}

/// A layer record, with its channels' data.
struct Record<'a> {
    /// Top, left, bottom, right.
    rect: [i32; 4],
    blend: [u8; 4],
    opacity: u8,
    clipped: bool,
    hidden: bool,
    /// Blend If ranges other than the full ones.
    blend_if: bool,
    mask: Option<MaskData>,
    name: String,
    blocks: Vec<([u8; 4], &'a [u8])>,
    /// By channel id, compression first.
    channels: Vec<(i16, &'a [u8])>,
}

impl Record<'_> {
    fn block(&self, key: &[u8; 4]) -> Option<&[u8]> {
        self.blocks.iter().find(|(k, _)| k == key).map(|(_, d)| *d)
    }

    /// The vector mask's block.
    fn vector_mask(&self) -> Option<&[u8]> {
        self.block(b"vmsk").or_else(|| self.block(b"vsms"))
    }

    fn user_mask(&self) -> Option<UserMask> {
        self.mask?.user(self.vector_mask().is_some())
    }
}

/// Refuses a layer or mask box no file can hold (the same limit as the
/// native reader's and both writers', [`layer_fits`]; PSD or PSB).
fn check_rect(rect: [i32; 4]) -> Result<()> {
    let (w, h) = size(rect);
    if !layer_fits(w, h) {
        return Err(FileError::Damaged);
    }
    Ok(())
}

/// Width and height of a top, left, bottom, right rectangle.
fn size([top, left, bottom, right]: [i32; 4]) -> (u32, u32) {
    let side = |a: i32, b: i32| (b as i64 - a as i64).clamp(0, u32::MAX as i64) as u32;
    (side(left, right), side(top, bottom))
}

#[derive(Clone, Copy)]
struct MaskData {
    /// The mask of channel -2: its box (top, left, bottom, right), value
    /// outside it, flags.
    rect: [i32; 4],
    default: u8,
    flags: u8,
    /// Channel -3's, when there is one.
    real: Option<([i32; 4], u8, u8)>,
    density: Option<u8>,
    feather: Option<f64>,
    vector_density: Option<u8>,
    vector_feather: Option<f64>,
}

/// The pixel mask the user made: its channel, box, default value,
/// whether it is off, and whether it is unlinked from the layer (flag bit
/// 0, "position relative to layer", which Photoshop sets on unlinked
/// masks).
struct UserMask {
    channel: i16,
    rect: [i32; 4],
    default: u8,
    disabled: bool,
    unlinked: bool,
}

impl MaskData {
    /// The pixel mask, as Photoshop stores it next to a vector mask: when
    /// channel -2 holds the vector mask's rendering ("came from rendering
    /// other data"), the user's is channel -3, if any.
    fn user(&self, vector: bool) -> Option<UserMask> {
        let disabled = self.flags & 2 != 0;
        match self.real {
            Some((rect, default, flags)) => Some(UserMask {
                channel: -3,
                rect,
                default,
                disabled: disabled || flags & 2 != 0,
                unlinked: flags & 1 != 0,
            }),
            None if vector && self.flags & 8 != 0 => None,
            None => Some(UserMask {
                channel: -2,
                rect: self.rect,
                default: self.default,
                disabled,
                unlinked: self.flags & 1 != 0,
            }),
        }
    }
}

/// Keys of the tagged blocks whose length takes 8 bytes in a PSB: the
/// specification's, and those ag-psd and psd-tools also read so.
const BIG_KEYS: [&[u8; 4]; 21] = [
    b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2",
    b"FEid", b"FXid", b"PxSD", b"cinf", b"lnk3", b"lnkE", b"pths", b"extd", b"extn", b"FELS",
    b"artd",
];

/// Of [`BIG_KEYS`], those found in files, which some writers give a 4-byte
/// length anyway (ag-psd): the length tells.
const OBSERVED_BIG_KEYS: [&[u8; 4]; 7] = [b"lnk3", b"lnkE", b"pths", b"extd", b"extn", b"FELS", b"artd"];

/// Whether the length of block `key` (after signature `sig`), at the start
/// of `r`, takes 8 bytes: in a PSB (`big`) for [`BIG_KEYS`], always after
/// "8B64". A 4-byte length of a key in [`OBSERVED_BIG_KEYS`] is told by
/// what follows: its high word is 0 (no block takes 4 GB) and the next
/// word isn't the signature of the next block.
fn long_length(r: &Reader, sig: &[u8], key: &[u8; 4], big: bool) -> bool {
    if sig == b"8B64" {
        return true;
    }
    if !big || !BIG_KEYS.contains(&key) {
        return false;
    }
    if !OBSERVED_BIG_KEYS.contains(&key) {
        return true;
    }
    let mut peek = r.clone();
    let high = peek.u32().ok();
    let next = peek.bytes(4).ok();
    high == Some(0) && !matches!(next, Some(b"8BIM" | b"8B64"))
}

fn tagged_blocks<'a>(r: &mut Reader<'a>, big: bool) -> Result<Vec<([u8; 4], &'a [u8])>> {
    let mut blocks = Vec::new();
    while r.remaining() >= 12 {
        let mut peek = r.clone();
        let sig = peek.bytes(4)?;
        if sig != b"8BIM" && sig != b"8B64" {
            break;
        }
        r.skip(4)?;
        let key = r.tag()?;
        let len = r.len(long_length(r, sig, &key, big))?;
        blocks.push((key, r.bytes(len)?));
    }
    Ok(blocks)
}

/// The records of a layer info section, then their channels' data; and
/// the layer count's sign (negative: the merged image's first alpha
/// channel is its transparency).
fn layer_info<'a>(r: &mut Reader<'a>, big: bool) -> Result<(Vec<Record<'a>>, bool)> {
    let count = r.i16()?;
    let mut records = Vec::new();
    let mut lengths = Vec::new();
    for _ in 0..count.unsigned_abs() {
        let (rec, lens) = record(r, big)?;
        records.push(rec);
        lengths.push(lens);
    }
    for (rec, lens) in records.iter_mut().zip(lengths) {
        for (id, len) in lens {
            rec.channels.push((id, r.bytes(len)?));
        }
    }
    Ok((records, count < 0))
}

fn record<'a>(r: &mut Reader<'a>, big: bool) -> Result<(Record<'a>, Vec<(i16, usize)>)> {
    let rect = [r.i32()?, r.i32()?, r.i32()?, r.i32()?];
    check_rect(rect)?;
    let n = r.u16()? as usize;
    if n > 56 {
        return Err(FileError::Damaged);
    }
    let mut lengths = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.i16()?;
        lengths.push((id, r.len(big)?));
    }
    if r.bytes(4)? != b"8BIM" {
        return Err(FileError::Damaged);
    }
    let blend = r.tag()?;
    let opacity = r.u8()?;
    let clipped = r.u8()? != 0;
    let flags = r.u8()?;
    r.u8()?;
    let extra = r.u32()? as usize;
    let mut x = r.sub(extra)?;
    let mask_len = x.u32()? as usize;
    let has_real = lengths.iter().any(|(id, _)| *id == -3);
    let mask = (mask_len > 0)
        .then(|| mask_data(&mut x.sub(mask_len)?, mask_len, has_real))
        .transpose()?;
    let ranges = x.u32()? as usize;
    let blend_if = x
        .bytes(ranges)?
        .chunks_exact(4)
        .any(|r| r != [0, 0, 255, 255]);
    let mut name = mac_roman(x.pascal(4)?);
    let blocks = tagged_blocks(&mut x, big)?;
    if let Some((_, d)) = blocks.iter().find(|(k, _)| k == b"luni") {
        name = Reader::new(d).unicode()?;
    }
    let rec = Record {
        rect,
        blend,
        opacity,
        clipped,
        hidden: flags & 2 != 0,
        blend_if,
        mask,
        name,
        blocks,
        channels: Vec::with_capacity(n),
    };
    Ok((rec, lengths))
}

fn mask_data(r: &mut Reader, len: usize, has_real: bool) -> Result<MaskData> {
    let rect = [r.i32()?, r.i32()?, r.i32()?, r.i32()?];
    check_rect(rect)?;
    let default = r.u8()?;
    let flags = r.u8()?;
    let mut m = MaskData {
        rect,
        default,
        flags,
        real: None,
        density: None,
        feather: None,
        vector_density: None,
        vector_feather: None,
    };
    // As Photoshop writes it: the real mask (only with its channel), then
    // the parameters.
    if has_real && len >= 36 {
        let flags = r.u8()?;
        let default = r.u8()?;
        let rect = [r.i32()?, r.i32()?, r.i32()?, r.i32()?];
        check_rect(rect)?;
        m.real = Some((rect, default, flags));
    }
    if flags & 16 != 0 && r.remaining() > 0 {
        let params = r.u8()?;
        if params & 1 != 0 {
            m.density = Some(r.u8()?);
        }
        if params & 2 != 0 {
            m.feather = Some(r.f64()?);
        }
        if params & 4 != 0 {
            m.vector_density = Some(r.u8()?);
        }
        if params & 8 != 0 {
            m.vector_feather = Some(r.f64()?);
        }
    }
    Ok(m)
}

/// The samples of a channel decoded to 8 bits (`color`: a color channel,
/// which 32 bits store linear).
fn decode(data: &[u8], (w, h): (u32, u32), depth: u16, big: bool, color: bool) -> Result<Vec<u8>> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }
    let mut r = Reader::new(data);
    let compression = r.u16()?;
    let row = (w * depth as usize).div_ceil(8);
    let raw = decompress(&mut r, compression, row, h, depth, big)?;
    Ok(to_8_bits(&raw, w, h, depth, color))
}

/// The samples of a channel, uncompressed (`row` bytes per row).
fn decompress(
    r: &mut Reader,
    compression: u16,
    row: usize,
    h: usize,
    depth: u16,
    big: bool,
) -> Result<Vec<u8>> {
    let size = row.checked_mul(h).ok_or(FileError::Damaged)?;
    match compression {
        0 => Ok(r.bytes(size)?.to_vec()),
        1 => {
            let counts = rle_counts(r, h, big)?;
            if !rle_fits(&counts, row) || counts.iter().sum::<usize>() > r.remaining() {
                return Err(FileError::Damaged);
            }
            let mut out = vec![0; size];
            for (y, n) in counts.into_iter().enumerate() {
                unpack_row(r.bytes(n)?, &mut out[y * row..(y + 1) * row])?;
            }
            Ok(out)
        }
        2 | 3 => {
            // Grows with what the data really holds, which deflate
            // shrinks at most about 1032 times.
            if r.remaining().saturating_mul(1100) + (1 << 16) < size {
                return Err(FileError::Damaged);
            }
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(r.bytes(r.remaining())?)
                .take(size as u64)
                .read_to_end(&mut out)
                .map_err(|_| FileError::Damaged)?;
            if out.len() != size {
                return Err(FileError::Damaged);
            }
            if compression == 3 {
                unpredict(&mut out, row, depth);
            }
            Ok(out)
        }
        _ => Err(FileError::Damaged),
    }
}

/// The byte counts of `n` PackBits rows, refused when the data is too
/// short to hold them.
fn rle_counts(r: &mut Reader, n: usize, big: bool) -> Result<Vec<usize>> {
    if r.remaining() < n.saturating_mul(if big { 4 } else { 2 }) {
        return Err(FileError::Damaged);
    }
    (0..n)
        .map(|_| {
            Ok(if big {
                r.u32()? as usize
            } else {
                r.u16()? as usize
            })
        })
        .collect()
}

/// Whether PackBits rows of these sizes can unpack to `row` bytes each:
/// two bytes give at most 128 (checked before allocating the output).
fn rle_fits(counts: &[usize], row: usize) -> bool {
    counts.iter().all(|&n| n.saturating_mul(64) >= row)
}

/// Undoes the prediction of "ZIP with prediction": deltas along each row
/// (of 16-bit values for 16 bits; of bytes split in four planes for 32).
fn unpredict(data: &mut [u8], row: usize, depth: u16) {
    for line in data.chunks_exact_mut(row) {
        match depth {
            16 => {
                let mut prev = 0u16;
                for v in line.chunks_exact_mut(2) {
                    let x = u16::from_be_bytes([v[0], v[1]]).wrapping_add(prev);
                    v.copy_from_slice(&x.to_be_bytes());
                    prev = x;
                }
            }
            _ => {
                for i in 1..line.len() {
                    line[i] = line[i].wrapping_add(line[i - 1]);
                }
                if depth == 32 {
                    let n = line.len() / 4;
                    let planes = line.to_vec();
                    for i in 0..n {
                        for b in 0..4 {
                            line[i * 4 + b] = planes[b * n + i];
                        }
                    }
                }
            }
        }
    }
}

fn to_8_bits(raw: &[u8], w: usize, h: usize, depth: u16, color: bool) -> Vec<u8> {
    match depth {
        8 => raw.to_vec(),
        16 => raw
            .chunks_exact(2)
            .map(|c| ((u16::from_be_bytes([c[0], c[1]]) as u32 + 128) / 257) as u8)
            .collect(),
        32 => raw
            .chunks_exact(4)
            .map(|c| {
                let v = f32::from_be_bytes([c[0], c[1], c[2], c[3]]);
                let v = if v.is_finite() {
                    v.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let v = if color { srgb_of_linear(v) } else { v };
                (v * 255.0).round() as u8
            })
            .collect(),
        // Bitmap: 1 is black.
        _ => {
            let row = w.div_ceil(8);
            let mut out = Vec::with_capacity(w * h);
            for y in 0..h {
                for x in 0..w {
                    let bit = (raw[y * row + x / 8] >> (7 - x % 8)) & 1;
                    out.push(if bit == 1 { 0 } else { 255 });
                }
            }
            out
        }
    }
}

fn srgb_of_linear(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// A mode's color planes (and alpha, opaque if `None`) to RGBA; CMYK and
/// gray through the file's profile (see `color::to_srgb`).
fn to_rgba(
    header: &Header,
    (w, h): (u32, u32),
    color: &[&[u8]],
    alpha: Option<&[u8]>,
    palette: &[u8],
) -> RgbaImage {
    let mode = header.mode;
    // Sides are bounded by the readers (`check_rect`, `check_size`).
    let n = (w as usize).checked_mul(h as usize).expect("bounded size");
    let at = |plane: usize, i: usize| {
        color
            .get(plane)
            .map_or(0, |p| p.get(i).copied().unwrap_or(0))
    };
    let managed = match mode {
        // Stored inverted: 255 is no ink.
        CMYK => {
            let inks: Vec<u8> = (0..n)
                .flat_map(|i| (0..4).map(move |c| 255 - at(c, i)))
                .collect();
            crate::document::color::to_srgb(&inks, true, header.icc.as_deref())
        }
        GRAYSCALE => {
            let gray: Vec<u8> = (0..n).map(|i| at(0, i)).collect();
            crate::document::color::to_srgb(&gray, false, header.icc.as_deref())
        }
        _ => None,
    };
    let mut out = vec![0u8; n * 4];
    for (i, px) in out.chunks_exact_mut(4).enumerate() {
        let [r, g, b] = match mode {
            _ if let Some(rgb) = &managed => [rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]],
            RGB => [at(0, i), at(1, i), at(2, i)],
            CMYK => {
                // Stored inverted: 255 is no ink.
                let k = at(3, i) as u32;
                let f = |c: u8| ((c as u32 * k + 127) / 255) as u8;
                [f(at(0, i)), f(at(1, i)), f(at(2, i))]
            }
            LAB => {
                let l = at(0, i) as f32 * 100.0 / 255.0;
                let (a, b) = (at(1, i) as f32 - 128.0, at(2, i) as f32 - 128.0);
                crate::color::to_u8(crate::color::lab_to_rgb([l, a, b]))
            }
            INDEXED => {
                let k = at(0, i) as usize;
                let c = |j: usize| palette.get(j * 256 + k).copied().unwrap_or(0);
                [c(0), c(1), c(2)]
            }
            _ => [at(0, i); 3],
        };
        let a = alpha.map_or(255, |p| p.get(i).copied().unwrap_or(0));
        px.copy_from_slice(&[r, g, b, a]);
    }
    RgbaImage::from_raw(w, h, out).expect("matching size")
}

/// The decoded image and mask of a record.
struct Decoded {
    image: RgbaImage,
    /// The image's cover, when it is of one color (the image then empty).
    cover: Option<crate::compose::Cover>,
    /// Pixel mask: (image, origin) in the canvas.
    mask: Option<(GrayImage, (i64, i64))>,
}

/// The most a record holds while it decodes: its planes (one at the
/// file's depth at a time, each kept in 8 bits), what color management
/// makes of them, and its image.
fn decoding_bytes(rec: &Record, h: &Header) -> u64 {
    let (w, ht) = size(rec.rect);
    let planes = rec.channels.iter().filter(|(id, _)| *id >= -1).count() as u64;
    let depth = u64::from(h.depth).div_ceil(8).max(1);
    let managed = if matches!(h.mode, CMYK | GRAYSCALE) { 7 } else { 0 };
    (u64::from(w) * u64::from(ht)).saturating_mul(planes + depth + managed + 4)
}

/// For an RGB record with transparency (a shape's may be of one color):
/// the most it holds while it is checked a plane at a time and made a
/// cover (its alpha, a plane at the file's depth, the cover's tiles).
fn cover_bytes(rec: &Record, h: &Header) -> Option<u64> {
    let (w, ht) = size(rec.rect);
    let alpha = rec.channels.iter().any(|(id, d)| *id == -1 && !d.is_empty());
    let depth = u64::from(h.depth).div_ceil(8).max(1);
    (h.mode == RGB && alpha && w * ht > 0).then(|| (u64::from(w) * u64::from(ht)).saturating_mul(4 + depth))
}

/// Most threads decoding the records of a file.
const DECODERS: usize = 4;

/// The records' channels decoded (see [`decode`]).
type Planes<'a> = dyn Fn(i16, [i32; 4], bool) -> Result<Option<Vec<u8>>> + 'a;

/// An RGB record's cover, if it is of one color (see [`Cover::of_one_color`]):
/// each color plane checked, then dropped, as it decodes (never all of
/// them, nor the image).
///
/// [`Cover::of_one_color`]: crate::compose::Cover::of_one_color
fn one_color(rec: &Record, plane: &Planes) -> Result<Option<crate::compose::Cover>> {
    let (w, ht) = size(rec.rect);
    let Some(a) = plane(-1, rec.rect, false)?.filter(|a| !a.is_empty()) else {
        return Ok(None);
    };
    let at = |p: &[u8], i: usize| p.get(i).copied().unwrap_or(0);
    let first = a.iter().position(|&v| v > 0);
    let mut color = [0; 3];
    for (c, v) in color.iter_mut().enumerate() {
        let p = plane(c as i16, rec.rect, true)?.unwrap_or_default();
        *v = first.map_or(0, |i| at(&p, i));
        if !(0..a.len()).all(|i| at(&p, i) == if a[i] > 0 { *v } else { 0 }) {
            return Ok(None);
        }
    }
    let coverage = GrayImage::from_raw(w, ht, a).ok_or(FileError::Damaged)?;
    Ok(Some(crate::compose::Cover::from_gray(&coverage, color)))
}

fn decode_record(
    rec: &Record,
    h: &Header,
    palette: &[u8],
    decoding: &crate::document::file_io::Decoding,
) -> Result<Decoded> {
    let (w, ht) = size(rec.rect);
    let n = color_channels(h.mode);
    let plane = |id: i16, rect: [i32; 4], color: bool| -> Result<Option<Vec<u8>>> {
        rec.channels
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, data)| decode(data, size(rect), h.depth, h.big, color))
            .transpose()
    };
    let mask = || -> Result<Option<(GrayImage, (i64, i64))>> {
        let Some(m) = rec.user_mask() else { return Ok(None) };
        let (mw, mh) = size(m.rect);
        Ok(plane(m.channel, m.rect, false)?.map(|p| {
            let image = GrayImage::from_raw(mw, mh, p).filter(|_| mw * mh > 0);
            let origin = (m.rect[1] as i64, m.rect[0] as i64);
            (image.unwrap_or_else(|| GrayImage::new(0, 0)), origin)
        }))
    };
    // Pixels of one color (a shape's) keep only their coverage, losslessly.
    if let Some(most) = cover_bytes(rec, h) {
        let mut held = decoding.start(most)?;
        if let Some(cover) = one_color(rec, &plane)? {
            held.keep(cover.bytes() as u64);
            drop(held);
            let image = RgbaImage::new(0, 0);
            return Ok(Decoded { image, cover: Some(cover), mask: mask()? });
        }
    }
    let mut held = decoding.start(decoding_bytes(rec, h))?;
    let mut colors = Vec::with_capacity(n);
    for c in 0..n as i16 {
        colors.push(plane(c, rec.rect, true)?.unwrap_or_default());
    }
    let alpha = plane(-1, rec.rect, false)?;
    // A box without any channel data holds nothing (damaged files).
    let pixels = colors.iter().chain(&alpha).any(|p| !p.is_empty());
    let (w, ht) = if pixels { (w, ht) } else { (0, 0) };
    let refs: Vec<&[u8]> = colors.iter().map(Vec::as_slice).collect();
    let mut image = to_rgba(h, (w, ht), &refs, alpha.as_deref(), palette);
    drop(refs);
    drop((colors, alpha));
    let cover = (w * ht > 0).then(|| crate::compose::Cover::of_one_color(&image)).flatten();
    if cover.is_some() {
        image = RgbaImage::new(0, 0);
    }
    held.keep(match &cover {
        Some(c) => c.bytes() as u64,
        None => image.as_raw().len() as u64,
    });
    drop(held);
    Ok(Decoded { image, cover, mask: mask()? })
}

/// What had to be simplified, by kind, with the layers concerned.
#[derive(Default)]
struct Notes {
    lines: Vec<String>,
    text: Vec<String>,
    smart: Vec<String>,
    vector: Vec<String>,
    shapes: Vec<String>,
    dropped: Vec<String>,
    styles: Vec<String>,
    pattern_fills: Vec<String>,
    /// Layers with blocks Atelier doesn't read.
    settings: Vec<String>,
    /// Brightness/Contrast layers in the legacy algorithm.
    legacy: Vec<String>,
}

impl Notes {
    fn finish(mut self) -> Vec<String> {
        // A layer is named once per kind.
        self.styles.dedup();
        let list = |names: &[String]| {
            const SHOWN: usize = 3;
            let mut s = names
                .iter()
                .take(SHOWN)
                .map(|n| t!("files3-quoted-name", name = n.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            if names.len() > SHOWN {
                s.push('…');
            }
            s
        };
        let groups = [
            (
                &self.text,
                t!("xchg-psd-note-text", names = list(&self.text)),
            ),
            (
                &self.smart,
                t!("ui6-psd-note-smart-objects", names = list(&self.smart)),
            ),
            (
                &self.vector,
                t!("xchg-psd-note-vector", names = list(&self.vector)),
            ),
            (
                &self.shapes,
                t!("xchg-psd-note-shapes", names = list(&self.shapes)),
            ),
            (
                &self.styles,
                t!("xchg-psd-note-styles", names = list(&self.styles)),
            ),
            (
                &self.dropped,
                t!("xchg-psd-note-dropped", names = list(&self.dropped)),
            ),
            (
                &self.pattern_fills,
                t!("pattern9-psd-note-fills", names = list(&self.pattern_fills)),
            ),
            (
                &self.legacy,
                t!("psd14-psd-note-legacy-brightness", names = list(&self.legacy)),
            ),
            (
                &self.settings,
                t!("psd14-psd-note-settings", names = list(&self.settings)),
            ),
        ];
        for (names, line) in groups {
            if !names.is_empty() {
                self.lines.push(line);
            }
        }
        self.lines
    }
}

/// Everything read from the file.
struct File<'a> {
    header: Header,
    resources: Resources,
    palette: Vec<u8>,
    records: Vec<Record<'a>>,
    /// The merged image's first alpha channel is its transparency.
    merged_alpha: bool,
    /// The blocks of the tiles of the Pattern Fill layers and Pattern
    /// Overlays, read once the memory is accounted for.
    pattern_blocks: Vec<&'a [u8]>,
    /// The merged image's data (compression first).
    image_data: &'a [u8],
    /// The saved paths' names in full ("pths"), in their order.
    path_names: Vec<String>,
}

/// The saved paths' names of a "pths" block: a version, then a descriptor
/// listing each path's information.
fn path_names(block: &[u8]) -> Option<Vec<String>> {
    let mut r = Reader::new(block);
    r.u32().ok()?;
    let d = Descriptor::read(&mut r).ok()?;
    let names = d.list(b"pathList")?.iter().map(|v| match v {
        super::descriptor::Value::Object(info) => match info.get(b"pathUnicodeName") {
            Some(super::descriptor::Value::Text(name)) => Some(name.clone()),
            _ => None,
        },
        _ => None,
    });
    names.collect()
}

fn parse(data: &[u8]) -> Result<File<'_>> {
    let mut r = Reader::new(data);
    let mut header = header(&mut r)?;
    let n = r.u32()? as usize;
    let palette = r.bytes(n)?.to_vec();
    let n = r.u32()? as usize;
    let resources = resources(&mut r.sub(n)?)?;
    header.icc = resources.icc.clone();
    let big = header.big;
    let n = r.len(big)?;
    let mut lm = r.sub(n)?;
    let image_data = r.bytes(r.remaining())?;
    let (mut records, mut merged_alpha) = (Vec::new(), false);
    let mut global = Vec::new();
    if lm.remaining() > 0 {
        let n = lm.len(big)?;
        let mut info = lm.sub(n)?;
        if n > 0 {
            (records, merged_alpha) = layer_info(&mut info, big)?;
        }
        if lm.remaining() >= 4 {
            let n = lm.u32()? as usize;
            lm.skip(n)?;
        }
        // Global tagged blocks, aligned to 4 bytes.
        while lm.remaining() >= 12 {
            let mut blocks = tagged_blocks(&mut lm, big)?;
            if blocks.is_empty() {
                lm.skip(1)?;
            }
            for (_, data) in &blocks {
                lm.skip((4 - data.len() % 4) % 4).ok();
            }
            global.append(&mut blocks);
        }
    }
    // 16 and 32 bits: the layers are in a global block.
    if records.is_empty()
        && let Some((_, block)) = global.iter().find(|(k, _)| k == b"Lr16" || k == b"Lr32")
    {
        (records, merged_alpha) = layer_info(&mut Reader::new(block), big)?;
    }
    merged_alpha |= global
        .iter()
        .any(|(k, _)| matches!(k, b"Mtrn" | b"Mt16" | b"Mt32"));
    // 'Pat2' and 'Pat3': the same block, in 16 and 32 bits documents.
    let pattern_blocks = global
        .iter()
        .filter(|(k, _)| matches!(k, b"Patt" | b"Pat2" | b"Pat3"))
        .map(|(_, block)| *block)
        .collect();
    let path_names = global
        .iter()
        .find(|(k, _)| k == b"pths")
        .and_then(|(_, block)| path_names(block))
        .unwrap_or_default();
    Ok(File {
        header,
        resources,
        palette,
        records,
        merged_alpha,
        pattern_blocks,
        image_data,
        path_names,
    })
}

/// Blending Options Atelier lacks, away from their defaults: Blend Clipped
/// Layers as Group off, Blend Interior Effects as Group, channels left out
/// of the blending, Transparency Shapes Layer off, Layer and Vector Mask
/// Hides Effects.
fn advanced_blending(rec: &Record) -> bool {
    let flag = |key: &[u8; 4], default: u8| {
        rec.block(key)
            .and_then(|d| d.first())
            .is_some_and(|&v| v != default)
    };
    flag(b"clbl", 1)
        || flag(b"infx", 0)
        || flag(b"tsly", 1)
        || flag(b"lmgm", 0)
        || flag(b"vmgm", 0)
        || rec.block(b"brst").is_some_and(|d| !d.is_empty())
}

/// Layer blocks Atelier reads, or that only describe the file as it was
/// (its ids and versions, the name's source, effects' reference point,
/// metadata, older copies of what it reads): leaving them out loses
/// nothing. A color label counts once it is set.
fn known_block(key: &[u8; 4], data: &[u8], rec: &Record) -> bool {
    const KNOWN: [&[u8; 4]; 52] = [
        b"luni", b"lyid", b"lsct", b"lsdk", b"iOpa", b"lspf", b"lfx2", b"lfxs", b"lmfx", b"knko",
        b"clbl", b"infx", b"tsly", b"lmgm", b"vmgm", b"brst", b"vmsk", b"vsms", b"vstk", b"vscg",
        b"vogk", b"TySh", b"SoLd", b"PlLd", b"SoLE", b"artb", b"artd", b"abdd", b"PtFl", b"GdFl",
        b"SoCo", b"levl", b"curv", b"hue2", b"hue ", b"blnc", b"brit", b"CgEd", b"vibA", b"expA",
        b"mixr", b"selc", b"blwh", b"nvrt", b"post", b"thrs", b"grdm", b"phfl", b"clrL", b"lnsr",
        b"lyvr", b"fxrp",
    ];
    const DESCRIPTIVE: [&[u8; 4]; 4] = [b"shmd", b"cust", b"ffxi", b"sn2P"];
    match key {
        // Older styles, beside the current ones.
        b"lrFX" => effects_of(rec).is_some(),
        b"lclr" => data.iter().all(|&b| b == 0),
        _ => KNOWN.contains(&key) || DESCRIPTIVE.contains(&key),
    }
}

/// The styles of a layer, as written.
fn effects_of(rec: &Record) -> Option<Descriptor> {
    let d = rec
        .block(b"lmfx")
        .or_else(|| rec.block(b"lfx2"))
        .or_else(|| rec.block(b"lfxs"))?;
    let mut r = Reader::new(d);
    r.skip(8).ok()?;
    Descriptor::read(&mut r).ok()
}

/// The identifiers of the tiles the layers use.
fn pattern_ids(records: &[Record]) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    for rec in records {
        let fill = rec.block(b"PtFl").and_then(|d| adjust::versioned(d).ok());
        if let Some(id) = fill.as_ref().and_then(super::pattern::id_of) {
            ids.insert(id.to_owned());
        }
        let fx = effects_of(rec);
        let overlay = fx.as_ref().and_then(|fx| fx.object(b"patternFill"));
        if let Some(id) = overlay.and_then(super::pattern::id_of) {
            ids.insert(id.to_owned());
        }
    }
    ids
}

/// The merged image's channels `wanted` (by index), decoded.
fn merged_planes(f: &File, wanted: &[usize]) -> Result<Vec<Vec<u8>>> {
    let h = &f.header;
    check_size(h.width, h.height)?;
    let (w, ht) = (h.width as usize, h.height as usize);
    let row = (w * h.depth as usize).div_ceil(8);
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut r = Reader::new(f.image_data);
    let compression = r.u16()?;
    let channels = h.channels as usize;
    let planes: Vec<Vec<u8>> = match compression {
        1 => {
            let counts = rle_counts(&mut r, channels * ht, h.big)?;
            if !rle_fits(&counts, row) {
                return Err(FileError::Damaged);
            }
            let mut planes = Vec::new();
            for c in 0..channels {
                let rows = &counts[c * ht..(c + 1) * ht];
                let total: usize = rows.iter().sum();
                let data = r.bytes(total)?;
                if !wanted.contains(&c) {
                    planes.push(Vec::new());
                    continue;
                }
                let mut raw = vec![0; row * ht];
                let mut at = 0;
                for (y, &n) in rows.iter().enumerate() {
                    unpack_row(&data[at..at + n], &mut raw[y * row..(y + 1) * row])?;
                    at += n;
                }
                planes.push(raw);
            }
            planes
        }
        _ => {
            let all = decompress(&mut r, compression, row, ht * channels, h.depth, h.big)?;
            all.chunks(row * ht).map(<[u8]>::to_vec).collect()
        }
    };
    let color = color_channels(h.mode);
    Ok(wanted
        .iter()
        .map(|&c| {
            planes
                .get(c)
                .map_or_else(Vec::new, |p| to_8_bits(p, w, ht, h.depth, c < color))
        })
        .collect())
}

/// Reads a Photoshop document from its bytes.
#[cfg(test)]
pub(super) fn document(data: &[u8]) -> Result<Imported> {
    document_within(data, Budget::new())
}

/// [`document`], its pixels taken from `budget` (all the layers decode at
/// once).
pub(super) fn document_within(data: &[u8], mut budget: Budget) -> Result<Imported> {
    let f = parse(data)?;
    let h = &f.header;
    check_size(h.width, h.height)?;
    // A layer is kept as its RGBA image (at most), or as its cover: taken
    // from the budget as it decodes (see `decode_record`). Its masks now.
    let depth = u64::from(h.depth).div_ceil(8).max(1);
    for rec in &f.records {
        if let Some(m) = &rec.mask {
            let (w, ht) = size(m.rect);
            budget.take(w, ht, 1)?;
            if let Some((rect, ..)) = m.real {
                let (w, ht) = size(rect);
                budget.take(w, ht, 1)?;
            }
        }
        // Rasterized over the canvas.
        if rec.vector_mask().is_some() {
            budget.take(h.width, h.height, 1)?;
        }
    }
    // The tiles some layer uses.
    let wanted = pattern_ids(&f.records);
    let mut patterns = super::pattern::Patterns::new();
    for block in &f.pattern_blocks {
        let contains = |id: &str| wanted.contains(id);
        patterns.extend(super::pattern::read_block(block, &contains, &mut budget)?);
    }
    // The merged image's channels (the alpha channels, or the flat image).
    budget.take(
        h.width,
        h.height,
        (u64::from(h.channels) * (depth + 1)).max(4),
    )?;
    if h.mode == MULTICHANNEL && h.channels < 3 {
        return Err(FileError::NotPsd);
    }
    let mut notes = Notes::default();
    if h.depth != 8 {
        notes.lines.push(t!("xchg-psd-note-depth", bits = h.depth));
    }
    let mode_name = match h.mode {
        BITMAP => Some(t!("xchg-psd-mode-bitmap")),
        GRAYSCALE => Some(t!("xchg-psd-mode-grayscale")),
        INDEXED => Some(t!("xchg-psd-mode-indexed")),
        CMYK => Some(t!("xchg-psd-mode-cmyk")),
        MULTICHANNEL => Some(t!("xchg-psd-mode-multichannel")),
        DUOTONE => Some(t!("xchg-psd-mode-duotone")),
        LAB => Some(t!("xchg-psd-mode-lab")),
        _ => None,
    };
    if let Some(mode) = mode_name {
        notes.lines.push(t!("xchg-psd-note-mode", mode = mode));
    }
    let mut doc = Document::new(RgbaImage::new(0, 0), None);
    doc.layers.clear();
    doc.canvas = (h.width, h.height);
    let canvas = (h.width, h.height);

    // Layers, decoded side by side as far as memory allows.
    let decoding = crate::document::file_io::Decoding::new(&budget);
    // As many threads as typical records decode at once, a few at most:
    // each keeps what it freed for its next records (its heap arena), and
    // more hardly go faster.
    let mut most: Vec<u64> = f
        .records
        .iter()
        .map(|r| cover_bytes(r, h).unwrap_or_else(|| decoding_bytes(r, h)))
        .collect();
    most.sort_unstable();
    let typical = most.get(most.len() / 2).copied().unwrap_or(0);
    let threads = ((decoding.at_once() / typical.max(1)) as usize).min(DECODERS);
    let decoded = par_map_on(threads, &f.records, |rec| decode_record(rec, h, &f.palette, &decoding));
    decoding.finish(&mut budget)?;
    let mut target = None;
    let mut depth = 0u32;
    for (i, (rec, decoded)) in f.records.iter().zip(decoded).enumerate() {
        let divider = rec.block(b"lsct").or_else(|| rec.block(b"lsdk"));
        let section = divider.map_or(Ok(0), |d| Reader::new(d).u32())?;
        if section == 3 {
            depth += 1;
            continue;
        }
        let Decoded { image, cover, mask } = decoded?;
        let mut layer = doc.make_layer(
            rec.name.clone(),
            image,
            (rec.rect[1] as i64, rec.rect[0] as i64),
        );
        if let Some(c) = cover {
            layer.set_cover(Arc::new(c));
        }
        layer.blend = blend_of(&rec.blend);
        if section == 1 || section == 2 {
            depth = depth.saturating_sub(1);
            layer.kind = LayerKind::Group {
                expanded: section == 1,
            };
            layer.replace_pixels(RgbaImage::new(0, 0));
            layer.offset = (0, 0);
            if let Some(d) = divider.filter(|d| d.len() >= 12) {
                layer.blend = blend_of(&d[8..12]);
            }
            let board = [b"artb", b"artd", b"abdd"]
                .iter()
                .find_map(|k| rec.block(k))
                .filter(|_| depth == 0)
                .and_then(artboard::read);
            if let Some((r, a)) = board {
                layer.offset = (r.x, r.y);
                layer.artboard = Some(a);
            }
        } else {
            match adjust::read(&rec.blocks, &patterns) {
                Some(Ok(kind)) => {
                    if adjust::legacy_brightness(&rec.blocks) {
                        notes.legacy.push(rec.name.clone());
                    }
                    layer.kind = kind;
                    layer.replace_pixels(RgbaImage::new(0, 0));
                    layer.offset = (0, 0);
                }
                // Its tile isn't in the file: what it looked like still is.
                Some(Err(())) if rec.block(b"PtFl").is_some() => {
                    notes.pattern_fills.push(rec.name.clone());
                }
                Some(Err(())) => {
                    notes.dropped.push(rec.name.clone());
                    continue;
                }
                None => {}
            }
        }
        if layer.blend == BlendMode::PassThrough && !layer.is_group() {
            layer.blend = BlendMode::Normal;
        }
        layer.depth = depth;
        layer.visible = !rec.hidden;
        layer.opacity = rec.opacity as f32 / 255.0;
        if let Some(mut d) = rec.block(b"iOpa").map(Reader::new) {
            layer.fill = d.u8()? as f32 / 255.0;
        }
        layer.clipped = rec.clipped && !layer.is_group();
        if let Some(mut d) = rec.block(b"lspf").map(Reader::new) {
            let lock = d.u32()?;
            layer.locked = lock & 0x8000_0000 != 0;
            layer.locks.transparent = lock & 1 != 0;
            layer.locks.pixels = lock & 2 != 0;
            layer.locks.position = lock & 4 != 0;
        }
        // Shape strokes; knockout and Blend If (Blending Options).
        if rec.block(b"vstk").is_some() {
            notes.shapes.push(rec.name.clone());
        }
        let knockout = rec
            .block(b"knko")
            .is_some_and(|d| d.first().is_some_and(|&k| k != 0));
        if knockout || rec.blend_if || advanced_blending(rec) {
            notes.styles.push(rec.name.clone());
        }
        if rec.blocks.iter().any(|(k, d)| !known_block(k, d, rec)) {
            notes.settings.push(rec.name.clone());
        }
        if layer.has_pixels() {
            if rec.block(b"TySh").is_some() {
                notes.text.push(rec.name.clone());
            }
            if [b"SoLd", b"PlLd", b"SoLE"]
                .iter()
                .any(|k| rec.block(k).is_some())
            {
                notes.smart.push(rec.name.clone());
            }
        }
        // Layer styles: those Atelier has.
        if let Some(fx) = effects_of(rec) {
            let angle = f.resources.global_angle.unwrap_or(120.0);
            let (effects, simplified) = effects::read(&fx, angle, &patterns);
            if simplified || (!layer.styleable() && effects.any_kept()) {
                notes.styles.push(rec.name.clone());
            }
            if layer.styleable() {
                layer.effects = effects;
            }
        }
        // A layer without pixels starts at the canvas origin, but its
        // record may have a box (a vector-masked fill): linked tiles count
        // from that box's corner, as the writer's `rebased` does.
        if !layer.has_pixels() && !layer.is_group() {
            let corner = (rec.rect[1] as f32, rec.rect[0] as f32);
            let fills = match &mut layer.kind {
                LayerKind::Fill(Fill::Pattern(p)) => Some(p),
                _ => None,
            };
            let overlay = &mut layer.effects.pattern_overlay.fill;
            for f in fills.into_iter().chain([overlay]) {
                if f.linked {
                    f.phase = (f.phase.0 + corner.0, f.phase.1 + corner.1);
                }
            }
        }
        // A group's fill opacity acts on what it holds, as its opacity
        // does (without knockout), unless styles stay unfaded.
        if layer.is_group() && !layer.effects.any() {
            layer.opacity *= layer.fill;
            layer.fill = 1.0;
        }
        // Masks: the pixel mask and the vector mask rasterized, multiplied.
        let pixel = mask
            .zip(rec.user_mask())
            .zip(rec.mask)
            .map(|(((image, origin), u), md)| {
                let mut m = Mask::new(image, origin, u.default, layer.offset);
                m.enabled = !u.disabled;
                if u.unlinked {
                    m.set_linked(false, layer.offset);
                }
                m.density = md.density.map_or(1.0, |d| d as f32 / 255.0);
                m.feather = md.feather.map_or(0.0, |f| f.clamp(0.0, 1000.0) as f32);
                m
            });
        let vector = match rec.vector_mask() {
            Some(v) => vector::rasterize(v, canvas)?,
            None => None,
        };
        layer.mask = match (pixel, vector) {
            (pixel, None) => pixel,
            (pixel, Some(coverage)) => {
                if layer.has_pixels() || pixel.is_some() {
                    notes.vector.push(rec.name.clone());
                }
                let md = rec.mask;
                let mut v = Mask::new(coverage, (0, 0), 0, layer.offset);
                v.density = md
                    .and_then(|m| m.vector_density)
                    .map_or(1.0, |d| d as f32 / 255.0);
                v.feather = md
                    .and_then(|m| m.vector_feather)
                    .map_or(0.0, |f| f.clamp(0.0, 1000.0) as f32);
                Some(combine(
                    &v,
                    pixel.as_ref().filter(|m| m.enabled),
                    canvas,
                    layer.offset,
                ))
            }
        };
        if f.resources.target_layer == Some(i) {
            target = Some(doc.layers.len());
        }
        // Its link group for now: made an id of the document's below.
        layer.link = f.resources.link_groups.get(i).filter(|&&g| g != 0).map(|&g| g.into());
        doc.layers.push(layer);
    }
    link_groups(&mut doc);
    // Deeper layers go in the deepest group Atelier keeps.
    let max = crate::document::MAX_GROUP_DEPTH;
    if doc.layers.iter().any(|l| l.depth > max) {
        notes.lines.push(t!("fix18-native-psd-note-deep-groups", max = max));
    }
    doc.fix_depths();
    // Files give a group no frame: it starts at what it holds.
    doc.frame_groups();
    doc.group_overlays_from_files();
    // A clipped layer needs one below it, in its group.
    for i in 0..doc.layers.len() {
        let below = i.checked_sub(1).map(|j| doc.layers[j].depth);
        if below.is_none_or(|d| d < doc.layers[i].depth) {
            doc.layers[i].clipped = false;
        }
    }

    // Alpha channels: after the color channels (and the merged
    // transparency).
    let color = color_channels(h.mode);
    let first_alpha =
        color + usize::from(f.merged_alpha || f.records.is_empty() && has_transparency(&f));
    let flat = doc.layers.is_empty();
    let mut wanted: Vec<usize> = (first_alpha..h.channels as usize).collect();
    if flat {
        wanted.extend(0..first_alpha.min(h.channels as usize));
    }
    // A damaged merged image only costs the alpha channels when there are
    // layers.
    let planes = match merged_planes(&f, &wanted) {
        Ok(planes) => planes,
        Err(_) if !flat => Vec::new(),
        Err(e) => return Err(e),
    };
    let alpha_count = h.channels as usize - first_alpha.min(h.channels as usize);
    for (k, plane) in planes.iter().take(alpha_count).enumerate() {
        let name = f
            .resources
            .alpha_names
            .get(k)
            .cloned()
            .unwrap_or_else(|| t!("xchg-psd-alpha-name", number = k + 1));
        if let Some(mask) = GrayImage::from_raw(h.width, h.height, plane.clone()) {
            doc.channels.push(Channel {
                name,
                mask: Arc::new(mask),
            });
        }
    }
    if flat {
        let p = &planes[alpha_count..];
        let refs: Vec<&[u8]> = p[..color.min(p.len())].iter().map(Vec::as_slice).collect();
        let alpha = (first_alpha > color)
            .then(|| p.get(color).map(Vec::as_slice))
            .flatten();
        let mut image = to_rgba(h, canvas, &refs, alpha, &f.palette);
        if alpha.is_some() {
            unmatte(&mut image);
        }
        let layer = doc.make_layer(t!("doc-background-layer-name"), image, (0, 0));
        doc.layers.push(layer);
    }
    doc.active = target.unwrap_or(doc.layers.len() - 1);
    doc.guides = f.resources.guides;
    // The newer block when it holds points, whatever their order in the file.
    let mut blocks = f.resources.sampler_blocks;
    blocks.sort_by_key(|b| std::cmp::Reverse(b.0));
    doc.samplers = blocks
        .iter()
        .map(|b| color_samplers(&b.1, canvas).unwrap_or_default())
        .find(|points| !points.is_empty())
        .unwrap_or_default();
    let path = |data: &[u8]| super::vector::path_of(data, canvas).ok();
    // Their names in full when the file has them.
    doc.paths = (f.resources.paths.iter())
        .enumerate()
        .filter_map(|(i, (name, data))| {
            let path = path(data)?;
            Some(crate::document::SavedPath {
                name: f.path_names.get(i).unwrap_or(name).clone(),
                path,
            })
        })
        .collect();
    doc.work_path = f.resources.work_path.as_deref().and_then(path);
    // With artboards, the canvas is their box (Photoshop's also reaches
    // the origin).
    doc.fit_artboards();
    // CMYK and Lab pixels are read in sRGB.
    doc.icc_profile = match h.mode {
        CMYK | LAB => Some(crate::cms::srgb().icc().to_vec()),
        mode => crate::document::color::rgb_profile(f.resources.icc, matches!(mode, RGB | INDEXED)),
    }
    .map(Arc::new);
    // The resolution, for what reads it (Crop's Resolution, exports).
    let resolution = f.resources.kept.iter().find(|k| k.id == 1005);
    if let Some(density) = resolution.and_then(|k| resolution_info(&k.data)) {
        let meta = doc.file_metadata.image.get_or_insert_default();
        Arc::make_mut(meta).density = Some(density);
    }
    doc.file_metadata.psd_resources = Arc::new(f.resources.kept.clone());
    doc.file_metadata.psd_layout = Some(crate::document::PsdLayout {
        canvas,
        channels: doc.channels.iter().map(|c| c.name.clone()).collect(),
    });
    if f.resources.comps {
        notes.lines.push(t!("files4-psd-note-comps"));
    }
    let lost = [
        (f.resources.animation, t!("files5-psd-note-animation")),
        (f.resources.spot, t!("files5-psd-note-spot")),
        (f.resources.variables, t!("files5-psd-note-variables")),
    ];
    let other = &f.resources.other;
    let other = (!other.is_empty()).then(|| {
        let ids: Vec<String> = other.iter().map(u16::to_string).collect();
        t!("files6-psd-note-other", ids = ids.join(", "))
    });
    notes.lines.extend(
        lost.into_iter()
            .filter(|(lost, _)| *lost)
            .map(|(_, note)| note)
            .chain(other),
    );
    doc.mark_saved();
    Ok(Imported {
        doc,
        notes: notes.finish(),
    })
}

/// The layers' link groups (as `link`) made links of the document: a group
/// of a single layer links nothing.
fn link_groups(doc: &mut Document) {
    let groups: Vec<Option<u64>> = doc.layers.iter_mut().map(|l| l.link.take()).collect();
    let mut ids: Vec<(u64, u64)> = Vec::new();
    for (i, g) in groups.iter().enumerate() {
        let Some(g) = *g else { continue };
        if groups.iter().filter(|&&h| h == Some(g)).count() < 2 {
            continue;
        }
        let id = match ids.iter().find(|(k, _)| *k == g) {
            Some(&(_, id)) => id,
            None => {
                doc.next_id += 1;
                ids.push((g, doc.next_id));
                doc.next_id
            }
        };
        doc.layers[i].link = Some(id);
    }
}

/// A flat file's extra channel is its transparency unless the alpha
/// channels are named as such.
fn has_transparency(f: &File) -> bool {
    let color = color_channels(f.header.mode);
    f.header.channels as usize > color
        && f.resources.alpha_names.len() < f.header.channels as usize - color
}

/// The merged image with transparency is matted against white: its colors
/// get theirs back.
fn unmatte(image: &mut RgbaImage) {
    for p in image.pixels_mut() {
        let a = p.0[3] as u32;
        if a == 0 {
            p.0 = [0; 4];
        } else if a < 255 {
            for c in &mut p.0[..3] {
                let v = (*c as i32 - (255 - a) as i32).max(0) as u32;
                *c = ((v * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// One mask over the canvas: the vector mask `v` times the pixel mask, each
/// with its density and feather.
fn combine(v: &Mask, pixel: Option<&Mask>, (w, h): (u32, u32), offset: (i64, i64)) -> Mask {
    let image = GrayImage::from_fn(w, h, |x, y| {
        let (x, y) = (x as i64, y as i64);
        let p = pixel.map_or(1.0, |m| m.value_at(x, y, offset));
        image::Luma([(v.value_at(x, y, offset) * p * 255.0).round() as u8])
    });
    Mask::new(image, (0, 0), 0, offset)
}

/// Canvas size of a Photoshop document, from its header.
pub fn canvas_size(path: &Path) -> Option<(u32, u32)> {
    let mut head = [0u8; 26];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    let h = header(&mut Reader::new(&head)).ok()?;
    Some((h.width, h.height))
}

/// Preview of a Photoshop document: its thumbnail resource, else its
/// merged image.
pub fn thumbnail_of(path: &Path, budget: &mut Budget) -> Option<RgbaImage> {
    let data = std::fs::read(path).ok()?;
    budget.take_bytes(data.len() as u64).ok()?;
    let f = parse(&data).ok()?;
    if let Some(jpeg) = &f.resources.thumbnail
        && let Some(image) =
            crate::document::file_io::decode_within(jpeg, image::ImageFormat::Jpeg, budget)
    {
        return Some(image);
    }
    let color = color_channels(f.header.mode);
    // The color planes merged, then made RGBA.
    let depth = u64::from(f.header.depth).div_ceil(8);
    (budget.take(f.header.width, f.header.height, color as u64 * depth + 4)).ok()?;
    let wanted: Vec<usize> = (0..color).collect();
    let planes = merged_planes(&f, &wanted).ok()?;
    let refs: Vec<&[u8]> = planes.iter().map(Vec::as_slice).collect();
    let size = (f.header.width, f.header.height);
    Some(to_rgba(&f.header, size, &refs, None, &f.palette))
}

/// The merged image of a file (tests).
#[cfg(test)]
pub(super) fn merged_image(data: &[u8]) -> Option<RgbaImage> {
    let f = parse(data).ok()?;
    let color = color_channels(f.header.mode);
    let alpha = f.merged_alpha || f.records.is_empty() && has_transparency(&f);
    let mut wanted: Vec<usize> = (0..color).collect();
    if alpha {
        wanted.push(color);
    }
    let planes = merged_planes(&f, &wanted).ok()?;
    let refs: Vec<&[u8]> = planes[..color].iter().map(Vec::as_slice).collect();
    let size = (f.header.width, f.header.height);
    let transparency = alpha.then(|| planes[color].as_slice());
    let mut image = to_rgba(&f.header, size, &refs, transparency, &f.palette);
    if alpha {
        unmatte(&mut image);
    }
    Some(image)
}

/// The name and clipping flag of each record of a file (tests).
#[cfg(test)]
pub(super) fn records_of(data: &[u8]) -> Vec<(String, bool)> {
    let f = parse(data).expect("a file");
    f.records.iter().map(|r| (r.name.clone(), r.clipped)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tagged block: signature, key, a length of 4 or 8 bytes, data.
    fn block(sig: &[u8; 4], key: &[u8; 4], long: bool, data: &[u8]) -> Vec<u8> {
        let mut out = [&sig[..], key].concat();
        if long {
            out.extend((data.len() as u64).to_be_bytes());
        } else {
            out.extend((data.len() as u32).to_be_bytes());
        }
        out.extend(data);
        out
    }

    fn keys(data: &[u8], big: bool) -> Vec<[u8; 4]> {
        let blocks = tagged_blocks(&mut Reader::new(data), big).unwrap();
        blocks.into_iter().map(|(k, _)| k).collect()
    }

    /// In a PSB, the keys ag-psd and psd-tools give 8-byte lengths are read
    /// so, and so is any block signed "8B64": the blocks after them stay.
    #[test]
    fn psb_blocks_have_the_lengths_other_readers_give_them() {
        let lsct = block(b"8BIM", b"lsct", false, &[0, 0, 0, 1]);
        for key in [b"cinf", b"artd", b"lnk3", b"pths", b"extn", b"lnkE", b"FELS"] {
            let data = [block(b"8BIM", key, true, &[]), lsct.clone()].concat();
            assert_eq!(keys(&data, true), [*key, *b"lsct"], "{key:?}");
            let data = [block(b"8BIM", key, true, &[1, 2, 3, 4]), lsct.clone()].concat();
            assert_eq!(keys(&data, true), [*key, *b"lsct"], "{key:?}");
        }
        let data = [block(b"8B64", b"cust", true, &[]), lsct.clone()].concat();
        assert_eq!(keys(&data, true), [*b"cust", *b"lsct"]);
        // Some writers give the keys found in files 4 bytes anyway.
        for len in [0, 8] {
            let data = [block(b"8BIM", b"lnk3", false, &vec![7; len]), lsct.clone()].concat();
            assert_eq!(keys(&data, true), [*b"lnk3", *b"lsct"], "{len}");
        }
        // A PSD's are all 4 bytes.
        let data = [block(b"8BIM", b"cinf", false, &[]), lsct.clone()].concat();
        assert_eq!(keys(&data, false), [*b"cinf", *b"lsct"]);
    }

    fn resource(sig: &[u8; 4], id: u16, data: &[u8]) -> Vec<u8> {
        let mut out = sig.to_vec();
        out.extend(id.to_be_bytes());
        out.extend([0, 0]);
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(data);
        out.resize(out.len() + data.len() % 2, 0);
        out
    }

    /// Resources of other applications don't end the list: those after
    /// them are read, and theirs are said.
    #[test]
    fn resources_after_another_signature_are_read() {
        let guides = [&[0, 0, 0, 1][..], &[0; 8], &[0, 0, 0, 1], &[0, 0, 1, 64, 0]].concat();
        let data = [
            resource(b"MeSa", 7000, b"vars"),
            resource(b"8BIM", 1032, &guides),
            resource(b"AgHg", 1234, &[1]),
        ]
        .concat();
        let r = resources(&mut Reader::new(&data)).unwrap();
        assert!(r.variables);
        assert_eq!(r.guides.len(), 1);
        assert_eq!(r.other, [1234]);
        assert!(r.kept.is_empty());
    }

    fn record_with<'a>(blocks: Vec<([u8; 4], &'a [u8])>) -> Record<'a> {
        Record {
            rect: [0; 4],
            blend: *b"norm",
            opacity: 255,
            clipped: false,
            hidden: false,
            blend_if: false,
            mask: None,
            name: "x".into(),
            blocks,
            channels: Vec::new(),
        }
    }

    /// Blending Options Atelier lacks count once away from their default,
    /// and blocks it doesn't know are never dropped silently.
    #[test]
    fn advanced_blending_and_unknown_blocks_are_said() {
        let defaults: Vec<([u8; 4], &[u8])> = vec![
            (*b"clbl", &[1, 0, 0, 0]),
            (*b"infx", &[0, 0, 0, 0]),
            (*b"tsly", &[1, 0, 0, 0]),
            (*b"lmgm", &[0, 0, 0, 0]),
            (*b"vmgm", &[0, 0, 0, 0]),
            (*b"brst", &[]),
            (*b"lclr", &[0; 8]),
            (*b"shmd", &[1, 2]),
        ];
        let rec = record_with(defaults.clone());
        assert!(!advanced_blending(&rec));
        assert!(rec.blocks.iter().all(|(k, d)| known_block(k, d, &rec)));
        for (key, value) in [
            (*b"clbl", &[0u8, 0, 0, 0][..]),
            (*b"infx", &[1, 0, 0, 0]),
            (*b"tsly", &[0, 0, 0, 0]),
            (*b"lmgm", &[1, 0, 0, 0]),
            (*b"vmgm", &[1, 0, 0, 0]),
            (*b"brst", &[0, 0, 0, 1]),
        ] {
            let mut blocks = defaults.clone();
            blocks.retain(|(k, _)| *k != key);
            blocks.push((key, value));
            assert!(advanced_blending(&record_with(blocks)), "{key:?}");
        }
        let rec = record_with(vec![(*b"lclr", &[0, 2, 0, 0, 0, 0, 0, 0])]);
        assert!(!known_block(&rec.blocks[0].0, rec.blocks[0].1, &rec));
        let rec = record_with(vec![(*b"zzzz", &[])]);
        assert!(!known_block(&rec.blocks[0].0, rec.blocks[0].1, &rec));
    }
}
