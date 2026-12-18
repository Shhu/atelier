//! Docking: every panel (Layers, Properties, History…) is a tab of a panel
//! group. Groups are stacked in the side column (a splitter between two,
//! each collapsible to its tab strip) or float over the canvas. Tabs are
//! dragged to reorder them, to another group, between two groups of the
//! column, or out onto the canvas (a floating group); a floating group is
//! dragged by its strip back into the column.
//!
//! This file holds the arrangement (kept with the workspace settings) and
//! what changes it; `dock_ui` draws it.

use serde::{Deserialize, Serialize};

use crate::i18n::t;

/// A panel: a tab in a group.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
pub(super) enum Panel {
    Properties,
    Layers,
    Channels,
    Paths,
    History,
    Navigator,
    Histogram,
    Info,
    Actions,
    Swatches,
}

impl Panel {
    pub(super) const ALL: [Panel; 10] = [
        Panel::Properties,
        Panel::Layers,
        Panel::Channels,
        Panel::Paths,
        Panel::History,
        Panel::Navigator,
        Panel::Histogram,
        Panel::Info,
        Panel::Actions,
        Panel::Swatches,
    ];

    /// Its id: that of its floating group when it founds one (the place
    /// and size the floating panels remember go by it).
    pub(super) fn key(self) -> &'static str {
        match self {
            Panel::Properties => "properties",
            Panel::Layers => "layers",
            Panel::Channels => "channels",
            Panel::Paths => "paths",
            Panel::History => "history",
            Panel::Navigator => "navigator",
            Panel::Histogram => "histogram",
            Panel::Info => "info",
            Panel::Actions => "actions",
            Panel::Swatches => "swatches",
        }
    }

    /// It shows something of the image (with none open, it says so).
    pub(super) fn needs_image(self) -> bool {
        !matches!(self, Panel::Actions | Panel::Swatches)
    }

    pub(super) fn title(self) -> String {
        match self {
            Panel::Properties => t!("panel-properties"),
            Panel::Layers => t!("panel-layers"),
            Panel::Channels => t!("xchg-channels-title"),
            Panel::Paths => t!("vector-paths-title"),
            Panel::History => t!("xchg-history-title"),
            Panel::Navigator => t!("panels8-navigator-title"),
            Panel::Histogram => t!("panels8-histogram-title"),
            Panel::Info => t!("panels8-info-title"),
            Panel::Actions => t!("actions-title"),
            Panel::Swatches => t!("uip-swatches-title"),
        }
    }
}

/// Tabs shown one at a time, under a strip of their names.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub(super) struct Group {
    /// Stable for the session and kept: where a closed tab goes back.
    pub id: u32,
    pub tabs: Vec<Panel>,
    /// The tab in front.
    pub active: usize,
    /// Only its tab strip shows.
    pub collapsed: bool,
    /// In the column: its share of the column's height, as dragged; `None`:
    /// as its content wants (the Layers fit their list), or what is left.
    pub share: Option<f32>,
}

impl Group {
    fn new(id: u32, tabs: Vec<Panel>) -> Self {
        Self {
            id,
            tabs,
            active: 0,
            collapsed: false,
            share: None,
        }
    }

    pub(super) fn front(&self) -> Option<Panel> {
        self.tabs.get(self.active).copied()
    }
}

/// A group floating over the canvas.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub(super) struct Float {
    pub group: Group,
    /// Whose id the window goes by (one of the panels, unique among the
    /// floating groups).
    pub key: Panel,
    /// Its top right corner, once placed; `None`: placed next to the
    /// column, around the other floating panels.
    pub at: Option<[f32; 2]>,
    /// Its width and the height of its body, once resized.
    pub size: Option<[f32; 2]>,
}

/// Where a closed panel goes back when it is shown again.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub(super) enum Place {
    /// In this group (if it is still there), the `index`th tab.
    Group { id: u32, index: usize },
    /// Floating, alone, there.
    Float {
        at: Option<[f32; 2]>,
        size: Option<[f32; 2]>,
    },
}

/// Where a dragged tab or group is dropped.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Target {
    /// Among the tabs of this group, before the `index`th.
    Tab { group: u32, index: usize },
    /// A new group in the column, before the `index`th.
    Column { index: usize },
    /// A new floating group, its top right corner there.
    Float { at: [f32; 2] },
}

/// The arrangement of the panels, kept from one session to the next.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub(super) struct Dock {
    /// The column's groups, top to bottom.
    pub column: Vec<Group>,
    /// The floating groups, back to front.
    pub floats: Vec<Float>,
    /// Where each closed panel was.
    pub closed: Vec<(Panel, Place)>,
    next_id: u32,
}

