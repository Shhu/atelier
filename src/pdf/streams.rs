//! What a PDF's streams take once decoded, told before the renderer
//! decodes them (whole, in memory): a megabyte of zeros compressed
//! inflates to a gigabyte. Counted without keeping what they decode to
//! (Flate through a sink, LZW by the lengths of its table's entries,
//! run lengths by their counts); a filter before them decoded as it is.

use std::collections::HashMap;
use std::io::Read;

use hayro::hayro_syntax::Filter;
use hayro::hayro_syntax::object::dict::keys::{CONTENTS, FUNCTION_TYPE};
use hayro::hayro_syntax::object::{Array, Dict, Object, Stream};

/// Most bytes one stream may decode to.
pub const MAX_STREAM: u64 = 256 << 20;

/// Most bytes all the streams may decode to.
pub const MAX_STREAMS: u64 = 2 << 30;

/// Bytes the streams of `objects` decode to, all together; `None` past
/// [`MAX_STREAM`] for one or [`MAX_STREAMS`] for all.
pub fn decoded_size<'a>(objects: impl IntoIterator<Item = Object<'a>>) -> Option<u64> {
    let mut total = 0u64;
    for o in objects {
        if let Object::Stream(s) = o {
            total = total.saturating_add(stream_size(&s)?);
            if total > MAX_STREAMS {
                return None;
            }
        }
    }
    Some(total)
}

/// Bytes the content of a page (its dictionary `page`) decodes to, its
/// streams joined, each as many times as it is listed: `None` past
/// [`MAX_STREAM`].
pub fn contents_size(page: &Dict) -> Option<u64> {
    if let Some(s) = page.get::<Stream>(CONTENTS) {
        return stream_size(&s);
    }
    let Some(array) = page.get::<Array>(CONTENTS) else {
        return Some(0);
    };
    let mut sizes = HashMap::new();
    let mut total = 0u64;
    for s in array.filter_iter::<Stream>() {
        let n = match sizes.get(&s.obj_id()) {
            Some(&n) => n,
            None => *sizes.entry(s.obj_id()).or_insert(stream_size(&s)?),
        };
        // And a space between two.
        total = total.saturating_add(n + 1);
        if total > MAX_STREAM {
            return None;
        }
    }
    Some(total)
}

/// Operations one sample of a shading's function takes at most: the
/// longest PostScript function (type 4) of `objects`, and a few more.
pub fn function_ops<'a>(objects: impl IntoIterator<Item = Object<'a>>) -> u64 {
    let mut most = 0;
    for o in objects {
        if let Object::Stream(s) = o
            && s.dict().get::<u8>(FUNCTION_TYPE) == Some(4)
            && let Ok(code) = s.decoded()
        {
            most = most.max(tokens(&code));
        }
    }
    most + 16
}

/// Words and braces of PostScript `code`.
fn tokens(code: &[u8]) -> u64 {
    let (mut n, mut word) = (0, false);
    for &b in code {
        match b {
            b'{' | b'}' => {
                n += 1;
                word = false;
            }
            b if b.is_ascii_whitespace() => word = false,
            _ => {
                n += u64::from(!word);
                word = true;
            }
        }
    }
    n
}

/// Bytes `s` decodes to (images: as stored, their decoders bound them).
fn stream_size(s: &Stream) -> Option<u64> {
    let raw = s.raw_data();
    let mut data: std::borrow::Cow<[u8]> = std::borrow::Cow::Borrowed(&raw);
    let filters = s.filters();
    for (i, f) in filters.iter().enumerate() {
        let last = filters[i + 1..]
            .iter()
            .all(|f| !matches!(f, Filter::FlateDecode | Filter::LzwDecode | Filter::RunLengthDecode));
        match f {
            Filter::AsciiHexDecode => data = ascii_hex(&data).into(),
            Filter::Ascii85Decode => data = ascii85(&data).into(),
            Filter::FlateDecode | Filter::LzwDecode | Filter::RunLengthDecode if last => {
                let n = match f {
                    Filter::FlateDecode => flate(&data, None).0,
                    Filter::LzwDecode => lzw(&data, true).max(lzw(&data, false)),
                    _ => run_length(&data),
                };
                return (n <= MAX_STREAM).then_some(n);
            }
            // Decompressed twice: the first decoded, within the limit.
            Filter::FlateDecode => {
                let (n, out) = flate(&data, Some(MAX_STREAM));
                if n > MAX_STREAM {
                    return None;
                }
                data = out.into();
            }
            // Rare after another: counted as their most.
            Filter::LzwDecode | Filter::RunLengthDecode => {
                let n = (data.len() as u64).saturating_mul(4096);
                return (n <= MAX_STREAM).then_some(n);
            }
            Filter::Crypt => {}
            // An image: its decoder checks its size.
            _ => break,
        }
    }
    Some(data.len() as u64)
}

fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = (data.iter())
        .take_while(|&&b| b != b'>')
        .filter_map(|&b| (b as char).to_digit(16).map(|d| d as u8))
        .collect();
    digits.chunks(2).map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0)).collect()
}

