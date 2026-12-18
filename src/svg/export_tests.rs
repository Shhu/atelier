//! Export As SVG: the file read back by `usvg` and drawn looks like the
//! document as Atelier draws it (shapes, strokes on every side, dashes,
//! path operations, gradients), in every styling; numbers, ids, text,
//! images, paths and what is left out.

use image::Rgba;

use super::*;
use crate::compose::gradient::GradientFill;
use crate::vector::{Live, Path, PathOp, ShapeKind, ShapeStroke, pt};

fn canvas(w: u32, h: u32) -> Document {
    Document::new(RgbaImage::new(w, h), None)
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> SubPath {
    SubPath::polygon([pt(x0, y0), pt(x1, y0), pt(x1, y1), pt(x0, y1)])
}

fn with_op(mut s: SubPath, op: PathOp) -> SubPath {
    s.op = op;
    s
}

fn filled(subpaths: Vec<SubPath>, fill: Paint) -> Shape {
    Shape {
        path: Path { subpaths },
        fill,
        stroke: ShapeStroke::default(),
        live: None,
    }
}

fn add(doc: &mut Document, shape: Shape) {
    doc.add_shape_layer("Shape".into(), "Shape", shape);
}

fn options() -> SvgOptions {
    SvgOptions {
        images: Images::None,
        ..SvgOptions::default()
    }
}

/// The file drawn back at the canvas size.
fn drawn(svg: &str, (w, h): (u32, u32)) -> RgbaImage {
    let source = crate::svg::Source::from_bytes(std::sync::Arc::new(svg.as_bytes().to_vec()), None)
        .unwrap_or_else(|e| panic!("{e}: {svg}"));
    source.render((w, h), true, None, None).unwrap()
}

/// Mean difference (premultiplied, 0..255) and the share of pixels off
/// by more than a quarter.
fn difference(a: &RgbaImage, b: &RgbaImage) -> (f64, f64) {
    let pre = |p: &Rgba<u8>| {
        let a = f64::from(p[3]) / 255.0;
        [f64::from(p[0]) * a, f64::from(p[1]) * a, f64::from(p[2]) * a, f64::from(p[3])]
    };
    let (mut sum, mut off) = (0.0, 0usize);
    for (p, q) in a.pixels().zip(b.pixels()) {
        let (p, q) = (pre(p), pre(q));
        let d = (0..4).map(|i| (p[i] - q[i]).abs()).fold(0.0, f64::max);
        sum += d;
        if d > 64.0 {
            off += 1;
        }
    }
    let n = (a.width() * a.height()) as f64;
    (sum / n, off as f64 / n)
}

/// Exported, read back: drawn as Atelier draws it.
fn round_trip(doc: &Document, o: &SvgOptions) -> String {
    let out = export(doc, o, "test");
    let back = drawn(&out.svg, (doc.width(), doc.height()));
    let (mean, off) = difference(&back, &doc.flatten());
    assert!(mean < 1.5 && off < 0.004, "mean {mean}, off {off}:\n{}", out.svg);
    out.svg
}

fn stroke(paint: Paint, width: f32, align: Align) -> ShapeStroke {
    ShapeStroke {
        paint,
        width,
        align,
        ..ShapeStroke::default()
    }
}

#[test]
fn numbers_and_ids() {
    assert_eq!(number(1.0, 2), "1");
    assert_eq!(number(1.256, 2), "1.26");
    assert_eq!(number(-0.001, 2), "0");
    assert_eq!(number(10.5, 7), "10.5");
    assert_eq!(number(f64::NAN, 2), "0");
    assert_eq!(number(1.23456, 0), "1.2", "at least one place");
    assert_eq!(minimal(0), "a");
    assert_eq!(minimal(25), "z");
    assert_eq!(minimal(26), "aa");
    assert_eq!(minimal(27), "ab");
    assert_eq!(valid_id("Shape 1"), "Shape_1");
    assert_eq!(valid_id("1 <logo>"), "_1__logo_");
    assert_eq!(valid_id("Étoile"), "Étoile");
}

#[test]
fn shapes_fills_strokes_and_dashes_look_the_same() {
    let mut doc = canvas(240, 160);
    add(
        &mut doc,
        Shape::live(
            Live::new(ShapeKind::Rectangle, Bounds::of(pt(10.0, 10.0), pt(80.0, 60.0))),
            Paint::Color([200, 30, 40]),
            stroke(Paint::Color([0, 0, 0]), 4.0, Align::Center),
        ),
    );
    add(
        &mut doc,
        Shape::live(
            Live::new(ShapeKind::Ellipse, Bounds::of(pt(100.5, 10.0), pt(170.0, 70.0))),
            Paint::Color([30, 160, 40]),
            stroke(Paint::Color([0, 0, 200]), 6.0, Align::Inside),
        ),
    );
    add(
        &mut doc,
        Shape::live(
            Live::new(ShapeKind::Triangle, Bounds::of(pt(180.0, 10.0), pt(230.0, 70.0))),
            Paint::None,
            stroke(Paint::Color([90, 0, 90]), 5.0, Align::Outside),
        ),
    );
    let mut dashed = stroke(Paint::Color([0, 0, 0]), 3.0, Align::Center);
    dashed.dash = Some([2.0, 1.0]);
    dashed.cap = Cap::Round;
    dashed.join = Join::Round;
    let mut open = SubPath::polygon([pt(20.0, 140.0), pt(60.0, 90.0), pt(100.0, 140.0)]);
    open.closed = false;
    add(
        &mut doc,
        Shape {
            path: Path {
                subpaths: vec![open],
            },
            fill: Paint::None,
            stroke: dashed,
            live: None,
        },
    );
    let mut square = stroke(Paint::Color([250, 120, 0]), 8.0, Align::Center);
    square.cap = Cap::Square;
    square.join = Join::Bevel;
    add(
        &mut doc,
        Shape {
            path: Path {
                subpaths: vec![{
                    let mut s = SubPath::polygon([pt(130.0, 100.0), pt(160.0, 140.0), pt(200.0, 95.0)]);
                    s.closed = false;
                    s
                }],
            },
            fill: Paint::None,
            stroke: square,
            live: None,
        },
    );
    let svg = round_trip(&doc, &options());
    // Readable as vector apps write it: a path per simple shape.
    assert!(svg.contains("stroke-dasharray:6 3"), "{svg}");
    assert!(svg.contains("<style>"), "internal CSS by default");
    // The other stylings draw the same.
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle] {
        for minify in [false, true] {
            let o = SvgOptions {
                styling,
                minify,
                ..options()
            };
            let svg = round_trip(&doc, &o);
            assert!(!svg.contains("class="));
            assert_eq!(svg.contains('\n'), !minify);
        }
    }
}

