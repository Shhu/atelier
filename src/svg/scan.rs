//! What an SVG file asks of the parser and the renderer, found before
//! they work: the elements the tree would hold once `<use>` copies and
//! marker instances are made (resources converted for each element that
//! uses them counted for each), the longest chain of references (they
//! are followed recursively), the text laid out (each copy's too), the
//! work of matching style sheets, filters' work bounded.
//! References come from attributes, `style` attributes and style sheets
//! alike, and markers are inherited, as the parser applies them; an id
//! borne by several elements stands for the costliest of them.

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

/// Most work matching style rules: each rule tried on each element, a
/// selector with descendant combinators on every way to pick its
/// ancestors (the matcher backtracks), attribute values read, and
/// declarations written on the elements matched.
const MAX_STYLE_WORK: f64 = 1e8;

/// Most bytes the style parser reads (see [`style_reading`]): about a
/// second.
const MAX_STYLE_READING: f64 = 2e9;

/// Most references, once each element's references to an id are made
/// references to each element with that id.
const MAX_LINKS: u64 = 4 * MAX_NODES;

/// What [`scan`] found.
pub(super) struct Scan {
    /// Elements of the tree once copies are made.
    pub elements: u64,
    /// Values replaced by bounded ones (their ranges in the text).
    pub patches: Vec<(Range<usize>, String)>,
}

/// `text` with `patches` (ranges in it, in any order, not overlapping)
/// replaced.
pub(super) fn patched(text: &str, patches: &[(Range<usize>, impl AsRef<str>)]) -> String {
    let mut sorted: Vec<&(Range<usize>, _)> = patches.iter().collect();
    sorted.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (r, value) in sorted {
        out.push_str(&text[at..r.start]);
        out.push_str(value.as_ref());
        at = r.end;
    }
    out.push_str(&text[at..]);
    out
}

/// Copies an element referring to a resource makes of it.
#[derive(Clone, Copy)]
enum Copies {
    /// None (read once: a gradient's stops), or one (`<use>`).
    Fixed(u64),
    /// As the resource says (see [`copies_per_use`]).
    PerUse,
}

/// What one element refers to: ids (as keys, see [`Graph`]).
#[derive(Default)]
struct Refs {
    /// Ids followed, and the copies of their element each makes.
    to: Vec<(usize, Copies)>,
    /// Its markers (start, middle, end), its own or inherited.
    markers: [Option<usize>; 3],
}

/// Elements and ids as one graph: an element's key is its node's index,
/// an id's comes after them all. An id stands for every element bearing
/// it: the parser resolves a `<use>` to the first and other references
/// to the last (copies made by `<use>` included), so a crafted file
/// cannot hide a chain behind a decoy of the same id.
struct Graph<'a, 'input> {
    xml: &'a Document<'input>,
    /// Elements of each id (`ids[key - nodes]`).
    ids: Vec<Vec<Node<'a, 'input>>>,
    keys: HashMap<&'a str, usize>,
    nodes: usize,
}

impl<'a, 'input> Graph<'a, 'input> {
    fn new(xml: &'a Document<'input>) -> Self {
        let nodes = xml.descendants().map(|n| n.id().get_usize() + 1).max().unwrap_or(0);
        let mut graph = Self {
            xml,
            ids: Vec::new(),
            keys: HashMap::new(),
            nodes,
        };
        for n in xml.descendants().filter(|n| n.is_element()) {
            if let Some(id) = n.attribute("id") {
                let key = *graph.keys.entry(id).or_insert_with(|| {
                    graph.ids.push(Vec::new());
                    nodes + graph.ids.len() - 1
                });
                graph.ids[key - nodes].push(n);
            }
        }
        graph
    }

    /// The key of the id `id`, if an element bears it.
    fn id(&self, id: &str) -> Option<usize> {
        self.keys.get(id).copied()
    }

    /// The elements of an id key.
    fn elements(&self, key: usize) -> &[Node<'a, 'input>] {
        key.checked_sub(self.nodes).and_then(|i| self.ids.get(i)).map_or(&[], Vec::as_slice)
    }
}

