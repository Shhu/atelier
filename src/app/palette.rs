//! Command palette (Ctrl+K): searches the tools and every menu command.

use std::collections::HashSet;
use std::ops::Range;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align2, FontId};

use super::keys;
use super::*;
use crate::i18n::t;

pub(super) const SHORTCUT_PALETTE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::K);

/// Results shown per group while typing (a line says how many more).
const MAX_TOOLS: usize = 4;
const MAX_COMMANDS: usize = 12;
const WIDTH: f32 = 640.0;
const ROW_HEIGHT: f32 = 38.0;

/// Palette state: closed, or open with its query and highlighted row.
#[derive(Default)]
pub(super) struct Palette {
    open: bool,
    pub(super) query: String,
    /// Highlighted result, counted across the groups.
    active: usize,
    /// The highlight moved with the keyboard: scroll it into view.
    scroll: bool,
    /// The query changed: the highlight goes to the first available result.
    fresh: bool,
}

impl Palette {
    pub(super) fn open(&mut self) {
        *self = Self {
            open: true,
            ..Self::default()
        };
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }
}

/// A result: a tool or a menu command.
struct Entry {
    label: String,
    /// Where it lives: "Image › Adjustments", "Tool".
    path: String,
    shortcut: Option<String>,
    enabled: bool,
    /// An option's state (View › Rulers, Window › History…).
    checked: Option<bool>,
    action: Action,
    /// How it matches the query (see [`ranked`]); 0 before typing.
    level: u32,
}

/// A group of results: its title, the results shown, how many more match.
type Group = (String, Vec<Entry>, usize);

impl AtelierApp {
    /// Draws the open palette and runs the chosen entry.
    pub(super) fn palette_window(&mut self, ctx: &egui::Context) {
        if !self.palette.open {
            return;
        }
        let query = self.palette.query.trim().to_owned();
        let groups = self.palette_groups(ctx, &query);
        let count = groups
            .iter()
            .map(|(_, entries, _)| entries.len())
            .sum::<usize>();

        // Keys first, so the search field doesn't see them.
        let (down, up, enter, escape) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape) | i.consume_shortcut(&SHORTCUT_PALETTE),
            )
        });
        let p = &mut self.palette;
        if std::mem::take(&mut p.fresh) {
            p.active = first_highlight(&groups);
        }
        if down {
            p.active += 1;
        }
        if up {
            p.active = p.active.saturating_sub(1);
        }
        p.active = p.active.min(count.saturating_sub(1));
        p.scroll |= down || up;
        let mut run = None;
        let active = groups
            .iter()
            .flat_map(|(_, entries, _)| entries)
            .nth(p.active);
        if enter {
            run = active.filter(|e| e.enabled).map(|e| e.action);
        }
        // A greyed result says why, instead of the keys' hints.
        let why = active
            .filter(|e| !e.enabled)
            .map(|e| self.why_unavailable(e.action));

        let id = egui::Id::new("command_palette");
        let width = WIDTH.min(ctx.content_rect().width() - 32.0);
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 92.0)))
            .backdrop_color(Color32::from_rgba_unmultiplied(6, 7, 8, 140))
            .frame(
                egui::Frame::new()
                    .fill(ui_kit::color::BG2)
                    .stroke(UiStroke::new(1.0, ui_kit::color::WINDOW_LINE))
                    .corner_radius(14)
                    .shadow(egui::Shadow {
                        offset: [0, 30],
                        blur: 80,
                        spread: 0,
                        color: Color32::from_black_alpha(153),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                self.palette_search(ui);
                let clicked = self.palette_results(ui, &groups, &query);
                palette_footer(ui, why.as_deref());
                clicked
            });
        run = run.or(modal.inner);
        if escape || run.is_some() || modal.should_close() {
            self.palette.open = false;
        }
        if let Some(action) = run {
            self.run(action);
        }
    }

    /// Tools and commands matching `query`, by group, the available ones
    /// and the best matches first; suggestions when empty.
    fn palette_groups(&self, ctx: &egui::Context, query: &str) -> Vec<Group> {
        let mut commands = Vec::new();
        for (title, entries) in self.menus() {
            flatten(ctx, &entries, &title, &mut commands);
        }
        commands.extend(self.palette_only());
        // The language in use first among equal matches ("langue"): Enter
        // keeps it.
        commands.sort_by_key(|e| matches!(e.action, Action::SetLanguage(l) if l != i18n::lang()));
        let tools = Tool::ALL.into_iter().map(|tool| Entry {
            label: tool.name(),
            path: t!("palette-tool"),
            shortcut: tool.shortcut().map(|k| k.name().to_owned()),
            enabled: true,
            checked: None,
            action: Action::Tool(tool),
            level: 0,
        });
        if query.is_empty() {
            // With no image: what starts one (tools included: Crop).
            let no_doc = self.doc.is_none();
            let mut suggested: Vec<Entry> = commands
                .into_iter()
                .chain(tools.filter(|_| !no_doc))
                .filter(|e| e.enabled && suggested(e.action, no_doc))
                .collect();
            // New, Open and Paste above the recent files.
            suggested.sort_by_key(|e| {
                matches!(
                    e.action,
                    Action::Workspace(workspace::Command::OpenRecent(_))
                )
            });
            return vec![(t!("palette-suggested"), suggested, 0)];
        }
        let tools: Vec<Entry> = tools.collect();
        let vocabulary = vocabulary(tools.iter().chain(&commands));
        let tools = ranked(tools, query, MAX_TOOLS, &vocabulary);
        let commands = ranked(commands, query, MAX_COMMANDS, &vocabulary);
        // The group with the better match first (Enter runs it).
        let commands_first = commands.2 > tools.2;
        let mut groups = vec![
            (t!("palette-tools"), tools.0, tools.1),
            (t!("palette-commands"), commands.0, commands.1),
        ];
        if commands_first {
            groups.reverse();
        }
        groups
            .into_iter()
            .filter(|(_, entries, _)| !entries.is_empty())
            .collect()
    }

    /// Entries only the palette lists: Layer Mask, which adds one (the
    /// Layers panel's button), the other half of Hide / Show Layers, greyed, so that
    /// "show layers" doesn't land on Hide Layers, and Stamp Visible (a
    /// shortcut only).
    fn palette_only(&self) -> Vec<Entry> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let path = t!("menu-layer");
        let entry = |label, enabled, action| Entry {
            label,
            path: path.clone(),
            shortcut: None,
            enabled,
            checked: None,
            action,
            level: 0,
        };
        let mask = if self.selection.is_some() {
            NewMask::RevealSelection
        } else {
            NewMask::RevealAll
        };
        let other = if self.selection_hidden() {
            t!("ui5-menu-hide-layers")
        } else {
            t!("ui5-menu-show-layers")
        };
        vec![
            entry(
                t!("core-menu-layer-mask"),
                doc.active_layer().mask.is_none(),
                Action::AddMask(mask),
            ),
            entry(other, false, Action::ToggleVisibility),
            // Out of the Layer menu, its shortcut still listed.
            Entry {
                shortcut: Some(keys::shortcut(&self.ctx, &super::SHORTCUT_STAMP_VISIBLE)),
                ..entry(t!("input6-menu-stamp-visible"), true, Action::StampVisible)
            },
        ]
    }

    /// Why a greyed command can't run now, in a few words.
    pub(super) fn why_unavailable(&self, action: Action) -> String {
        unavailable_reason(&self.greyed_facts(), action)
    }

    /// Search field row: icon, query (focused), Esc.
    fn palette_search(&mut self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            UiStroke::new(1.0, ui_kit::color::LINE),
        );
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(16.0, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 12.0;
        row.label(
            egui::RichText::new(icon::MAGNIFYING_GLASS)
                .size(18.0)
                .color(ui_kit::color::LABEL),
        );
        row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui_kit::kbd(ui, &keys::key(Key::Escape));
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.palette.query)
                    .id(egui::Id::new("command_palette_query"))
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .font(egui::FontId::proportional(15.0))
                    .text_color(ui_kit::color::TEXT)
                    .hint_text(
                        egui::RichText::new(t!("palette-placeholder")).color(ui_kit::color::LABEL),
                    )
                    .desired_width(ui.available_width()),
            );
            if edit.changed() {
                // The results were built before the field: show the new ones.
                self.palette.active = 0;
                self.palette.fresh = true;
                ui.ctx().request_repaint();
            }
            // The field keeps the keyboard while the palette is open.
            edit.request_focus();
        });
    }

    /// Result groups (scrolling past 400 px); returns the clicked action.
    fn palette_results(
        &mut self,
        ui: &mut egui::Ui,
        groups: &[Group],
        query: &str,
    ) -> Option<Action> {
        let mut clicked = None;
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 6,
                right: 6,
                top: 4,
                bottom: 8,
            })
            .show(ui, |ui| {
                if groups.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new(t!("palette-no-match", query = query))
                                .color(ui_kit::color::LABEL),
                        );
                    });
                    ui.add_space(24.0);
                    return;
                }
                egui::ScrollArea::vertical()
                    .max_height(400.0 - 12.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
                        let mut index = 0;
                        for (title, entries, more) in groups {
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.add_space(10.0);
                                ui_kit::section(ui, title);
                            });
                            ui.add_space(4.0);
                            for entry in entries {
                                let active = index == self.palette.active;
                                let mut response = palette_row(ui, entry, query, active);
                                if !entry.enabled {
                                    response =
                                        response.on_hover_text(self.why_unavailable(entry.action));
                                }
                                if response.hovered() && moved {
                                    self.palette.active = index;
                                }
                                if active && self.palette.scroll {
                                    response.scroll_to_me(None);
                                }
                                if response.clicked() && entry.enabled {
                                    clicked = Some(entry.action);
                                }
                                index += 1;
                            }
                            if *more > 0 {
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(10.0);
                                    ui.label(
                                        egui::RichText::new(t!("ui3-palette-more", count = *more))
                                            .size(12.0)
                                            .color(ui_kit::color::LABEL),
                                    );
                                });
                            }
                        }
                    });
            });
        self.palette.scroll = false;
        clicked
    }
}

