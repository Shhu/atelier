//! Captures of the workspace's look (offscreen render), to compare with
//! the design: a poster of some 25 layers in groups, a shape selected.
//!
//! `ATELIER_CAPTURE=out.png ATELIER_LANG=fr cargo test capture_workspace
//! -- --ignored`, with `ATELIER_WIDTH` × `ATELIER_HEIGHT` (1440 × 900 by
//! default), `ATELIER_MENU=<menu title>` to open a menu and
//! `ATELIER_DIALOG=size` to open the Image Size dialog.

use super::*;
use egui_kittest::kittest::Queryable as _;
use crate::vector::{Bounds, Custom, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};

/// A shape layer named `name`: `kind` in `x0, y0, x1, y1`, filled `rgb`.
fn shape(doc: &mut Document, name: &str, kind: ShapeKind, b: [f32; 4], rgb: [u8; 3]) {
    let live = Live::new(kind, Bounds::of(pt(b[0], b[1]), pt(b[2], b[3])));
    let shape = Shape::live(live, Paint::Color(rgb), ShapeStroke::default());
    doc.add_shape_layer(name.into(), name, shape);
    doc.active_layer_mut().name = name.into();
}

/// A pixel layer named `name`, a block of `rgba` at `at`.
fn pixels(doc: &mut Document, name: &str, at: (i64, i64), size: (u32, u32), rgba: [u8; 4]) {
    let image = image::RgbaImage::from_pixel(size.0, size.1, image::Rgba(rgba));
    doc.add_layer(name.into(), image, at);
}

/// Groups the layers named `names` as `group`.
fn group(doc: &mut Document, group: &str, names: &[&str]) {
    let picked: Vec<usize> = names
        .iter()
        .filter_map(|n| doc.layers.iter().position(|l| l.name == *n))
        .collect();
    assert!(doc.group_layers(&picked), "grouped {group}");
    doc.active_layer_mut().name = group.into();
}

fn poster() -> Document {
    let paper = image::RgbaImage::from_pixel(420, 560, image::Rgba([244, 241, 234, 255]));
    let mut doc = Document::new(paper, Some("affiche-printemps.png".into()));
    doc.active_layer_mut().locked = true;
    pixels(&mut doc, "Grain", (0, 0), (420, 560), [189, 182, 166, 40]);
    pixels(&mut doc, "Texture", (0, 0), (420, 560), [216, 210, 196, 60]);
    shape(&mut doc, "Band", ShapeKind::Rectangle, [0.0, 420.0, 420.0, 560.0], [31, 58, 95]);
    doc.add_adjustment_layer(AdjustKind::Levels.initial(), None);
    doc.add_adjustment_layer(AdjustKind::HueSaturation.initial(), None);
    pixels(&mut doc, "Cloud 1", (40, 60), (90, 30), [255, 255, 255, 200]);
    pixels(&mut doc, "Cloud 2", (300, 90), (70, 24), [255, 255, 255, 200]);
    shape(&mut doc, "Sun", ShapeKind::Ellipse, [130.0, 80.0, 370.0, 320.0], [240, 138, 60]);
    doc.active_layer_mut().effects.shadow.enabled = true;
    shape(&mut doc, "Inner sun", ShapeKind::Ellipse, [172.0, 122.0, 328.0, 278.0], [246, 179, 106]);
    let rays: Vec<String> = (1..=6).map(|i| format!("Ray {i}")).collect();
    for (i, name) in rays.iter().enumerate() {
        let x = 60.0 + 50.0 * i as f32;
        shape(&mut doc, name, ShapeKind::Rectangle, [x, 20.0, x + 8.0, 60.0], [246, 179, 106]);
    }
    let star = Custom::Star;
    shape(&mut doc, "Star 3", ShapeKind::Custom(star), [300.0, 330.0, 360.0, 390.0], [31, 58, 95]);
    shape(&mut doc, "Star 2", ShapeKind::Custom(star), [220.0, 350.0, 260.0, 390.0], [31, 58, 95]);
    shape(&mut doc, "Star 1", ShapeKind::Custom(star), [108.0, 288.0, 222.0, 398.0], [31, 58, 95]);
    doc.active_layer_mut().effects.stroke.enabled = true;
    shape(&mut doc, "Title", ShapeKind::Rectangle, [32.0, 450.0, 300.0, 496.0], [244, 241, 234]);
    shape(&mut doc, "Date", ShapeKind::Rectangle, [34.0, 508.0, 240.0, 522.0], [246, 179, 106]);
    // Grouped once all are in their places, from the inside out.
    let rays: Vec<&str> = rays.iter().map(String::as_str).collect();
    group(&mut doc, "Rays", &rays);
    let illustration = ["Sun", "Inner sun", "Rays", "Star 1", "Star 2", "Star 3"];
    group(&mut doc, "Illustration", &illustration);
    group(&mut doc, "Titles", &["Title", "Date"]);
    let star = doc.layers.iter().position(|l| l.name == "Star 1");
    doc.active = star.expect("the star");
    doc
}

#[test]
#[ignore = "needs a graphics renderer"]
fn capture_workspace() {
    if std::env::var("ATELIER_LANG").as_deref() == Ok("fr") {
        i18n::set_lang(i18n::Lang::Fr);
    }
    let size = |var, default| {
        std::env::var(var)
            .ok()
            .and_then(|w| w.parse().ok())
            .unwrap_or(default)
    };
    let mut h = egui_kittest::Harness::builder()
        .with_size([size("ATELIER_WIDTH", 1440.0), size("ATELIER_HEIGHT", 900.0)])
        .wgpu()
        .build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            app.doc = Some(poster());
            app.add_tab(Document::new(
                image::RgbaImage::from_pixel(300, 200, image::Rgba([40, 160, 120, 255])),
                Some("logo-educ.ai".into()),
            ));
            app.switch_tab(0);
            app.primary = Color32::from_rgb(240, 138, 60);
            app.secondary = Color32::from_rgb(244, 241, 234);
            app.set_tool(Tool::PathSelect);
            app
        });
    h.run_steps(6);
    if let Ok(menu) = std::env::var("ATELIER_MENU") {
        h.get_by_label(&menu).click();
        h.run_steps(3);
    }
    if std::env::var("ATELIER_DIALOG").as_deref() == Ok("size") {
        h.state_mut().run(Action::ImageSize);
        h.run_steps(4);
    }
    let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "workspace.png".into());
    h.render().expect("a renderer").save(out).expect("written");
}