/// Looks at `xml`: refused if its copies, its chains of references,
/// its text or its style sheets are past what any drawing needs.
pub(super) fn scan(xml: &Document) -> Result<Scan, FileError> {
    let graph = Graph::new(xml);
    let texts: Vec<String> = xml
        .descendants()
        .filter(|n| n.has_tag_name("style"))
        .filter(|n| (n.attribute("type")).is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("text/css")))
        .map(|n| n.children().filter_map(|c| c.text()).collect())
        .collect();
    let styles = (xml.descendants().filter_map(|n| n.attribute("style"))).chain(texts.iter().map(String::as_str));
    if styles.map(style_reading).sum::<f64>() > MAX_STYLE_READING {
        return Err(FileError::TooComplex);
    }
    let mut sheet = simplecss::StyleSheet::new();
    for t in &texts {
        sheet.parse_more(t);
    }
    check_style(xml, &sheet.rules)?;
    // Only the rules that refer to something matter.
    let rules: Vec<&simplecss::Rule> = (sheet.rules.iter())
        .filter(|r| r.declarations.iter().any(|d| d.value.contains("url(")))
        .collect();
    check_text(xml)?;
    let mut refs: HashMap<NodeId, Refs> = HashMap::new();
    let mut links = 0u64;
    for n in xml.descendants().filter(|n| n.is_element()) {
        let r = element_refs(n, &graph, &rules, &refs);
        if !r.to.is_empty() || r.markers.iter().any(Option::is_some) {
            links += r.to.len() as u64;
            refs.insert(n.id(), r);
        }
    }
    if links > MAX_LINKS {
        return Err(FileError::TooComplex);
    }
    let done = expanded(&graph, &refs)?;
    if done.size > MAX_NODES || done.text > MAX_ALL_TEXT {
        return Err(FileError::TooComplex);
    }
    Ok(Scan {
        elements: done.size,
        patches: patches(xml),
    })
}

/// Refuses style sheets whose matching would take longer than any
/// drawing needs: the parser tries every rule on every element (a
/// selector with `k` descendant combinators on every choice of `k` of
/// the element's ancestors, an attribute selector reading the values of
/// its attribute), then writes each declaration of a rule on every
/// element it matches. Stopped once the job reading the file is
/// cancelled.
fn check_style(xml: &Document, rules: &[simplecss::Rule]) -> Result<(), FileError> {
    if rules.is_empty() {
        return Ok(());
    }
    let elements: Vec<Node> = xml.descendants().filter(|n| n.is_element()).collect();
    let count = elements.len().max(1) as f64;
    // Elements at each depth.
    let mut at_depth: Vec<f64> = Vec::new();
    let mut depth: Vec<usize> = Vec::new();
    for n in &elements {
        let d = n.parent_element().and_then(|p| depth.get(p.id().get_usize())).map_or(0, |d| d + 1);
        let i = n.id().get_usize();
        if depth.len() <= i {
            depth.resize(i + 1, 0);
        }
        depth[i] = d;
        if at_depth.len() <= d {
            at_depth.resize(d + 1, 0.0);
        }
        at_depth[d] += 1.0;
    }
    // Bytes of each attribute selectors read, over all elements.
    let mut values: HashMap<String, f64> = HashMap::new();
    // Work of a selector with `k` descendant combinators.
    let mut by_k: HashMap<usize, f64> = HashMap::new();
    let mut work = 0.0;
    // Declarations written, at most on every element: counted exactly
    // (the matching known to be bounded) only if that is too much.
    let mut writes: Vec<(&simplecss::Rule, f64)> = Vec::new();
    for rule in rules {
        let selector = format!("{:?}", rule.selector);
        let k = selector.matches("combinator: Descendant").count();
        let matching = *by_k.entry(k).or_insert_with(|| {
            let choices = |d: usize| -> f64 {
                // d choose k, in floating point (it may be huge).
                (0..k.min(d + 1)).fold(1.0, |c, i| c * (d - i) as f64 / (i + 1) as f64).max(1.0)
            };
            at_depth.iter().enumerate().map(|(d, n)| n * choices(d)).sum()
        });
        // Each element's value of the attribute read (bar a mere
        // presence), a step every few bytes.
        let read: f64 = attribute_selectors(&selector)
            .map(|name| {
                *values.entry(name.to_owned()).or_insert_with(|| {
                    elements.iter().filter_map(|n| n.attribute(name)).map(|v| v.len() as f64).sum()
                })
            })
            .sum();
        work += matching * (1.0 + read / VALUE_BYTES / count);
        writes.push((rule, rule.declarations.len() as f64 * DECLARATION_WORK));
        if work > MAX_STYLE_WORK {
            return Err(FileError::TooComplex);
        }
        cancelled()?;
    }
    // At most: the rules not counted yet on every element.
    let mut rest: f64 = writes.iter().map(|(_, w)| w * count).sum();
    // The costliest counted first, until the rest fits.
    writes.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (rule, per) in writes {
        if work + rest <= MAX_STYLE_WORK {
            break;
        }
        rest -= per * count;
        for chunk in elements.chunks(4096) {
            cancelled()?;
            work += per * chunk.iter().filter(|&&n| rule.selector.matches(&Element(n))).count() as f64;
            if work > MAX_STYLE_WORK {
                return Err(FileError::TooComplex);
            }
        }
    }
    Ok(())
}

