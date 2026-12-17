//! Draws the panels' arrangement (see `dock`): the column's groups, stacked
//! with a splitter between two, the floating groups, their tab strips, and
//! a tab or group being dragged with the places it can be dropped lit.

use super::dialogs::{DialogSpec, floating_dialog};
use super::dock::{Dock, Group, Panel, Target};
use super::right_panel::{BLOCK_GAP, HEADING_HEIGHT, paint_block, panel_line};
use super::*;
use egui::{Align2, Id, LayerId, Order, Ui, UiBuilder};
use ui_kit::color;

/// Height of a group's tab strip.
pub(super) const STRIP: f32 = HEADING_HEIGHT;
/// Least body of a panel other than Properties and Layers.
const MIN_BODY: f32 = 60.0;
/// Half the height of the drop zone between two groups of the column.
const EDGE: f32 = 7.0;
/// A floating group's width at first.
const FLOAT_WIDTH: f32 = 282.0;
/// Height of a tab, in its strip.
const TAB_HEIGHT: f32 = 22.0;

/// A panel's content, in its group: `height`, the body height it wants
/// when floating (`None`: as high as its content).
pub(super) fn panel_body(
    ui: &mut Ui,
    panel: Panel,
    height: Option<f32>,
    body: impl FnOnce(&mut Ui),
) {
    if let Some(h) = height {
        ui.ctx().data_mut(|d| d.insert_temp(wanted_id(panel), h));
    }
    body(ui);
}

fn wanted_id(panel: Panel) -> Id {
    Id::new(("dock-wanted", panel.key()))
}

/// Body height of a floating group whose front tab is `panel`, at first.
fn float_body(ctx: &egui::Context, panel: Panel) -> Option<f32> {
    match panel {
        Panel::Properties => Some(420.0),
        Panel::Layers => Some(340.0),
        // As high as their content.
        Panel::Channels | Panel::Paths | Panel::Swatches => None,
        _ => Some(
            ctx.data(|d| d.get_temp::<f32>(wanted_id(panel)))
                .unwrap_or(200.0),
        ),
    }
}

fn float_width(panel: Panel) -> f32 {
    match panel {
        Panel::Properties | Panel::Layers => 300.0,
        Panel::Actions => 300.0,
        _ => FLOAT_WIDTH,
    }
}

/// What is dragged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Dragged {
    Tab(Panel),
    Group(u32),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Drag {
    pub what: Dragged,
    /// From the dragged tab's (or strip's) top left corner to the pointer.
    grab: Vec2,
}

/// A place to drop, as laid out this frame.
#[derive(Clone, Debug)]
enum Zone {
    /// Among a group's tabs: `edges`, the left of each tab, then the right
    /// of the last.
    Strip {
        rect: Rect,
        group: u32,
        edges: Vec<f32>,
    },
    /// On a group: added as its last tab.
    Body { rect: Rect, group: u32, tabs: usize },
    /// Between two groups of the column (or above the first, below the
    /// last): a new group there.
    Edge {
        rect: Rect,
        index: usize,
        line: Rect,
    },
}

impl Zone {
    fn rect(&self) -> Rect {
        match self {
            Zone::Strip { rect, .. } | Zone::Body { rect, .. } | Zone::Edge { rect, .. } => *rect,
        }
    }

    fn group(&self) -> Option<u32> {
        match self {
            Zone::Strip { group, .. } | Zone::Body { group, .. } => Some(*group),
            Zone::Edge { .. } => None,
        }
    }

    /// Where a drop at `p` goes, and what to light.
    fn target(&self, p: Pos2) -> (Target, Lit) {
        match self {
            Zone::Strip { rect, group, edges } => {
                let mids: Vec<f32> = edges.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect();
                let index = mids.iter().filter(|&&m| m < p.x).count();
                let x = edges.get(index).copied().unwrap_or(rect.left() + 4.0);
                let bar = Rect::from_x_y_ranges(
                    x - 1.0..=x + 1.0,
                    rect.top() + 3.0..=rect.bottom() - 3.0,
                );
                (
                    Target::Tab {
                        group: *group,
                        index,
                    },
                    Lit::Strip(*rect, bar),
                )
            }
            Zone::Body { rect, group, tabs } => (
                Target::Tab {
                    group: *group,
                    index: *tabs,
                },
                Lit::Group(*rect),
            ),
            Zone::Edge { index, line, .. } => (Target::Column { index: *index }, Lit::Line(*line)),
        }
    }
}