/// The row highlighted after typing: the best match, or the first
/// available row matching as well (a label holding the query, its menu
/// path, its keywords…) below a greyed one, which stays in sight above.
/// Otherwise the greyed best match: the footer says why, Enter does
/// nothing (a looser match is not what was asked for).
fn first_highlight(groups: &[Group]) -> usize {
    let mut all = groups.iter().flat_map(|(_, entries, _)| entries);
    let Some(best) = all.next() else { return 0 };
    if best.enabled {
        return 0;
    }
    all.position(|e| e.enabled && e.level == best.level)
        .map_or(0, |i| i + 1)
}

/// Menu commands, submenus flattened ("Image › Adjustments").
fn flatten(ctx: &egui::Context, entries: &[MenuEntry], path: &str, out: &mut Vec<Entry>) {
    for entry in entries {
        match entry {
            MenuEntry::Separator => {}
            MenuEntry::Submenu(label, sub) => flatten(ctx, sub, &format!("{path} › {label}"), out),
            MenuEntry::Item(label, enabled, shortcut, action) => out.push(Entry {
                label: label.clone(),
                path: path.to_owned(),
                shortcut: shortcut.map(|s| keys::shortcut(ctx, s)),
                enabled: *enabled,
                checked: None,
                action: *action,
                level: 0,
            }),
            MenuEntry::Check(label, enabled, checked, shortcut, action) => out.push(Entry {
                label: label.clone(),
                path: path.to_owned(),
                shortcut: shortcut.map(|s| keys::shortcut(ctx, s)),
                enabled: *enabled,
                checked: Some(*checked),
                action: *action,
                level: 0,
            }),
            MenuEntry::Choice(label, selected, action) => out.push(Entry {
                label: label.clone(),
                path: path.to_owned(),
                shortcut: None,
                enabled: true,
                checked: Some(*selected),
                action: *action,
                level: 0,
            }),
            MenuEntry::Unavailable(..) => {}
        }
    }
}

/// What the reason a command is greyed depends on, gathered once per menu
/// draw (the menus can't borrow the app while they run).
#[derive(Clone, Copy, Default)]
pub(super) struct Facts {
    /// Define Pattern can't run: in Quick Mask, or the selection isn't a
    /// plain rectangle.
    quick_mask_on: bool,
    shaped_selection: bool,
    doc: bool,
    selection: bool,
    last_selection: bool,
    layer_below: bool,
    mask: bool,
    pixels: bool,
    smart: bool,
    smart_pixels: bool,
    linked: bool,
    live: bool,
    group: bool,
    artboard: bool,
    artboards: bool,
    styled: bool,
    styleable: bool,
    guides: bool,
    saved_selections: bool,
    last_filter: bool,
    last_transform: bool,
    busy: bool,
    /// The selected layers are all hidden.
    hidden: bool,
    /// Selected shape layers that can change.
    shapes: usize,
    /// A path to edit (Layer › Path).
    path: bool,
    /// The active layer is a text on a path.
    path_text: bool,
    /// The active layer is a plain pixel layer (Image Trace).
    pixel_layer: bool,
}

impl AtelierApp {
    /// What `unavailable_reason` needs to know now.
    pub(super) fn greyed_facts(&self) -> Facts {
        let doc = self.doc.as_ref();
        let layer = doc.map(Document::active_layer);
        Facts {
            quick_mask_on: self.in_quick_mask(),
            shaped_selection: self
                .selection
                .as_ref()
                .is_some_and(|s| s.mask.is_some() || s.inverted),
            doc: doc.is_some(),
            selection: self.selection.is_some(),
            last_selection: self.last_selection.is_some(),
            layer_below: doc.is_some_and(|d| d.active > 0 || d.active_layer().is_group()),
            mask: layer.is_some_and(|l| l.mask.is_some()),
            pixels: layer.is_some_and(Layer::has_pixels),
            smart: layer.is_some_and(Layer::is_smart),
            smart_pixels: self.smart_filters_apply(),
            linked: layer
                .and_then(|l| l.smart.as_deref())
                .is_some_and(|s| s.link.is_some()),
            live: layer.is_some_and(Layer::is_live),
            group: layer.is_some_and(Layer::is_group),
            artboard: layer.is_some_and(|l| l.artboard.is_some()),
            artboards: doc.is_some_and(Document::has_artboards),
            styleable: layer.is_some_and(Layer::styleable),
            styled: layer.is_some_and(|l| l.effects.any()),
            guides: doc.is_some_and(|d| !d.guides.is_empty()),
            saved_selections: doc.is_some_and(|d| !d.channels.is_empty()),
            last_filter: self.has_last_filter(),
            last_transform: self.has_last_transform(),
            busy: self.subject_job.is_some(),
            hidden: self.selection_hidden(),
            shapes: self.shape_targets().len(),
            path: self.target_path().is_some(),
            path_text: self.active_path_text().is_some(),
            pixel_layer: layer.is_some_and(|l| matches!(l.kind, LayerKind::Pixels)),
        }
    }
}

impl AtelierApp {
    /// Every menu command and tool with its name, without "…" ("Image
    /// Size", "Brush"): what Diagnostics shows of what it measured.
    pub(super) fn command_names(&self, ctx: &egui::Context) -> Vec<(Action, String)> {
        let mut commands = Vec::new();
        for (title, entries) in self.menus() {
            flatten(ctx, &entries, &title, &mut commands);
        }
        let tools = Tool::ALL.into_iter().map(|t| (Action::Tool(t), t.name()));
        commands
            .into_iter()
            .map(|e| {
                let label = full_name(e.action).unwrap_or(e.label);
                (e.action, label.trim_end_matches('…').to_owned())
            })
            .chain(tools)
            .collect()
    }
}

/// The full name of a command that the Layer › New submenu shortens
/// ("Layer", "Group"), for the names of what was measured.
fn full_name(action: Action) -> Option<String> {
    match action {
        Action::NewLayer => Some(t!("menu-layer-new")),
        Action::NewGroup => Some(t!("core-menu-new-group")),
        Action::Artboard(artboard_tool::Command::New) => Some(t!("artboard-menu-new")),
        _ => None,
    }
}

