//! The fonts of the text in SVG files: chosen among the system's (looked
//! for once, for the type layers as well) and Inter (the copy the
//! program holds), as `usvg`'s own font database resolver does
//! (Apache-2.0 OR MIT).

use std::sync::Arc;

use cosmic_text::fontdb::{self, Database, Family, ID, Query};
use usvg::{Font, FontData, FontFamily, FontKey, FontResolver, FontStretch, FontStyle};

/// The resolver shared by every file read.
pub(super) fn resolver() -> &'static Resolver {
    static RESOLVER: Resolver = Resolver;
    &RESOLVER
}

/// Fonts loaded when text first needs one.
pub(super) struct Resolver;

/// The database and the keys of its faces.
struct State {
    db: Arc<Database>,
    ids: Vec<ID>,
}

fn state() -> &'static State {
    static STATE: std::sync::OnceLock<State> = std::sync::OnceLock::new();
    STATE.get_or_init(|| {
        let mut db = crate::text::system_fonts().clone();
        db.load_font_source(crate::text::inter_source());
        let ids = db.faces().map(|f| f.id).collect();
        State {
            db: Arc::new(db),
            ids,
        }
    })
}

impl State {
    fn key(&self, id: ID) -> Option<FontKey> {
        let i = self.ids.iter().position(|x| *x == id)?;
        Some(FontKey(i as u64))
    }

    fn id(&self, key: FontKey) -> Option<ID> {
        self.ids.get(usize::try_from(key.0).ok()?).copied()
    }
}

fn stretch(s: FontStretch) -> fontdb::Stretch {
    use fontdb::Stretch as S;
    match s {
        FontStretch::UltraCondensed => S::UltraCondensed,
        FontStretch::ExtraCondensed => S::ExtraCondensed,
        FontStretch::Condensed => S::Condensed,
        FontStretch::SemiCondensed => S::SemiCondensed,
        FontStretch::Normal => S::Normal,
        FontStretch::SemiExpanded => S::SemiExpanded,
        FontStretch::Expanded => S::Expanded,
        FontStretch::ExtraExpanded => S::ExtraExpanded,
        FontStretch::UltraExpanded => S::UltraExpanded,
    }
}

fn style(s: FontStyle) -> fontdb::Style {
    match s {
        FontStyle::Normal => fontdb::Style::Normal,
        FontStyle::Italic => fontdb::Style::Italic,
        FontStyle::Oblique => fontdb::Style::Oblique,
    }
}

impl FontResolver for Resolver {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        let state = state();
        let mut families: Vec<Family> = font
            .families()
            .iter()
            .map(|f| match f {
                FontFamily::Serif => Family::Serif,
                FontFamily::SansSerif => Family::SansSerif,
                FontFamily::Cursive => Family::Cursive,
                FontFamily::Fantasy => Family::Fantasy,
                FontFamily::Monospace => Family::Monospace,
                FontFamily::Named(s) => Family::Name(s),
            })
            .collect();
        // Then the default fonts, the one shipped last (always there).
        families.extend([Family::SansSerif, Family::Serif, Family::Name("Inter")]);
        let query = Query {
            families: &families,
            weight: fontdb::Weight(font.weight()),
            stretch: stretch(font.stretch()),
            style: style(font.style()),
        };
        state.db.query(&query).and_then(|id| state.key(id))
    }

    fn select_fallback(&self, c: char, _: &Font, used: &[FontKey]) -> Option<FontKey> {
        let state = state();
        let base = state.db.face(state.id(*used.first()?)?)?;
        state.db.faces().enumerate().find_map(|(i, face)| {
            let key = FontKey(i as u64);
            let unlike = base.style != face.style
                && base.weight != face.weight
                && base.stretch != face.stretch;
            (!used.contains(&key) && !unlike && has_char(&state.db, face.id, c)).then_some(key)
        })
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        let state = state();
        let id = state.id(key)?;
        state
            .db
            .with_face_data(id, |data, index| FontData::new(data.to_vec(), index))
    }
}

fn has_char(db: &Database, id: ID, c: char) -> bool {
    db.with_face_data(id, |data, index| {
        let font = skrifa::FontRef::from_index(data, index).ok()?;
        skrifa::MetadataProvider::charmap(&font).map(c)
    })
    .flatten()
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The system's fonts are looked for once, for the type layers and
    /// SVG text alike, and Inter is the program's one copy.
    #[test]
    fn fonts_are_shared() {
        let state = state();
        let system = crate::text::system_fonts();
        assert!(state.db.len() > system.len());
        let inter: Vec<_> = (state.db.faces())
            .filter_map(|f| match &f.source {
                fontdb::Source::Binary(data) => Some((**data).as_ref().as_ptr()),
                _ => None,
            })
            .collect();
        assert!(!inter.is_empty());
        assert!(inter.iter().all(|&p| p == crate::text::INTER.as_ptr()));
    }
}