impl Default for Dock {
    /// Properties over Layers, with Channels and Paths beside the Layers;
    /// the other panels closed (they open floating, next to the column).
    fn default() -> Self {
        Self {
            column: vec![
                Group::new(1, vec![Panel::Properties]),
                Group::new(2, vec![Panel::Layers, Panel::Channels, Panel::Paths]),
            ],
            floats: Vec::new(),
            closed: Vec::new(),
            next_id: 3,
        }
    }
}

/// Where a group is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Loc {
    Column(usize),
    Float(usize),
}

impl Dock {
    fn new_id(&mut self) -> u32 {
        let used = |id: u32| {
            self.column.iter().any(|g| g.id == id) || self.floats.iter().any(|f| f.group.id == id)
        };
        let mut id = self.next_id.max(1);
        while used(id) {
            id += 1;
        }
        self.next_id = id + 1;
        id
    }

    pub(super) fn group(&self, loc: Loc) -> &Group {
        match loc {
            Loc::Column(i) => &self.column[i],
            Loc::Float(i) => &self.floats[i].group,
        }
    }

    fn group_mut(&mut self, loc: Loc) -> &mut Group {
        match loc {
            Loc::Column(i) => &mut self.column[i],
            Loc::Float(i) => &mut self.floats[i].group,
        }
    }

    /// Where the group `id` is.
    pub(super) fn locate(&self, id: u32) -> Option<Loc> {
        if let Some(i) = self.column.iter().position(|g| g.id == id) {
            return Some(Loc::Column(i));
        }
        self.floats
            .iter()
            .position(|f| f.group.id == id)
            .map(Loc::Float)
    }

    /// The group that holds `panel`, and the tab's place in it.
    pub(super) fn find(&self, panel: Panel) -> Option<(Loc, usize)> {
        let column = self
            .column
            .iter()
            .enumerate()
            .map(|(i, g)| (Loc::Column(i), g));
        let floats = self
            .floats
            .iter()
            .enumerate()
            .map(|(i, f)| (Loc::Float(i), &f.group));
        column
            .chain(floats)
            .find_map(|(loc, g)| g.tabs.iter().position(|&p| p == panel).map(|k| (loc, k)))
    }

    pub(super) fn is_open(&self, panel: Panel) -> bool {
        self.find(panel).is_some()
    }

    /// Open, in front of its group, the group expanded (whether the column
    /// is shown aside).
    pub(super) fn in_front(&self, panel: Panel) -> bool {
        self.find(panel).is_some_and(|(loc, k)| {
            let g = self.group(loc);
            g.active == k && !g.collapsed
        })
    }

    /// Shows `panel`: in front of its group if it is open, otherwise
    /// where it was closed, or floating.
    pub(super) fn open(&mut self, panel: Panel) {
        if let Some((loc, k)) = self.find(panel) {
            let g = self.group_mut(loc);
            g.active = k;
            g.collapsed = false;
            if let Loc::Float(i) = loc {
                // In front of the other floating groups.
                let f = self.floats.remove(i);
                self.floats.push(f);
            }
            return;
        }
        let place = self
            .closed
            .iter()
            .position(|&(p, _)| p == panel)
            .map(|i| self.closed.remove(i).1);
        match place {
            Some(Place::Group { id, index }) if self.locate(id).is_some() => {
                let loc = self.locate(id).expect("located");
                let g = self.group_mut(loc);
                let index = index.min(g.tabs.len());
                g.tabs.insert(index, panel);
                g.active = index;
                g.collapsed = false;
            }
            Some(Place::Float { at, size }) => self.float(vec![panel], at, size),
            _ => self.float(vec![panel], None, None),
        }
    }

    /// A new floating group of `tabs`.
    fn float(&mut self, tabs: Vec<Panel>, at: Option<[f32; 2]>, size: Option<[f32; 2]>) {
        let id = self.new_id();
        let taken: Vec<Panel> = self.floats.iter().map(|f| f.key).collect();
        let key = tabs
            .iter()
            .chain(Panel::ALL.iter())
            .copied()
            .find(|p| !taken.contains(p))
            .expect("fewer groups than panels");
        self.floats.push(Float {
            group: Group::new(id, tabs),
            key,
            at,
            size,
        });
    }