/// Why a greyed command can't run, in a few words that say what to do.
pub(super) fn unavailable_reason(f: &Facts, action: Action) -> String {
    use select_menu::Command as Select;
    use smart_ui::Command as Smart;
    if matches!(action, Action::Workspace(workspace::Command::ClearRecent)) {
        return t!("ui4-why-no-recent");
    }
    if !f.doc {
        return t!("ui3-why-no-image");
    }
    let needs_selection = matches!(
        action,
        Action::ClearSelection
            | Action::ContentAwareFill
            | Action::Deselect
            | Action::InvertSelection
            | Action::CropToSelection
            | Action::PasteInto
            | Action::AddMask(NewMask::RevealSelection | NewMask::HideSelection)
            | Action::Select(
                Select::Modify(_)
                    | Select::Grow
                    | Select::Similar
                    | Select::Transform
                    | Select::Save
                    | Select::SelectAndMask
            )
    );
    let mask_action = matches!(
        action,
        Action::DeleteMask | Action::ApplyMask | Action::ToggleMaskEnabled | Action::ToggleMaskLink
    );
    let smart_action = matches!(
        action,
        Action::Smart(
            Smart::NewViaCopy
                | Smart::ResetTransform
                | Smart::EditContents
                | Smart::ExportContents
                | Smart::ReplaceContents
                | Smart::UpdateModified
                | Smart::EmbedLinked
        )
    );
    if matches!(action, Action::DefinePattern) && f.quick_mask_on {
        t!("pattern8-why-quick-mask")
    } else if matches!(action, Action::DefinePattern) && f.shaped_selection {
        t!("pattern8-why-rectangle")
    } else if matches!(action, Action::AddMask(_)) && f.mask {
        t!("ui4-why-has-mask")
    } else if needs_selection && !f.selection {
        t!("ui3-why-no-selection")
    } else if matches!(action, Action::Undo) {
        t!("ui3-why-nothing-to-undo")
    } else if matches!(action, Action::Redo) {
        t!("ui3-why-nothing-to-redo")
    } else if mask_action && !f.mask {
        t!("ui4-why-no-mask")
    } else if matches!(action, Action::ApplyMask) && !f.pixels {
        t!("ui4-why-no-pixels")
    } else if smart_action && !f.smart {
        t!("ui4-why-not-smart")
    } else if matches!(
        action,
        Action::Smart(Smart::UpdateModified | Smart::EmbedLinked)
    ) && !f.linked
    {
        t!("ui4-why-not-linked")
    } else if matches!(action, Action::Rasterize) && !f.live {
        t!("ui4-why-not-live")
    } else if matches!(action, Action::Fade) {
        t!("adjust9-why-no-fade")
    } else if matches!(action, Action::Adjust(_) | Action::AutoAdjust(_) | Action::Stroke)
        && f.smart_pixels
    {
        t!("ui4-why-smart-adjust")
    } else if matches!(action, Action::MergeDown) && !f.layer_below {
        t!("ui4-why-no-layer-below")
    } else if matches!(action, Action::Ungroup) && !f.group {
        t!("ui4-why-not-group")
    } else if matches!(action, Action::Artboard(artboard_tool::Command::Ungroup)) && !f.artboard {
        t!("ui4-why-not-artboard")
    } else if matches!(action, Action::Artboard(artboard_tool::Command::FromGroup)) {
        t!("ui4-why-not-top-group")
    } else if matches!(action, Action::Artboard(artboard_tool::Command::FromLayers)) && f.artboard {
        t!("ui4-why-in-artboard")
    } else if matches!(action, Action::Artboard(artboard_tool::Command::ToFiles)) && !f.artboards {
        t!("ui4-why-no-artboards")
    } else if matches!(action, Action::ClearLayerStyle) && !f.styled {
        t!("ui4-why-no-style")
    } else if matches!(action, Action::Lock(_)) {
        t!("layers8-why-lock")
    } else if matches!(action, Action::LayerStyle(_)) && !f.styleable {
        t!("ui4-why-no-pixels")
    } else if matches!(action, Action::View(rulers::Command::ClearGuides)) && !f.guides {
        t!("ui4-why-no-guides")
    } else if matches!(action, Action::Select(Select::Load)) && !f.saved_selections {
        t!("ui4-why-no-saved-selection")
    } else if matches!(action, Action::Reselect) && !f.last_selection {
        t!("ui4-why-no-last-selection")
    } else if matches!(action, Action::LastFilter) && !f.last_filter {
        t!("ui4-why-no-filter-yet")
    } else if matches!(action, Action::Transform(transform::Command::Again)) && !f.last_transform {
        t!("ui4-why-no-transform-yet")
    } else if matches!(action, Action::RemoveBackground | Action::SelectSubject) && f.busy {
        t!("ui4-why-busy")
    } else if matches!(action, Action::PathEdit(_)) && !f.path {
        t!("vector-status-no-path")
    } else if matches!(
        action,
        Action::VectorOps(vector_ops::Command::MakeBlend | vector_ops::Command::BlendOptions)
    ) && f.shapes < 2
    {
        t!("vop-status-two-shapes")
    } else if matches!(action, Action::VectorOps(_)) && f.shapes == 0 {
        t!("vop-status-no-shape")
    } else if matches!(action, Action::TypePath(_)) && !f.path_text {
        t!("trc-path-status-none")
    } else if matches!(action, Action::ImageTrace) && !f.pixel_layer {
        t!("trc-status-no-pixels")
    } else if matches!(action, Action::ToggleVisibility) {
        // The palette's other half of Hide / Show Layers.
        if f.hidden {
            t!("ui6-why-already-hidden")
        } else {
            t!("ui6-why-already-visible")
        }
    } else {
        t!("ui3-why-not-now")
    }
}

/// Commands proposed before typing: what starts an image when there is
/// none, otherwise a few frequent ones.
fn suggested(action: Action, no_doc: bool) -> bool {
    if no_doc {
        return matches!(
            action,
            Action::Open
                | Action::NewDocument
                | Action::Paste
                | Action::Workspace(workspace::Command::OpenRecent(_))
        );
    }
    matches!(
        action,
        Action::RemoveBackground
            | Action::SelectSubject
            | Action::Tool(Tool::Canvas)
            | Action::ImageSize
            | Action::Split
            | Action::Fit
    )
}

