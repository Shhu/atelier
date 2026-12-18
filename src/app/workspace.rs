//! Workspace: the side panel's width and the Properties / Layers split
//! (kept with the settings), panels hidden with Tab, Window › Layers and
//! Properties, File › Open Recent, the Help menu (Keyboard Shortcuts,
//! About) and the alert that reports a failed open or save.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::dialogs::{DialogSpec, floating_dialog};
use super::dock::{Dock, Panel};
use super::dock_ui::DockUi;
use super::keys;
use super::*;
use crate::i18n::t;

/// Side panel width (its blocks, without the gaps around them): by
/// default, narrowest, widest.
pub(super) const SIDE_WIDTH: f32 = 252.0;
pub(super) const SIDE_MIN: f32 = 220.0;
pub(super) const SIDE_MAX: f32 = 480.0;

/// Tab hides the tool bar, the options bar and the panels; Shift+Tab
/// only the panels.
pub(super) const SHORTCUT_PANELS: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::NONE, Key::Tab);
pub(super) const SHORTCUT_SIDE_PANEL: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::SHIFT, Key::Tab);

/// Window › Info.
pub(super) const SHORTCUT_INFO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::NONE, Key::F8);
/// Window › Layers (the side panel, with Properties).
pub(super) const SHORTCUT_LAYERS: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::NONE, Key::F7);
/// Help › Keyboard Shortcuts.
pub(super) const SHORTCUT_SHORTCUTS: KeyboardShortcut = KeyboardShortcut::new(
    Modifiers::COMMAND
        .plus(Modifiers::SHIFT)
        .plus(Modifiers::ALT),
    Key::K,
);

/// How long Full Screen says how to leave it (s).
const NOTICE: f64 = 4.0;

/// F cycles them, Shift+F the other way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ScreenMode {
    #[default]
    Standard,
    /// The menus and panels around the image, on the whole screen.
    FullWithMenu,
    /// Only the image; Tab shows the panels.
    Full,
}

impl ScreenMode {
    fn next(self, back: bool) -> Self {
        match (self, back) {
            (ScreenMode::Standard, false) | (ScreenMode::Full, true) => ScreenMode::FullWithMenu,
            (ScreenMode::FullWithMenu, false) | (ScreenMode::Standard, true) => ScreenMode::Full,
            (ScreenMode::Full, false) | (ScreenMode::FullWithMenu, true) => ScreenMode::Standard,
        }
    }
}

/// F typed: `Some(back)`, Shift+F going the other way.
pub(super) fn screen_mode_key(i: &egui::InputState) -> Option<bool> {
    [(Modifiers::NONE, false), (Modifiers::SHIFT, true)]
        .into_iter()
        .find(|&(m, _)| key_typed(i, m, Key::F))
        .map(|(_, back)| back)
}

const WEBSITE: &str = "https://shu-app.com/atelier/";
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// Where problems are reported (Help › Report a Problem, then Diagnostics'
/// button, with the report copied).
pub(super) const ISSUES_URL: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues");

/// What the user arranged, kept from one session to the next.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub(super) struct Layout {
    pub side_width: f32,
    /// The panels: their groups, in the side column or floating.
    pub dock: Dock,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            side_width: SIDE_WIDTH,
            dock: Dock::default(),
        }
    }
}

impl Layout {
    fn load() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        std::fs::read(settings_file())
            .ok()
            .and_then(|json| serde_json::from_slice::<Self>(&json).ok())
            .map(|mut l| {
                l.side_width = l.side_width.clamp(SIDE_MIN, SIDE_MAX);
                l.dock.mend();
                l
            })
            .unwrap_or_default()
    }

    fn save(&self) {
        if cfg!(test) {
            return;
        }
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = crate::store::write(&settings_file(), &json);
        }
    }
}

fn settings_file() -> PathBuf {
    crate::config::dir().join("workspace.json")
}

pub(super) struct Workspace {
    pub layout: Layout,
    /// Tabs and groups being dragged, where they were drawn.
    pub dock_ui: DockUi,
    /// Tab: the tool bar, options bar and side panel are hidden.
    pub hide_all: bool,
    /// Shift+Tab: the panels are hidden (docked and floating).
    pub hide_side: bool,
    /// View › Screen Mode.
    pub screen: ScreenMode,
    /// Tab's state before Full Screen hid the panels; since when it is on.
    before_full: bool,
    full_since: Option<f64>,
    /// Help › Keyboard Shortcuts open, and its filter.
    pub shortcuts: Option<String>,
    about: bool,
    /// File › Open Recent › Clear Recent File List asks first.
    pub clear_recent: bool,
    /// A failed open or save, shown until dismissed.
    alert: Option<String>,
    /// The status message that reports an error (shown as one).
    pub error_status: Option<String>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            layout: Layout::load(),
            dock_ui: DockUi::default(),
            hide_all: false,
            hide_side: false,
            screen: ScreenMode::Standard,
            before_full: false,
            full_since: None,
            shortcuts: None,
            about: false,
            clear_recent: false,
            alert: None,
            error_status: None,
        }
    }
}

impl Workspace {
    /// A window that takes the keyboard is open (About, an alert).
    pub(super) fn modal(&self) -> bool {
        self.about || self.clear_recent || self.alert.is_some()
    }

    /// The layout changed by a drag: kept for the next sessions.
    pub(super) fn save_layout(&self) {
        self.layout.save();
    }
}

/// Workspace commands (File › Open Recent, Window, Help).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Command {
    /// One of the recent files, by its place in the list.
    OpenRecent(usize),
    ClearRecent,
    /// Tab: every panel.
    TogglePanels,
    /// Shift+Tab: the side panel.
    ToggleSidePanel,
    /// Window › Layers, Properties.
    LayersPanel,
    PropertiesPanel,
    /// Window › Info, Histogram, Navigator.
    Info,
    Histogram,
    Navigator,
    /// View › Screen Mode.
    ScreenMode(ScreenMode),
    /// F, or Shift+F (`true`).
    CycleScreenMode(bool),
    ResetWorkspace,
    Shortcuts,
    Website,
    ReportProblem,
    Diagnostics,
    /// Help › Check for Updates…, and Edit › Preferences' automatic check.
    CheckForUpdates,
    AutomaticUpdates,
    About,
}

/// Window › History, Channels…: shows a panel (in front of its group,
/// where it was if it was closed), or closes it when it is already in
/// sight. With the panels hidden (Tab), it shows them all again, that one
/// open. Says whether it is open.
pub(super) fn toggle_panel(workspace: &mut Workspace, panel: Panel) -> bool {
    let dock = &mut workspace.layout.dock;
    // (Shift+Tab hides the floating panels too.)
    let column_hidden = workspace.hide_side && dock.is_open(panel);
    if workspace.hide_all {
        workspace.hide_all = false;
        dock.open(panel);
    } else if dock.in_front(panel) && !column_hidden {
        dock.close(panel);
    } else {
        dock.open(panel);
    }
    if dock.is_open(panel) {
        workspace.hide_side = false;
    }
    dock.is_open(panel)
}