    /// Takes `panel` out of its group (an emptied group goes), and says
    /// where it was.
    fn take(&mut self, panel: Panel) -> Option<Place> {
        let (loc, k) = self.find(panel)?;
        let place = match loc {
            Loc::Float(i) if self.floats[i].group.tabs.len() == 1 => {
                let f = self.floats.remove(i);
                Place::Float {
                    at: f.at,
                    size: f.size,
                }
            }
            _ => {
                let g = self.group_mut(loc);
                g.tabs.remove(k);
                if g.active > k || g.active >= g.tabs.len() {
                    g.active = g.active.saturating_sub(1);
                }
                let id = g.id;
                if g.tabs.is_empty()
                    && let Loc::Column(i) = loc
                {
                    self.column.remove(i);
                }
                Place::Group { id, index: k }
            }
        };
        Some(place)
    }

    /// Closes `panel` (Window menu, or its tab's menu): it comes back there.
    pub(super) fn close(&mut self, panel: Panel) {
        if let Some(place) = self.take(panel) {
            self.closed.retain(|&(p, _)| p != panel);
            self.closed.push((panel, place));
        }
    }

    /// Closes all the tabs of a group.
    pub(super) fn close_group(&mut self, id: u32) {
        let Some(loc) = self.locate(id) else { return };
        let (tabs, place) = match loc {
            Loc::Column(i) => (self.column.remove(i).tabs, None),
            Loc::Float(i) => {
                let f = self.floats.remove(i);
                let place = Place::Float {
                    at: f.at,
                    size: f.size,
                };
                (f.group.tabs, Some(place))
            }
        };
        for (k, panel) in tabs.into_iter().enumerate() {
            // Floating: the first comes back where the group was; docked,
            // the group is gone: they come back floating.
            let place = match place {
                Some(p) if k == 0 => p,
                _ => Place::Float {
                    at: None,
                    size: None,
                },
            };
            self.closed.retain(|&(p, _)| p != panel);
            self.closed.push((panel, place));
        }
    }

    pub(super) fn toggle_collapsed(&mut self, id: u32) {
        if let Some(loc) = self.locate(id) {
            let g = self.group_mut(loc);
            g.collapsed = !g.collapsed;
        }
    }

    pub(super) fn activate(&mut self, id: u32, k: usize) {
        if let Some(loc) = self.locate(id) {
            let g = self.group_mut(loc);
            if k < g.tabs.len() {
                g.active = k;
                g.collapsed = false;
            }
        }
    }

    /// Moves a tab where it is dropped.
    pub(super) fn move_tab(&mut self, panel: Panel, target: Target) {
        let Some((from, k)) = self.find(panel) else {
            return;
        };
        let from_id = self.group(from).id;
        match target {
            Target::Tab { group, index } if group == from_id => {
                // Reordered within its group.
                let g = self.group_mut(from);
                let index = if index > k { index - 1 } else { index };
                let p = g.tabs.remove(k);
                let index = index.min(g.tabs.len());
                g.tabs.insert(index, p);
                g.active = index;
            }
            Target::Tab { group, index } => {
                if self.locate(group).is_none() {
                    return;
                }
                self.take(panel);
                let loc = self.locate(group).expect("still there");
                let g = self.group_mut(loc);
                let index = index.min(g.tabs.len());
                g.tabs.insert(index, panel);
                g.active = index;
                g.collapsed = false;
            }
            Target::Column { index } => {
                // (Its own group, alone in it, dropped next to itself: no
                // change.)
                let alone = self.group(from).tabs.len() == 1;
                let beside =
                    from == Loc::Column(index) || index > 0 && from == Loc::Column(index - 1);
                if alone && beside {
                    return;
                }
                // Counted before the tab's group may go.
                let before = self.column.get(index).map(|g| g.id);
                self.take(panel);
                let id = self.new_id();
                let index = before
                    .and_then(|b| self.column.iter().position(|g| g.id == b))
                    .unwrap_or(self.column.len());
                self.column.insert(index, Group::new(id, vec![panel]));
            }
            Target::Float { at } => {
                if let Loc::Float(i) = from
                    && self.floats[i].group.tabs.len() == 1
                {
                    self.floats[i].at = Some(at);
                    return;
                }
                self.take(panel);
                self.float(vec![panel], Some(at), None);
            }
        }
    }