/// Other words a command is looked for by ("resize" for Image Size), in
/// the language of the interface.
fn keywords(action: Action) -> String {
    match action {
        Action::ImageSize => t!("ui3-palette-keywords-image-size"),
        Action::CanvasSize => t!("ui3-palette-keywords-canvas-size"),
        Action::RotateCanvas(_) | Action::RotateArbitrary => t!("ui3-palette-keywords-rotate"),
        Action::FlipCanvas(_) => t!("ui7-palette-keywords-flip"),
        Action::Tool(Tool::Canvas) => format!(
            "{} {}",
            t!("ui3-palette-keywords-crop"),
            t!("ui6-palette-keywords-straighten")
        ),
        Action::CropToSelection | Action::CropToContent => t!("ui3-palette-keywords-crop"),
        Action::NewDocument => t!("ui5-palette-keywords-new"),
        Action::ToggleVisibility => t!("ui5-palette-keywords-visibility"),
        Action::ToggleLock | Action::Lock(_) => t!("layers8-palette-keywords-lock"),
        Action::Tool(Tool::ObjectSelect) => t!("ui5-palette-keywords-object-select"),
        Action::Automate(actions_panel::Command::Panel) => t!("ui5-palette-keywords-actions"),
        Action::Undo => t!("ui5-palette-keywords-undo"),
        Action::SetLanguage(Lang::En) => t!("ui6-palette-keywords-english"),
        Action::SetLanguage(Lang::Fr) => t!("ui6-palette-keywords-french"),
        Action::Adjust(AdjustKind::HueSaturation) => t!("ui5-palette-keywords-desaturate"),
        Action::AutoAdjust(_) => t!("adjust8-keywords-auto"),
        Action::Fade => t!("adjust8-keywords-fade"),
        Action::Stroke => t!("adjust8-keywords-stroke"),
        Action::Adjust(AdjustKind::Exposure)
        | Action::NewAdjustmentLayer(AdjustKind::Exposure) => t!("adjust8-keywords-exposure"),
        Action::Adjust(AdjustKind::ChannelMixer)
        | Action::NewAdjustmentLayer(AdjustKind::ChannelMixer) => t!("adjust8-keywords-mixer"),
        Action::Adjust(AdjustKind::SelectiveColor)
        | Action::NewAdjustmentLayer(AdjustKind::SelectiveColor) => {
            t!("adjust8-keywords-selective")
        }
        Action::Transform(transform::Command::Mode(transform::Mode::Scale)) => {
            t!("ui5-palette-keywords-scale")
        }
        Action::Tool(Tool::Transform) => t!("ui3-palette-keywords-move"),
        Action::Tool(Tool::Text) => t!("ui3-palette-keywords-type"),
        Action::Adjust(AdjustKind::BlackWhite)
        | Action::NewAdjustmentLayer(AdjustKind::BlackWhite) => format!(
            "{} {}",
            t!("ui3-palette-keywords-black-white"),
            t!("ui5-palette-keywords-desaturate")
        ),
        Action::ExportAs => format!(
            "{} {}",
            t!("ui3-palette-keywords-export"),
            t!("ui5-palette-keywords-save-for-web")
        ),
        Action::Automate(actions_panel::Command::QuickExport) => {
            t!("ui4-palette-keywords-quick-export")
        }
        Action::Save | Action::SaveAs => t!("ui3-palette-keywords-save"),
        Action::Import | Action::Smart(smart_ui::Command::PlaceLinked) => {
            t!("ui4-palette-keywords-place")
        }
        Action::Quit => t!("ui4-palette-keywords-quit"),
        Action::Select(select_menu::Command::QuickMask) => t!("ui4-palette-keywords-quick-mask"),
        Action::Tool(Tool::RedEye) => t!("ui4-palette-keywords-red-eye"),
        Action::RemoveBackground => t!("ui3-palette-keywords-cut-out"),
        Action::SelectSubject => format!(
            "{} {}",
            t!("ui6-palette-keywords-subject"),
            t!("ui3-palette-keywords-cut-out")
        ),
        Action::InvertSelection | Action::Adjust(AdjustKind::Invert) => {
            t!("ui6-palette-keywords-invert")
        }
        Action::LayerStyle(None) => t!("ui6-palette-keywords-blending"),
        Action::DefinePattern | Action::NewPatternFill => t!("pattern8-palette-keywords"),
        Action::Adjust(AdjustKind::Levels | AdjustKind::Curves) => {
            t!("ui6-palette-keywords-exposure")
        }
        Action::Workspace(workspace::Command::TogglePanels) => {
            t!("ui6-palette-keywords-full-screen")
        }
        Action::Tool(Tool::Brush) => t!("ui6-palette-keywords-brush"),
        Action::Tool(Tool::RotateView) => t!("view8-palette-keywords-rotate-view"),
        Action::View(rulers::Command::FlipHorizontal) => t!("view8-palette-keywords-flip"),
        Action::Tool(Tool::Eyedropper) => t!("ui6-palette-keywords-eyedropper"),
        Action::Tool(Tool::ColorSampler) => t!("panels8-keywords-sampler"),
        Action::Tool(Tool::Ruler) => t!("panels8-keywords-ruler"),
        Action::Workspace(workspace::Command::Info) => t!("panels8-keywords-info"),
        Action::Workspace(workspace::Command::Histogram) => t!("panels8-keywords-histogram"),
        Action::Workspace(workspace::Command::Navigator) => t!("panels8-keywords-navigator"),
        Action::Workspace(workspace::Command::ScreenMode(_)) => t!("panels8-keywords-screen-mode"),
        Action::Workspace(workspace::Command::Shortcuts) => t!("ui3-palette-keywords-shortcuts"),
        Action::Workspace(workspace::Command::About) => t!("ui3-palette-keywords-about"),
        Action::Workspace(workspace::Command::Diagnostics) => t!("diag-palette-keywords"),
        Action::Workspace(workspace::Command::OpenRecent(_)) => t!("ui3-palette-keywords-recent"),
        Action::Filter(kind) => filters_ui::keywords(kind),
        Action::ImageTrace => t!("trc-palette-keywords"),
        _ => String::new(),
    }
}

/// The entries matching `query`, the best matches first, at most `max`;
/// how many more match; the best score. Within a level of match (a label
/// that starts with the query, one holding its words, its menu path, its
/// keywords…), the available ones come first, then the finer score, then
/// the shallower in the menus.
/// How an entry ranks: its level, whether it is available, its score, its
/// depth in the menus (shallower first).
type Rank = (
    u32,
    bool,
    bool,
    bool,
    std::cmp::Reverse<usize>,
    u32,
    std::cmp::Reverse<usize>,
    bool,
);

fn ranked(
    entries: Vec<Entry>,
    query: &str,
    max: usize,
    vocabulary: &HashSet<String>,
) -> (Vec<Entry>, usize, u32) {
    let mut scored: Vec<(Rank, Entry)> = entries
        .into_iter()
        .filter_map(|e| {
            let score = score_in(&e.label, &e.path, &keywords(e.action), query, vocabulary)?;
            let depth = e.path.matches('›').count();
            // Clear Recent File List can't be undone: never ahead of
            // anything (the files themselves for "recent").
            let level = match e.action {
                // On the selected anchors only: never ahead of an image
                // command either ("inverser": Invert, not Reverse Path
                // Direction).
                Action::Workspace(workspace::Command::ClearRecent) | Action::PathEdit(_) => 0,
                // One click on the whole layer, or only the view: never
                // ahead of the command with its settings ("contrast") or
                // the one that changes the image ("flip").
                Action::AutoAdjust(_) | Action::View(rulers::Command::FlipHorizontal) => (score / 20).min(4),
                _ => score / 20,
            };
            // A recent file's name matches by chance: commands first.
            let command = !matches!(
                e.action,
                Action::Workspace(workspace::Command::OpenRecent(_))
            );
            // A command that asks first ("…") before one that acts at once.
            let asks = e.label.ends_with('…');
            // A label starting with the query: the shallower first (Window ›
            // Layers before View › Snap To › Layers).
            let near = std::cmp::Reverse(if level >= 5 { depth } else { 0 });
            // "Auto Contrast" and "Brightness/Contrast…" match alike.
            let settings = !matches!(e.action, Action::AutoAdjust(_));
            Some((
                (
                    level,
                    e.enabled,
                    command,
                    settings,
                    near,
                    score,
                    std::cmp::Reverse(depth),
                    asks,
                ),
                e,
            ))
        })
        .collect();
    // Stable: equal matches keep the menus' order.
    scored.sort_by_key(|(key, _)| std::cmp::Reverse(*key));
    let best = scored
        .first()
        .map_or(0, |((_, _, _, _, _, score, _, _), _)| *score);
    let more = scored.len().saturating_sub(max);
    let entries = scored
        .into_iter()
        .take(max)
        .map(|(rank, e)| Entry { level: rank.0, ..e })
        .collect();
    (entries, more, best)
}

/// The whole words of the entries' labels and menu paths, folded.
fn vocabulary<'a>(entries: impl Iterator<Item = &'a Entry>) -> HashSet<String> {
    let mut all = HashSet::new();
    for e in entries {
        for text in [&e.label, &e.path] {
            all.extend(words(&fold(text)).map(str::to_owned));
        }
    }
    all
}

/// Small words a query may hold that commands don't ("black and white").
const FILLERS: [&str; 24] = [
    "a", "and", "for", "of", "the", "to", "with", "et", "au", "aux", "avec", "d", "de", "des",
    "du", "en", "l", "la", "le", "les", "pour", "selon", "un", "une",
];

/// [`score_in`] without the words of the menus.
#[cfg(test)]
fn score(label: &str, path: &str, keywords: &str, query: &str) -> Option<u32> {
    score_in(label, path, keywords, query, &HashSet::new())
}

/// How well a command matches `query` (higher is better), or `None`. A
/// typed word that is a whole word of the menus (`vocabulary`: "masque",
/// "select"), or its plural ("masques"), stands for that word (or its
/// plural): a command holding it
/// only inside a longer word ("Masquer", "Selection") or a near spelling
/// matches at the lowest level.
fn score_in(
    label: &str,
    path: &str,
    keywords: &str,
    query: &str,
    vocabulary: &HashSet<String>,
) -> Option<u32> {
    rate(label, path, keywords, query, Some(vocabulary))
        .or_else(|| rate(label, path, keywords, query, None).map(|s| 20 + s / 20))
}

