//! Draws the panels' arrangement (see `dock`): the column's groups, stacked
//! with a splitter between two, the floating groups, their tab strips, and
//! a tab or group being dragged with the places it can be dropped lit.

use super::dialogs::{DialogSpec, floating_dialog};
use super::dock::{Dock, Group, Panel, Target};
use super::right_panel::{self, BLOCK_GAP, HEADING_HEIGHT, paint_block, panel_line};
use super::*;
use egui::{Align2, Id, LayerId, Order, Ui, UiBuilder};
use ui_kit::color;

/// Height of a group's tab strip.
pub(super) const STRIP: f32 = HEADING_HEIGHT;
/// From a floating group's body to its window's sides, and to its strip:
/// the Layers and Properties span it, as docked.
const FLOAT_MARGIN: Vec2 = vec2(8.0, 16.0);
/// Above and below a docked panel's content (other than Properties and
/// Layers).
const COLUMN_PAD: f32 = 6.0;
/// Body of a docked panel that says there is no image.
const NO_IMAGE_BODY: f32 = 48.0;
/// With no group docked, the width along the right of the window where a
/// dropped tab or group makes the column again.
const EMPTY_DROP: f32 = 48.0;
/// Least body of a panel other than Properties and Layers.
const MIN_BODY: f32 = 60.0;
/// Half the height of the drop zone between two groups of the column.
const EDGE: f32 = 7.0;
/// A floating group's width at first.
const FLOAT_WIDTH: f32 = 282.0;
/// Height of a tab, in its strip.
const TAB_HEIGHT: f32 = 22.0;
/// Least width of a tab that isn't in front: its name cut short, with "…"
/// (a few letters still show: "Calq…", "Couc…", not "Cal…", "Cou…").
const MIN_TAB: f32 = 56.0;
/// Between two tabs.
const TAB_GAP: f32 = 2.0;
/// The button that lists the tabs that don't fit: as wide as the kit's
/// icon buttons.
const MORE: f32 = ui_kit::ICON_BUTTON;
/// Corners of a tab: the kit's.
const TAB_RADIUS: f32 = 5.0;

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
        return body(ui);
    }
    // As high as its content: how high that is, for the column.
    let top = ui.min_rect().top();
    body(ui);
    let used = ui.min_rect().bottom() - top;
    ui.ctx().data_mut(|d| d.insert_temp(content_id(panel), used));
}