/// What is lit under a dragged tab.
#[derive(Clone, Copy, Debug)]
enum Lit {
    Strip(Rect, Rect),
    Group(Rect),
    Line(Rect),
    Float(Rect),
}

/// The dock's state for the session: drags, and where things were drawn.
#[derive(Default)]
pub(super) struct DockUi {
    pub drag: Option<Drag>,
    /// A floating group moved by its strip.
    moving: Option<u32>,
    column_zones: Vec<Zone>,
    float_zones: Vec<(LayerId, Zone)>,
    /// The panels drawn this frame.
    drawn: Vec<Panel>,
    /// Each floating group's key, as last drawn.
    keys: Vec<(Panel, u32)>,
    /// The panels' flags (open or not) as last set from the arrangement.
    synced: Vec<(Panel, bool)>,
    /// The arrangement as last saved.
    saved: Option<Dock>,
    /// A splitter dragged: its groups' ids, their heights and the pointer
    /// at the press.
    split: Option<(u32, u32, f32, f32, f32)>,
}

/// What a tab strip asks for.
enum Ask {
    Activate(u32, usize),
    Drag(Dragged, Vec2),
    Collapse(u32),
    Close(Panel),
    CloseGroup(u32),
}

/// A group's tab strip in `strip`: its tabs, then the room left (for the
/// front panel's buttons). `moves`: dragging the empty part drags the
/// group (in the column; a floating group moves with its window).
fn tab_strip(
    ui: &mut Ui,
    strip: Rect,
    group: &Group,
    dragged: Option<Dragged>,
    moves: bool,
    asks: &mut Vec<Ask>,
) -> (Rect, Zone) {
    let font = ui_kit::medium(ui_kit::TEXT_SIZE);
    let titles: Vec<String> = group.tabs.iter().map(|p| p.title()).collect();
    let wanted: Vec<f32> = titles
        .iter()
        .map(|t| {
            ui.painter()
                .layout_no_wrap(t.clone(), font.clone(), color::TEXT)
                .size()
                .x
                + 16.0
        })
        .collect();
    // Narrower when they don't fit, their names cut.
    let room = (strip.width() - 8.0).max(0.0);
    let total: f32 = wanted.iter().sum::<f32>() + 2.0 * wanted.len().saturating_sub(1) as f32;
    let k = if total > room { room / total } else { 1.0 };
    let mut x = strip.left() + 4.0;
    let mut edges = Vec::new();
    for (i, (&panel, title)) in group.tabs.iter().zip(&titles).enumerate() {
        let w = (wanted[i] * k)
            .max(24.0)
            .min(strip.right() - 4.0 - x)
            .max(0.0);
        let tab = Rect::from_min_size(
            pos2(x, strip.center().y - TAB_HEIGHT / 2.0),
            vec2(w, TAB_HEIGHT),
        );
        edges.push(x);
        x += w + 2.0;
        let front = i == group.active;
        let response = ui.interact(
            tab,
            Id::new(("dock-tab", panel.key())),
            Sense::click_and_drag(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, front, title)
        });
        let away = dragged == Some(Dragged::Tab(panel));
        let fill = if front {
            color::RAISED
        } else if response.hovered() {
            color::BG3
        } else {
            Color32::TRANSPARENT
        };
        let text = if front { color::TEXT } else { color::LABEL };
        let (fill, text) = if away {
            (fill.gamma_multiply(0.4), text.gamma_multiply(0.4))
        } else {
            (fill, text)
        };
        ui.painter().rect_filled(tab, 6.0, fill);
        let galley = ui
            .painter()
            .layout_no_wrap(title.clone(), font.clone(), text);
        let at = pos2(
            (tab.center().x - galley.size().x / 2.0).max(tab.left() + 8.0),
            tab.center().y - galley.size().y / 2.0,
        );
        ui.painter()
            .with_clip_rect(tab.shrink2(vec2(4.0, 0.0)).intersect(ui.clip_rect()))
            .galley(at, galley, text);
        if response.double_clicked() {
            asks.push(Ask::Collapse(group.id));
        } else if response.clicked() {
            asks.push(Ask::Activate(group.id, i));
        }
        if response.drag_started()
            && let Some(press) = ui.input(|i| i.pointer.press_origin())
        {
            asks.push(Ask::Drag(Dragged::Tab(panel), press - tab.min));
        }
        response.context_menu(|ui| tab_menu(ui, Some(panel), group, asks));
    }
    edges.push(x - 2.0);
    ui.painter()
        .hline(strip.x_range(), strip.bottom() - 0.5, panel_line());
    // The rest of the strip: double click (un)collapses the group; in the
    // column, dragging it drags the group.
    let rest = Rect::from_min_max(pos2(x.min(strip.right()), strip.top()), strip.max);
    let sense = if moves {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let response = ui.interact(rest, Id::new(("dock-strip", group.id)), sense);
    if response.double_clicked() {
        asks.push(Ask::Collapse(group.id));
    }
    if response.drag_started()
        && let Some(press) = ui.input(|i| i.pointer.press_origin())
    {
        asks.push(Ask::Drag(Dragged::Group(group.id), press - strip.min));
    }
    response.context_menu(|ui| tab_menu(ui, None, group, asks));
    let zone = Zone::Strip {
        rect: strip,
        group: group.id,
        edges,
    };
    (rest, zone)
}