#[test]
fn path_operations_give_the_same_area() {
    let ops = [PathOp::Combine, PathOp::Subtract, PathOp::Intersect, PathOp::Exclude];
    for op in ops {
        let mut doc = canvas(120, 100);
        add(
            &mut doc,
            filled(
                vec![
                    rect(10.0, 10.0, 70.0, 70.0),
                    with_op(rect(40.0, 30.0, 100.0, 90.0), op),
                ],
                Paint::Color([0, 90, 200]),
            ),
        );
        let svg = round_trip(&doc, &options());
        // One path, whatever the operation: no masks.
        assert!(!svg.contains("<mask") && svg.matches("<path").count() == 1, "{op:?}: {svg}");
    }
    // A hole within one part, the other part turned the other way (both
    // combined): still one compound path.
    let mut doc = canvas(200, 100);
    let mut reversed_part = rect(120.0, 10.0, 190.0, 90.0);
    reversed_part.anchors.reverse();
    add(
        &mut doc,
        filled(
            vec![
                rect(10.0, 10.0, 90.0, 90.0),
                reversed_part,
                with_op(rect(30.0, 30.0, 70.0, 70.0), PathOp::Subtract),
                with_op(rect(140.0, 30.0, 170.0, 70.0), PathOp::Subtract),
            ],
            Paint::Color([0, 0, 0]),
        ),
    );
    let mut inside = stroke(Paint::Color([255, 0, 0]), 3.0, Align::Inside);
    inside.join = Join::Miter;
    doc.set_shape(doc.active, {
        let mut s = doc.active_layer().shape.as_deref().unwrap().clone();
        s.stroke = inside;
        s
    });
    let svg = round_trip(&doc, &options());
    assert_eq!(svg.matches("<path").count(), 3, "fill, stroke, mask: {svg}");
    // Three operations in a row.
    let mut doc = canvas(120, 100);
    add(
        &mut doc,
        filled(
            vec![
                rect(10.0, 10.0, 60.0, 60.0),
                with_op(rect(30.0, 30.0, 90.0, 90.0), PathOp::Exclude),
                with_op(rect(20.0, 20.0, 110.0, 50.0), PathOp::Intersect),
                with_op(rect(50.0, 0.0, 60.0, 100.0), PathOp::Subtract),
            ],
            Paint::Color([0, 120, 0]),
        ),
    );
    doc.set_shape(doc.active, {
        let mut s = doc.active_layer().shape.as_deref().unwrap().clone();
        s.stroke = stroke(Paint::Color([0, 0, 0]), 2.0, Align::Outside);
        s
    });
    round_trip(&doc, &options());
}