fn content_id(panel: Panel) -> Id {
    Id::new(("dock-content", panel.key()))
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
    /// Among a group's tabs: `edges`, the left of each tab shown and its
    /// place in the group, then the right of the last and the place after
    /// it.
    Strip {
        rect: Rect,
        group: u32,
        edges: Vec<(f32, usize)>,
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
                let mids: Vec<f32> = edges.windows(2).map(|w| (w[0].0 + w[1].0) / 2.0).collect();
                let k = mids.iter().filter(|&&m| m < p.x).count();
                let (x, index) = edges.get(k).copied().unwrap_or((rect.left() + 4.0, 0));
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

/// What a group's strip shows on the right of its tabs, for its front
/// panel.
enum StripExtra {
    /// The Layers' count.
    Count(usize),
    /// The kind of layer the Properties show.
    Kind(String),
}

/// What a tab strip asks for.
enum Ask {
    Activate(u32, usize),
    Drag(Dragged, Vec2),
    Collapse(u32),
    Close(Panel),
    CloseGroup(u32),
}

/// Tabs' widths in a strip `room` wide, `wanted` the width each wants: all
/// as they want when they fit; otherwise the one in front (`front`) whole
/// and the others narrower, `MIN_TAB` at least, as many as fit (`None`:
/// listed by the `MORE` button instead, never the front one). Says whether
/// the button shows.
pub(super) fn tab_widths(wanted: &[f32], front: usize, room: f32) -> (Vec<Option<f32>>, bool) {
    let n = wanted.len();
    let gaps = |c: usize| TAB_GAP * c.saturating_sub(1) as f32;
    if wanted.iter().sum::<f32>() + gaps(n) <= room {
        return (wanted.iter().map(|&w| Some(w)).collect(), false);
    }
    let front = front.min(n.saturating_sub(1));
    // The front one and the first `c - 1` others, as many as fit.
    for c in (1..=n).rev() {
        let more = c < n;
        let room = room - if more { MORE + TAB_GAP } else { 0.0 };
        let others = (c - 1) as f32;
        let front_w = wanted[front].min(room - others * (MIN_TAB + TAB_GAP));
        if c > 1 && front_w < wanted[front].min(room) {
            continue;
        }
        let shown: Vec<usize> = (0..n).filter(|&i| i != front).take(c - 1).collect();
        // The others share what is left: none wider than it wants, the
        // narrowest whole first.
        let mut left = (room - front_w - gaps(c)).max(0.0);
        let mut order = shown.clone();
        order.sort_by(|&a, &b| wanted[a].total_cmp(&wanted[b]));
        let mut widths = vec![None; n];
        widths[front] = Some(front_w.max(0.0));
        for (k, &i) in order.iter().enumerate() {
            let w = wanted[i].min(left / (order.len() - k) as f32);
            widths[i] = Some(w);
            left -= w;
        }
        return (widths, more);
    }
    unreachable!("one tab always fits")
}

/// A group's tab strip in `strip`, its tabs ending at `end` at most (the
/// front panel's buttons on their right): its tabs, then the room left.
/// `moves`: dragging the empty part drags the group (in the column; a
/// floating group moves with its window).
fn tab_strip(
    ui: &mut Ui,
    strip: Rect,
    end: f32,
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
    // Narrower when they don't fit, their names cut short; those that
    // still don't, in a menu.
    let end = end.min(strip.right());
    let room = (end - strip.left() - 8.0).max(0.0);
    let (widths, more) = tab_widths(&wanted, group.active, room);
    let mut x = strip.left() + 4.0;
    let mut edges = Vec::new();
    let mut hidden = Vec::new();
    for (i, (&panel, title)) in group.tabs.iter().zip(&titles).enumerate() {
        let Some(w) = widths[i] else {
            hidden.push(i);
            continue;
        };
        let tab = Rect::from_min_size(
            pos2(x, strip.center().y - TAB_HEIGHT / 2.0),
            vec2(w, TAB_HEIGHT),
        );
        edges.push((x, i));
        x += w + TAB_GAP;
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
        ui.painter().rect_filled(tab, TAB_RADIUS, fill);
        // Cut short with "…" (the whole name in the tooltip).
        let mut job = egui::text::LayoutJob::single_section(
            title.clone(),
            egui::TextFormat::simple(font.clone(), text),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((w - 12.0).max(0.0));
        let galley = ui.painter().layout_job(job);
        let elided = galley.elided;
        let at = pos2(
            (tab.center().x - galley.size().x / 2.0).max(tab.left() + 6.0),
            tab.center().y - galley.size().y / 2.0,
        );
        ui.painter()
            .with_clip_rect(tab.intersect(ui.clip_rect()))
            .galley(at, galley, text);
        let response = if elided {
            response.on_hover_text(title)
        } else {
            response
        };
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
    let after = edges.last().map_or(0, |&(_, i)| i + 1);
    edges.push((x - TAB_GAP, after));
    if more {
        let button = Rect::from_min_size(
            pos2(x, strip.center().y - MORE / 2.0),
            vec2(MORE, MORE),
        );
        x += MORE + TAB_GAP;
        let response = ui
            .interact(button, Id::new(("dock-more", group.id)), Sense::click())
            .on_hover_text(t!("dock-more-tabs"));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t!("dock-more-tabs"))
        });
        if response.hovered() {
            ui.painter().rect_filled(button, TAB_RADIUS, color::BG3);
        }
        ui.painter().text(
            button.center(),
            Align2::CENTER_CENTER,
            icon::CARET_DOUBLE_RIGHT,
            egui::FontId::proportional(12.0),
            color::LABEL,
        );
        egui::Popup::menu(&response).show(|ui| {
            for &i in &hidden {
                if ui.button(&titles[i]).clicked() {
                    asks.push(Ask::Activate(group.id, i));
                    ui.close();
                }
            }
        });
    }
    ui.painter()
        .hline(strip.x_range(), strip.bottom() - 0.5, panel_line());
    // The rest of the strip: double click (un)collapses the group; in the
    // column, dragging it drags the group.
    let rest = Rect::from_min_max(
        pos2(x.min(end), strip.top()),
        pos2(end.max(x.min(end)), strip.bottom()),
    );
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
/// as dragged; its height fitted to its content; the height it keeps
/// before the others give up theirs; its least height.
#[derive(Clone, Copy, Debug)]
pub(super) struct Need {
    pub collapsed: bool,
    pub share: Option<f32>,
    pub natural: Option<f32>,
    pub kept: f32,
    pub min: f32,
    /// A panel of a fixed height (Navigator, Histogram, Info): rather than
    /// cut through, down to its strip.
    pub rigid: bool,
}

/// The groups' places in the column `full`, `gap` apart: collapsed ones
/// as high as their strip; the others as dragged, or fitted to their
/// content, those that are neither sharing what is left. Short of room,
/// they give up room down to what they keep, then to their least height,
/// then down to their strip: every strip stays in sight.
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
    // Too high: down to what they keep, then to their least heights (a
    // panel of a fixed height keeps it: rather than cut through, it shows
    // only its strip, the lowest first), then to their strips.
    let shrink = |h: &mut Vec<f32>, floor: &dyn Fn(&Need) -> f32| {
        let over = h.iter().sum::<f32>() - room;
        if over <= 0.0 {
            return;
        }
        let spare: f32 = open.iter().map(|&i| (h[i] - floor(&needs[i])).max(0.0)).sum();
        if spare <= 0.0 {
            return;
        }
        let k = (over / spare).min(1.0);
        for &i in &open {
            let s = (h[i] - floor(&needs[i])).max(0.0);
            h[i] -= s * k;
        }
    };
    shrink(&mut h, &|g| g.kept);
    shrink(&mut h, &|g| if g.rigid { g.kept } else { g.min });
    while h.iter().sum::<f32>() - room > 0.5 {
        let Some(i) = open.iter().rev().copied().find(|&i| needs[i].rigid && h[i] > STRIP + 0.5) else {
            break;
        };
        h[i] = STRIP;
        // Room left over: back to the others shrunk, up to what they keep.
        let mut free = room - h.iter().sum::<f32>();
        for &j in &open {
            if free > 0.0 && !needs[j].rigid && h[j] < needs[j].kept {
                let add = (needs[j].kept - h[j]).min(free);
                h[j] += add;
                free -= add;
            }
        }
        if free > 0.0
            && let Some(j) = open.iter().copied().find(|&j| !needs[j].rigid)
        {
            h[j] += free;
        }
    }
    shrink(&mut h, &|_| STRIP);
    let mut y = full.top();
    h.iter()
        .map(|&h| {
            let r = Rect::from_x_y_ranges(full.x_range(), y..=y + h);
            y += h + gap;
            r
        })
        .collect()
}

/// Group `from` of the column gives `room` of its height to its nearest
/// expanded neighbor (below, else above); the groups between move.
fn give_room(rects: &mut [Rect], groups: &[Group], from: usize, room: f32, gap: f32) {
    if room <= 0.5 {
        return;
    }
    let open = |&j: &usize| !groups[j].collapsed;
    let Some(to) = (from + 1..groups.len()).find(open).or_else(|| (0..from).rev().find(open)) else {
        return;
    };
    let mut heights: Vec<f32> = rects.iter().map(Rect::height).collect();
    heights[from] -= room;
    heights[to] += room;
    let mut y = rects[0].top();
    for (r, h) in rects.iter_mut().zip(heights) {
        *r = Rect::from_x_y_ranges(r.x_range(), y..=y + h);
        y += h + gap;
    }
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
        let layers = self.layers_room(ui, full);
        let compact = layers.compact;
        let props_min = Self::properties_min();
        let image = self.doc.is_some();
        let needs: Vec<Need> = groups
            .iter()
            .map(|g| {
                let min = g
                    .tabs
                    .iter()
                    .map(|p| match p {
                        Panel::Properties => props_min,
                        Panel::Layers => layers.least,
                        _ => STRIP + MIN_BODY,
                    })
                    .fold(STRIP, f32::max);
                // As high as they want: the Layers fitted to their list, the
                // panels with a height of their own (Navigator, Info…) that
                // height; the others share what is left. Short of room, the
                // lists (Layers, History, Actions) scroll first, down to a few
                // rows.
                let (natural, kept) = match g.front() {
                    Some(Panel::Layers) => (Some(layers.natural), layers.kept),
                    Some(p) if !image && p.needs_image() && p != Panel::Properties => {
                        (Some(STRIP + NO_IMAGE_BODY), STRIP + NO_IMAGE_BODY)
                    }
                    Some(p) if p != Panel::Properties => match float_body(&self.ctx, p) {
                        Some(body) => {
                            let natural = STRIP + body + 2.0 * COLUMN_PAD;
                            let kept = match p {
                                Panel::History | Panel::Actions => natural / 2.0,
                                _ => natural,
                            };
                            (Some(natural), kept)
                        }
                        // As high as their content (Channels, Paths), once
                        // drawn: the room they leave goes to the others.
                        None => match self.ctx.data(|d| d.get_temp::<f32>(content_id(p))) {
                            Some(body) => {
                                let natural = STRIP + body + 2.0 * COLUMN_PAD;
                                let kept = match p {
                                    Panel::Paths => natural / 2.0,
                                    _ => natural,
                                };
                                (Some(natural), kept)
                            }
                            None => (None, min),
                        },
                    },
                    _ => (None, min),
                };
                let rigid = image
                    && natural.is_some()
                    && matches!(g.front(), Some(Panel::Navigator | Panel::Histogram | Panel::Info));
                Need {
                    collapsed: g.collapsed,
                    share: g.share,
                    natural,
                    kept: kept.max(min),
                    min,
                    rigid,
                }
            })
            .collect();
        let mut rects = column_layout(full, &needs, BLOCK_GAP);
        // The Properties end at the end of one of their sections, whatever
        // is in front below them: no control cut through, no heading alone.
        if let Some(i) = groups
            .iter()
            .position(|g| !g.collapsed && g.front() == Some(Panel::Properties))
        {
            let height = rects[i].height();
            let fitted = self.properties_fit(ui, height);
            give_room(&mut rects, &groups, i, height - fitted, BLOCK_GAP);
        }
        let dragged = self.workspace.dock_ui.drag.map(|d| d.what);
        let mut asks = Vec::new();
        let mut zones = Vec::new();
        for (g, &r) in groups.iter().zip(&rects) {
            paint_block(ui, r);
            let strip = Rect::from_min_size(r.min, vec2(r.width(), STRIP.min(r.height())));
            // The front panel's buttons on the right of the strip, its tabs
            // in the room they leave.
            let mut end = strip.right();
            if let Some(front) = g.front() {
                let room = Rect::from_min_max(pos2(strip.left() + 4.0 + MIN_TAB, strip.top()), strip.max);
                let mut buttons = ui.new_child(
                    UiBuilder::new()
                        .max_rect(room.shrink2(vec2(6.0, 0.0)))
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                match front {
                    Panel::Properties => self.properties_strip(&mut buttons),
                    Panel::Layers => self.layers_strip(&mut buttons, compact && !g.collapsed),
                    _ => {}
                }
                let used = buttons.min_rect();
                if used.width() > 0.5 {
                    end = used.left() - 4.0;
                }
            }
            let (_, zone) = tab_strip(ui, strip, end, g, dragged, true, &mut asks);
            zones.push(Zone::Body {
                rect: r,
                group: g.id,
                tabs: g.tabs.len(),
            });
            zones.push(zone);
            let Some(front) = g.front() else { continue };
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
        if self.doc.is_none() && panel.needs_image() {
            return no_image(ui, column);
        }
        self.workspace.dock_ui.drawn.push(panel);
        match (panel, column) {
            (Panel::Properties, true) => return self.properties_panel(ui),
            (Panel::Layers, true) => return self.layers_panel(ui, compact),
            // Floating: across the window, under its strip, as docked.
            (Panel::Properties | Panel::Layers, false) => {
                let r = ui.max_rect();
                let rect = Rect::from_min_max(r.min - FLOAT_MARGIN, pos2(r.max.x + FLOAT_MARGIN.x, r.max.y));
                let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
                ui.advance_cursor_after_rect(r);
                return match panel {
                    Panel::Properties => self.properties_panel(&mut child),
                    _ => self.layers_panel(&mut child, compact),
                };
            }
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
        let inner = ui.max_rect().shrink2(vec2(8.0, COLUMN_PAD));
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
            // The front panel's count or kind, as docked.
            let extra = match front {
                Panel::Layers => self.doc.as_ref().map(|d| StripExtra::Count(d.layers.len())),
                Panel::Properties => self.properties_kind().map(StripExtra::Kind),
                _ => None,
            };
            let out = floating_dialog(
                ctx,
                DialogSpec {
                    modal: false,
                    footer: false,
                    width,
                    // With no image, as high as what says so.
                    resize: float_body(ctx, front)
                        .filter(|_| self.doc.is_some() || !front.needs_image()),
                    tabs: Some(Box::new(|ui: &mut Ui, strip: Rect| {
                        let end = extra.map_or(strip.right(), |extra| {
                            let room = Rect::from_min_max(
                                pos2(strip.left() + 4.0 + MIN_TAB, strip.top()),
                                strip.max,
                            );
                            let mut buttons = ui.new_child(
                                UiBuilder::new()
                                    .max_rect(room.shrink2(vec2(2.0, 0.0)))
                                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
                            );
                            match extra {
                                StripExtra::Count(n) => right_panel::count_pill(&mut buttons, n),
                                StripExtra::Kind(kind) => right_panel::badge(&mut buttons, &kind),
                            }
                            buttons.min_rect().left() - 4.0
                        });
                        let (_, zone) =
                            tab_strip(ui, strip, end, group, dragged, false, &mut header_asks);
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
        if !self.panels_shown() {
            return None;
        }
        if self.workspace.layout.dock.column.is_empty() {
            // No column: dropped along the right of the window, a group
            // makes one there.
            let area = dialogs::canvas_area(ctx);
            let edge = Rect::from_x_y_ranges(area.right() - EMPTY_DROP..=area.right(), area.y_range());
            return edge
                .contains(p)
                .then_some((Target::Column { index: 0 }, Lit::Group(edge)));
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
        // A name edited in the Layers ends with them (kept).
        if !drawn.contains(&Panel::Layers)
            && let Some(edit) = self.layer_rename.take()
        {
            self.rename_layer(edit.id, edit.text);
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
            painter.rect_stroke(strip.shrink(1.0), TAB_RADIUS, stroke, egui::StrokeKind::Inside);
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

/// A panel that shows the image, with none open: says so, in the middle
/// of its body (`fill`), or on a short body of its own (floating).
fn no_image(ui: &mut Ui, fill: bool) {
    let text = egui::RichText::new(t!("panel-no-image")).color(color::LABEL);
    if fill {
        ui.painter().text(
            ui.max_rect().center(),
            Align2::CENTER_CENTER,
            t!("panel-no-image"),
            egui::FontId::proportional(ui_kit::TEXT_SIZE),
            color::LABEL,
        );
    } else {
        ui.vertical_centered(|ui| {
            ui.add_space(10.0);
            ui.label(text);
            ui.add_space(10.0);
        });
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
        TAB_RADIUS,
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
            kept: min,
            min,
            rigid: false,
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

    #[test]
    fn tabs_too_many_for_their_strip_keep_a_readable_width() {
        let wanted = [70.0, 80.0, 60.0, 90.0, 75.0, 66.0, 72.0, 85.0];
        // They fit: as they want.
        let (w, more) = tab_widths(&wanted[..2], 1, 200.0);
        assert_eq!(w, vec![Some(70.0), Some(80.0)]);
        assert!(!more);
        for front in 0..wanted.len() {
            let (w, more) = tab_widths(&wanted, front, 240.0);
            assert!(more);
            assert_eq!(w[front], Some(wanted[front]), "the front one whole");
            let shown: Vec<f32> = w.iter().flatten().copied().collect();
            assert!(shown.iter().all(|&x| x >= MIN_TAB - 0.01), "{w:?}");
            let total: f32 = shown.iter().sum::<f32>() + TAB_GAP * shown.len() as f32 + MORE;
            assert!(total <= 240.0 + 0.01, "{w:?}");
        }
        // Hardly any room: the front one alone, never below nothing.
        let (w, _) = tab_widths(&wanted, 3, 30.0);
        assert_eq!(w.iter().flatten().count(), 1);
        assert!(w[3].unwrap() >= 0.0);
    }

    #[test]
    fn a_panel_of_a_fixed_height_shows_its_strip_rather_than_cut() {
        let full = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 500.0));
        let fixed = |h: f32| Need {
            collapsed: false,
            share: None,
            natural: Some(h),
            kept: h,
            min: 88.0,
            rigid: true,
        };
        let needs = [need(false, None, None, 90.0), fixed(200.0), fixed(200.0), fixed(150.0)];
        let r = column_layout(full, &needs, 6.0);
        for (k, n) in needs.iter().enumerate().skip(1) {
            let h = r[k].height();
            assert!((h - STRIP).abs() < 0.01 || h >= n.kept - 0.01, "{k}: {r:?}");
        }
        // The lowest give way first.
        assert!(r[1].height() >= 200.0 - 0.01, "{r:?}");
        assert!(r[3].bottom() <= 500.01, "{r:?}");
    }

    #[test]
    fn the_properties_keep_up_to_the_end_of_a_section() {
        let ends = [80.0, 175.0, 400.0];
        assert_eq!(right_panel::properties_keep(&ends, 90.0, 220.0), 175.0);
        // The next end too far: the one before.
        assert_eq!(right_panel::properties_keep(&ends, 200.0, 300.0), 175.0);
        assert_eq!(right_panel::properties_keep(&[], 90.0, 200.0), 90.0);
    }

    #[test]
    fn lists_scroll_before_the_panels_of_a_fixed_height_shrink() {
        let full = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 800.0));
        let fixed = |h: f32| Need {
            collapsed: false,
            share: None,
            natural: Some(h),
            kept: h,
            min: 88.0,
            rigid: true,
        };
        let layers = Need {
            collapsed: false,
            share: None,
            natural: Some(600.0),
            kept: 270.0,
            min: 140.0,
            rigid: false,
        };
        let r = column_layout(
            full,
            &[need(false, None, None, 90.0), layers, fixed(200.0), fixed(150.0)],
            6.0,
        );
        assert_eq!(r[2].height(), 200.0);
        assert_eq!(r[3].height(), 150.0);
        assert!(r[1].height() >= 230.0, "{r:?}");
        assert!(r[3].bottom() <= 800.01);
    }
}