/// A tab's (or a strip's) menu: close it, close its group, collapse.
fn tab_menu(ui: &mut Ui, panel: Option<Panel>, group: &Group, asks: &mut Vec<Ask>) {
    if let Some(panel) = panel
        && ui.button(t!("dock-close-tab")).clicked()
    {
        asks.push(Ask::Close(panel));
        ui.close();
    }
    if ui.button(t!("dock-close-group")).clicked() {
        asks.push(Ask::CloseGroup(group.id));
        ui.close();
    }
    let fold = if group.collapsed {
        t!("dock-expand")
    } else {
        t!("dock-collapse")
    };
    if ui.button(fold).clicked() {
        asks.push(Ask::Collapse(group.id));
        ui.close();
    }
}

/// What a group of the column wants: collapsed to its strip; its share
/// as dragged; its height fitted to its content; its least height.
#[derive(Clone, Copy, Debug)]
pub(super) struct Need {
    pub collapsed: bool,
    pub share: Option<f32>,
    pub natural: Option<f32>,
    pub min: f32,
}

/// The groups' places in the column `full`, `gap` apart: collapsed ones
/// as high as their strip; the others as dragged, or fitted to their
/// content, those that are neither sharing what is left. Short of room,
/// they give up room down to their least height, then down to their strip:
/// every strip stays in sight.
pub(super) fn column_layout(full: Rect, needs: &[Need], gap: f32) -> Vec<Rect> {
    let n = needs.len();
    if n == 0 {
        return Vec::new();
    }
    let room = (full.height() - gap * (n - 1) as f32).max(0.0);
    let mut h: Vec<f32> = needs
        .iter()
        .map(|g| match (g.collapsed, g.share, g.natural) {
            (true, ..) => STRIP,
            (false, Some(s), _) => s * full.height(),
            (false, None, Some(natural)) => natural,
            (false, None, None) => 0.0,
        })
        .collect();
    let open: Vec<usize> = (0..n).filter(|&i| !needs[i].collapsed).collect();
    let flexible: Vec<usize> = open
        .iter()
        .copied()
        .filter(|&i| needs[i].share.is_none() && needs[i].natural.is_none())
        .collect();
    let sized: f32 = h.iter().sum();
    if !flexible.is_empty() {
        let each = (room - sized) / flexible.len() as f32;
        for &i in &flexible {
            h[i] = each.max(needs[i].min);
        }
    } else if let Some(&first) = open.first()
        && sized < room
    {
        // What is left goes to the first.
        h[first] += room - sized;
    }
    // Too high: down to their least heights, then to their strips.
    for floor in [|g: &Need| g.min, |_: &Need| STRIP] {
        let over = h.iter().sum::<f32>() - room;
        if over <= 0.0 {
            break;
        }
        let spare: f32 = open
            .iter()
            .map(|&i| (h[i] - floor(&needs[i])).max(0.0))
            .sum();
        if spare <= 0.0 {
            continue;
        }
        let k = (over / spare).min(1.0);
        for &i in &open {
            let s = (h[i] - floor(&needs[i])).max(0.0);
            h[i] -= s * k;
        }
    }
    let mut y = full.top();
    h.iter()
        .map(|&h| {
            let r = Rect::from_x_y_ranges(full.x_range(), y..=y + h);
            y += h + gap;
            r
        })
        .collect()
}

