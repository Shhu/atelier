//! Export As SVG: the file read back by `usvg` and drawn looks like the
//! document as Atelier draws it (shapes, strokes on every side, dashes,
//! path operations, gradients), in every styling; numbers, ids, text,
//! images, paths and what is left out.

use image::Rgba;

use super::*;
use crate::compose::gradient::GradientFill;
use crate::vector::{Live, ShapeKind, ShapeStroke, pt};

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
fn numbers_ids_and_base64() {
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
    for (data, b64) in [
        (&b""[..], ""),
        (b"f", "Zg=="),
        (b"fo", "Zm8="),
        (b"foo", "Zm9v"),
        (b"foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64(data), b64);
    }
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
        // Overlapping parts: only Combine is a single path.
        assert_eq!(svg.contains("<mask"), op != PathOp::Combine, "{op:?}: {svg}");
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
    // Three operations in a row, as masks.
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