/// The score: its label starts with `query`; each word of it starts a word
/// of the label; the label holds it from the start of a word; each word
/// starts a word of the menu path and label, or of the keywords. Case and
/// accents don't count. Within a level, a few points more: the label's
/// words it covers, the query as a phrase in the menu path and label, an
/// earlier keyword. With `whole`, the words of the menus typed stand for
/// themselves (see [`score_in`]).
fn rate(
    label: &str,
    path: &str,
    keywords: &str,
    query: &str,
    whole: Option<&HashSet<String>>,
) -> Option<u32> {
    // The British spelling finds the commands too.
    let query = fold(query).replace("colour", "color");
    let label = fold(label);
    let wanted: Vec<&str> = words(&query).filter(|w| !FILLERS.contains(w)).collect();
    let exact = |typed: &str| whole.and_then(|v| menu_word(typed, v)).is_some();
    let matches = |word: &str, typed: &str| match whole.and_then(|v| menu_word(typed, v)) {
        Some(stem) => word
            .strip_prefix(stem)
            .is_some_and(|rest| matches!(rest, "" | "s" | "es")),
        None => starts_like(word, typed),
    };
    // `text` holds the query at the start of a word, ending a word too when
    // its last word is one of the menus'.
    let holds = |text: &str, from_start: bool| {
        let last = words(&query).last().unwrap_or("");
        text.match_indices(query.as_str()).any(|(i, _)| {
            let starts = if from_start {
                i == 0
            } else {
                text[..i]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric())
            };
            let rest = &text[i + query.len()..];
            let tail: String = rest.chars().take_while(|c| c.is_alphanumeric()).collect();
            starts && (!exact(last) || matches!(tail.as_str(), "" | "s" | "es"))
        })
    };
    // The share of the label's words the query starts (0 to 4).
    let covered = || {
        let own: Vec<&str> = words(&label).filter(|w| !FILLERS.contains(w)).collect();
        let hit = own
            .iter()
            .filter(|w| wanted.iter().any(|q| matches(w, q)))
            .count();
        (4 * hit / own.len().max(1)) as u32
    };
    if holds(&label, true) {
        return Some(100 + covered());
    }
    if wanted.is_empty() {
        return holds(&label, false).then_some(60);
    }
    let all_found = |text: &str| {
        let have: Vec<&str> = words(text).collect();
        wanted.iter().all(|q| have.iter().any(|w| matches(w, q)))
    };
    let full = format!("{} {label}", fold(path));
    let phrase = if holds(&full, false) { 5 } else { 0 };
    if all_found(&label) {
        Some(80 + covered())
    } else if holds(&label, false) {
        Some(60)
    } else if all_found(&full) {
        Some(40 + phrase)
    } else {
        let keywords = fold(keywords);
        if !all_found(&format!("{full} {keywords}")) {
            return None;
        }
        // The earlier the keyword, the closer the command.
        let first = words(&keywords)
            .position(|k| wanted.iter().any(|q| matches(k, q)))
            .unwrap_or(usize::MAX);
        // A keyword typed whole before one it only resembles ("fondu", "fond").
        let whole = wanted.iter().all(|q| words(&keywords).any(|k| k == *q));
        Some(30 + phrase + 4u32.saturating_sub(first.min(4) as u32) + 5 * u32::from(whole))
    }
}

/// The word of the menus `typed` stands for: itself, or its singular
/// ("masques", "masks"), when the menus hold it.
fn menu_word<'a>(typed: &'a str, vocabulary: &HashSet<String>) -> Option<&'a str> {
    [
        Some(typed),
        typed.strip_suffix("es"),
        typed.strip_suffix('s'),
    ]
    .into_iter()
    .flatten()
    .find(|w| !w.is_empty() && vocabulary.contains(*w))
}

/// The words of folded text.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

/// `word` starts with `typed`, or with all of it but its last letter once
/// it is 5 letters long ("rotate" finds "rotation", "layers" "layer").
fn starts_like(word: &str, typed: &str) -> bool {
    if word.starts_with(typed) {
        return true;
    }
    let n = typed.chars().count();
    n >= 5 && {
        let stem: String = typed.chars().take(n - 1).collect();
        word.starts_with(&stem)
    }
}

/// `text` for searching: lower case, without accents ("é" → "e", "œ" →
/// "oe").
pub(super) fn fold(text: &str) -> String {
    folded_chars(text).into_iter().map(|(c, _)| c).collect()
}

/// The folded characters of `text`, each with the byte range of the
/// character it comes from.
fn folded_chars(text: &str) -> Vec<(char, Range<usize>)> {
    let mut out = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        let range = i..i + c.len_utf8();
        for lower in c.to_lowercase() {
            match base_letters(lower) {
                Some(base) => out.extend(base.chars().map(|b| (b, range.clone()))),
                None => out.push((lower, range.clone())),
            }
        }
    }
    out
}

/// The plain letters of an accented lower case letter.
fn base_letters(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => "a",
        'ç' => "c",
        'è' | 'é' | 'ê' | 'ë' => "e",
        'ì' | 'í' | 'î' | 'ï' => "i",
        'ñ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => "o",
        'ù' | 'ú' | 'û' | 'ü' => "u",
        'ý' | 'ÿ' => "y",
        'œ' => "oe",
        'æ' => "ae",
        'ß' => "ss",
        // Typographic apostrophes match the typed one.
        '’' | '‘' => "'",
        _ => return None,
    })
}

/// The part of `label` to highlight for `query` (byte range in `label`):
/// where it holds the whole query, otherwise the word the first typed
/// word starts.
fn highlight(label: &str, query: &str) -> Option<Range<usize>> {
    let chars = folded_chars(label);
    let query: Vec<char> = fold(query).chars().collect();
    if query.is_empty() {
        return None;
    }
    let span = |from: usize, len: usize| chars[from].1.start..chars[from + len - 1].1.end;
    if let Some(at) = chars
        .windows(query.len())
        .position(|w| w.iter().map(|(c, _)| *c).eq(query.iter().copied()))
    {
        return Some(span(at, query.len()));
    }
    let typed: String = query.iter().collect();
    let first: Vec<char> = words(&typed)
        .find(|w| !FILLERS.contains(w))?
        .chars()
        .collect();
    let len = first.len().min(chars.len());
    (0..chars.len()).find_map(|at| {
        let start_of_word = at == 0 || !chars[at - 1].0.is_alphanumeric();
        let n = (0..len.min(chars.len() - at))
            .take_while(|&k| chars[at + k].0 == first[k])
            .count();
        (start_of_word && n >= len.saturating_sub(1).max(1)).then(|| span(at, n))
    })
}

/// A greyed entry's text: on the highlighted row, one shade lighter, still
/// readable on its background (4.5:1).
pub(super) fn greyed(active: bool) -> egui::Color32 {
    match active {
        true => ui_kit::color::LABEL,
        false => ui_kit::color::DISABLED,
    }
}