/// Bytes of an attribute's value an attribute selector reads in a step
/// of matching.
const VALUE_BYTES: f64 = 16.0;

/// Steps of matching a declaration written on an element is worth (its
/// value copied, the element's attributes searched).
const DECLARATION_WORK: f64 = 20.0;

/// The attributes whose values a selector (as debug printed) compares.
fn attribute_selectors(selector: &str) -> impl Iterator<Item = &str> {
    selector.split("Attribute(\"").skip(1).filter_map(|rest| {
        let (name, rest) = rest.split_once('"')?;
        (!rest.starts_with(", Exists")).then_some(name)
    })
}

/// Refused (as an interrupted read) once the job reading the file is
/// cancelled.
fn cancelled() -> Result<(), FileError> {
    if crate::vector_import::job_cancelled() {
        return Err(FileError::Io(std::io::ErrorKind::Interrupted.into()));
    }
    Ok(())
}

/// Bytes the style parser reads on `text` (a style sheet or a `style`
/// attribute): at the end of each declaration's value (and after a
/// number without a unit) it measures the line it is at from the start
/// of the text, quadratic in the declarations.
fn style_reading(text: &str) -> f64 {
    let declarations = text.bytes().enumerate().filter(|&(_, b)| b == b':');
    declarations.map(|(at, _)| 2.0 * at as f64).sum::<f64>() + text.len() as f64
}

