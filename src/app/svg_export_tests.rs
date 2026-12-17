//! File › Export › Export As SVG through the app: the file asked first,
//! then the SVG Options; the file written with the options chosen, its
//! linked images beside it; what it left out said.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use image::{Rgba, RgbaImage};

use super::*;
use crate::vector::{Bounds, Live, Paint, Shape, ShapeKind, ShapeStroke, pt};

fn app(doc: Option<Document>) -> Harness<'static, AtelierApp> {
    let mut doc = doc;
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .build_eframe(move |cc| {
            let mut app = AtelierApp::new(cc, None);
            app.doc = doc.take();
            app
        });
    h.run_steps(3);
    h
}

fn document() -> Document {
    let mut doc = Document::new(RgbaImage::from_pixel(120, 80, Rgba([250, 250, 250, 255])), None);
    let live = Live::new(ShapeKind::Ellipse, Bounds::of(pt(10.0, 10.0), pt(70.0, 60.0)));
    let shape = Shape::live(live, Paint::Color([255, 0, 0]), ShapeStroke::default());
    doc.add_shape_layer("Ellipse".into(), "Ellipse", shape);
    doc
}

#[test]
fn export_as_svg_asks_where_then_the_options() {
    let dir = crate::testing::test_dir("svg-export-app");
    let file = dir.join("art.svg");
    let mut h = app(Some(document()));
    files::SAVE_DIALOG.with_borrow_mut(|d| {
        d.asked.clear();
        d.answer = Some(file.clone());
    });
    // From the File › Export menu.
    let item = h
        .state()
        .menus()
        .into_iter()
        .flat_map(|(_, entries)| entries)
        .any(|e| matches!(&e, MenuEntry::Submenu(_, sub) if sub.iter().any(|s| matches!(s, MenuEntry::Item(l, true, _, Action::ExportSvg) if *l == t!("svg-export-menu")))));
    assert!(item, "File › Export › Export As SVG…");
    h.state_mut().run(Action::ExportSvg);
    h.run_steps(3);
    let asked = files::SAVE_DIALOG.with_borrow_mut(|d| std::mem::take(&mut d.asked));
    assert_eq!(asked, [(t!("svg-export-title"), "svg".to_string())]);
    assert!(h.state().modal_open(), "the options keep the keyboard");
    // Images linked, then OK.
    let label = t!("svg-export-images");
    let combo = h
        .query_all_by_label(&label)
        .max_by(|a, b| a.rect().width().total_cmp(&b.rect().width()))
        .expect("Images drop-down")
        .rect();
    h.hover_at(combo.center());
    h.run_steps(1);
    h.drag_at(combo.center());
    h.run_steps(1);
    h.event(egui::Event::PointerButton {
        pos: combo.center(),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
    h.get_by_label(&t!("svg-images-link")).click();
    h.run_steps(2);
    h.get_by_label(&t!("svg-export-minify")).click();
    h.run_steps(2);
    let o = &h.state().svg_export.dialog.as_ref().unwrap().options;
    assert_eq!(o.images, crate::svg::export::Images::Link);
    assert!(o.minify);
    h.get_by_label(&t!("dialog-ok")).click();
    h.run_steps(3);
    assert!(h.state().svg_export.dialog.is_none());
    let svg = std::fs::read_to_string(&file).expect("written");
    assert!(svg.contains("<ellipse") || svg.contains("<path"), "{svg}");
    assert!(!svg.contains('\n'), "minified");
    assert!(svg.contains("xlink:href=\"art-1.png\""), "{svg}");
    let png = image::open(dir.join("art-1.png")).expect("the background beside it");
    assert_eq!(png.width(), 120);
    assert_eq!(
        h.state().status,
        t!("file-status-exported", path = file.display().to_string())
    );
    // The options are kept for the next export.
    assert!(h.state().svg_export.last.minify);
    // Cancelled where to: nothing asked further.
    files::SAVE_DIALOG.with_borrow_mut(|d| d.answer = None);
    h.state_mut().run(Action::ExportSvg);
    h.run_steps(2);
    assert!(h.state().svg_export.dialog.is_none());
}

#[test]
fn what_svg_leaves_out_is_said() {
    let dir = crate::testing::test_dir("svg-export-notes");
    let file = dir.join("notes.svg");
    let mut doc = document();
    doc.active_layer_mut().blend = crate::compose::BlendMode::Screen;
    let name = doc.active_layer().name.clone();
    let mut h = app(Some(doc));
    files::SAVE_DIALOG.with_borrow_mut(|d| d.answer = Some(file.clone()));
    h.state_mut().run(Action::ExportSvg);
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(file.exists());
    let status = h.state().status.to_string();
    assert!(status.contains(&name), "{status}");
    let quoted = t!("files3-quoted-name", name = name.as_str());
    let note = t!("svg-note-blend", names = quoted);
    assert!(status.contains(&note), "{status}");
}

/// The SVG Options window to look at:
/// `ATELIER_CAPTURE=out.png ATELIER_LANG=fr cargo test capture_svg_options -- --ignored`.
#[test]
#[ignore = "needs a graphics renderer"]
fn capture_svg_options() {
    if std::env::var("ATELIER_LANG").as_deref() == Ok("fr") {
        crate::i18n::set_lang(crate::i18n::Lang::Fr);
    }
    let dir = crate::testing::test_dir("svg-export-capture");
    let mut h = app(Some(document()));
    files::SAVE_DIALOG.with_borrow_mut(|d| d.answer = Some(dir.join("a.svg")));
    h.state_mut().run(Action::ExportSvg);
    h.run_steps(5);
    let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "svg-options.png".into());
    h.render().expect("a renderer").save(out).expect("written");
}