impl AtelierApp {
    /// Before the panels are drawn: the panels opened or closed by their
    /// flags (`history.open`…) since, the drop zones forgotten.
    pub(super) fn dock_begin(&mut self) {
        let mut flags = Vec::new();
        for panel in Panel::ALL {
            if let Some(flag) = self.panel_flag(panel) {
                flags.push((panel, *flag));
            }
        }
        let ws = &mut self.workspace;
        for (panel, flag) in flags {
            let last = ws.dock_ui.synced.iter().find(|s| s.0 == panel).map(|s| s.1);
            if last.is_some_and(|l| l != flag) && flag != ws.layout.dock.is_open(panel) {
                if flag {
                    ws.layout.dock.open(panel);
                } else {
                    ws.layout.dock.close(panel);
                }
            }
        }
        let ui = &mut ws.dock_ui;
        ui.column_zones.clear();
        ui.float_zones.clear();
        ui.drawn.clear();
        self.sync_panel_flags();
    }

    /// The panels' flags, from the arrangement.
    fn sync_panel_flags(&mut self) {
        let mut synced = Vec::new();
        for panel in Panel::ALL {
            let open = self.workspace.layout.dock.is_open(panel);
            if let Some(flag) = self.panel_flag(panel) {
                *flag = open;
                synced.push((panel, open));
            }
        }
        self.workspace.dock_ui.synced = synced;
    }

    /// Whether a panel is open (its flag, for those that keep one: it may
    /// have been set since the last frame).
    pub(super) fn panel_open(&self, panel: Panel) -> bool {
        match panel {
            Panel::Properties | Panel::Layers => self.workspace.layout.dock.is_open(panel),
            Panel::Channels => self.channels.open,
            Panel::Paths => self.vector.panel.open,
            Panel::History => self.history.open,
            Panel::Navigator => self.navigator.open,
            Panel::Histogram => self.hist_panel.open,
            Panel::Info => self.info.open,
            Panel::Actions => self.actions.open,
            Panel::Swatches => self.colors.panel_open,
        }
    }

    /// Whether a panel is open, for those that keep it.
    fn panel_flag(&mut self, panel: Panel) -> Option<&mut bool> {
        match panel {
            Panel::Properties | Panel::Layers => None,
            Panel::Channels => Some(&mut self.channels.open),
            Panel::Paths => Some(&mut self.vector.panel.open),
            Panel::History => Some(&mut self.history.open),
            Panel::Navigator => Some(&mut self.navigator.open),
            Panel::Histogram => Some(&mut self.hist_panel.open),
            Panel::Info => Some(&mut self.info.open),
            Panel::Actions => Some(&mut self.actions.open),
            Panel::Swatches => Some(&mut self.colors.panel_open),
        }
    }