    /// Moves a whole group where it is dropped.
    pub(super) fn move_group(&mut self, id: u32, target: Target) {
        let Some(from) = self.locate(id) else { return };
        match target {
            Target::Tab { group, .. } if group == id => {}
            Target::Tab { group, index } => {
                if self.locate(group).is_none() {
                    return;
                }
                let g = self.remove_group(from);
                let loc = self.locate(group).expect("still there");
                let to = self.group_mut(loc);
                let index = index.min(to.tabs.len());
                let active = g.front();
                for (n, p) in g.tabs.into_iter().enumerate() {
                    to.tabs.insert(index + n, p);
                }
                to.active = active
                    .and_then(|a| to.tabs.iter().position(|&p| p == a))
                    .unwrap_or(0);
                to.collapsed = false;
            }
            Target::Column { index } => {
                if let Loc::Column(i) = from
                    && (index == i || index == i + 1)
                {
                    return;
                }
                let before = self.column.get(index).map(|g| g.id);
                let mut g = self.remove_group(from);
                g.share = None;
                let index = before
                    .and_then(|b| self.column.iter().position(|g| g.id == b))
                    .unwrap_or(self.column.len());
                self.column.insert(index, g);
            }
            Target::Float { at } => {
                if let Loc::Float(i) = from {
                    self.floats[i].at = Some(at);
                    return;
                }
                let g = self.remove_group(from);
                self.float(Vec::new(), Some(at), None);
                let f = self.floats.last_mut().expect("just made");
                let key = g.tabs.first().copied();
                f.group = Group {
                    id: f.group.id,
                    ..g
                };
                f.group.share = None;
                // Named for one of its own panels, when free.
                let taken: Vec<Panel> = self.floats.iter().rev().skip(1).map(|f| f.key).collect();
                if let Some(key) = key.filter(|k| !taken.contains(k)) {
                    self.floats.last_mut().expect("just made").key = key;
                }
            }
        }
    }

    fn remove_group(&mut self, loc: Loc) -> Group {
        match loc {
            Loc::Column(i) => self.column.remove(i),
            Loc::Float(i) => self.floats.remove(i).group,
        }
    }