#[test]
fn gradients_look_the_same() {
    use crate::paint::gradient::Shape as G;
    for (style, angle, reverse) in [
        (G::Linear, 90.0, false),
        (G::Linear, 30.0, true),
        (G::Radial, 0.0, false),
        (G::Reflected, 0.0, false),
        (G::Reflected, 45.0, true),
    ] {
        let mut gradient = crate::paint::gradient::Gradient::default();
        // A midpoint off center: sampled between the stops.
        if let Some(s) = gradient.colors.first_mut() {
            s.midpoint = 0.3;
        }
        let fill = GradientFill {
            gradient: gradient.resolved([255, 0, 0], [0, 0, 255]),
            style,
            angle,
            scale: 0.8,
            reverse,
        };
        let mut doc = canvas(160, 100);
        add(
            &mut doc,
            filled(vec![rect(10.0, 10.0, 150.0, 90.0)], Paint::Gradient(fill)),
        );
        round_trip(&doc, &options());
    }
    // Angle and diamond: approximated, said so.
    let mut doc = canvas(100, 100);
    let fill = GradientFill {
        style: G::Angle,
        ..GradientFill::default()
    };
    add(&mut doc, filled(vec![rect(10.0, 10.0, 90.0, 90.0)], Paint::Gradient(fill)));
    let out = export(&doc, &options(), "t");
    assert_eq!(out.notes.len(), 1);
    assert!(out.notes[0].contains("Shape 1"), "{:?}", out.notes);
}

#[test]
fn groups_opacity_hidden_layers_and_ids() {
    let mut doc = canvas(100, 100);
    add(&mut doc, filled(vec![rect(0.0, 0.0, 50.0, 50.0)], Paint::Color([255, 0, 0])));
    add(&mut doc, filled(vec![rect(50.0, 0.0, 100.0, 50.0)], Paint::Color([0, 255, 0])));
    add(&mut doc, filled(vec![rect(0.0, 50.0, 50.0, 100.0)], Paint::Color([0, 0, 255])));
    doc.active_layer_mut().visible = false;
    let n = doc.layers.len();
    doc.layers[n - 2].opacity = 0.5;
    doc.layers[n - 2].name = "Shape 1".into();
    assert!(doc.group_layers(&[n - 3, n - 2]));
    let svg = round_trip(&doc, &options());
    assert!(svg.contains("<g id=\"Group_1\""), "{svg}");
    assert!(svg.contains("id=\"Shape_1\"") && svg.contains("id=\"Shape_1-2\""), "{svg}");
    assert!(svg.contains("opacity:0.5"));
    assert!(!svg.contains("#0000ff"), "hidden: left out");
    // Minimal: no ids but those referred to; unique: unlike layer names.
    let minimal = export(&doc, &SvgOptions { ids: ObjectIds::Minimal, ..options() }, "t").svg;
    assert!(!minimal.contains("id="), "{minimal}");
    let unique = export(&doc, &SvgOptions { ids: ObjectIds::Unique, ..options() }, "t").svg;
    assert!(!unique.contains("Shape_1") && unique.contains("id=\"a"), "{unique}");
    // Responsive: no size; else its size in pixels.
    assert!(!svg.contains("width=\"100px\""));
    let fixed = export(&doc, &SvgOptions { responsive: false, ..options() }, "t").svg;
    assert!(fixed.contains("width=\"100px\" height=\"100px\""));
}