    /// The column's groups, in the side panel.
    pub(super) fn dock_column(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let groups = self.workspace.layout.dock.column.clone();
        let (layers, layers_min, compact) = self.layers_room(ui, full);
        let props_min = Self::properties_min();
        let needs: Vec<Need> = groups
            .iter()
            .map(|g| Need {
                collapsed: g.collapsed,
                share: g.share,
                natural: (g.front() == Some(Panel::Layers)).then_some(layers),
                min: g
                    .tabs
                    .iter()
                    .map(|p| match p {
                        Panel::Properties => props_min,
                        Panel::Layers => layers_min,
                        _ => STRIP + MIN_BODY,
                    })
                    .fold(STRIP, f32::max),
            })
            .collect();
        let rects = column_layout(full, &needs, BLOCK_GAP);
        let dragged = self.workspace.dock_ui.drag.map(|d| d.what);
        let mut asks = Vec::new();
        let mut zones = Vec::new();
        // From the bottom: a double click in the Layers focuses the Name
        // field in the Properties in the same frame.
        for (g, &r) in groups.iter().zip(&rects).rev() {
            paint_block(ui, r);
            let strip = Rect::from_min_size(r.min, vec2(r.width(), STRIP.min(r.height())));
            let (rest, zone) = tab_strip(ui, strip, g, dragged, true, &mut asks);
            zones.push(Zone::Body {
                rect: r,
                group: g.id,
                tabs: g.tabs.len(),
            });
            zones.push(zone);
            let Some(front) = g.front() else { continue };
            let mut buttons = ui.new_child(
                UiBuilder::new()
                    .max_rect(rest.shrink2(vec2(6.0, 0.0)))
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            match front {
                Panel::Properties => self.properties_strip(&mut buttons),
                Panel::Layers => self.layers_strip(&mut buttons, compact && !g.collapsed),
                _ => {}
            }
            if g.collapsed || r.height() < STRIP + 2.0 {
                continue;
            }
            let body = Rect::from_min_max(pos2(r.left(), strip.bottom()), r.max);
            let mut child =
                ui.new_child(UiBuilder::new().max_rect(body).id_salt(("dock-body", g.id)));
            child.set_clip_rect(body.shrink(1.0).intersect(ui.clip_rect()));
            self.dock_body(front, &mut child, compact, true);
        }
        self.column_splitters(ui, full, &groups, &rects, &needs);
        // Between the groups, above the first and below the last: a new
        // group there.
        let x = full.x_range();
        let line = |y: f32| Rect::from_x_y_ranges(x.shrink(6.0), y - 1.5..=y + 1.5);
        for i in 0..=rects.len() {
            let y = match i {
                0 => full.top(),
                i if i == rects.len() => rects[i - 1].bottom() + BLOCK_GAP / 2.0,
                i => (rects[i - 1].bottom() + rects[i].top()) / 2.0,
            };
            let y = y.min(full.bottom() - 2.0);
            let mut rect = Rect::from_x_y_ranges(x, y - EDGE..=y + EDGE);
            // Below the last: all the room left.
            if i == rects.len() {
                rect.max.y = rect.max.y.max(full.bottom());
            }
            zones.push(Zone::Edge {
                rect,
                index: i,
                line: line(y),
            });
        }
        self.workspace.dock_ui.column_zones = zones;
        self.dock_asks(asks);
    }

    /// The borders between two expanded groups: dragging one gives the
    /// group below more room (kept for the next sessions), a double click
    /// fits it to its content again.
    fn column_splitters(
        &mut self,
        ui: &mut Ui,
        full: Rect,
        groups: &[Group],
        rects: &[Rect],
        needs: &[Need],
    ) {
        for i in 1..groups.len() {
            let (up, down) = (&groups[i - 1], &groups[i]);
            if up.collapsed || down.collapsed {
                continue;
            }
            let split = (rects[i - 1].bottom() + rects[i].top()) / 2.0;
            let rect = Rect::from_x_y_ranges(full.x_range(), split - 3.0..=split + 3.0);
            let response = ui
                .interact(
                    rect,
                    Id::new(("dock-splitter", down.id)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeVertical);
            let ws = &mut self.workspace;
            if response.drag_started()
                && let Some(press) = ui.input(|i| i.pointer.press_origin())
            {
                ws.dock_ui.split = Some((
                    up.id,
                    down.id,
                    rects[i - 1].height(),
                    rects[i].height(),
                    press.y,
                ));
            }
            let dock = &mut ws.layout.dock;
            if response.double_clicked() {
                if let Some(g) = dock.column.iter_mut().find(|g| g.id == down.id) {
                    g.share = None;
                }
            } else if response.dragged()
                && let Some((a, b, upper, lower, press)) = ws.dock_ui.split
                && (a, b) == (up.id, down.id)
                && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                // From the heights and the pointer at the press: past a
                // limit, the border comes back with the pointer.
                let most = (upper + lower - needs[i - 1].min).max(needs[i].min);
                let height = (lower - (pointer.y - press)).clamp(needs[i].min, most);
                let k = full.height().max(1.0);
                for g in &mut dock.column {
                    if g.id == down.id {
                        g.share = Some((height / k).clamp(0.0, 1.0));
                    } else if g.id == up.id && g.share.is_some() {
                        g.share = Some(((upper + lower - height) / k).clamp(0.0, 1.0));
                    }
                }
            }
            if response.drag_stopped() {
                ws.dock_ui.split = None;
            }
            // The gap between the blocks: lit while it is being dragged.
            if response.hovered() || response.dragged() {
                let gap =
                    Rect::from_x_y_ranges(full.x_range().shrink(10.0), split - 1.0..=split + 1.0);
                ui.painter().rect_filled(gap, 1.0, color::ACCENT);
            }
        }
    }

    /// A panel's content in `ui` (its group's body). In the column, those
    /// as high as their content scroll.
    fn dock_body(&mut self, panel: Panel, ui: &mut Ui, compact: bool, column: bool) {
        self.workspace.dock_ui.drawn.push(panel);
        match panel {
            Panel::Properties => return self.properties_panel(ui),
            Panel::Layers => return self.layers_panel(ui, compact),
            _ => {}
        }
        let draw = |app: &mut Self, ui: &mut Ui| match panel {
            Panel::Properties | Panel::Layers => {}
            Panel::Channels => app.channels_panel(ui),
            Panel::Paths => app.paths_panel(ui),
            Panel::History => app.history_panel(ui),
            Panel::Navigator => app.navigator_panel(ui),
            Panel::Histogram => app.histogram_panel(ui),
            Panel::Info => app.info_panel(ui),
            Panel::Actions => app.actions_panel(ui),
            Panel::Swatches => app.swatches_panel(ui),
        };
        if !column {
            return draw(self, ui);
        }
        let inner = ui.max_rect().shrink2(vec2(8.0, 6.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        if float_body(&self.ctx, panel).is_none() {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(&mut child, |ui| draw(self, ui));
        } else {
            draw(self, &mut child);
        }
    }

    /// The floating groups.
    pub(super) fn dock_floats(&mut self, ctx: &egui::Context) {
        let floats = self.workspace.layout.dock.floats.clone();
        let dragged = self.workspace.dock_ui.drag.map(|d| d.what);
        let mut asks = Vec::new();
        for f in &floats {
            let key = f.key.key();
            let id = Id::new(key);
            let (offset_id, size_id) = (id.with("offset"), id.with("size"));
            // A key that named another group: its place and size go.
            let ui_state = &mut self.workspace.dock_ui;
            if ui_state
                .keys
                .iter()
                .any(|&(k, g)| k == f.key && g != f.group.id)
            {
                ctx.data_mut(|d| {
                    d.remove::<Vec2>(offset_id);
                    d.remove::<Vec2>(size_id);
                });
            }
            ui_state.keys.retain(|&(k, _)| k != f.key);
            ui_state.keys.push((f.key, f.group.id));
            if let Some([w, h]) = f.size
                && ctx.data(|d| d.get_temp::<Vec2>(size_id)).is_none()
            {
                ctx.data_mut(|d| d.insert_temp(size_id, vec2(w, h)));
            }
            // (Its place among the floating panels, kept up to date.)
            let placed = dialogs::panel_pos(ctx, key);
            let pos = f.at.map_or(placed, |[x, y]| pos2(x, y));
            let Some(front) = f.group.front() else {
                continue;
            };
            let width = f
                .group
                .tabs
                .iter()
                .map(|&p| float_width(p))
                .fold(FLOAT_WIDTH, f32::max);
            let mut strip_zone = None;
            let group = &f.group;
            let mut header_asks = Vec::new();
            let out = floating_dialog(
                ctx,
                DialogSpec {
                    modal: false,
                    footer: false,
                    width,
                    resize: float_body(ctx, front),
                    tabs: Some(Box::new(|ui: &mut Ui, strip: Rect| {
                        let (_, zone) =
                            tab_strip(ui, strip, group, dragged, false, &mut header_asks);
                        strip_zone = Some(zone);
                    })),
                    collapsed: group.collapsed,
                    ..DialogSpec::new(key, front.title(), pos)
                },
                |ui| self.dock_body(front, ui, false, false),
            );
            asks.append(&mut header_asks);
            if out.cancel {
                asks.push(Ask::CloseGroup(f.group.id));
            }
            let ws = &mut self.workspace;
            if let Some(rect) = out.rect.filter(|r| r.is_positive()) {
                let layer = LayerId::new(Order::Foreground, id);
                ws.dock_ui.float_zones.push((
                    layer,
                    Zone::Body {
                        rect,
                        group: f.group.id,
                        tabs: f.group.tabs.len(),
                    },
                ));
                if let Some(zone) = strip_zone {
                    ws.dock_ui.float_zones.push((layer, zone));
                }
            }
            if out.moved {
                ws.dock_ui.moving = Some(f.group.id);
            }
            // Moved or resized: kept with the arrangement.
            let offset = ctx
                .data(|d| d.get_temp::<Vec2>(offset_id))
                .unwrap_or_default();
            let size = ctx.data(|d| d.get_temp::<Vec2>(size_id));
            if let Some(model) = ws
                .layout
                .dock
                .floats
                .iter_mut()
                .find(|m| m.group.id == f.group.id)
            {
                if offset != Vec2::ZERO {
                    let at = pos + offset;
                    model.at = Some([at.x, at.y]);
                    ctx.data_mut(|d| d.insert_temp(offset_id, Vec2::ZERO));
                }
                if let Some(s) = size {
                    model.size = Some([s.x, s.y]);
                }
            }
        }
        self.dock_asks(asks);
    }

    fn dock_asks(&mut self, asks: Vec<Ask>) {
        let ws = &mut self.workspace;
        let dock = &mut ws.layout.dock;
        for ask in asks {
            match ask {
                Ask::Activate(g, k) => dock.activate(g, k),
                Ask::Collapse(g) => dock.toggle_collapsed(g),
                Ask::Close(p) => dock.close(p),
                Ask::CloseGroup(g) => dock.close_group(g),
                Ask::Drag(what, grab) => ws.dock_ui.drag = Some(Drag { what, grab }),
            }
        }
    }

    /// Where a drop at `p` goes: on the floating groups first (the front
    /// one first), then on the column. `except`: the group dragged.
    fn drop_at(&self, ctx: &egui::Context, p: Pos2, except: Option<u32>) -> Option<(Target, Lit)> {
        let ui = &self.workspace.dock_ui;
        let order: Vec<LayerId> = ctx.memory(|m| m.layer_ids().collect());
        let depth = |l: &LayerId| order.iter().position(|o| o == l).unwrap_or(0);
        let mut floats: Vec<&(LayerId, Zone)> = ui.float_zones.iter().collect();
        // Front first; within a group, its strip before its body.
        floats.sort_by_key(|(l, z)| (std::cmp::Reverse(depth(l)), matches!(z, Zone::Body { .. })));
        for (_, zone) in floats {
            if zone.rect().contains(p) && (zone.group().is_none() || zone.group() != except) {
                return Some(zone.target(p));
            }
        }
        if !self.side_shown() {
            return None;
        }
        let rank = |z: &Zone| match z {
            Zone::Edge { .. } => 0,
            Zone::Strip { .. } => 1,
            Zone::Body { .. } => 2,
        };
        ui.column_zones
            .iter()
            .filter(|z| z.rect().contains(p) && (z.group().is_none() || z.group() != except))
            .min_by_key(|z| rank(z))
            .map(|z| z.target(p))
    }

    /// After the panels are drawn: a dragged tab or group follows the
    /// pointer, the place it would go lit, and goes there when dropped.
    pub(super) fn dock_end(&mut self, ctx: &egui::Context) {
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        let released = ctx.input(|i| !i.pointer.primary_down());
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("dock-drag")));
        // A floating group moved by its strip, over another group or the
        // column: it docks there when dropped.
        if let Some(id) = self.workspace.dock_ui.moving {
            let target = pointer.and_then(|p| self.drop_at(ctx, p, Some(id)));
            if let Some((_, lit)) = target {
                paint_lit(&painter, lit);
            }
            if released || escape {
                self.workspace.dock_ui.moving = None;
                if let Some((t, _)) = target.filter(|_| !escape) {
                    self.workspace.layout.dock.move_group(id, t);
                }
            }
        }
        if let Some(drag) = self.workspace.dock_ui.drag {
            let except = match drag.what {
                Dragged::Group(g) => Some(g),
                Dragged::Tab(p) => {
                    let dock = &self.workspace.layout.dock;
                    dock.find(p)
                        .map(|(loc, _)| dock.group(loc))
                        .filter(|g| g.tabs.len() == 1)
                        .map(|g| g.id)
                }
            };
            let target = pointer.map(|p| {
                self.drop_at(ctx, p, except).unwrap_or_else(|| {
                    // Over the canvas: a floating group there.
                    let corner = p - drag.grab - vec2(4.0, 0.0);
                    let at = [corner.x + FLOAT_WIDTH, corner.y];
                    let r = Rect::from_min_size(corner, vec2(FLOAT_WIDTH, 160.0));
                    (Target::Float { at }, Lit::Float(r))
                })
            });
            if let Some((_, lit)) = target {
                paint_lit(&painter, lit);
            }
            if let Some(p) = pointer {
                let label = match drag.what {
                    Dragged::Tab(panel) => panel.title(),
                    Dragged::Group(g) => {
                        let dock = &self.workspace.layout.dock;
                        dock.locate(g)
                            .map(|loc| {
                                let titles: Vec<String> =
                                    dock.group(loc).tabs.iter().map(|p| p.title()).collect();
                                titles.join(" · ")
                            })
                            .unwrap_or_default()
                    }
                };
                paint_ghost(&painter, p - drag.grab, &label);
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            if escape {
                self.workspace.dock_ui.drag = None;
            } else if released {
                self.workspace.dock_ui.drag = None;
                if let Some((t, _)) = target {
                    let dock = &mut self.workspace.layout.dock;
                    match drag.what {
                        Dragged::Tab(p) => dock.move_tab(p, t),
                        Dragged::Group(g) => dock.move_group(g, t),
                    }
                }
            }
        }
        // Panels that weren't drawn have nothing to compute for.
        let drawn = std::mem::take(&mut self.workspace.dock_ui.drawn);
        if !drawn.contains(&Panel::Navigator) {
            self.navigator.grab = None;
        }
        if !drawn.contains(&Panel::Histogram) {
            self.hist_panel.stop();
        }
        self.workspace.dock_ui.drawn = drawn;
        self.sync_panel_flags();
        // Changed: kept, once the pointer is up.
        let ws = &mut self.workspace;
        let up = ctx.input(|i| !i.pointer.any_down());
        if up && ws.dock_ui.saved.as_ref() != Some(&ws.layout.dock) {
            if ws.dock_ui.saved.is_some() {
                ws.save_layout();
            }
            ws.dock_ui.saved = Some(ws.layout.dock.clone());
        }
    }
}

fn paint_lit(painter: &egui::Painter, lit: Lit) {
    let stroke = egui::Stroke::new(2.0, color::ACCENT);
    match lit {
        Lit::Strip(strip, bar) => {
            painter.rect_stroke(strip.shrink(1.0), 6.0, stroke, egui::StrokeKind::Inside);
            painter.rect_filled(bar.expand2(vec2(0.5, 0.0)), 1.0, color::ACCENT);
        }
        Lit::Group(r) => {
            painter.rect_filled(r, color::PANEL_RADIUS, color::ACCENT.gamma_multiply(0.12));
            painter.rect_stroke(r, color::PANEL_RADIUS, stroke, egui::StrokeKind::Inside);
        }
        Lit::Line(r) => {
            painter.rect_filled(r, 1.5, color::ACCENT);
        }
        Lit::Float(r) => {
            painter.rect_filled(r, color::PANEL_RADIUS, color::ACCENT.gamma_multiply(0.06));
            painter.rect_stroke(
                r,
                color::PANEL_RADIUS,
                egui::Stroke::new(1.0, color::ACCENT.gamma_multiply(0.6)),
                egui::StrokeKind::Inside,
            );
        }
    }
}

/// The dragged tab, under the pointer.
fn paint_ghost(painter: &egui::Painter, at: Pos2, label: &str) {
    let galley = painter.layout_no_wrap(
        label.to_owned(),
        ui_kit::medium(ui_kit::TEXT_SIZE),
        color::TEXT,
    );
    let r = Rect::from_min_size(at, vec2(galley.size().x + 16.0, TAB_HEIGHT));
    painter.rect(
        r,
        6.0,
        color::RAISED.gamma_multiply(0.92),
        egui::Stroke::new(1.0, color::ACCENT),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        Align2::CENTER_CENTER
            .align_size_within_rect(galley.size(), r)
            .min,
        galley,
        color::TEXT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn need(collapsed: bool, share: Option<f32>, natural: Option<f32>, min: f32) -> Need {
        Need {
            collapsed,
            share,
            natural,
            min,
        }
    }

    #[test]
    fn the_layers_fit_their_list_and_the_properties_take_the_rest() {
        let full = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 800.0));
        let r = column_layout(
            full,
            &[
                need(false, None, None, 160.0),
                need(false, None, Some(300.0), 120.0),
            ],
            6.0,
        );
        assert_eq!(r[1].height(), 300.0);
        assert_eq!(r[0].height(), 494.0);
        assert_eq!(r[1].bottom(), 800.0);
    }

    #[test]
    fn a_dragged_share_leaves_the_others_their_least_height() {
        let full = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 600.0));
        let r = column_layout(
            full,
            &[
                need(false, None, None, 160.0),
                need(false, Some(1.0), None, 120.0),
            ],
            6.0,
        );
        assert_eq!(r[0].height(), 160.0);
        assert_eq!(r[1].bottom(), 600.0);
    }

    #[test]
    fn collapsed_groups_keep_their_strip_and_every_strip_stays_in_sight() {
        let full = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0));
        let needs = [
            need(false, None, None, 160.0),
            need(true, None, None, 160.0),
            need(false, None, Some(400.0), 150.0),
            need(false, Some(0.5), None, 100.0),
        ];
        let r = column_layout(full, &needs, 6.0);
        assert_eq!(r[1].height(), STRIP);
        for rect in &r {
            assert!(rect.height() >= STRIP - 0.01, "{rect:?}");
        }
        assert!(r[3].bottom() <= 200.01, "{r:?}");
    }
}