impl AtelierApp {
    pub(super) fn workspace_command(&mut self, command: Command) {
        match command {
            Command::OpenRecent(i) => {
                let Some(path) = self.recent.paths().get(i).cloned() else {
                    return;
                };
                self.open_path(&path);
                // Gone: off both lists (a RAW file opens later, through
                // Camera Raw).
                if crate::recent::gone(&path) {
                    self.recent.forget(&path);
                }
            }
            // It can't be undone: asked first.
            Command::ClearRecent => self.workspace.clear_recent = true,
            Command::TogglePanels => self.workspace.hide_all = !self.workspace.hide_all,
            Command::ToggleSidePanel => {
                let ws = &mut self.workspace;
                if ws.hide_all {
                    ws.hide_all = false;
                    ws.hide_side = false;
                } else {
                    ws.hide_side = !ws.hide_side;
                }
            }
            Command::Info => self.info.open = toggle_panel(&mut self.workspace, Panel::Info),
            Command::Histogram => {
                self.hist_panel.open = toggle_panel(&mut self.workspace, Panel::Histogram);
            }
            Command::Navigator => {
                self.navigator.open = toggle_panel(&mut self.workspace, Panel::Navigator);
            }
            Command::LayersPanel => {
                toggle_panel(&mut self.workspace, Panel::Layers);
            }
            Command::PropertiesPanel => {
                toggle_panel(&mut self.workspace, Panel::Properties);
            }
            Command::ScreenMode(mode) => self.set_screen_mode(mode),
            Command::CycleScreenMode(back) => {
                self.set_screen_mode(self.workspace.screen.next(back));
            }
            Command::ResetWorkspace => {
                self.set_screen_mode(ScreenMode::Standard);
                let ws = &mut self.workspace;
                ws.hide_all = false;
                ws.hide_side = false;
                ws.layout = Layout::default();
                ws.dock_ui.drag = None;
                ws.save_layout();
                // The floating panels go back to their first place.
                super::dialogs::forget_panel_places(&self.ctx);
            }
            Command::Shortcuts => self.workspace.shortcuts = Some(String::new()),
            Command::Website => self.ctx.open_url(egui::OpenUrl::new_tab(WEBSITE)),
            // Diagnostics first: its button copies the report and opens
            // the page.
            Command::ReportProblem => self.open_diagnostics(),
            Command::Diagnostics => self.open_diagnostics(),
            Command::CheckForUpdates => self.check_for_updates(),
            Command::AutomaticUpdates => self.toggle_automatic_updates(),
            Command::About => self.workspace.about = true,
        }
    }