#[test]
fn images_embedded_linked_or_left_out() {
    let mut pixels = RgbaImage::new(40, 30);
    for (x, _, p) in pixels.enumerate_pixels_mut() {
        *p = Rgba([(x * 6) as u8, 100, 50, 255]);
    }
    let mut doc = Document::new(pixels, None);
    add(&mut doc, filled(vec![rect(5.0, 5.0, 20.0, 20.0)], Paint::Color([0, 0, 0])));
    let embedded = SvgOptions {
        images: Images::Embed,
        ..options()
    };
    let svg = round_trip(&doc, &embedded);
    assert!(svg.contains("xlink:href=\"data:image/png;base64,"));
    assert!(svg.contains("xmlns:xlink"));
    let linked = export(&doc, &SvgOptions { images: Images::Link, ..options() }, "art");
    assert_eq!(linked.linked.len(), 1);
    assert_eq!(linked.linked[0].0, "art-1.png");
    assert!(linked.svg.contains("xlink:href=\"art-1.png\""));
    let none = export(&doc, &options(), "art");
    assert!(none.linked.is_empty() && !none.svg.contains("<image"));
    assert!(none.notes.is_empty(), "left out as asked: {:?}", none.notes);
}

#[test]
fn text_paths_and_notes() {
    let mut doc = canvas(200, 100);
    let mut text = crate::text::TextData {
        text: "Hello & <you>\nSecond".into(),
        anchor: (10.0, 40.0),
        ..Default::default()
    };
    text.runs[0].len = text.text.len();
    let mut layer = doc.active_layer().clone();
    layer.name = "Title".into();
    layer.text = Some(text.clone());
    layer.offset = (5, 0);
    doc.layers.push(layer);
    // Paragraph text: as pixels, said so.
    let mut boxed = doc.layers[0].clone();
    boxed.name = "Box".into();
    boxed.text = Some(crate::text::TextData {
        frame: Some((100.0, 50.0)),
        ..text
    });
    doc.layers.push(boxed);
    // Styles, masks, blend modes: said so.
    add(&mut doc, filled(vec![rect(0.0, 0.0, 10.0, 10.0)], Paint::Color([0, 0, 0])));
    doc.active_layer_mut().effects.stroke.enabled = true;
    doc.active_layer_mut().blend = BlendMode::Multiply;
    doc.work_path = Some(Path {
        subpaths: vec![rect(1.0, 2.0, 3.0, 4.0)],
    });
    let out = export(&doc, &options(), "t");
    let svg = &out.svg;
    assert!(svg.contains("<text id=\"Title\" transform=\"translate(15 40)\""), "{svg}");
    assert!(svg.contains(">Hello &amp; &lt;you&gt;</tspan>"), "{svg}");
    assert!(svg.contains("<tspan x=\"0\" y=\"57.6\">Second</tspan>"), "{svg}");
    assert!(svg.contains("font-size:48"));
    assert!(svg.contains("d=\"M1 2 L3 2 L3 4 L1 4 Z\""), "the Work Path: {svg}");
    assert_eq!(out.notes.len(), 3, "{:?}", out.notes);
    assert!(out.notes[0].contains("Box"));
    let no_paths = export(&doc, &SvgOptions { paths: false, ..options() }, "t");
    assert!(!no_paths.svg.contains("M1 2"));
    // Still a valid file, read back.
    drawn(svg, (200, 100));
}

#[test]
fn degenerate_documents() {
    // Nothing at all, empty paths, a zero-size and a huge shape.
    let mut doc = canvas(1, 1);
    drawn(&export(&doc, &options(), "t").svg, (1, 1));
    add(&mut doc, filled(vec![SubPath::default()], Paint::Color([0, 0, 0])));
    add(&mut doc, filled(vec![rect(0.0, 0.0, 0.0, 0.0)], Paint::Color([0, 0, 0])));
    let mut point = SubPath::polygon([pt(0.5, 0.5), pt(0.5, 0.5), pt(0.5, 0.5)]);
    point.op = PathOp::Exclude;
    add(
        &mut doc,
        filled(vec![rect(-1e7, -1e7, 1e7, 1e7), point], Paint::Color([0, 0, 0])),
    );
    let out = export(&doc, &options(), "t");
    assert!(!out.svg.contains("NaN") && !out.svg.contains("inf"));
    drawn(&out.svg, (1, 1));
}