/// One result row: label with the match highlighted, menu path, shortcut.
fn palette_row(ui: &mut egui::Ui, entry: &Entry, query: &str, active: bool) -> egui::Response {
    use ui_kit::color;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let painter = ui.painter_at(rect);
    if active {
        painter.rect_filled(rect, 7.0, color::ACCENT_SOFT);
    }
    let inner = rect.shrink2(vec2(10.0, 0.0));
    let mut right = inner.right();
    if let Some(key) = &entry.shortcut {
        right -= paint_kbd(
            &painter,
            pos2(right, rect.center().y),
            key,
            ui_kit::mono(11.0),
        ) + 12.0;
    }
    let path = painter.layout_no_wrap(entry.path.clone(), FontId::proportional(12.0), color::LABEL);
    right -= path.size().x;
    painter.galley(
        pos2(right, rect.center().y - path.size().y / 2.0),
        path,
        color::LABEL,
    );
    right -= 12.0;

    let text = if entry.enabled {
        color::TEXT
    } else {
        greyed(active)
    };
    let format = |font_id, color| TextFormat {
        font_id,
        color,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    // An option shows its state first.
    if let Some(checked) = entry.checked {
        let (glyph, mark) = if checked {
            (icon::CHECK_SQUARE, color::ACCENT_TEXT)
        } else {
            (icon::SQUARE, color::LABEL)
        };
        job.append(glyph, 0.0, format(FontId::proportional(13.0), mark));
        job.append(" ", 0.0, format(FontId::proportional(13.0), text));
    }
    let hit = highlight(&entry.label, query);
    let (start, end) = hit.map_or((entry.label.len(), entry.label.len()), |r| (r.start, r.end));
    job.append(
        &entry.label[..start],
        0.0,
        format(FontId::proportional(13.0), text),
    );
    let strong = if entry.enabled {
        color::ACCENT_TEXT
    } else {
        text
    };
    job.append(
        &entry.label[start..end],
        0.0,
        format(ui_kit::bold(13.0), strong),
    );
    job.append(
        &entry.label[end..],
        0.0,
        format(FontId::proportional(13.0), text),
    );
    job.wrap = TextWrapping::truncate_at_width((right - inner.left()).max(0.0));
    let label = painter.layout_job(job);
    painter.galley(
        pos2(inner.left(), rect.center().y - label.size().y / 2.0),
        label,
        text,
    );
    response
}

/// Keyboard key ending at `right_center`; returns its width.
fn paint_kbd(painter: &egui::Painter, right_center: Pos2, key: &str, font: FontId) -> f32 {
    let galley = painter.layout_no_wrap(key.to_owned(), font, ui_kit::color::MUTED);
    let size = vec2(galley.size().x + 10.0, 18.0);
    let rect = Rect::from_min_size(right_center - vec2(size.x, size.y / 2.0), size);
    painter.rect(
        rect,
        4.0,
        ui_kit::color::BG1,
        UiStroke::new(1.0, ui_kit::color::KBD_LINE),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        rect.center() - galley.size() / 2.0,
        galley,
        ui_kit::color::MUTED,
    );
    size.x
}

/// Key hints at the bottom, or why the highlighted command is greyed.
fn palette_footer(ui: &mut egui::Ui, why: Option<&str>) {
    use ui_kit::color;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    // Rounded at the bottom, like the palette.
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: 13,
            se: 13,
        },
        color::LAYERS,
    );
    ui.painter().hline(
        rect.x_range(),
        rect.top() + 0.5,
        UiStroke::new(1.0, color::LINE),
    );
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(16.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    if let Some(why) = why {
        row.label(
            egui::RichText::new(format!("{}  {why}", icon::INFO))
                .size(12.0)
                .color(color::MUTED),
        );
        return;
    }
    // Arrows are Phosphor icons, missing from the monospace font.
    let arrow = || FontId::proportional(11.0);
    let hint = |ui: &mut egui::Ui, keys: &[(&str, FontId)], text: String| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (key, font) in keys {
            let width = ui
                .painter()
                .layout_no_wrap(key.to_string(), font.clone(), color::MUTED)
                .size()
                .x;
            let (rect, _) = ui.allocate_exact_size(vec2(width + 10.0, 18.0), Sense::hover());
            paint_kbd(ui.painter(), rect.right_center(), key, font.clone());
        }
        ui.label(egui::RichText::new(text).size(12.0).color(color::LABEL));
        ui.add_space(10.0);
    };
    hint(
        &mut row,
        &[(icon::ARROW_UP, arrow()), (icon::ARROW_DOWN, arrow())],
        t!("palette-navigate"),
    );
    hint(
        &mut row,
        &[(&keys::key(Key::Enter), ui_kit::mono(11.0))],
        t!("palette-run"),
    );
    hint(
        &mut row,
        &[(&keys::key(Key::Escape), ui_kit::mono(11.0))],
        t!("palette-close"),
    );
}

