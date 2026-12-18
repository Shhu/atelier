//! What an SVG file asks of the parser and the renderer, found before
//! they work: the elements the tree would hold once `<use>` copies and
//! marker instances are made (resources converted for each element that
//! uses them counted for each), the longest chain of references (they
//! are followed recursively), the text laid out, filters' work bounded.
//! References come from attributes, `style` attributes and style sheets
//! alike, and markers are inherited, as the parser applies them.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use usvg::roxmltree::{Document, Node, NodeId};

use super::MAX_NODES;
use crate::document::FileError;

/// Longest chain of references followed (a pattern filled with a pattern
/// filled with…); real files nest a few.
const MAX_CHAIN: u32 = 64;

/// Most characters of one text element (laid out in quadratic time), and
/// of all of them.
const MAX_TEXT: u64 = 20_000;
const MAX_ALL_TEXT: u64 = 500_000;

/// Most octaves of turbulence: past ten, each adds less than a level of
/// 8-bit color (browsers bound them as well).
const MAX_OCTAVES: f64 = 10.0;

/// Most cells of a convolution kernel, and of a side: a larger kernel
/// passes its input through, as an invalid one does.
const MAX_KERNEL: f64 = 256.0;
const MAX_KERNEL_SIDE: f64 = 32.0;

/// Most style rules × elements matched.
const MAX_STYLE_WORK: u64 = 50_000_000;

/// What [`scan`] found.
pub(super) struct Scan {
    /// Elements of the tree once copies are made.
    pub elements: u64,
    /// Values replaced by bounded ones (their ranges in the text).
    pub patches: Vec<(Range<usize>, String)>,
}

/// `text` with `patches` (ranges in it, in any order, not overlapping)
/// replaced.
pub(super) fn patched(text: &str, patches: &[(Range<usize>, String)]) -> String {
    let mut sorted: Vec<&(Range<usize>, String)> = patches.iter().collect();
    sorted.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (r, value) in sorted {
        out.push_str(&text[at..r.start]);
        out.push_str(value);
        at = r.end;
    }
    out.push_str(&text[at..]);
    out
}

/// What one element refers to.
#[derive(Default)]
struct Refs {
    /// Elements followed, and the copies of each it makes.
    to: Vec<(NodeId, u64)>,
    /// Its markers (start, middle, end), its own or inherited.
    markers: [Option<NodeId>; 3],
}

/// Looks at `xml`: refused if its copies, its chains of references or
/// its text are past what any drawing needs.
pub(super) fn scan(xml: &Document) -> Result<Scan, FileError> {
    let mut ids: HashMap<&str, Node> = HashMap::new();
    for n in xml.descendants().filter(|n| n.is_element()) {
        if let Some(id) = n.attribute("id") {
            ids.entry(id).or_insert(n);
        }
    }
    let texts: Vec<String> = xml
        .descendants()
        .filter(|n| n.has_tag_name("style"))
        .filter(|n| (n.attribute("type")).is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("text/css")))
        .map(|n| n.children().filter_map(|c| c.text()).collect())
        .collect();
    let mut sheet = simplecss::StyleSheet::new();
    for t in &texts {
        sheet.parse_more(t);
    }
    // Only the rules that refer to something matter.
    let rules: Vec<&simplecss::Rule> = (sheet.rules.iter())
        .filter(|r| r.declarations.iter().any(|d| d.value.contains("url(")))
        .collect();
    let elements = xml.descendants().filter(|n| n.is_element()).count() as u64;
    if (rules.len() as u64).saturating_mul(elements) > MAX_STYLE_WORK {
        return Err(FileError::TooComplex);
    }
    check_text(xml)?;
    let mut refs: HashMap<NodeId, Refs> = HashMap::new();
    for n in xml.descendants().filter(|n| n.is_element()) {
        let r = element_refs(n, &ids, &rules, &refs);
        if !r.to.is_empty() || r.markers.iter().any(Option::is_some) {
            refs.insert(n.id(), r);
        }
    }
    let elements = expanded(xml, &refs)?;
    if elements > MAX_NODES {
        return Err(FileError::TooComplex);
    }
    Ok(Scan {
        elements,
        patches: patches(xml),
    })
}