    /// Mends a read arrangement: each panel once, no empty group, tabs in
    /// front that exist, ids unique, Layers and Properties somewhere.
    pub(super) fn mend(&mut self) {
        let mut seen = Vec::new();
        let mut ids = Vec::new();
        let mut keep = |g: &mut Group| {
            g.tabs.retain(|p| {
                let fresh = !seen.contains(p);
                seen.push(*p);
                fresh
            });
            if g.active >= g.tabs.len() {
                g.active = 0;
            }
            g.share = g.share.filter(|s| s.is_finite()).map(|s| s.clamp(0.0, 1.0));
            let unique = !ids.contains(&g.id);
            ids.push(g.id);
            !g.tabs.is_empty() && unique
        };
        self.column.retain_mut(&mut keep);
        self.floats.retain_mut(|f| keep(&mut f.group));
        let mut keys = Vec::new();
        for f in &mut self.floats {
            if keys.contains(&f.key) {
                f.key = Panel::ALL
                    .into_iter()
                    .find(|p| !keys.contains(p))
                    .expect("fewer groups than panels");
            }
            keys.push(f.key);
            let finite = |v: [f32; 2]| v.iter().all(|x| x.is_finite());
            f.at = f.at.filter(|&v| finite(v));
            f.size = f.size.filter(|&v| finite(v));
        }
        self.closed.retain(|(p, _)| !seen.contains(p));
        self.closed.dedup_by_key(|(p, _)| *p);
        self.next_id = self.next_id.max(ids.iter().max().copied().unwrap_or(0) + 1);
        for panel in [Panel::Properties, Panel::Layers] {
            if !self.is_open(panel) && !self.closed.iter().any(|&(p, _)| p == panel) {
                let id = self.new_id();
                self.column.push(Group::new(id, vec![panel]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(d: &Dock) -> Vec<Vec<Panel>> {
        d.column.iter().map(|g| g.tabs.clone()).collect()
    }

    #[test]
    fn the_default_is_properties_over_layers_channels_and_paths() {
        let d = Dock::default();
        assert_eq!(
            tabs(&d),
            vec![
                vec![Panel::Properties],
                vec![Panel::Layers, Panel::Channels, Panel::Paths]
            ]
        );
        assert!(d.in_front(Panel::Layers) && !d.in_front(Panel::Channels));
        assert!(!d.is_open(Panel::History));
    }

    #[test]
    fn a_closed_tab_reopens_in_its_group() {
        let mut d = Dock::default();
        d.close(Panel::Channels);
        assert_eq!(tabs(&d)[1], vec![Panel::Layers, Panel::Paths]);
        d.open(Panel::Channels);
        assert_eq!(
            tabs(&d)[1],
            vec![Panel::Layers, Panel::Channels, Panel::Paths]
        );
        assert!(d.in_front(Panel::Channels));
    }

    #[test]
    fn a_panel_never_shown_opens_floating_and_back_there() {
        let mut d = Dock::default();
        d.open(Panel::History);
        assert_eq!(d.floats.len(), 1);
        assert_eq!(d.floats[0].key, Panel::History);
        d.floats[0].at = Some([500.0, 100.0]);
        d.close(Panel::History);
        assert!(d.floats.is_empty());
        d.open(Panel::History);
        assert_eq!(d.floats[0].at, Some([500.0, 100.0]));
    }

    #[test]
    fn tabs_reorder_and_move_between_groups() {
        let mut d = Dock::default();
        d.move_tab(Panel::Paths, Target::Tab { group: 2, index: 0 });
        assert_eq!(
            tabs(&d)[1],
            vec![Panel::Paths, Panel::Layers, Panel::Channels]
        );
        d.move_tab(Panel::Paths, Target::Tab { group: 2, index: 3 });
        assert_eq!(
            tabs(&d)[1],
            vec![Panel::Layers, Panel::Channels, Panel::Paths]
        );
        d.move_tab(Panel::Channels, Target::Tab { group: 1, index: 1 });
        assert_eq!(tabs(&d)[0], vec![Panel::Properties, Panel::Channels]);
        assert!(d.in_front(Panel::Channels));
        // The last tab of a group moved away: the group goes.
        d.move_tab(Panel::Properties, Target::Tab { group: 2, index: 0 });
        d.move_tab(Panel::Channels, Target::Tab { group: 2, index: 0 });
        assert_eq!(d.column.len(), 1);
    }

    #[test]
    fn a_tab_floats_out_and_docks_back() {
        let mut d = Dock::default();
        d.move_tab(Panel::Channels, Target::Float { at: [600.0, 200.0] });
        assert_eq!(d.floats.len(), 1);
        assert_eq!(d.floats[0].group.tabs, vec![Panel::Channels]);
        let id = d.floats[0].group.id;
        d.move_group(id, Target::Column { index: 1 });
        assert!(d.floats.is_empty());
        assert_eq!(tabs(&d)[1], vec![Panel::Channels]);
        assert_eq!(d.column.len(), 3);
    }

    #[test]
    fn a_group_merges_into_another_and_floats() {
        let mut d = Dock::default();
        d.move_group(1, Target::Tab { group: 2, index: 1 });
        assert_eq!(
            tabs(&d),
            vec![vec![
                Panel::Layers,
                Panel::Properties,
                Panel::Channels,
                Panel::Paths
            ]]
        );
        assert!(d.in_front(Panel::Properties));
        d.move_group(2, Target::Float { at: [1.0, 2.0] });
        assert!(d.column.is_empty());
        assert_eq!(d.floats[0].key, Panel::Layers);
    }

    #[test]
    fn a_tab_dropped_next_to_its_own_group_stays() {
        let mut d = Dock::default();
        d.move_tab(Panel::Properties, Target::Column { index: 1 });
        assert_eq!(tabs(&d)[0], vec![Panel::Properties]);
        d.move_tab(Panel::Channels, Target::Column { index: 0 });
        assert_eq!(tabs(&d)[0], vec![Panel::Channels]);
        assert_eq!(d.column.len(), 3);
    }

    #[test]
    fn a_closed_group_comes_back_floating() {
        let mut d = Dock::default();
        d.close_group(2);
        assert_eq!(d.column.len(), 1);
        d.open(Panel::Layers);
        assert_eq!(d.floats.len(), 1);
    }

    #[test]
    fn a_read_arrangement_is_mended() {
        let json = r#"{"column":[{"id":4,"tabs":["Layers","Layers"],"active":9,"collapsed":false,"share":7.0},{"id":4,"tabs":["History"],"active":0,"collapsed":false,"share":null}],"floats":[{"group":{"id":5,"tabs":[],"active":0,"collapsed":false,"share":null},"key":"Info","at":null,"size":null}],"closed":[]}"#;
        let mut d: Dock = serde_json::from_str(json).expect("reads");
        d.mend();
        assert_eq!(tabs(&d), vec![vec![Panel::Layers], vec![Panel::Properties]]);
        assert_eq!(d.column[0].active, 0);
        assert_eq!(d.column[0].share, Some(1.0));
        assert!(d.floats.is_empty());
        assert_ne!(d.column[0].id, d.column[1].id);
    }

    #[test]
    fn the_arrangement_round_trips() {
        let mut d = Dock::default();
        d.move_tab(Panel::Channels, Target::Float { at: [600.0, 200.0] });
        d.open(Panel::History);
        d.toggle_collapsed(1);
        d.close(Panel::Paths);
        let json = serde_json::to_string(&d).expect("writes");
        let mut back: Dock = serde_json::from_str(&json).expect("reads");
        back.mend();
        assert_eq!(back, d);
    }
}
