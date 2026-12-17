//! A gradient on a shape's stroke, chosen in the stroke options of the
//! Properties panel: within, along or across the stroke, one undo step.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use image::{Rgba, RgbaImage};

use super::*;
use crate::compose::gradient::GradientFill;
use crate::vector::{
    Align, Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, StrokeGradient, pt,
};

fn app(gpu: bool) -> Harness<'static, AtelierApp> {
    let b = Harness::builder().with_size([1400.0, 1500.0]);
    let b = if gpu { b.wgpu() } else { b };
    let mut h = b.build_eframe(|cc| {
        let mut app = AtelierApp::new(cc, None);
        let mut doc = Document::new(RgbaImage::from_pixel(300, 200, Rgba([255; 4])), None);
        let live = Live::new(
            ShapeKind::Ellipse,
            Bounds::of(pt(40.0, 30.0), pt(260.0, 170.0)),
        );
        let stroke = ShapeStroke {
            paint: Paint::Gradient(GradientFill::default()),
            width: 24.0,
            align: Align::Center,
            ..Default::default()
        };
        doc.add_shape_layer(
            "Ellipse".into(),
            "Ellipse",
            Shape::live(live, Paint::None, stroke),
        );
        app.doc = Some(doc);
        app
    });
    h.run_steps(3);
    h
}

fn stroke(h: &Harness<'static, AtelierApp>) -> ShapeStroke {
    let d = h.state().doc.as_ref().unwrap();
    d.active_layer().shape.as_ref().unwrap().stroke.clone()
}

/// Opens the stroke options of the Properties panel (the drop-down list
/// showing the alignment).
fn open_options(h: &mut Harness<'static, AtelierApp>) {
    let center = t!("vector-align-center");
    h.get_by(move |n| {
        n.role() == egui::accesskit::Role::ComboBox && n.value().as_deref() == Some(&center)
    })
    .click();
    h.run_steps(2);
}

/// Opens the stroke options and picks `label`.
fn pick(h: &mut Harness<'static, AtelierApp>, label: &str) {
    open_options(h);
    h.get_by_label(label).click();
    h.run_steps(2);
}

#[test]
fn a_stroke_gradient_is_laid_along_or_across_from_the_properties() {
    let mut h = app(false);
    let steps = h.state().doc.as_ref().unwrap().history_step();
    let before = h.state().doc.as_ref().unwrap().active_layer().rev();
    pick(&mut h, &t!("trc-stroke-gradient-along"));
    assert_eq!(stroke(&h).gradient, StrokeGradient::Along);
    let d = h.state().doc.as_ref().unwrap();
    assert_eq!(d.history_step(), steps + 1);
    assert_ne!(d.active_layer().rev(), before, "rendered again");
    pick(&mut h, &t!("trc-stroke-gradient-across"));
    assert_eq!(stroke(&h).gradient, StrokeGradient::Across);
    h.state_mut().run(Action::Undo);
    h.run_steps(2);
    assert_ne!(stroke(&h).gradient, StrokeGradient::Across);
}

#[test]
fn a_stroke_of_one_color_offers_no_gradient_choice() {
    let mut h = app(false);
    {
        let d = h.state_mut().doc.as_mut().unwrap();
        let i = d.active;
        let mut shape = d.active_layer().shape.as_deref().cloned().unwrap();
        shape.stroke.paint = Paint::Color([0, 0, 0]);
        d.set_shape(i, shape);
    }
    h.run_steps(2);
    open_options(&mut h);
    assert!(h.query_by_label(&t!("vector-dashed-line")).is_some());
    assert!(h.query_by_label(&t!("trc-stroke-gradient-along")).is_none());
}

/// Capture of the stroke options and an ellipse stroked along
/// (`ATELIER_STROKE_GRADIENT`: within, along or across).
#[test]
#[ignore = "needs a graphics renderer"]
fn capture_stroke_gradient() {
    if std::env::var("ATELIER_LANG").as_deref() == Ok("fr") {
        crate::i18n::set_lang(crate::i18n::Lang::Fr);
    }
    let mut h = app(true);
    let label = match std::env::var("ATELIER_STROKE_GRADIENT").as_deref() {
        Ok("within") => t!("trc-stroke-gradient-within"),
        Ok("across") => t!("trc-stroke-gradient-across"),
        _ => t!("trc-stroke-gradient-along"),
    };
    pick(&mut h, &label);
    // The options shown again.
    open_options(&mut h);
    h.run_steps(5);
    let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "stroke.png".into());
    h.render().expect("a renderer").save(out).expect("written");
}