/// The element `n`'s references (its markers inherited from its parent's
/// in `done`).
fn element_refs<'a>(
    n: Node<'a, '_>,
    ids: &HashMap<&str, Node<'a, '_>>,
    rules: &[&simplecss::Rule],
    done: &HashMap<NodeId, Refs>,
) -> Refs {
    let mut out = Refs {
        markers: (n.parent_element())
            .and_then(|p| done.get(&p.id()))
            .map_or([None; 3], |r| r.markers),
        ..Refs::default()
    };
    let mut property = |name: &str, value: &str| {
        let slots: &[usize] = match name {
            "marker" => &[0, 1, 2],
            "marker-start" => &[0],
            "marker-mid" => &[1],
            "marker-end" => &[2],
            _ => &[],
        };
        let targets = urls(value).filter_map(|id| ids.get(id)).copied();
        if slots.is_empty() {
            out.to.extend(targets.map(|t| (t.id(), copies_per_use(t))));
            return;
        }
        let target = targets.map(|t| t.id()).next();
        for &s in slots {
            out.markers[s] = target;
        }
    };
    for rule in rules {
        if rule.selector.matches(&Element(n)) {
            for d in &rule.declarations {
                property(d.name, d.value);
            }
        }
    }
    for a in n.attributes() {
        if a.name() == "style" {
            for d in simplecss::DeclarationTokenizer::from(a.value()) {
                property(d.name, d.value);
            }
        } else if a.name() != "href" {
            property(a.name(), a.value());
        }
    }
    let href = n
        .attribute(("http://www.w3.org/1999/xlink", "href"))
        .or_else(|| n.attribute("href"));
    if let Some(t) = href.and_then(|h| h.trim().strip_prefix('#')).and_then(|id| ids.get(id)) {
        // Copied where it is used; others (a gradient's stops) read once.
        let copies = u64::from(matches!(n.tag_name().name(), "use" | "feImage"));
        out.to.push((t.id(), copies));
    }
    out
}

/// The ids `value` refers to as `url(#id)`.
fn urls(value: &str) -> impl Iterator<Item = &str> {
    value.split("url(").skip(1).filter_map(|rest| {
        let rest = rest.trim_start().trim_start_matches(['"', '\'']);
        let id = rest.strip_prefix('#')?;
        let end = id.find([')', '"', '\'', ' ']).unwrap_or(id.len());
        Some(id[..end].trim_end())
    })
}

/// Copies of the resource `t` each element using it makes: one when it
/// depends on the element's bounding box (the parser converts it for
/// each), none when it is converted once.
fn copies_per_use(t: Node) -> u64 {
    let is = |attr: &str, units: &str| t.attribute(attr) == Some(units);
    let user = "userSpaceOnUse";
    let object = "objectBoundingBox";
    let shared = match t.tag_name().name() {
        "mask" => is("maskUnits", user) && !is("maskContentUnits", object),
        "clipPath" => !is("clipPathUnits", object),
        "filter" => is("filterUnits", user) && !is("primitiveUnits", object),
        _ => true,
    };
    u64::from(!shared)
}

/// Vertices of a shape markers are drawn on (an upper bound: numbers
/// counted as pairs).
fn vertices(n: Node) -> u64 {
    let data = match n.tag_name().name() {
        "path" => n.attribute("d"),
        "polyline" | "polygon" => n.attribute("points"),
        "line" => return 2,
        _ => return 0,
    };
    let Some(data) = data else { return 0 };
    let mut runs = 0u64;
    let mut digit = false;
    for b in data.bytes() {
        let d = b.is_ascii_digit();
        runs += u64::from(d && !digit);
        digit = d;
    }
    runs / 2 + 1
}