/// Exported, read back: drawn as Atelier draws it, within `mean` and
/// `share` (see [`difference`]).
fn round_trip_within(doc: &Document, out: &Exported, mean: f64, share: f64) {
    let (m, off) = drawn_difference(doc, out);
    assert!(m < mean && off < share, "mean {m}, off {off}");
}

/// The file drawn back against the document.
fn drawn_difference(doc: &Document, out: &Exported) -> (f64, f64) {
    let back = drawn(&out.svg, (doc.width(), doc.height()));
    let (m, off) = difference(&back, &doc.flatten());
    if let Ok(dir) = std::env::var("SVGX_DUMP") {
        back.save(format!("{dir}/back.png")).unwrap();
        doc.flatten().save(format!("{dir}/flat.png")).unwrap();
        std::fs::write(format!("{dir}/out.svg"), &out.svg).unwrap();
    }
    (m, off)
}

/// Image Trace's output (a component per outline or hole, holes before
/// the islands in them): one path a layer, no masks, read back by
/// Atelier as it drew it. It was a chain of a mask per component, which
/// Atelier itself refused to open again.
#[test]
fn traced_shapes_are_one_path_each() {
    use crate::vector::image_trace::{Job as TraceJob, Preset, trace_image};
    // Rings (each a shape with a hole) on a grid, black on white, black
    // squares holding white holes holding black rings.
    let n = 1200u32;
    let img = RgbaImage::from_fn(n, n, |x, y| {
        let (cx, cy) = ((x % 60) as f32 - 30.0, (y % 60) as f32 - 30.0);
        let r = (cx * cx + cy * cy).sqrt();
        if (10.0..20.0).contains(&r) || (x / 300 + y / 300) % 2 == 0 && r > 26.0 {
            Rgba([0, 0, 0, 255])
        } else {
            Rgba([255, 255, 255, 255])
        }
    });
    let traced = trace_image(&img, &Preset::Default.settings(), &TraceJob::default()).unwrap();
    let mut doc = canvas(n, n);
    let shapes: Vec<(String, Shape)> = (traced.colors.iter())
        .map(|c| ("Traced".to_string(), filled(c.path.subpaths.clone(), Paint::Color(c.color))))
        .collect();
    let components: usize = shapes.iter().map(|(_, s)| s.path.subpaths.len()).sum();
    assert!(components > 2000, "{components}");
    assert!(
        (shapes.iter()).any(|(_, s)| {
            let ops: Vec<PathOp> = s.path.subpaths.iter().map(|p| p.op).collect();
            ops.windows(2).any(|w| w == [PathOp::Subtract, PathOp::Combine])
        }),
        "a component combined after one subtracted"
    );
    add_traced(&mut doc, shapes);
    let out = export(&doc, &options(), "t");
    assert_eq!(out.svg.matches("<mask").count(), 0);
    assert_eq!(out.svg.matches("<use").count(), 0);
    assert_eq!(out.svg.matches("<path").count(), traced.colors.len());
    // The anchors as they are: the file about the size of their numbers.
    let anchors: usize = (doc.layers.iter())
        .filter_map(|l| l.shape.as_ref())
        .map(|s| s.path.subpaths.iter().map(|p| p.anchors.len()).sum::<usize>())
        .sum();
    assert!(out.svg.len() < anchors * 60, "{} bytes, {anchors} anchors", out.svg.len());
    round_trip_within(&doc, &out, 1.0, 0.002);
}