    /// Full Screen hides the panels (Tab shows them) until it is left, when
    /// they are as they were.
    pub(super) fn set_screen_mode(&mut self, mode: ScreenMode) {
        let ws = &mut self.workspace;
        if ws.screen == mode {
            return;
        }
        if ws.screen == ScreenMode::Full {
            ws.hide_all = ws.before_full;
            ws.full_since = None;
        }
        if mode == ScreenMode::Full {
            ws.before_full = ws.hide_all;
            ws.hide_all = true;
            ws.full_since = Some(self.ctx.input(|i| i.time));
        }
        let was_standard = ws.screen == ScreenMode::Standard;
        ws.screen = mode;
        let standard = mode == ScreenMode::Standard;
        if was_standard != standard {
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!standard));
        }
    }

    /// Esc, with nothing else to give up, leaves Full Screen.
    pub(super) fn esc_leaves_full_screen(&self) -> bool {
        self.workspace.screen == ScreenMode::Full
            && !self.transform_pending()
            && self.canvas_rect.is_none()
    }

    /// View › Screen Mode.
    pub(super) fn screen_mode_entries(&self) -> Vec<MenuEntry> {
        let entry = |label: String, mode: ScreenMode| {
            MenuEntry::Choice(
                label,
                self.workspace.screen == mode,
                Action::Workspace(Command::ScreenMode(mode)),
            )
        };
        vec![
            MenuEntry::Separator,
            MenuEntry::Submenu(
                t!("panels8-menu-screen-mode"),
                vec![
                    entry(t!("panels8-screen-standard"), ScreenMode::Standard),
                    entry(t!("panels8-screen-full-menu"), ScreenMode::FullWithMenu),
                    entry(t!("panels8-screen-full"), ScreenMode::Full),
                ],
            ),
        ]
    }

    /// What Full Screen says over the image: for a moment on entering it, how
    /// to leave it; and the message the hidden status bar would show, for as
    /// long. Each with how visible it is, and its color.
    pub(super) fn full_screen_notices(
        &mut self,
        ctx: &egui::Context,
    ) -> Vec<(String, f32, Color32)> {
        if self.workspace.screen != ScreenMode::Full {
            return Vec::new();
        }
        let mut notices = Vec::new();
        let now = ctx.input(|i| i.time);
        if self.workspace.full_since.is_some_and(|t| now - t < NOTICE) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(NOTICE));
            notices.push((t!("panels8-screen-notice"), 1.0, ui_kit::color::TEXT));
        }
        let (alpha, error) = self.status_fade(ctx);
        if alpha > 0.0 && !self.status.is_empty() {
            notices.push(if error {
                (
                    format!("{}  {}", icon::WARNING, self.status),
                    alpha,
                    WARNING,
                )
            } else {
                (self.status.to_string(), alpha, ui_kit::color::TEXT)
            });
        }
        notices
    }

    pub(super) fn draw_full_screen_notice(
        &mut self,
        ctx: &egui::Context,
        painter: &egui::Painter,
        area: Rect,
    ) {
        let mut top = area.top() + 12.0;
        for (message, alpha, color) in self.full_screen_notices(ctx) {
            let font = ui_kit::medium(ui_kit::TEXT_SIZE);
            let galley = painter.layout_no_wrap(message, font, color);
            let size = galley.size() + vec2(24.0, 12.0);
            let r = Rect::from_center_size(pos2(area.center().x, top + size.y / 2.0), size);
            painter.rect_filled(r, 6.0, Color32::from_black_alpha(190).gamma_multiply(alpha));
            painter.galley(
                r.center() - galley.size() / 2.0,
                galley,
                color.gamma_multiply(alpha),
            );
            top = r.bottom() + 6.0;
        }
    }

    /// The tool bar and options bar are shown.
    pub(super) fn chrome_shown(&self) -> bool {
        !self.workspace.hide_all
    }

    /// The side panel (Properties and Layers) is shown: not hidden, and
    /// not empty (the canvas then takes its room).
    pub(super) fn side_shown(&self) -> bool {
        self.panels_shown() && !self.workspace.layout.dock.column.is_empty()
    }

    /// The panels, docked and floating, aren't hidden (Tab, Shift+Tab).
    pub(super) fn panels_shown(&self) -> bool {
        !self.workspace.hide_all && !self.workspace.hide_side
    }

    /// Why a painting or retouching tool can't change the active layer
    /// (not in Quick Mask Mode, where it paints the mask): its strokes
    /// would be refused, said before the click.
    pub(super) fn paint_block(&self) -> Option<PaintBlock> {
        let paints = self.tool.sized_brush()
            || matches!(
                self.tool,
                Tool::Gradient | Tool::Bucket | Tool::RedEye | Tool::Patch
            );
        let doc = self
            .doc
            .as_ref()
            .filter(|d| paints && d.quick_mask().is_none())?;
        if doc.is_locked(doc.active) || doc.pixels_locked() {
            Some(PaintBlock::Locked)
        } else if !doc.shown(doc.active) {
            Some(PaintBlock::Hidden)
        } else {
            None
        }
    }

    /// The hidden group that hides the active layer, its own eye being on.
    pub(super) fn hidden_group(&self) -> Option<String> {
        let doc = self.doc.as_ref()?;
        if !doc.active_layer().visible {
            return None;
        }
        let mut at = doc.parent(doc.active);
        while let Some(j) = at {
            if !doc.layers[j].visible {
                return Some(doc.layers[j].name.clone());
            }
            at = doc.parent(j);
        }
        None
    }

    /// A painting tool over a locked layer.
    pub(super) fn paints_on_locked_layer(&self) -> bool {
        self.paint_block() == Some(PaintBlock::Locked)
    }

    /// Reports a failed operation: in the status bar, in the warning color,
    /// and in a window that stays until dismissed (`alert`), so that it
    /// can't go unnoticed. Batch runs keep only the status.
    pub(super) fn report_error(&mut self, message: impl Into<crate::i18n::Message>) {
        let message = message.into();
        crate::diag::error(message.clone());
        self.actions.refused(&message.shown);
        self.show_alert(message.shown);
    }

    /// [`Self::report_error`] for what didn't fail but must be seen (a
    /// linked file not found on opening), logged as a warning.
    pub(super) fn report_warning(&mut self, message: impl Into<crate::i18n::Message>) {
        let message = message.into();
        crate::diag::warn(message.clone());
        self.show_alert(message.shown);
    }

    /// `message` in the status bar, in the warning color, and in the alert
    /// window (only the status in Batch runs).
    fn show_alert(&mut self, message: String) {
        self.status.set(message.clone());
        self.workspace.error_status = Some(message.clone());
        if !self.automate.running() {
            // Several at once (files dropped together): all of them.
            match &mut self.workspace.alert {
                Some(shown) if *shown != message => {
                    shown.push('\n');
                    shown.push_str(&message);
                }
                _ => self.workspace.alert = Some(message),
            }
        }
    }

    /// Reports a failed operation in the status bar only (and the
    /// diagnostics' log), in the warning color, for what can be tried
    /// again at once.
    pub(super) fn status_failed(&mut self, message: impl Into<crate::i18n::Message>) {
        let message = message.into();
        crate::diag::error(message.clone());
        let message = message.shown;
        self.actions.refused(&message);
        self.status.set(message.clone());
        self.workspace.error_status = Some(message);
    }

    /// A lock refused what was asked: in the status bar with the lock's
    /// glyph, in the warning color. Nothing failed: a warning in the log,
    /// in words only.
    pub(super) fn status_refused(&mut self, message: impl Into<crate::i18n::Message>) {
        let message = message.into();
        crate::diag::warn(message.clone());
        self.actions.refused(&message.shown);
        let shown = format!("{} {}", icon::LOCK_SIMPLE, message.shown);
        self.status.set(shown.clone());
        self.workspace.error_status = Some(shown);
    }

    /// What was asked can't be done here (nothing selected, no pixels to
    /// change…): in the status bar, and an action being played stops at
    /// that step. (A step that does nothing, and says so, writes `status`.)
    pub(super) fn status_cannot(&mut self, why: String) {
        self.actions.refused(&why);
        self.status.set(why);
    }

    /// File › Open Recent: the recent files (by name, with their folder
    /// when two share a name), then Clear Recent File List.
    pub(super) fn recent_menu(&self) -> Vec<MenuEntry> {
        use MenuEntry::{Item, Separator};
        let paths = self.recent.paths();
        let name = |p: &PathBuf| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string())
        };
        let mut entries: Vec<MenuEntry> = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let shown = name(path);
                let twins = paths.iter().filter(|p| name(p) == shown).count() > 1;
                let label = match path.parent().and_then(|d| d.file_name()) {
                    Some(dir) if twins => format!("{shown} — {}", dir.to_string_lossy()),
                    _ => shown,
                };
                Item(label, true, None, Action::Workspace(Command::OpenRecent(i)))
            })
            .collect();
        if !entries.is_empty() {
            entries.push(Separator);
        }
        entries.push(Item(
            t!("ui3-menu-clear-recent"),
            !paths.is_empty(),
            None,
            Action::Workspace(Command::ClearRecent),
        ));
        entries
    }

    /// An action was given F`number` alone, which otherwise shows a panel
    /// (F7 Layers, F8 Info).
    pub(super) fn fn_key_has_action(&self, number: u8) -> bool {
        let key = crate::actions::FnKey {
            number,
            shift: false,
            ctrl: false,
        };
        self.actions.library.with_key(key).is_some()
    }

    /// Window menu: every panel, in the alphabetical order of the
    /// language (checked when open), then hiding them and the workspace.
    pub(super) fn window_menu(&self) -> Vec<MenuEntry> {
        use MenuEntry::{Check, Item, Separator, Submenu};
        let check = |panel: Panel, shortcut, action| {
            // (Named as in the menus of before, for the panels that were.)
            let label = match panel {
                Panel::Channels => t!("xchg-menu-channels"),
                Panel::History => t!("xchg-menu-history"),
                Panel::Paths => t!("vector-menu-paths"),
                Panel::Swatches => t!("uip-menu-swatches"),
                _ => panel.title(),
            };
            Check(label, true, self.panel_open(panel), shortcut, action)
        };
        let mut panels = vec![
            check(
                Panel::Actions,
                Some(&actions_panel::SHORTCUT_ACTIONS),
                Action::Automate(actions_panel::Command::Panel),
            ),
            check(Panel::Channels, None, Action::Channels),
            check(Panel::History, None, Action::History),
            check(Panel::Histogram, None, Action::Workspace(Command::Histogram)),
            check(
                Panel::Info,
                // An action given F8 keeps the key (see `keyboard`).
                (!self.fn_key_has_action(8)).then_some(&SHORTCUT_INFO),
                Action::Workspace(Command::Info),
            ),
            check(
                Panel::Layers,
                // An action given F7 keeps the key.
                (!self.fn_key_has_action(7)).then_some(&SHORTCUT_LAYERS),
                Action::Workspace(Command::LayersPanel),
            ),
            check(Panel::Navigator, None, Action::Workspace(Command::Navigator)),
            check(Panel::Paths, None, Action::Paths),
            check(Panel::Properties, None, Action::Workspace(Command::PropertiesPanel)),
            check(Panel::Swatches, None, Action::Swatches),
        ];
        let key = |e: &MenuEntry| match e {
            Check(label, ..) => super::palette::fold(label),
            _ => String::new(),
        };
        panels.sort_by_cached_key(key);
        panels.extend([
            Separator,
            Check(
                t!("ui3-menu-hide-panels"),
                true,
                self.workspace.hide_all,
                Some(&SHORTCUT_PANELS),
                Action::Workspace(Command::TogglePanels),
            ),
            Check(
                t!("dock-menu-hide-side"),
                true,
                self.workspace.hide_side && !self.workspace.hide_all,
                Some(&SHORTCUT_SIDE_PANEL),
                Action::Workspace(Command::ToggleSidePanel),
            ),
            Submenu(
                t!("dock-menu-workspace"),
                vec![Item(
                    t!("ui3-menu-reset-workspace"),
                    true,
                    None,
                    Action::Workspace(Command::ResetWorkspace),
                )],
            ),
        ]);
        panels
    }

    /// Help menu.
    pub(super) fn help_menu(&self) -> Vec<MenuEntry> {
        use MenuEntry::{Item, Separator};
        let item = |label, command| Item(label, true, None, Action::Workspace(command));
        vec![
            Item(
                t!("ui3-menu-shortcuts"),
                true,
                Some(&SHORTCUT_SHORTCUTS),
                Action::Workspace(Command::Shortcuts),
            ),
            Separator,
            item(t!("ui3-menu-website"), Command::Website),
            item(t!("ui3-menu-report-problem"), Command::ReportProblem),
            item(t!("diag-menu"), Command::Diagnostics),
            Separator,
            item(t!("update-menu-check"), Command::CheckForUpdates),
            item(t!("ui3-menu-about"), Command::About),
        ]
    }

    /// Keyboard Shortcuts, Diagnostics, About and the alert.
    pub(super) fn workspace_windows(&mut self, ctx: &egui::Context) {
        self.shortcuts_window(ctx);
        self.diagnostics_window(ctx);
        self.about_window(ctx);
        self.clear_recent_window(ctx);
        self.error_alert_window(ctx);
    }

    /// "Clear the recent file list?": Clear / Cancel.
    fn clear_recent_window(&mut self, ctx: &egui::Context) {
        if !self.workspace.clear_recent {
            return;
        }
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 400.0,
                ok: t!("ui6-clear-recent-ok"),
                ..DialogSpec::new(
                    "clear_recent",
                    t!("ui3-menu-clear-recent"),
                    ctx.content_rect().center(),
                )
            },
            |ui| {
                ui.add(egui::Label::new(t!("ui6-clear-recent-text")).wrap());
            },
        );
        if out.ok {
            self.recent.clear();
        }
        if out.ok || out.cancel {
            self.workspace.clear_recent = false;
        }
    }

    fn error_alert_window(&mut self, ctx: &egui::Context) {
        let Some(message) = self.workspace.alert.clone() else {
            return;
        };
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 420.0,
                cancel: false,
                ..DialogSpec::new("alert", t!("ui3-alert-title"), ctx.content_rect().center())
            },
            |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(egui::RichText::new(icon::WARNING).size(20.0).color(WARNING));
                    ui.add(egui::Label::new(message.as_str()).wrap());
                });
            },
        );
        if out.ok || out.cancel {
            self.workspace.alert = None;
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.workspace.about {
            return;
        }
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 380.0,
                cancel: false,
                ..DialogSpec::new("about", t!("ui3-menu-about"), ctx.content_rect().center())
            },
            |ui| {
                ui.label(egui::RichText::new("Atelier").font(ui_kit::bold(20.0)));
                ui.label(
                    egui::RichText::new(t!(
                        "ui3-about-version",
                        version = env!("CARGO_PKG_VERSION")
                    ))
                    .font(ui_kit::mono(12.0))
                    .color(ui_kit::color::MUTED),
                );
                ui.label(t!("ui3-about-description"));
                ui.label(
                    egui::RichText::new(t!(
                        "ui3-about-license",
                        license = env!("CARGO_PKG_LICENSE")
                    ))
                    .color(ui_kit::color::LABEL),
                );
                ui_kit::link(ui, &t!("ui3-menu-website"), WEBSITE);
                ui_kit::link(ui, &t!("ui3-about-source"), REPOSITORY);
            },
        );
        if out.ok || out.cancel {
            self.workspace.about = false;
        }
    }

    /// Help › Keyboard Shortcuts: every menu command with a shortcut, the
    /// tools' keys and the other keys, filtered as you type.
    fn shortcuts_window(&mut self, ctx: &egui::Context) {
        let Some(mut filter) = self.workspace.shortcuts.take() else {
            return;
        };
        let rows = self.shortcut_rows(ctx);
        let folded = super::palette::fold(filter.trim());
        let mut escaped = false;
        let out = floating_dialog(
            ctx,
            DialogSpec {
                modal: false,
                footer: false,
                width: 520.0,
                resize: Some(420.0),
                // Typed names go to the filter, not to the tools.
                filter_field: true,
                ..DialogSpec::new(
                    "shortcuts",
                    t!("ui3-shortcuts-title"),
                    super::dialogs::panel_pos(ctx, "shortcuts"),
                )
            },
            |ui| {
                let field = ui_kit::text_field(
                    ui,
                    &t!("ui3-shortcuts-filter"),
                    &mut filter,
                    egui::Id::new("shortcuts-filter"),
                );
                // Esc in the filter closes the window too.
                escaped = field.response.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Escape));
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let tools = t!("palette-tools");
                        let mut group = None;
                        for (section, label, key) in &rows {
                            let haystack =
                                super::palette::fold(&format!("{section} {label} {key}"));
                            if !folded.is_empty() && !haystack.contains(&folded) {
                                continue;
                            }
                            if group != Some(section) {
                                group = Some(section);
                                ui.add_space(6.0);
                                ui_kit::section(ui, section);
                                // Said once, not on every row of a group.
                                if *section == tools {
                                    ui_kit::hint(ui, t!("ui5-shortcuts-cycle-note"));
                                }
                            }
                            ui.horizontal(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui_kit::kbd(ui, key);
                                        // A long list of tools ends with "…",
                                        // whole on hover.
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.add(egui::Label::new(label.as_str()).truncate())
                                            },
                                        );
                                    },
                                );
                            });
                        }
                    });
            },
        );
        if !out.cancel && !escaped {
            self.workspace.shortcuts = Some(filter);
        }
    }

    /// (section, what, keys) of every shortcut: the tools', the menus' (with
    /// the other keys that do the same), the other keys, and where an AZERTY
    /// keyboard has them elsewhere.
    pub(super) fn shortcut_rows(&self, ctx: &egui::Context) -> Vec<(String, String, String)> {
        struct Walk<'a> {
            ctx: &'a egui::Context,
            app: &'a AtelierApp,
            rows: Vec<(String, String, String)>,
            azerty: Vec<(String, String)>,
        }
        fn walk(w: &mut Walk, entries: &[MenuEntry], path: &str, section: &str) {
            for entry in entries {
                match entry {
                    MenuEntry::Submenu(label, sub) => {
                        walk(w, sub, &format!("{path} › {label}"), section);
                    }
                    MenuEntry::Item(label, _, Some(s), _)
                    | MenuEntry::Check(label, _, _, Some(s), _) => {
                        let what = match path.split_once(" › ") {
                            Some((_, rest)) => format!("{rest} › {label}"),
                            None => label.clone(),
                        };
                        let all: Vec<_> = std::iter::once(**s)
                            .chain(w.app.shortcut_twins(s))
                            .collect();
                        let key = all
                            .iter()
                            .map(|s| keys::shortcut(w.ctx, s))
                            .collect::<Vec<_>>()
                            .join(", ");
                        if let Some(azerty) = keys::azerty(w.ctx, s) {
                            w.azerty.push((what.clone(), azerty));
                        }
                        w.rows.push((section.to_owned(), what, key));
                    }
                    _ => {}
                }
            }
        }
        let mut rows = Vec::new();
        let tools = t!("palette-tools");
        // One row per key: the tools that share it, and Shift+key to go
        // from one to the next.
        let mut keyed: Vec<(Key, Vec<String>)> = Vec::new();
        for tool in Tool::ALL {
            let Some(k) = tool.shortcut() else { continue };
            match keyed.iter_mut().find(|(key, _)| *key == k) {
                Some((_, names)) => names.push(tool.name()),
                None => keyed.push((k, vec![tool.name()])),
            }
        }
        for (k, names) in keyed {
            let key = if names.len() > 1 {
                let next = keys::shortcut(ctx, &KeyboardShortcut::new(Modifiers::SHIFT, k));
                t!("ui4-shortcuts-tools-cycle", key = k.name(), next = next)
            } else {
                k.name().to_owned()
            };
            rows.push((tools.clone(), names.join(", "), key));
        }
        let mut w = Walk {
            ctx,
            app: self,
            rows,
            azerty: Vec::new(),
        };
        for (title, entries) in self.menus() {
            walk(&mut w, &entries, &title, &title);
        }
        let Walk {
            mut rows,
            mut azerty,
            ..
        } = w;
        let shortcut = |s: KeyboardShortcut| keys::shortcut(ctx, &s);
        let combo = |m: Modifiers, what: &str| keys::combo(ctx, m, what);
        let both = |a: String, b: String| format!("{a}, {b}");
        let (alt, shift, ctrl) = (Modifiers::ALT, Modifiers::SHIFT, Modifiers::COMMAND);
        let delete = both(keys::key(Key::Delete), keys::key(Key::Backspace));
        let space_click = format!("{}+{}", keys::key(Key::Space), t!("hint-key-click"));
        let more = [
            (
                t!("ui3-shortcuts-palette"),
                shortcut(super::palette::SHORTCUT_PALETTE),
            ),
            (t!("panels8-shortcut-screen-mode"), "F".to_owned()),
            (
                t!("ui9-shortcut-screen-mode-back"),
                shortcut(KeyboardShortcut::new(Modifiers::SHIFT, Key::F)),
            ),
            (t!("ui9-shortcut-rotate-view-hold"), "R".to_owned()),
            (t!("panel-swap-colors"), "X".to_owned()),
            (t!("panel-default-colors"), "D".to_owned()),
            (t!("ui3-shortcuts-brush-size"), "[ ]".to_owned()),
            (t!("input14-shortcuts-hardness"), combo(shift, "[ ]")),
            (
                t!("input14-shortcuts-brush-drag"),
                combo(alt, &t!("input14-key-right-drag")),
            ),
            (t!("input14-shortcuts-opacity"), "0–9".to_owned()),
            (t!("input14-shortcuts-flow"), combo(shift, "0–9")),
            (t!("input14-shortcuts-layer-step"), combo(alt, "[ ]")),
            (t!("input14-shortcuts-layer-edge"), combo(alt, ", .")),
            (t!("input14-shortcuts-blend-step"), combo(shift, "+ −")),
            (
                t!("input14-shortcuts-blend-letter"),
                combo(alt.plus(shift), &t!("input14-key-letter")),
            ),
            (t!("input14-shortcuts-channels"), combo(ctrl, "2–9")),
            // Not in the Layer menu.
            (
                t!("input6-menu-stamp-visible"),
                shortcut(super::SHORTCUT_STAMP_VISIBLE),
            ),
            (
                t!("input14-shortcuts-documents"),
                both(
                    shortcut(super::SHORTCUT_NEXT_DOCUMENT),
                    shortcut(super::SHORTCUT_PREVIOUS_DOCUMENT),
                ),
            ),
            (
                t!("input14-shortcuts-nudge"),
                both(t!("input14-key-arrows"), combo(shift, &t!("input14-key-arrows"))),
            ),
            (t!("input14-shortcuts-delete"), delete),
            (
                t!("input14-shortcuts-fill-keep"),
                both(
                    shortcut(super::SHORTCUT_FILL_PRIMARY_KEEP),
                    shortcut(super::SHORTCUT_FILL_SECONDARY_KEEP),
                ),
            ),
            (t!("ui3-shortcuts-pan"), keys::key(Key::Space)),
            (
                t!("input14-shortcuts-click-zoom"),
                both(combo(ctrl, &space_click), combo(alt, &space_click)),
            ),
            (
                t!("input14-shortcuts-wheel-zoom"),
                combo(alt, &t!("key-wheel")),
            ),
            (
                t!("input14-shortcuts-apply"),
                both(keys::key(Key::Enter), keys::key(Key::Escape)),
            ),
        ];
        let other = t!("ui3-shortcuts-other");
        rows.extend(
            more.into_iter()
                .map(|(what, key)| (other.clone(), what, key)),
        );
        // AZERTY: the [ ] keys are ^ $ (they need AltGr), ' is ù, and "/"
        // is typed with Shift.
        let brackets = |m: Modifiers| combo(m, "^ $");
        azerty.extend([
            (t!("ui3-shortcuts-brush-size"), "^ $".to_owned()),
            (t!("input14-shortcuts-hardness"), brackets(shift)),
            (t!("input14-shortcuts-layer-step"), brackets(alt)),
        ]);
        let section = t!("input14-shortcuts-azerty");
        rows.extend(
            azerty
                .into_iter()
                .map(|(what, key)| (section.clone(), what, key)),
        );
        rows
    }

    /// Drag handle on the side panel's left edge: its width, kept for the
    /// next sessions.
    pub(super) fn side_panel_grip(&mut self, ui: &mut egui::Ui, panel: Rect) {
        // Mostly inside the panel: the canvas takes the pointer outside.
        let grip = Rect::from_x_y_ranges(panel.left() - 2.0..=panel.left() + 4.0, panel.y_range());
        let response = ui
            .interact(grip, egui::Id::new("side-panel-grip"), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        // The width at the press, and where it was: the edge follows the
        // pointer, past a limit and back again.
        let start_id = egui::Id::new("side-panel-grip-start");
        if response.drag_started()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            ui.data_mut(|d| d.insert_temp(start_id, (panel.width(), origin.x)));
        }
        if response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            // From the width shown (less than the saved one in a narrow
            // window).
            let (width, x) = ui
                .data(|d| d.get_temp::<(f32, f32)>(start_id))
                .unwrap_or((panel.width(), panel.left()));
            let pointer = response.interact_pointer_pos().map_or(x, |p| p.x);
            let layout = &mut self.workspace.layout;
            layout.side_width = (width - (pointer - x)).clamp(SIDE_MIN, SIDE_MAX);
        }
        if response.drag_stopped() {
            self.workspace.save_layout();
        }
    }
}