/// Elements of the tree once every copy is made (saturating: a cycle,
/// broken by the parser, counts once), refused past [`MAX_CHAIN`]
/// references in a row. Depth first without recursion: files nest
/// deeply.
fn expanded(xml: &Document, refs: &HashMap<NodeId, Refs>) -> Result<u64, FileError> {
    // Children (no chain), then references (one more in the chain).
    let deps = |n: &Node| -> Vec<(NodeId, bool)> {
        let children = n.children().filter(|c| c.is_element()).map(|c| (c.id(), false));
        let r = refs.get(&n.id());
        let to = r.into_iter().flat_map(|r| r.to.iter().map(|(t, _)| (*t, true)));
        let markers = r.into_iter().flat_map(|r| r.markers.iter().flatten().map(|m| (*m, true)));
        children.chain(to).chain(markers).collect()
    };
    /// Elements, longest chain, vertices markers would be drawn on.
    #[derive(Clone, Copy)]
    struct Done {
        size: u64,
        chain: u32,
        vertices: u64,
    }
    let cycle = Done {
        size: 1,
        chain: 0,
        vertices: 0,
    };
    let mut done: HashMap<NodeId, Done> = HashMap::new();
    let mut open: HashSet<NodeId> = HashSet::new();
    let root = xml.root_element();
    let mut stack = vec![(root, false)];
    while let Some((n, ready)) = stack.pop() {
        if done.contains_key(&n.id()) {
            continue;
        }
        if !ready {
            if !open.insert(n.id()) {
                continue;
            }
            stack.push((n, true));
            for (d, _) in deps(&n) {
                if !done.contains_key(&d) && !open.contains(&d) {
                    stack.push((xml.get_node(d).unwrap_or(n), false));
                }
            }
            continue;
        }
        // A dependency still open is an ancestor: a cycle, counted once.
        let get = |d: &NodeId| done.get(d).copied().unwrap_or(cycle);
        let mut d = Done {
            size: 1,
            chain: 0,
            vertices: vertices(n),
        };
        for c in n.children().filter(|c| c.is_element()) {
            let c = get(&c.id());
            d.size = d.size.saturating_add(c.size);
            d.chain = d.chain.max(c.chain);
            d.vertices = d.vertices.saturating_add(c.vertices);
        }
        if let Some(r) = refs.get(&n.id()) {
            for (t, copies) in &r.to {
                let t = get(t);
                d.size = d.size.saturating_add(t.size.saturating_mul(*copies));
                d.chain = d.chain.max(t.chain + 1);
                // A <use> draws markers on its copy's shapes.
                d.vertices = d.vertices.saturating_add(t.vertices.saturating_mul(*copies));
            }
            // Its markers drawn at each vertex of its shapes (inherited
            // by its children, which count their own).
            let own = match n.tag_name().name() {
                "use" => d.vertices,
                _ => vertices(n),
            };
            let instances = if own == 0 { 0 } else { own.saturating_add(2) };
            for m in r.markers.iter().flatten() {
                let m = get(m);
                d.size = d.size.saturating_add(m.size.saturating_mul(instances));
                d.chain = d.chain.max(m.chain + 1);
            }
        }
        if d.chain > MAX_CHAIN {
            return Err(FileError::TooComplex);
        }
        done.insert(n.id(), d);
        open.remove(&n.id());
    }
    Ok(done.get(&root.id()).map_or(0, |d| d.size))
}

/// Refuses text past [`MAX_TEXT`] characters in one element, or
/// [`MAX_ALL_TEXT`] in all.
fn check_text(xml: &Document) -> Result<(), FileError> {
    let (mut end, mut one, mut all) = (0usize, 0u64, 0u64);
    for n in xml.descendants() {
        let id = n.id().get_usize();
        if id > end && n.is_element() && n.has_tag_name("text") {
            one = 0;
            end = n.descendants().next_back().map_or(id, |d| d.id().get_usize());
        }
        if id <= end && n.is_text() {
            let chars = n.text().map_or(0, |t| t.chars().count()) as u64;
            one += chars;
            all += chars;
            if one > MAX_TEXT || all > MAX_ALL_TEXT {
                return Err(FileError::TooComplex);
            }
        }
    }
    Ok(())
}

/// Filter values bounded: turbulence octaves, convolution kernels.
fn patches(xml: &Document) -> Vec<(Range<usize>, String)> {
    let numbers = |v: &str| -> Vec<f64> {
        (v.split(|c: char| c.is_whitespace() || c == ','))
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().unwrap_or(f64::INFINITY))
            .collect()
    };
    let mut out = Vec::new();
    for n in xml.descendants().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            "feTurbulence" => {
                if let Some(a) = n.attribute_node("numOctaves")
                    && numbers(a.value()).first().is_some_and(|&o| o > MAX_OCTAVES)
                {
                    out.push((a.range_value(), format!("{MAX_OCTAVES}")));
                }
            }
            "feConvolveMatrix" => {
                if let Some(a) = n.attribute_node("order") {
                    let o = numbers(a.value());
                    let (x, y) = (o.first().copied().unwrap_or(3.0), o.get(1).or(o.first()).copied().unwrap_or(3.0));
                    if x.max(y) > MAX_KERNEL_SIDE || x * y > MAX_KERNEL {
                        // Invalid: its kernel no longer matches, passed through.
                        out.push((a.range_value(), "0".into()));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// An element as style sheets match it (as the parser does).
#[derive(Clone, Copy)]
struct Element<'a, 'input>(Node<'a, 'input>);

impl simplecss::Element for Element<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Element)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Element)
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator) -> bool {
        self.0.attribute(name).is_some_and(|v| operator.matches(v))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass) -> bool {
        matches!(class, simplecss::PseudoClass::FirstChild) && self.prev_sibling_element().is_none()
    }
}