/// Overlapping components in any order of operations: one path of the
/// exact area, drawn back as Atelier draws it.
#[test]
fn any_operations_give_one_exact_path() {
    let mut doc = canvas(200, 160);
    let star = |c: Pt, r: f32, k: usize| {
        SubPath::polygon((0..k).map(|i| {
            let a = i as f32 * std::f32::consts::TAU * 2.0 / k as f32;
            pt(c.x + r * a.cos(), c.y + r * a.sin())
        }))
    };
    add(
        &mut doc,
        filled(
            vec![
                rect(10.0, 10.0, 120.0, 120.0),
                with_op(rect(60.0, 40.0, 190.0, 100.0), PathOp::Subtract),
                with_op(star(pt(90.0, 80.0), 60.0, 5), PathOp::Combine),
                with_op(rect(20.0, 60.0, 180.0, 70.0), PathOp::Subtract),
                with_op(rect(30.0, 30.0, 50.0, 150.0), PathOp::Combine),
                with_op(rect(0.0, 0.0, 200.0, 140.0), PathOp::Intersect),
                with_op(rect(100.0, 100.0, 150.0, 150.0), PathOp::Exclude),
            ],
            Paint::Color([200, 30, 30]),
        ),
    );
    let out = export(&doc, &options(), "t");
    assert!(!out.svg.contains("<mask") && out.svg.matches("<path").count() == 1, "{}", out.svg);
    assert!(out.svg.contains("fill-rule:evenodd"), "the area's own contours: {}", out.svg);
    round_trip_within(&doc, &out, 1.0, 0.003);
}

/// A shape with a stroke whose gradient runs along or across it.
fn ring(how: StrokeGradient) -> Document {
    use crate::paint::gradient::Gradient;
    let mut doc = canvas(140, 140);
    let gradient = GradientFill {
        gradient: Gradient::default().resolved([255, 0, 0], [0, 0, 255]),
        ..GradientFill::default()
    };
    let live = Live::new(ShapeKind::Ellipse, Bounds::of(pt(20.0, 20.0), pt(120.0, 120.0)));
    let stroke = ShapeStroke {
        gradient: how,
        ..stroke(Paint::Gradient(gradient), 16.0, Align::Center)
    };
    add(&mut doc, Shape::live(live, Paint::Color([250, 240, 200]), stroke));
    doc
}

/// SVG has no gradient along or across a stroke: the stroke drawn as an
/// image over its vector fill, said so. It was a plain linear gradient.
#[test]
fn gradient_strokes_along_or_across_as_images() {
    let o = SvgOptions {
        images: Images::Embed,
        ..options()
    };
    for how in [StrokeGradient::Along, StrokeGradient::Across] {
        let doc = ring(how);
        let out = export(&doc, &o, "t");
        assert_eq!(out.svg.matches("<image").count(), 1, "{how:?}");
        let fill = ["fill=\"#faf0c8\"", "fill:#faf0c8"];
        assert!(fill.iter().any(|f| out.svg.contains(f)), "the fill as a path");
        let note = t!("svg-note-stroke-gradients", names = t!("files3-quoted-name", name = "Shape 1"));
        assert_eq!(out.notes, [note], "{how:?}");
        round_trip_within(&doc, &out, 1.0, 0.002);
    }
    // Within the shape's box: an SVG gradient as before.
    let doc = ring(StrokeGradient::Within);
    let out = export(&doc, &o, "t");
    assert!(!out.svg.contains("<image") && out.notes.is_empty());
}