/// The element `n`'s references (its markers inherited from its parent's
/// in `done`).
fn element_refs(
    n: Node,
    graph: &Graph,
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
        let mut targets = urls(value).filter_map(|id| graph.id(id));
        if slots.is_empty() {
            out.to.extend(targets.map(|t| (t, Copies::PerUse)));
            return;
        }
        let target = targets.next();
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
    if let Some(t) = href.and_then(|h| h.trim().strip_prefix('#')).and_then(|id| graph.id(id)) {
        // Copied where it is used; others (a gradient's stops) read once.
        let copies = u64::from(matches!(n.tag_name().name(), "use" | "feImage"));
        out.to.push((t, Copies::Fixed(copies)));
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

/// What an element (or an id) makes once its copies are: elements,
/// longest chain of references, vertices markers would be drawn on,
/// characters of text laid out.
#[derive(Clone, Copy, Default)]
struct Done {
    size: u64,
    chain: u32,
    vertices: u64,
    text: u64,
    /// For an id: the most of its elements' size, vertices and text times
    /// the copies each use makes ([`copies_per_use`]).
    per_use: (u64, u64, u64),
}

impl Done {
    /// The larger of each.
    fn max(self, o: Self) -> Self {
        Self {
            size: self.size.max(o.size),
            chain: self.chain.max(o.chain),
            vertices: self.vertices.max(o.vertices),
            text: self.text.max(o.text),
            per_use: (
                self.per_use.0.max(o.per_use.0),
                self.per_use.1.max(o.per_use.1),
                self.per_use.2.max(o.per_use.2),
            ),
        }
    }

    /// Its size, vertices and text, `copies` times.
    fn copied(&self, copies: Copies) -> (u64, u64, u64) {
        match copies {
            Copies::Fixed(k) => (
                self.size.saturating_mul(k),
                self.vertices.saturating_mul(k),
                self.text.saturating_mul(k),
            ),
            Copies::PerUse => self.per_use,
        }
    }
}

/// Characters of text each element holds directly, laid out (within a
/// `<text>`).
fn own_text(xml: &Document) -> HashMap<NodeId, u64> {
    let mut out: HashMap<NodeId, u64> = HashMap::new();
    let mut end = 0;
    for n in xml.descendants() {
        let id = n.id().get_usize();
        if id > end && n.is_element() && n.has_tag_name("text") {
            end = n.descendants().next_back().map_or(id, |d| d.id().get_usize());
        }
        if id <= end
            && n.is_text()
            && let Some(p) = n.parent()
        {
            *out.entry(p.id()).or_default() += n.text().map_or(0, |t| t.chars().count()) as u64;
        }
    }
    out
}

/// What the root element makes once every copy is (saturating: a cycle,
/// broken by the parser, counts once), refused past [`MAX_CHAIN`]
/// references in a row. Depth first without recursion: files nest
/// deeply.
fn expanded(graph: &Graph, refs: &HashMap<NodeId, Refs>) -> Result<Done, FileError> {
    let xml = graph.xml;
    let text = own_text(xml);
    let node = |key: usize| (key < graph.nodes).then(|| xml.get_node(NodeId::from(key))).flatten();
    // Children (no chain) and references (one more in the chain) of an
    // element; the elements of an id.
    let deps = |key: usize| -> Vec<usize> {
        let Some(n) = node(key) else {
            return graph.elements(key).iter().map(|e| e.id().get_usize()).collect();
        };
        let children = n.children().filter(|c| c.is_element()).map(|c| c.id().get_usize());
        let r = refs.get(&n.id());
        let to = r.into_iter().flat_map(|r| r.to.iter().map(|(t, _)| *t));
        let markers = r.into_iter().flat_map(|r| r.markers.iter().flatten().copied());
        children.chain(to).chain(markers).collect()
    };
    let cycle = Done {
        size: 1,
        ..Done::default()
    };
    let mut done: HashMap<usize, Done> = HashMap::new();
    let mut open: HashSet<usize> = HashSet::new();
    let root = xml.root_element().id().get_usize();
    let mut stack = vec![(root, false)];
    while let Some((key, ready)) = stack.pop() {
        if done.contains_key(&key) {
            continue;
        }
        if !ready {
            if !open.insert(key) {
                continue;
            }
            stack.push((key, true));
            for d in deps(key) {
                if !done.contains_key(&d) && !open.contains(&d) {
                    stack.push((d, false));
                }
            }
            continue;
        }
        // A dependency still open is an ancestor: a cycle, counted once.
        let get = |d: &usize| done.get(d).copied().unwrap_or(cycle);
        let Some(n) = node(key) else {
            // An id: the most any of its elements makes.
            let d = graph.elements(key).iter().fold(Done::default(), |d, e| {
                let mut e_done = get(&e.id().get_usize());
                let k = copies_per_use(*e);
                e_done.per_use = (
                    e_done.size.saturating_mul(k),
                    e_done.vertices.saturating_mul(k),
                    e_done.text.saturating_mul(k),
                );
                d.max(e_done)
            });
            done.insert(key, d);
            open.remove(&key);
            continue;
        };
        let mut d = Done {
            size: 1,
            vertices: vertices(n),
            text: text.get(&n.id()).copied().unwrap_or(0),
            ..Done::default()
        };
        for c in n.children().filter(|c| c.is_element()) {
            let c = get(&c.id().get_usize());
            d.size = d.size.saturating_add(c.size);
            d.chain = d.chain.max(c.chain);
            d.vertices = d.vertices.saturating_add(c.vertices);
            d.text = d.text.saturating_add(c.text);
        }
        if let Some(r) = refs.get(&n.id()) {
            for (t, copies) in &r.to {
                let t_done = get(t);
                let (size, vertices, text) = t_done.copied(*copies);
                d.size = d.size.saturating_add(size);
                d.chain = d.chain.max(t_done.chain + 1);
                // A <use> draws markers on its copy's shapes.
                d.vertices = d.vertices.saturating_add(vertices);
                d.text = d.text.saturating_add(text);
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
                d.text = d.text.saturating_add(m.text.saturating_mul(instances));
                d.chain = d.chain.max(m.chain + 1);
            }
        }
        if d.chain > MAX_CHAIN {
            return Err(FileError::TooComplex);
        }
        done.insert(key, d);
        open.remove(&key);
    }
    Ok(done.get(&root).copied().unwrap_or_default())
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use super::*;

    /// A style sheet's costing stops once the job reading the file is
    /// cancelled.
    #[test]
    fn style_costing_stops_on_cancel() {
        let body = format!("<style>*{{fill:red}}</style>{}", "<g/>".repeat(100));
        let text = String::from_utf8(crate::svg::tests::svg("10", "10", &body)).unwrap();
        let xml = Document::parse(&text).unwrap();
        assert!(scan(&xml).is_ok());
        let cancel = Arc::new(AtomicBool::new(true));
        let read = crate::vector_import::as_job(cancel, crate::vector_import::group(), || scan(&xml));
        let interrupted = |e: &FileError| matches!(e, FileError::Io(e) if e.kind() == std::io::ErrorKind::Interrupted);
        assert!(read.as_ref().err().is_some_and(interrupted), "{:?}", read.err());
    }
}