fn ascii85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 5 * 4 + 4);
    let (mut group, mut n) = (0u64, 0);
    for &b in data {
        match b {
            b'~' => break,
            b'z' if n == 0 => out.extend([0; 4]),
            b'!'..=b'u' => {
                group = group * 85 + u64::from(b - b'!');
                n += 1;
                if n == 5 {
                    out.extend((group as u32).to_be_bytes());
                    (group, n) = (0, 0);
                }
            }
            _ => {}
        }
    }
    if n > 1 {
        for _ in n..5 {
            group = group * 85 + 84;
        }
        out.extend(&(group as u32).to_be_bytes()[..n - 1]);
    }
    out
}

/// Bytes Flate `data` inflates to (a zlib header or not, a damaged end
/// counted as far as it goes), and what it inflates to if `keep` (at most
/// that many bytes).
fn flate(data: &[u8], keep: Option<u64>) -> (u64, Vec<u8>) {
    let zlib = matches!(data, [cmf, flg, ..]
        if cmf & 0x0f == 8 && (u16::from(*cmf) << 8 | u16::from(*flg)) % 31 == 0 && flg & 0x20 == 0);
    let body = if zlib { &data[2..] } else { data };
    let mut decoder = flate2::read::DeflateDecoder::new(body);
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 << 10];
    let mut n = 0u64;
    loop {
        match decoder.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(k) => {
                n += k as u64;
                if let Some(most) = keep {
                    if n > most {
                        break;
                    }
                    out.extend_from_slice(&buf[..k]);
                } else if n > MAX_STREAM {
                    break;
                }
            }
        }
    }
    (n, out)
}

/// Bytes LZW `data` decodes to (`early`: the code length changes one code
/// early, the default).
fn lzw(data: &[u8], early: bool) -> u64 {
    const CLEAR: usize = 256;
    const END: usize = 257;
    const MAX_ENTRIES: usize = 4096;
    // Lengths of the table's entries.
    let mut lengths: Vec<u64> = vec![1; 258];
    let width = |len: usize| {
        let adjusted = len + usize::from(early);
        match adjusted {
            a if a >= 2048 => 12,
            a if a >= 1024 => 11,
            a if a >= 512 => 10,
            _ => 9,
        }
    };
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut bytes = data.iter();
    let mut prev: Option<usize> = None;
    let mut n = 0u64;
    loop {
        let w = width(lengths.len());
        while bits < w {
            let Some(&b) = bytes.next() else { return n };
            acc = acc << 8 | u32::from(b);
            bits += 8;
        }
        let code = ((acc >> (bits - w)) & ((1 << w) - 1)) as usize;
        bits -= w;
        match code {
            CLEAR => {
                lengths.truncate(258);
                prev = None;
            }
            END => return n,
            c if c < lengths.len() => {
                n += lengths[c];
                if let Some(p) = prev
                    && lengths.len() < MAX_ENTRIES
                {
                    lengths.push(lengths[p] + 1);
                }
                prev = Some(c);
            }
            c if c == lengths.len() && prev.is_some() && lengths.len() < MAX_ENTRIES => {
                let len = lengths[prev.unwrap_or(0)] + 1;
                lengths.push(len);
                n += len;
                prev = Some(c);
            }
            _ => return n,
        }
        if n > MAX_STREAM {
            return n;
        }
    }
}

/// Bytes run-length `data` decodes to.
fn run_length(data: &[u8]) -> u64 {
    let (mut i, mut n) = (0, 0u64);
    while let Some(&len) = data.get(i) {
        match len {
            128 => break,
            0..=127 => {
                n += u64::from(len) + 1;
                i += usize::from(len) + 2;
            }
            _ => {
                n += 257 - u64::from(len);
                i += 2;
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_sizes_are_counted_without_decoding() {
        use std::io::Write;
        let text = b"BT /F1 12 Tf (Hello) Tj ET ".repeat(1000);
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&text).unwrap();
        let z = z.finish().unwrap();
        assert_eq!(flate(&z, None).0, text.len() as u64);
        assert_eq!(flate(&z[2..], None).0, text.len() as u64, "raw deflate");
        let (n, kept) = flate(&z, Some(1000));
        assert!(n > 1000 && kept.len() <= 1000);
        // ABABAB… in LZW (9-bit codes): 256 clear, 65 'A', 66 'B', 258 'AB',
        // 260 'ABA'? Here: A B AB BA → 1 + 1 + 2 + 2.
        let codes = [256u32, 65, 66, 258, 259, 257];
        let mut bits = 0u64;
        let mut len = 0;
        for c in codes {
            bits = bits << 9 | u64::from(c);
            len += 9;
        }
        let bytes: Vec<u8> = {
            let pad = (8 - len % 8) % 8;
            let v = bits << pad;
            let total = (len + pad) / 8;
            (0..total).rev().map(|i| (v >> (i * 8)) as u8).collect()
        };
        assert_eq!(lzw(&bytes, true), 6);
        assert_eq!(run_length(&[2, b'a', b'b', b'c', 253, b'x', 128]), 7);
        assert_eq!(ascii_hex(b"48 65 6c6c 6F>"), b"Hello");
        assert_eq!(ascii85(b"87cURDZ~>"), b"Hello");
        assert_eq!(tokens(b"{ 1 pop dup{0}if }"), 9);
    }
}