/// Type on a path as `<textPath>`: along the path, flipped, aligned and
/// raised as Atelier lays it; what SVG can't lay that way (another
/// effect, glyphs past the end) as an image, said so. It was a straight
/// line of text.
#[test]
fn type_on_a_path_follows_the_path() {
    use crate::text::TextEngine;
    use crate::vector::Anchor;
    let mut engine = TextEngine::new();
    // Inter: built in, the same in both.
    let style = CharStyle {
        size: 22.0,
        family: "Inter".into(),
        ..CharStyle::default()
    };
    let first = pt(30.0, 160.0);
    let curve = SubPath::new(
        vec![
            Anchor::smooth(pt(30.0, 160.0), pt(30.0, 100.0)),
            Anchor::smooth(pt(150.0, 90.0), pt(220.0, 90.0)),
            Anchor::smooth(pt(280.0, 170.0), pt(280.0, 220.0)),
        ],
        false,
    );
    let mut local = curve;
    local.map(&|p| p - first);
    let make = |engine: &mut TextEngine, text: &str, tp: TextPath, align: TextAlign| {
        let mut data = TextData::plain(text, style.clone());
        data.paragraphs[0].align = align;
        data.path = Some(tp);
        let rendered = engine.render(&data);
        let mut doc = canvas(320, 240);
        doc.add_text_layer(data, rendered, (first.x, first.y));
        let layout = engine.layout(doc.active_layer().text.as_ref().unwrap());
        let mut job = Job::default();
        job.layouts.insert(doc.active_layer().id, layout);
        (doc, job)
    };
    let o = SvgOptions {
        images: Images::Embed,
        ..options()
    };
    // The same text straight: drawn as the text engine draws it (its
    // optical size as it is, not set from the font size).
    {
        let data = TextData::plain("Along the curve", style.clone());
        let rendered = engine.render(&data);
        let mut doc = canvas(320, 240);
        doc.add_text_layer(data, rendered, (first.x, first.y));
        round_trip_within(&doc, &export(&doc, &o, "t"), 0.3, 0.001);
    }
    for (flip, start, end, align, line) in [
        (false, 0.0, 1.0, TextAlign::Left, PathAlign::Baseline),
        (true, 0.08, 0.93, TextAlign::Center, PathAlign::Center),
        (false, 0.1, 0.9, TextAlign::Right, PathAlign::Ascender),
    ] {
        let tp = TextPath {
            start,
            end,
            flip,
            align: line,
            ..TextPath::new(local.clone())
        };
        let (doc, job) = make(&mut engine, "Along the curve", tp, align);
        let out = export_with(&doc, &o, "t", &job).unwrap();
        assert!(out.svg.contains("<textPath"), "{}", out.svg);
        assert!(!out.svg.contains("<image") && out.notes.is_empty(), "{:?}", out.notes);
        let (mean, off) = drawn_difference(&doc, &out);
        assert!(mean < 0.6 && off < 0.004, "{flip} {align:?} {line:?}: mean {mean}, off {off}");
    }
    // Skewed glyphs, or glyphs past the end: as Atelier draws them.
    let skew = TextPath {
        effect: PathEffect::Skew,
        ..TextPath::new(local.clone())
    };
    let long = TextPath {
        end: 0.3,
        ..TextPath::new(local.clone())
    };
    for (tp, text) in [(skew, "Along the curve"), (long, "Along the curve, too long")] {
        let (doc, job) = make(&mut engine, text, tp, TextAlign::Left);
        let out = export_with(&doc, &o, "t", &job).unwrap();
        assert!(!out.svg.contains("<textPath") && out.svg.contains("<image"));
        let name = doc.active_layer().name.clone();
        let note = t!("svg-note-text", names = t!("files3-quoted-name", name = name.as_str()));
        assert_eq!(out.notes, [note]);
        round_trip_within(&doc, &out, 0.2, 0.001);
    }
}

/// One class per paint: the masks' white is the fills' white.
#[test]
fn the_same_color_is_one_class() {
    let mut doc = canvas(100, 100);
    let shape = Shape {
        stroke: stroke(Paint::Color([0, 0, 0]), 4.0, Align::Inside),
        ..filled(vec![rect(10.0, 10.0, 90.0, 90.0)], Paint::Color([255, 255, 255]))
    };
    add(&mut doc, shape);
    let svg = export(&doc, &options(), "t").svg;
    assert!(svg.contains("<mask"), "{svg}");
    assert_eq!(svg.matches("{fill:#ffffff;}").count(), 1, "{svg}");
    assert!(!svg.contains("#fff;"), "{svg}");
}

/// The export followed: its progress up to the end, or cancelled.
#[test]
fn progress_and_cancel() {
    let mut doc = canvas(100, 100);
    for k in 0..4 {
        let x = k as f32 * 20.0;
        add(&mut doc, filled(vec![rect(x, x, x + 30.0, x + 30.0)], Paint::Color([0, 0, 0])));
    }
    let job = Job::default();
    assert!(export_with(&doc, &options(), "t", &job).is_some());
    assert_eq!(job.progress.load(Ordering::Relaxed), 1000);
    job.cancel.store(true, Ordering::Relaxed);
    assert!(export_with(&doc, &options(), "t", &job).is_none());
}