/// Why the painting tools would refuse the active layer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PaintBlock {
    Locked,
    /// Hidden, or in a hidden group.
    Hidden,
}

/// Warning color: errors in the status bar and the alert.
pub(super) const WARNING: Color32 = Color32::from_rgb(0xf0, 0xb4, 0x5a);

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    /// A window of `size` with a 512 × 512 image, or none.
    fn app(size: [f32; 2], with_doc: bool) -> Harness<'static, AtelierApp> {
        i18n::set_lang(Lang::En);
        let mut h = Harness::builder().with_size(size).build_eframe(move |cc| {
            let mut app = AtelierApp::new(cc, None);
            if with_doc {
                let img = image::RgbaImage::from_pixel(512, 512, image::Rgba([90, 120, 200, 255]));
                app.doc = Some(Document::new(img, None));
            }
            app
        });
        h.run_steps(3);
        h
    }

    fn click(h: &mut Harness<'static, AtelierApp>, at: Pos2) {
        h.hover_at(at);
        h.run_steps(1);
        h.drag_at(at);
        h.run_steps(1);
        h.drop_at(at);
        h.run_steps(2);
    }

    /// A small laptop (1366 × 768 less the taskbar): every tool is on
    /// screen, in two columns.
    #[test]
    fn every_tool_is_visible_on_a_low_window() {
        let mut h = app([1366.0, 728.0], true);
        h.run_steps(2);
        let window = h.ctx.content_rect();
        for (index, _) in Tool::GROUPS.iter().enumerate() {
            let tool = h.state().group_shown(index);
            // The toolbar's slot (the options bar names the active tool too).
            let slot = h
                .get_all_by_label(&tool.name())
                .map(|n| n.rect())
                .find(|r| r.left() < 100.0)
                .expect("in the toolbar");
            assert!(window.contains_rect(slot), "{} at {slot:?}", tool.name());
        }
        // A tall window keeps one column.
        assert_eq!(toolbar::columns(1100.0), 1);
        assert_eq!(toolbar::columns(600.0), 2);
    }

    /// 1366 × 768 at 125 % (1093 × 614 points): the two columns are packed,
    /// so the last tools (Hand, Zoom) are above the colors, not scrolled out.
    #[test]
    fn two_columns_pack_the_tools_on_a_scaled_laptop() {
        let mut h = app([1093.0, 614.0], true);
        h.run_steps(2);
        // Above the colors (40) and the status bar (28).
        let bottom = h.ctx.content_rect().bottom() - 28.0 - 40.0;
        for tool in [Tool::Hand, Tool::Zoom] {
            let slot = h
                .get_all_by_label(&tool.name())
                .map(|n| n.rect())
                .find(|r| r.left() < 100.0)
                .expect("in the toolbar");
            assert!(slot.bottom() <= bottom, "{} at {slot:?}", tool.name());
        }
    }

    /// The Move tool's bar during Free Transform shows the transform's
    /// options instead of Auto-Select, and never splits Apply from Cancel,
    /// whatever the width.
    #[test]
    fn the_move_bar_keeps_its_items_and_apply_next_to_cancel() {
        for width in [1600.0, 1366.0, 1024.0, 820.0] {
            let mut h = app([width, 768.0], true);
            h.state_mut().set_tool(Tool::Transform);
            h.run_steps(2);
            assert!(h.query_by_label(&t!("input3-auto-select")).is_some());
            h.state_mut()
                .run(Action::Transform(transform::Command::Free));
            h.run_steps(3);
            assert!(h.query_by_label(&t!("input3-auto-select")).is_none());
            let in_bar = |h: &Harness<'static, AtelierApp>, label: &str| {
                h.get_all_by_label(label)
                    .map(|n| n.rect())
                    .find(|r| r.top() < 40.0 + 3.0 * 46.0)
                    .unwrap_or_else(|| panic!("{label} in the options bar at {width}"))
            };
            let apply = in_bar(&h, &t!("options-apply"));
            let cancel = in_bar(&h, &t!("dialog-cancel"));
            assert!(
                (apply.center().y - cancel.center().y).abs() < 4.0,
                "{width}: {apply:?} {cancel:?}"
            );
            assert!(apply.left() > cancel.left(), "{width}");
        }
    }

    /// The Layer menu, taller than a small laptop's window, scrolls instead
    /// of covering the menu bar.
    #[test]
    fn a_tall_menu_stays_below_the_menu_bar() {
        let mut h = app([1280.0, 620.0], true);
        let menu_bar = |h: &Harness<'static, AtelierApp>, label: &str| {
            h.get_all_by_label(label)
                .map(|n| n.rect())
                .find(|r| r.top() < ui_kit::chrome::TITLE_BAR)
                .expect("in the menu bar")
        };
        let layer = menu_bar(&h, &t!("menu-layer")).center();
        click(&mut h, layer);
        h.run_steps(2);
        let first = h
            .get_all_by_label_contains(&t!("menu-layer-new-submenu"))
            .map(|n| n.rect())
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("Layer › New");
        assert!(first.top() >= ui_kit::chrome::TITLE_BAR, "{first:?}");
        let window = h.ctx.content_rect();
        let last = t!("menu-layer-split");
        // The last item is reachable: listed, inside the window once scrolled.
        let item = h.get_by_label_contains(&last);
        item.scroll_to_me();
        h.run_steps(3);
        let rect = h.get_by_label_contains(&last).rect();
        assert!(rect.bottom() <= window.bottom(), "{rect:?}");
        // And it runs.
        click(&mut h, rect.center());
        assert!(h.state().split_open);
    }

    #[test]
    fn tab_hides_the_panels_and_shift_tab_the_side_panel() {
        let mut h = app([1280.0, 800.0], true);
        let layers = t!("panel-layers");
        assert!(h.query_by_label(&layers).is_some());
        h.key_press(Key::Tab);
        h.run_steps(2);
        assert!(h.state().workspace.hide_all);
        assert!(h.query_by_label(&layers).is_none());
        assert!(h.query_by_label(&Tool::Brush.name()).is_none());
        h.key_press(Key::Tab);
        h.run_steps(2);
        assert!(h.query_by_label(&Tool::Brush.name()).is_some());
        h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
        h.run_steps(2);
        assert!(h.query_by_label(&layers).is_none());
        assert!(h.query_by_label(&Tool::Brush.name()).is_some());
        assert!(h.ctx.memory(|m| m.focused()).is_none());
        // Window › Layers brings it back.
        h.state_mut()
            .run(Action::Workspace(Command::LayersPanel));
        h.run_steps(2);
        assert!(h.query_by_label(&layers).is_some());
    }

    #[test]
    fn the_window_menu_lists_every_panel_in_the_languages_order() {
        for lang in [Lang::En, Lang::Fr] {
            let h = app([1280.0, 800.0], true);
            i18n::set_lang(lang);
            let labels: Vec<String> = h
                .state()
                .window_menu()
                .iter()
                .take_while(|e| !matches!(e, MenuEntry::Separator))
                .filter_map(|e| match e {
                    MenuEntry::Check(label, ..) => Some(label.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(labels.len(), 10);
            assert!(labels.contains(&t!("panel-layers")));
            assert!(labels.contains(&t!("panel-properties")));
            let mut sorted = labels.clone();
            sorted.sort_by_key(|l| super::super::palette::fold(l));
            assert_eq!(labels, sorted, "{}", lang.code());
        }
        i18n::set_lang(Lang::En);
    }

    #[test]
    fn open_recent_opens_and_clears() {
        let dir = crate::testing::test_dir("ui3-recent");
        let path = dir.join("recent.png");
        image::RgbaImage::from_pixel(8, 6, image::Rgba([1, 2, 3, 255]))
            .save(&path)
            .unwrap();
        let mut h = app([1280.0, 800.0], false);
        h.state_mut().recent = crate::recent::Recent::with_paths(vec![path.clone()]);
        let menu = h.state().recent_menu();
        assert!(matches!(&menu[0], MenuEntry::Item(label, true, _, _) if label == "recent.png"));
        h.state_mut().run(Action::Workspace(Command::OpenRecent(0)));
        h.run_steps(2);
        assert_eq!(h.state().doc.as_ref().map(Document::width), Some(8));
        // Asked first: Enter clears.
        h.state_mut().run(Action::Workspace(Command::ClearRecent));
        h.run_steps(2);
        assert!(!h.state().recent.paths().is_empty());
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert!(h.state().recent.paths().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A recent file that is gone leaves both lists (the menu's too); a
    /// RAW file, which opens later through Camera Raw, stays.
    #[test]
    fn a_missing_recent_file_leaves_the_menu_and_a_raw_one_stays() {
        let dir = crate::testing::test_dir("ui4-recent");
        let gone = dir.join("gone.png");
        let raw = dir.join("photo.dng");
        std::fs::write(&raw, b"not really a raw file").unwrap();
        let mut h = app([1280.0, 800.0], false);
        h.state_mut().recent = crate::recent::Recent::with_paths(vec![gone, raw.clone()]);
        h.state_mut().run(Action::Workspace(Command::OpenRecent(0)));
        h.run_steps(2);
        assert_eq!(h.state().recent.paths(), std::slice::from_ref(&raw));
        h.state_mut().run(Action::Workspace(Command::OpenRecent(0)));
        h.run_steps(2);
        assert_eq!(h.state().recent.paths(), [raw]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An image dropped on an open document is placed, on the tab bar as
    /// on the canvas: where an OS drag ends is known on no platform.
    #[test]
    fn a_drop_on_the_tabs_or_on_the_canvas_places() {
        let dir = crate::testing::test_dir("ui4-drop");
        let path = dir.join("dropped.png");
        image::RgbaImage::from_pixel(8, 6, image::Rgba([1, 2, 3, 255]))
            .save(&path)
            .unwrap();
        #[derive(Debug)]
        struct Dropped(PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                std::fs::read(&self.0).map_err(|e| e.to_string())
            }
        }
        let mut h = app([1280.0, 800.0], true);
        let drop = |h: &mut Harness<'static, AtelierApp>, at: Pos2| {
            h.hover_at(at);
            h.run_steps(1);
            h.input_mut()
                .dropped_files
                .push(std::sync::Arc::new(Dropped(path.clone())));
            h.run_steps(3);
            // Placed through Free Transform: Enter places it.
            if h.state().transform_pending() {
                h.key_press(Key::Enter);
                h.run_steps(2);
            }
        };
        // The tab strip, under the title and options bars.
        let tabs = h.state().tab_count();
        let layers = h.state().doc.as_ref().map_or(0, |d| d.layers.len());
        drop(&mut h, pos2(400.0, 40.0 + 46.0 + 17.0));
        drop(&mut h, pos2(500.0, 400.0));
        assert_eq!(h.state().tab_count(), tabs);
        let after = h.state().doc.as_ref().map_or(0, |d| d.layers.len());
        assert_eq!(after, layers + 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Several files that fail together are all reported.
    #[test]
    fn failures_at_once_are_all_in_the_alert() {
        let mut h = app([1280.0, 800.0], false);
        h.state_mut().report_error("first");
        h.state_mut().report_error("second");
        let alert = h.state().workspace.alert.clone().unwrap_or_default();
        assert!(
            alert.contains("first") && alert.contains("second"),
            "{alert}"
        );
    }

    #[test]
    fn a_failed_open_is_reported_in_an_alert() {
        let mut h = app([1280.0, 800.0], false);
        let path = crate::testing::root().join("ui3-missing.png");
        h.state_mut().open_path(&path);
        h.run_steps(3);
        assert!(h.state().workspace.alert.is_some());
        assert!(h.state().modal_open());
        // Enter is OK.
        h.key_press(Key::Enter);
        h.run_steps(2);
        assert!(h.state().workspace.alert.is_none());
        // The status keeps it, in the warning color, with the name only.
        assert!(h.state().status.contains("ui3-missing.png"));
        assert!(!h.state().status.contains(&path.display().to_string()) || cfg!(windows));
    }

    #[test]
    fn help_shows_the_shortcuts_and_the_version() {
        let mut h = app([1280.0, 800.0], true);
        let rows = h.state().shortcut_rows(&h.ctx.clone());
        let save = keys::shortcut(&h.ctx, &SHORTCUT_SAVE);
        assert!(
            rows.iter()
                .any(|(_, what, key)| *what == t!("menu-file-save") && *key == save)
        );
        assert!(
            rows.iter()
                .any(|(_, what, key)| *what == Tool::Brush.name() && key == "B")
        );
        h.state_mut().run(Action::Workspace(Command::About));
        h.run_steps(3);
        let version = t!("ui3-about-version", version = env!("CARGO_PKG_VERSION"));
        assert!(h.query_by_label(&version).is_some());
    }

    /// History and Channels, opened together, don't cover each other, and
    /// stay above the status bar.
    #[test]
    fn floating_panels_open_side_by_side() {
        let mut h = app([1366.0, 728.0], true);
        // Channels floating (not beside the Layers).
        h.state_mut().workspace.layout.dock.column[1].tabs.retain(|&p| p == Panel::Layers);
        h.state_mut().run(Action::History);
        h.run_steps(3);
        h.state_mut().run(Action::Channels);
        h.run_steps(3);
        h.state_mut()
            .run(Action::Automate(actions_panel::Command::Panel));
        h.run_steps(3);
        let rect = |id: &str| {
            h.ctx
                .memory(|m| m.area_rect(egui::Id::new(id)))
                .unwrap_or_else(|| panic!("{id} shown"))
        };
        let (history, channels, actions) = (rect("history"), rect("channels"), rect("actions"));
        assert!(!history.intersects(channels), "{history:?} {channels:?}");
        assert!(!actions.intersects(channels) && !actions.intersects(history));
        let status_top = h.ctx.content_rect().bottom() - 28.0;
        for r in [history, channels, actions] {
            assert!(r.bottom() <= status_top, "{r:?}");
            assert!(r.top() >= 40.0 + 46.0, "{r:?}");
        }
    }

    /// Dragging the border between Properties and Layers gives the Layers
    /// more room; a double click fits them again.
    #[test]
    fn the_layers_split_is_dragged() {
        let mut h = app([1280.0, 800.0], true);
        let heading = h.get_by_label(&t!("panel-layers")).rect();
        // The border is the gap above the Layers' tab strip (their tab
        // 3 px down in it).
        let at = pos2(heading.center().x, heading.top() - 3.0 - ui_kit::chrome::GAP / 2.0);
        h.hover_at(at);
        h.run_steps(1);
        h.drag_at(at);
        h.run_steps(1);
        h.hover_at(at - vec2(0.0, 120.0));
        h.run_steps(1);
        h.drop_at(at - vec2(0.0, 120.0));
        h.run_steps(2);
        let dock = &h.state().workspace.layout.dock;
        let layers = dock.find(Panel::Layers).map(|(loc, _)| dock.group(loc).share);
        assert!(matches!(layers, Some(Some(_))), "the split moved: {layers:?}");
        let moved = h.get_by_label(&t!("panel-layers")).rect();
        assert!(moved.top() < heading.top() - 100.0, "{moved:?}");
    }

    /// A split dragged on a tall screen (most of the panel for the Layers)
    /// still leaves the Properties their name field, whole, in a small
    /// window (down to the end of a section: none cut through).
    #[test]
    fn a_saved_split_keeps_room_for_the_properties() {
        let mut h = app([1280.0, 720.0], true);
        h.state_mut().workspace.layout.dock.column[1].share = Some(1.0);
        h.run_steps(3);
        let properties = h.get_by_label(&t!("panel-properties")).rect();
        let layers = h.get_by_label(&t!("panel-layers")).rect();
        let name = h
            .query_all_by_label(&t!("panel-name"))
            .map(|n| n.rect())
            .find(|r| r.top() > properties.bottom())
            .expect("the name field");
        assert!(
            name.bottom() <= layers.top() - ui_kit::chrome::GAP,
            "{properties:?} {name:?} {layers:?}"
        );
    }

    /// With many layers on a low panel, the default split shows 3 rows,
    /// not 5, and leaves the Properties their room.
    #[test]
    fn many_layers_on_a_small_screen_leave_room_for_the_properties() {
        let mut h = app([1093.0, 614.0], true);
        for _ in 0..7 {
            h.state_mut().run(Action::NewLayer);
        }
        h.run_steps(3);
        let properties = h.get_by_label(&t!("panel-properties")).rect();
        let layers = h.get_by_label(&t!("panel-layers")).rect();
        assert!(
            layers.top() - properties.top() >= 200.0,
            "{properties:?} {layers:?}"
        );
    }

    /// A wide side panel, saved on a large screen, leaves a narrow window's
    /// canvas its room (and comes back when the window grows).
    #[test]
    fn a_saved_side_width_leaves_room_for_the_canvas() {
        let mut h = app([800.0, 700.0], true);
        h.state_mut().workspace.layout.side_width = SIDE_MAX;
        h.run_steps(3);
        let layers = h.get_by_label(&t!("panel-layers")).rect();
        let toolbar = toolbar::width(toolbar::columns(700.0 - 40.0 - 46.0 - 28.0));
        assert!(layers.left() >= toolbar + 360.0 - 1.0, "{layers:?}");
        assert_eq!(h.state().workspace.layout.side_width, SIDE_MAX);
    }

    /// The side panel is wider when its edge is dragged, within limits.
    #[test]
    fn the_side_panel_is_resized() {
        let mut h = app([1280.0, 800.0], true);
        let edge = h.ctx.content_rect().right() - ui_kit::chrome::GAP - SIDE_WIDTH + 2.0;
        let at = pos2(edge, 400.0);
        h.hover_at(at);
        h.run_steps(1);
        h.drag_at(at);
        h.run_steps(1);
        h.hover_at(at - vec2(400.0, 0.0));
        h.run_steps(1);
        h.drop_at(at - vec2(400.0, 0.0));
        h.run_steps(2);
        assert_eq!(h.state().workspace.layout.side_width, SIDE_MAX);
        h.state_mut()
            .run(Action::Workspace(Command::ResetWorkspace));
        assert_eq!(h.state().workspace.layout.side_width, SIDE_WIDTH);
    }

    #[test]
    fn the_start_screen_offers_new() {
        let mut h = app([1280.0, 800.0], false);
        let new = h
            .get_by_label(&t!("artboard-menu-new-document"))
            .rect()
            .center();
        click(&mut h, new);
        assert!(h.state().new_doc.is_open());
    }
}