#[cfg(test)]
#[path = "ui16_tests.rs"]
mod ui16_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;

    fn app(with_doc: bool, lang: Lang) -> Harness<'static, AtelierApp> {
        i18n::set_lang(lang);
        let mut h = Harness::builder()
            .with_size([1280.0, 800.0])
            .build_eframe(move |cc| {
                let mut app = AtelierApp::new(cc, None);
                if with_doc {
                    let img =
                        image::RgbaImage::from_pixel(64, 64, image::Rgba([90, 120, 200, 255]));
                    app.doc = Some(Document::new(img, None));
                }
                app
            });
        h.run_steps(2);
        h
    }

    /// The labels found for `query`, all groups.
    fn found(h: &Harness<'static, AtelierApp>, query: &str) -> Vec<(String, Action)> {
        h.state()
            .palette_groups(&h.ctx, query)
            .into_iter()
            .flat_map(|(_, entries, _)| entries)
            .map(|e| (e.label, e.action))
            .collect()
    }

    /// One-click commands and the view's flip don't come first; a keyword
    /// typed whole beats one it only resembles.
    #[test]
    fn settings_and_image_commands_before_one_click_and_view() {
        let h = app(true, Lang::En);
        let first = |q: &str| found(&h, q).into_iter().next().unwrap().1;
        assert!(matches!(first("contrast"), Action::Adjust(AdjustKind::BrightnessContrast)));
        assert!(!matches!(first("flip"), Action::View(_)));
        // Exactly its name still finds it first.
        assert!(matches!(first("auto contrast"), Action::AutoAdjust(_)));
        i18n::set_lang(Lang::Fr);
        assert!(matches!(first("contraste"), Action::Adjust(AdjustKind::BrightnessContrast)));
        let fondu = |keywords| score("Commande", "Menu", keywords, "fondu");
        assert!(fondu("estomper fondu") > fondu("fond arrière-plan"));
        assert!(found(&h, "pincement")[0].0.starts_with(&t!("distort8-pinch")));
    }

    #[test]
    fn folding_drops_case_and_accents() {
        assert_eq!(fold("Luminosité/Contraste"), "luminosite/contraste");
        assert_eq!(fold("Œil Rouge"), "oeil rouge");
        assert_eq!(highlight("Netteté optimisée…", "nettete"), Some(0..8));
        assert_eq!(highlight("Image Size…", "size"), Some(6..10));
    }

    #[test]
    fn menu_paths_and_word_prefixes_match() {
        let h = app(true, Lang::En);
        let first = |q: &str| found(&h, q).first().map(|(label, _)| label.clone());
        assert_eq!(first("select all"), Some(t!("menu-select-all")));
        assert_eq!(first("sel sub"), Some(t!("menu-select-subject")));
        let rotate = found(&h, "rotate");
        assert!(
            rotate
                .iter()
                .any(|(_, a)| matches!(a, Action::RotateCanvas(90)))
        );
        let mask = found(&h, "layer mask");
        assert!(
            mask.iter()
                .any(|(_, a)| matches!(a, Action::AddMask(NewMask::RevealAll)))
        );
        assert!(
            found(&h, "language")
                .iter()
                .any(|(_, a)| matches!(a, Action::SetLanguage(_)))
        );
        assert!(
            found(&h, "black and white")
                .iter()
                .any(|(_, a)| matches!(a, Action::Adjust(AdjustKind::BlackWhite)))
        );
        assert!(
            found(&h, "shortcuts")
                .iter()
                .any(|(_, a)| matches!(a, Action::Workspace(workspace::Command::Shortcuts)))
        );
    }

    /// Keywords find a command by another name; small words are skipped.
    #[test]
    fn keywords_and_fillers() {
        let keywords = "resize scale resample";
        assert!(score("Image Size…", "Image", keywords, "resize").is_some());
        assert!(score("Image Size…", "Image", "", "resize").is_none());
        assert!(
            score(
                "Black & White…",
                "Image › Adjustments",
                "",
                "black and white"
            )
            .is_some()
        );
        assert!(score("Image Rotation", "Image", "", "rotate").is_some());
        // The label's own words rank above the menu path's.
        let own = score("Select Subject", "Select", "", "subject").unwrap();
        let path = score("All", "Select", "", "select all").unwrap();
        assert!(own > path);
    }

    /// Image Trace is found by "vectorize" and "vectoriser".
    #[test]
    fn image_trace_is_found_by_vectorize() {
        for (lang, query) in [(Lang::En, "vectorize"), (Lang::Fr, "vectoriser")] {
            let h = app(true, lang);
            let found = found(&h, query);
            i18n::set_lang(Lang::En);
            assert!(
                found.iter().any(|(_, a)| matches!(a, Action::ImageTrace)),
                "{query}: {found:?}"
            );
        }
    }

    #[test]
    fn french_is_found_without_accents() {
        let h = app(true, Lang::Fr);
        let label = AdjustKind::BrightnessContrast;
        let found = found(&h, "luminosite");
        i18n::set_lang(Lang::En);
        assert!(
            found
                .iter()
                .any(|(_, a)| matches!(a, Action::Adjust(k) if *k == label))
        );
    }

    /// The best match comes first, greyed or not (among equal matches, the
    /// available one); a greyed one says why.
    #[test]
    fn the_best_match_comes_first() {
        let h = app(true, Lang::En);
        let first = |q: &str| found(&h, q).first().map(|(_, a)| *a);
        // Not Edit in Quick Mask Mode (found by its path), though greyed.
        assert!(matches!(
            first("select and mask"),
            Some(Action::Select(select_menu::Command::SelectAndMask))
        ));
        assert_eq!(
            h.state().why_unavailable(Action::CropToSelection),
            t!("ui3-why-no-selection")
        );
        // Mid-word letters don't match: "lock" isn't in "Clockwise".
        assert!(
            found(&h, "lock")
                .iter()
                .all(|(_, a)| !matches!(a, Action::RotateCanvas(_)))
        );
        // Black & White before Fill with Background Color with…
        assert!(matches!(
            first("b&w"),
            Some(Action::Adjust(AdjustKind::BlackWhite))
        ));
        // The keyword of Export As, not Quick Export as PNG.
        assert!(matches!(first("jpg"), Some(Action::ExportAs)));
        // The Layer Mask items before Create Clipping Mask.
        let mask = found(&h, "layer mask");
        let at = |want: fn(&Action) -> bool| mask.iter().position(|(_, a)| want(a));
        let reveal = at(|a| matches!(a, Action::AddMask(NewMask::RevealAll)));
        let clipping = at(|a| matches!(a, Action::ToggleClipping));
        assert!(reveal < clipping.or(Some(usize::MAX)), "{mask:?}");
        // "text" finds the Type tool.
        assert!(matches!(first("text"), Some(Action::Tool(Tool::Text))));
        assert!(matches!(first("resolution"), Some(Action::ImageSize)));
        assert!(matches!(first("import"), Some(Action::Import)));
        assert!(matches!(first("quit"), Some(Action::Quit)));
        assert!(
            found(&h, "colour range")
                .iter()
                .any(|(_, a)| matches!(a, Action::Select(select_menu::Command::ColorRange)))
        );
    }

    /// In French: commands before a tool that only holds the word inside
    /// another; Quick Mask and Red Eye by their usual names.
    #[test]
    fn french_queries_find_the_command() {
        let h = app(true, Lang::Fr);
        let first = |q: &str| found(&h, q).first().map(|(_, a)| *a);
        let version = first("version");
        let quick_mask = first("masque rapide");
        let red_eye = first("yeux rouges");
        i18n::set_lang(Lang::En);
        assert!(matches!(
            version,
            Some(Action::Workspace(workspace::Command::About))
        ));
        assert!(matches!(
            quick_mask,
            Some(Action::Select(select_menu::Command::QuickMask))
        ));
        assert!(matches!(red_eye, Some(Action::Tool(Tool::RedEye))));
    }

    /// A greyed command says what it needs, not a generic reason.
    #[test]
    fn greyed_commands_say_why() {
        let h = app(true, Lang::En);
        let why = |a: Action| h.state().why_unavailable(a);
        let feather = Action::Select(select_menu::Command::Modify(
            select_menu::ModifyKind::Feather,
        ));
        assert_eq!(why(feather), t!("ui3-why-no-selection"));
        assert_eq!(why(Action::PasteInto), t!("ui3-why-no-selection"));
        assert_eq!(why(Action::MergeDown), t!("ui4-why-no-layer-below"));
        assert_eq!(why(Action::DeleteMask), t!("ui4-why-no-mask"));
        assert_eq!(
            why(Action::Smart(smart_ui::Command::EditContents)),
            t!("ui4-why-not-smart")
        );
        assert_eq!(why(Action::LastFilter), t!("ui4-why-no-filter-yet"));
        // On a plain pixel layer: not a smart object at all.
        assert_eq!(
            why(Action::Smart(smart_ui::Command::UpdateModified)),
            t!("ui4-why-not-smart")
        );
        assert_eq!(
            why(Action::View(rulers::Command::ClearGuides)),
            t!("ui4-why-no-guides")
        );
        let empty = app(false, Lang::En);
        assert_eq!(
            empty
                .state()
                .why_unavailable(Action::Workspace(workspace::Command::ClearRecent)),
            t!("ui4-why-no-recent")
        );
    }

    /// With no image, the suggestions start one: none is greyed.
    #[test]
    fn suggestions_without_an_image_are_available() {
        let h = app(false, Lang::En);
        let groups = h.state().palette_groups(&h.ctx, "");
        let suggested = &groups[0].1;
        assert!(suggested.iter().any(|e| matches!(e.action, Action::Open)));
        assert!(
            suggested
                .iter()
                .any(|e| matches!(e.action, Action::NewDocument))
        );
        assert!(suggested.iter().all(|e| e.enabled));
    }

    /// The highlighted row after typing `query`: its label and action, and
    /// whether it is available.
    fn highlighted(h: &mut Harness<'static, AtelierApp>, query: &str) -> (String, Action, bool) {
        let p = &mut h.state_mut().palette;
        p.open();
        p.query = query.to_owned();
        p.fresh = true;
        h.run_steps(2);
        let app = h.state();
        let groups = app.palette_groups(&h.ctx, query);
        let row = groups
            .iter()
            .flat_map(|(_, entries, _)| entries)
            .nth(app.palette.active)
            .map(|e| (e.label.clone(), e.action, e.enabled))
            .expect("a row");
        h.state_mut().palette.open = false;
        h.run_steps(1);
        row
    }

    /// Stamp Visible, a shortcut out of the Layer menu, is still found.
    #[test]
    fn stamp_visible_is_found_out_of_the_menus() {
        let mut h = app(true, Lang::En);
        let row = highlighted(&mut h, "stamp vis");
        assert!(row.2 && matches!(row.1, Action::StampVisible), "{row:?}");
    }

    /// The row Enter runs after typing: an available one matching as well
    /// as a greyed best match (which stays listed above, saying why), never
    /// a looser match: "expand" doesn't open Canvas Size.
    #[test]
    fn the_highlight_stays_at_the_level_of_the_best_match() {
        let mut h = app(true, Lang::En);
        for query in ["layer mask", "crop", "new layer"] {
            let row = highlighted(&mut h, query);
            assert!(row.2, "{query}: {row:?}");
        }
        // Cut takes the layers without a selection: available.
        let row = highlighted(&mut h, "cut");
        assert!(row.2 && matches!(row.1, Action::Cut), "cut: {row:?}");
        for (query, not) in [
            (
                "select and mask",
                Action::Select(select_menu::Command::QuickMask),
            ),
            ("expand", Action::CanvasSize),
            ("clear", Action::Workspace(workspace::Command::ClearRecent)),
        ] {
            let row = highlighted(&mut h, query);
            assert!(!row.2, "{query}: the greyed best match stays: {row:?}");
            assert_ne!(format!("{:?}", row.1), format!("{not:?}"), "{query}");
        }
        // A label starting with the word typed may be available.
        let row = highlighted(&mut h, "sel");
        assert_ne!(
            format!("{:?}", row.1),
            format!("{:?}", Action::CropToElement)
        );
        // Enter on a greyed row does nothing.
        h.state_mut().palette.open();
        h.run_steps(2);
        for c in ["c", "u", "t"] {
            h.event(egui::Event::Text(c.into()));
            h.run_steps(1);
        }
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(h.state().model_prompt.is_none(), "no model download asked");
    }

    /// "recent" finds the recent files before Clear Recent File List, which
    /// asks before emptying the list.
    #[test]
    fn clearing_the_recent_files_asks_first() {
        let mut h = app(true, Lang::En);
        let groups = h.state().palette_groups(&h.ctx, "recent");
        let all: Vec<Action> = groups
            .iter()
            .flat_map(|(_, e, _)| e)
            .map(|e| e.action)
            .collect();
        let clear = all
            .iter()
            .position(|a| matches!(a, Action::Workspace(workspace::Command::ClearRecent)));
        if let Some(clear) = clear {
            assert_eq!(clear, all.len() - 1, "{all:?}");
        }
        h.state_mut()
            .run(Action::Workspace(workspace::Command::ClearRecent));
        h.run_steps(2);
        assert!(h.state().workspace.clear_recent, "asked");
        assert!(h.state().workspace.modal());
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(!h.state().workspace.clear_recent, "Esc cancels");
    }

    /// Plurals keep the whole-word rule; the panel, the layer mask and the
    /// languages by their names; Show Layers never lands on Hide Layers.
    #[test]
    fn plurals_panels_and_languages() {
        let first = |lang: Lang, q: &str| {
            let h = app(true, lang);
            let first = found(&h, q).first().map(|(_, a)| *a);
            i18n::set_lang(Lang::En);
            first
        };
        for (lang, q) in [
            (Lang::Fr, "masques"),
            (Lang::Fr, "masque"),
            (Lang::En, "mask"),
        ] {
            assert!(
                matches!(first(lang, q), Some(Action::AddMask(_))),
                "{q}: {:?}",
                first(lang, q)
            );
        }
        for (lang, q) in [(Lang::En, "layers"), (Lang::Fr, "calques")] {
            assert!(
                matches!(
                    first(lang, q),
                    Some(Action::Workspace(workspace::Command::LayersPanel))
                ),
                "{q}: {:?}",
                first(lang, q)
            );
        }
        assert!(matches!(
            first(Lang::En, "french"),
            Some(Action::SetLanguage(Lang::Fr))
        ));
        // The language in use first: Enter keeps it.
        assert!(matches!(
            first(Lang::Fr, "langue"),
            Some(Action::SetLanguage(Lang::Fr))
        ));
        assert!(matches!(
            first(Lang::En, "rotation"),
            Some(Action::RotateArbitrary)
        ));
        let mut h = app(true, Lang::En);
        let row = highlighted(&mut h, "show layers");
        assert!(!row.2, "{row:?}");
        assert_eq!(
            h.state().why_unavailable(row.1),
            t!("ui6-why-already-visible")
        );
        for (lang, q, want) in [
            (Lang::En, "opacity", "LayerStyle(None)"),
            (Lang::Fr, "inverser", "Adjust(Invert)"),
            (Lang::Fr, "selectionner le sujet", "SelectSubject"),
        ] {
            let got = format!("{:?}", first(lang, q));
            assert!(got.contains(want), "{q}: {got}");
        }
    }

    /// Image › Image Rotation is found by its older name too, and its
    /// canvas flips by "symmetry".
    #[test]
    fn image_rotation_and_canvas_flips() {
        let first = |lang: Lang, q: &str| {
            let h = app(true, lang);
            let first = found(&h, q).first().map(|(_, a)| *a);
            i18n::set_lang(Lang::En);
            first
        };
        // The older name lists the whole submenu, turns and flips.
        let h = app(true, Lang::Fr);
        let top: Vec<Action> = found(&h, "rotation de la zone de travail")
            .into_iter()
            .take(6)
            .map(|(_, a)| a)
            .collect();
        i18n::set_lang(Lang::En);
        assert!(top.iter().any(|a| matches!(a, Action::RotateCanvas(90))), "{top:?}");
        assert!(top.iter().any(|a| matches!(a, Action::RotateArbitrary)), "{top:?}");
        assert!(top.iter().any(|a| matches!(a, Action::FlipCanvas(true))), "{top:?}");
        for (lang, q) in [
            (Lang::Fr, "rotation de l'image"),
            (Lang::En, "image rotation"),
            (Lang::En, "rotate canvas"),
        ] {
            assert!(
                matches!(
                    first(lang, q),
                    Some(Action::RotateCanvas(_) | Action::RotateArbitrary)
                ),
                "{q}: {:?}",
                first(lang, q)
            );
        }
        for (lang, q) in [
            (Lang::Fr, "symétrie horizontale"),
            (Lang::Fr, "symetrie zone de travail"),
            (Lang::En, "flip canvas horizontal"),
        ] {
            assert!(
                matches!(first(lang, q), Some(Action::FlipCanvas(_))),
                "{q}: {:?}",
                first(lang, q)
            );
        }
    }

    /// Whole words typed don't run a command that only holds a longer
    /// word ("masque" is not "Masquer les panneaux"); common phrasings.
    #[test]
    fn whole_words_and_common_phrasings() {
        let first = |lang: Lang, q: &str| {
            let h = app(true, lang);
            let first = found(&h, q).first().map(|(_, a)| *a);
            i18n::set_lang(Lang::En);
            first
        };
        assert!(matches!(
            first(Lang::En, "hide layer"),
            Some(Action::ToggleVisibility)
        ));
        assert!(matches!(
            first(Lang::Fr, "masquer le calque"),
            Some(Action::ToggleVisibility)
        ));
        assert!(!matches!(
            first(Lang::Fr, "masque"),
            Some(Action::Workspace(workspace::Command::TogglePanels))
        ));
        assert!(!matches!(
            first(Lang::Fr, "selection rapide"),
            Some(Action::Select(select_menu::Command::QuickMask))
        ));
        for (lang, q) in [
            (Lang::En, "new document"),
            (Lang::En, "new image"),
            (Lang::Fr, "nouveau document"),
            (Lang::Fr, "nouvelle image"),
        ] {
            assert!(matches!(first(lang, q), Some(Action::NewDocument)), "{q}");
        }
        let h = app(true, Lang::En);
        assert!(
            found(&h, "crop to selection")
                .iter()
                .any(|(_, a)| matches!(a, Action::CropToSelection))
        );
        // A near spelling ranks below the word itself.
        let h = app(true, Lang::Fr);
        let forme = found(&h, "forme");
        i18n::set_lang(Lang::En);
        let export = forme
            .iter()
            .position(|(_, a)| matches!(a, Action::Automate(actions_panel::Command::QuickExport)));
        assert!(export.is_none_or(|i| i > 0), "{forme:?}");
    }

    /// Without an image: New, Open and Paste before the recent files.
    #[test]
    fn paste_comes_before_the_recent_files() {
        let h = app(false, Lang::En);
        let groups = h.state().palette_groups(&h.ctx, "");
        let actions: Vec<Action> = groups[0].1.iter().map(|e| e.action).collect();
        let paste = actions.iter().position(|a| matches!(a, Action::Paste));
        let recent = actions
            .iter()
            .position(|a| matches!(a, Action::Workspace(workspace::Command::OpenRecent(_))));
        if let (Some(paste), Some(recent)) = (paste, recent) {
            assert!(paste < recent);
        }
    }

    /// Options show their state; cut lists say how many more match.
    #[test]
    fn toggles_show_their_state_and_cut_lists_say_so() {
        let mut h = app(true, Lang::En);
        h.state_mut().history.open = true;
        let groups = h.state().palette_groups(&h.ctx, &t!("xchg-menu-history"));
        let history = groups
            .iter()
            .flat_map(|(_, e, _)| e)
            .find(|e| matches!(e.action, Action::History))
            .expect("Window › History");
        assert_eq!(history.checked, Some(true));
        let groups = h.state().palette_groups(&h.ctx, "e");
        assert!(groups.iter().any(|(_, _, more)| *more > 0));
    }

    /// What only an options bar does is found by its words, through its
    /// tool.
    #[test]
    fn options_bar_commands_find_their_tool() {
        let h = app(true, Lang::En);
        let finds = |h: &Harness<'static, AtelierApp>, query: &str, tool: Tool| {
            let hits = found(h, query);
            assert!(
                hits.iter().take(3).any(|(_, a)| matches!(a, Action::Tool(t) if *t == tool)),
                "{query:?}: {hits:?}"
            );
        };
        finds(&h, "reset view", Tool::RotateView);
        finds(&h, "rotate all windows", Tool::RotateView);
        finds(&h, "clear samplers", Tool::ColorSampler);
        i18n::set_lang(Lang::Fr);
        finds(&h, "réinitialiser affichage", Tool::RotateView);
        finds(&h, "pivoter toutes les fenêtres", Tool::RotateView);
        finds(&h, "effacer échantillons", Tool::ColorSampler);
        i18n::set_lang(Lang::En);
    }
}