/// Cancel stops a shape's area being computed, not only between layers.
#[test]
fn cancel_stops_within_a_shape() {
    let mut doc = canvas(200, 200);
    let mut subpaths = Vec::new();
    for k in 0..2400 {
        let (x, y) = ((k % 40) as f32 * 2.0, (k / 40) as f32 * 2.0);
        let mut s = crate::vector::shape::ellipse(Bounds::of(pt(x, y), pt(x + 60.0, y + 50.0)));
        if k % 2 == 1 {
            s.op = PathOp::Subtract;
        }
        subpaths.push(s);
    }
    add(&mut doc, filled(subpaths, Paint::Color([0, 0, 0])));
    let started = std::time::Instant::now();
    assert!(export_with(&doc, &options(), "t", &Job::default()).is_some());
    let whole = started.elapsed();
    let job = Job::default();
    let cancel = Arc::clone(&job.cancel);
    let started = std::time::Instant::now();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(whole / 10);
        cancel.store(true, Ordering::Relaxed);
    });
    assert!(export_with(&doc, &options(), "t", &job).is_none());
    let _ = stopper.join();
    assert!(started.elapsed() < whole * 3 / 4, "{:?} of {whole:?}", started.elapsed());
}

/// Export As SVG of a large trace (Image Trace's High Fidelity Photo):
/// time, size, heap. `cargo test --release svg_export_of_a_large_trace -- --ignored --nocapture`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "a measurement"]
fn svg_export_of_a_large_trace() {
    use crate::vector::image_trace::{Job as TraceJob, Preset, trace_image};
    let (w, h) = (2449u32, 1633u32);
    let hash = |x: u32, y: u32| {
        let mut v = x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B) ^ 1;
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^ (v >> 12)
    };
    let img = RgbaImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let n = (hash(x, y) % 41) as f32 - 20.0;
        let blob = ((fx * 9.0).sin() * (fy * 7.0).cos() * 3.0).floor();
        let r = 128.0 + 90.0 * (fx * 6.0 + blob).sin() + n;
        let g = 128.0 + 90.0 * (fy * 5.0 - blob).cos() + n;
        let b = 128.0 + 80.0 * ((fx + fy) * 8.0).sin() + n;
        Rgba([r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8, 255])
    });
    for preset in [Preset::Default, Preset::SixteenColors, Preset::HighFidelityPhoto] {
        let traced = trace_image(&img, &preset.settings(), &TraceJob::default()).unwrap();
        let mut doc = canvas(w, h);
        let shapes: Vec<(String, Shape)> = (traced.colors.iter())
            .map(|c| ("Traced".to_string(), filled(c.path.subpaths.clone(), Paint::Color(c.color))))
            .collect();
        let (paths, anchors) = (shapes.iter()).fold((0, 0), |(p, a), (_, s)| {
            let n: usize = s.path.subpaths.iter().map(|c| c.anchors.len()).sum();
            (p + s.path.subpaths.len(), a + n)
        });
        add_traced(&mut doc, shapes);
        drop(traced);
        // Heap in use, sampled (glibc).
        let heap = || {
            // SAFETY: mallinfo2 only reads the allocator's counters.
            let m = unsafe { libc::mallinfo2() };
            (m.uordblks + m.hblkhd) as u64
        };
        let before = heap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sampler = {
            let stop = std::sync::Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut peak = 0;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    peak = peak.max(heap());
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                peak
            })
        };
        let t = std::time::Instant::now();
        let out = export(&doc, &SvgOptions::default(), "t");
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let peak = sampler.join().unwrap().max(heap()).saturating_sub(before) >> 10;
        let contours = out.svg.matches("fill-rule").count();
        println!(
            "{preset:?}: {paths} components, {anchors} anchors: {:.2} s, heap peak +{} MB, \
             {:.1} MB, {} paths ({contours} as contours), notes {:?}",
            t.elapsed().as_secs_f64(),
            peak / 1024,
            out.svg.len() as f64 / 1e6,
            out.svg.matches("<path").count(),
            out.notes
        );
        let t = std::time::Instant::now();
        let back = crate::svg::Source::from_bytes(std::sync::Arc::new(out.svg.into_bytes()), None);
        println!("  read back: {:?} in {:.2} s", back.err(), t.elapsed().as_secs_f64());
    }
}

/// `shapes` added as Image Trace adds them.
fn add_traced(doc: &mut Document, shapes: Vec<(String, Shape)>) {
    let (names, shapes): (Vec<String>, Vec<Shape>) = shapes.into_iter().unzip();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let layers =
        crate::document::traced_layers(shapes, doc.traced_limit(), &cancel, &|_| {}).unwrap();
    doc.add_traced_layers("Trace".into(), None, names.into_iter().zip(layers).collect());
}
