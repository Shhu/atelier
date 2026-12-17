//! Type on a path in the manifest: the path (text coordinates), the span
//! the text lies in, flip, effect and alignment.

use serde::{Deserialize, Serialize};

use super::vectors::{PathEntry, path_entry, path_of};
use crate::text::on_path::{PathAlign, PathEffect, TextPath};
use crate::vector::Path;

#[derive(Serialize, Deserialize)]
pub(super) struct TextPathEntry {
    path: PathEntry,
    start: f32,
    end: f32,
    #[serde(default)]
    flip: bool,
    #[serde(default)]
    effect: EffectEntry,
    #[serde(default)]
    align: AlignEntry,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum EffectEntry {
    #[default]
    Rainbow,
    Skew,
    Ribbon,
    StairStep,
    Gravity,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum AlignEntry {
    #[default]
    Baseline,
    Ascender,
    Descender,
    Center,
}

const EFFECTS: [(PathEffect, EffectEntry); 5] = [
    (PathEffect::Rainbow, EffectEntry::Rainbow),
    (PathEffect::Skew, EffectEntry::Skew),
    (PathEffect::Ribbon, EffectEntry::Ribbon),
    (PathEffect::StairStep, EffectEntry::StairStep),
    (PathEffect::Gravity, EffectEntry::Gravity),
];

const ALIGNS: [(PathAlign, AlignEntry); 4] = [
    (PathAlign::Baseline, AlignEntry::Baseline),
    (PathAlign::Ascender, AlignEntry::Ascender),
    (PathAlign::Descender, AlignEntry::Descender),
    (PathAlign::Center, AlignEntry::Center),
];

pub(super) fn entry(t: &TextPath) -> TextPathEntry {
    TextPathEntry {
        path: path_entry(&Path {
            subpaths: vec![t.path.clone()],
        }),
        start: t.start,
        end: t.end,
        flip: t.flip,
        effect: EFFECTS
            .iter()
            .find(|(e, _)| *e == t.effect)
            .map_or(EffectEntry::Rainbow, |(_, x)| *x),
        align: ALIGNS
            .iter()
            .find(|(a, _)| *a == t.align)
            .map_or(AlignEntry::Baseline, |(_, x)| *x),
    }
}

/// `None` without a component.
pub(super) fn text_path(e: &TextPathEntry) -> Option<TextPath> {
    let sub = path_of(&e.path).subpaths.into_iter().next()?;
    let mut t = TextPath {
        start: e.start,
        end: e.end,
        flip: e.flip,
        effect: EFFECTS
            .iter()
            .find(|(_, x)| *x as u8 == e.effect as u8)
            .map_or(PathEffect::Rainbow, |(p, _)| *p),
        align: ALIGNS
            .iter()
            .find(|(_, x)| *x as u8 == e.align as u8)
            .map_or(PathAlign::Baseline, |(p, _)| *p),
        ..TextPath::new(sub)
    };
    t.sanitize();
    Some(t)
}
