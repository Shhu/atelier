//! What reading a manifest may take in memory. Its parsed form can be
//! far larger than its bytes: a layer written as a JSON array of a few
//! values becomes a structure of kilobytes, and a value inside a tagged
//! enum is buffered first. So the values a manifest holds are counted
//! before it is parsed (nothing kept), every value charged as much as
//! any but the largest structures take; those (layers, text runs and
//! paragraphs, smart filters) are charged one by one as they are parsed,
//! and the layers are counted.

use std::cell::Cell;
use std::marker::PhantomData;

use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;

use crate::document::file_io::Budget;
use crate::document::FileError;

/// Layers a document holds at most (as many as a Photoshop file can).
pub(super) const MAX_LAYERS: usize = 32_767;

/// Most memory a JSON value takes once parsed (its node while it is
/// buffered, twice for the growth of the list holding it), but for the
/// structures charged one by one ([`bounded`]).
const VALUE_BYTES: u64 = 64;

thread_local! {
    /// While a manifest is parsed: what its structures charged one by one
    /// may still take, in bytes (`None`: not reading a file).
    static LEFT: Cell<Option<u64>> = const { Cell::new(None) };
    /// They took more (or there were too many layers): why the parse stopped.
    static SHORT: Cell<Option<Short>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
enum Short {
    Memory,
    Layers,
}

/// The values of a JSON document (each scalar, key, array and object),
/// counted without keeping any.
struct Values(u64);

impl<'de> Deserialize<'de> for Values {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Count)
    }
}

struct Count;

impl<'de> Visitor<'de> for Count {
    type Value = Values;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> Result<Values, E> {
        Ok(Values(1))
    }
    fn visit_i64<E>(self, _: i64) -> Result<Values, E> {
        Ok(Values(1))
    }
    fn visit_u64<E>(self, _: u64) -> Result<Values, E> {
        Ok(Values(1))
    }
    fn visit_f64<E>(self, _: f64) -> Result<Values, E> {
        Ok(Values(1))
    }
    fn visit_str<E>(self, _: &str) -> Result<Values, E> {
        Ok(Values(1))
    }
    fn visit_unit<E>(self) -> Result<Values, E> {
        Ok(Values(1))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Values, A::Error> {
        let mut n = 1u64;
        while let Some(Values(k)) = seq.next_element()? {
            n = n.saturating_add(k);
        }
        Ok(Values(n))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Values, A::Error> {
        let mut n = 1u64;
        while let Some(Values(k)) = map.next_key()? {
            let Values(v) = map.next_value()?;
            n = n.saturating_add(k).saturating_add(v);
        }
        Ok(Values(n))
    }
}

/// Parses the manifest `data`, its memory taken from `budget` (`T`: the
/// manifest); `None` when it isn't JSON of that shape.
pub(super) fn parse<T: for<'de> Deserialize<'de>>(
    data: &[u8],
    budget: &mut Budget,
) -> Result<Option<T>, FileError> {
    let Ok(Values(values)) = serde_json::from_slice::<Values>(data) else {
        return Ok(None);
    };
    // Its strings' bytes, and each value.
    let len = data.len() as u64;
    budget.take_bytes(len.saturating_add(values.saturating_mul(VALUE_BYTES)))?;
    let allowed = budget.left();
    let outer = (LEFT.replace(Some(allowed)), SHORT.replace(None));
    let parsed = serde_json::from_slice::<T>(data);
    let left = LEFT.get().unwrap_or(0);
    let short = SHORT.get();
    LEFT.set(outer.0);
    SHORT.set(outer.1);
    match (parsed, short) {
        (Ok(m), _) => {
            budget.take_bytes(allowed - left)?;
            Ok(Some(m))
        }
        // Refused as the budget refuses what it can't give.
        (Err(_), Some(Short::Memory)) => Err(budget
            .take_bytes(u64::MAX)
            .err()
            .unwrap_or(FileError::Damaged)),
        (Err(_), Some(Short::Layers)) => Err(FileError::Damaged),
        (Err(_), None) => Ok(None),
    }
}

/// A list of the manifest whose elements are charged one by one (see
/// the module).
pub(super) fn bounded<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    d.deserialize_seq(List(usize::MAX, PhantomData))
}

/// The layers: [`bounded`], [`MAX_LAYERS`] at most.
pub(super) fn bounded_layers<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    d.deserialize_seq(List(MAX_LAYERS, PhantomData))
}

struct List<T>(usize, PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for List<T> {
    type Value = Vec<T>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
        // Each element, and as much again as the list may grow by.
        let each = 2 * std::mem::size_of::<T>() as u64;
        let mut out = Vec::new();
        loop {
            let fits = LEFT.with(|l| match l.get() {
                None => true,
                Some(left) => left.checked_sub(each).map(|r| l.set(Some(r))).is_some(),
            });
            if !fits {
                SHORT.set(Some(Short::Memory));
                return Err(de::Error::custom("out of memory"));
            }
            let Some(v) = seq.next_element()? else {
                LEFT.with(|l| l.set(l.get().map(|left| left + each)));
                return Ok(out);
            };
            if out.len() == self.0 {
                SHORT.set(Some(Short::Layers));
                return Err(de::Error::custom("too many layers"));
            }
            out.push(v);
        }
    }
}
