//! Opening and placing PDF and Illustrator files through the app: the
//! Import PDF window, its page and box, Cancel, the memory question, the
//! rendering cancelled, placed PDFs scaled up from their vectors.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use image::{Rgba, RgbaImage};

use super::*;
use crate::pdf::tests::{TestPage, pdf, red_square};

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

fn folder(name: &str) -> PathBuf {
    crate::testing::test_dir(&format!("pdf-app-{name}"))
}

/// Runs frames until `done`.
fn settle(h: &mut Harness<'static, AtelierApp>, done: impl Fn(&AtelierApp) -> bool) {
    for _ in crate::testing::patience() {
        h.run_steps(1);
        if done(h.state()) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let a = h.state();
    let i = &a.pdf_import;
    let state = (
        i.loading.is_some(),
        i.window.is_some(),
        i.rendering.is_some(),
    );
    panic!(
        "not done: {} (reading, window, rendering: {state:?}; {} tabs)",
        a.status,
        a.tab_count()
    );
}

fn window<'a>(h: &'a Harness<'static, AtelierApp>) -> &'a ImportWindow {
    h.state()
        .pdf_import
        .window
        .as_deref()
        .expect("Import PDF open")
}

fn window_open(app: &AtelierApp) -> bool {
    app.pdf_import.window.is_some()
}

fn opened(app: &AtelierApp) -> bool {
    app.tab_count() > 0 && !app.pdf_import.busy()
}

/// A 2 × 1 inch page with a red square of 1/2 inch at its bottom left,
/// its artwork box around it.
fn logo(dir: &Path, name: &str) -> PathBuf {
    let square = red_square(0.0, 0.0, 36.0);
    let page = TestPage {
        extra: "/ArtBox [0 0 36 36]",
        ..TestPage::new(144.0, 72.0, &square)
    };
    let path = dir.join(name);
    std::fs::write(&path, pdf(&[page])).unwrap();
    path
}

#[test]
fn opening_a_pdf_asks_how_then_opens_its_page() {
    let dir = folder("open");
    let path = logo(&dir, "logo.pdf");
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    // Its first frame only sizes it.
    h.run_steps(3);
    assert!(h.state().modal_open(), "the window keeps the keyboard");
    // A PDF opens with its crop box, at 300 ppi.
    let w = window(&h);
    assert_eq!(
        (w.crop, w.width, w.height, w.ppi),
        (CropTo::Crop, 600, 300, 300.0)
    );
    assert!(!w.white && w.anti_aliased && w.keep_ratio);
    h.get_by_label(&t!("dialog-ok")).click();
    settle(&mut h, opened);
    let doc = h.state().doc.as_ref().unwrap();
    assert_eq!((doc.width(), doc.height()), (600, 300));
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.resolution(), 300.0);
    assert_eq!(doc.path.as_deref(), Some(path.as_path()));
    let image = doc.flatten();
    assert_eq!(image.get_pixel(20, 280).0, [255, 0, 0, 255]);
    // Transparent around it, edges sharp.
    assert_eq!(image.get_pixel(150, 280)[3], 0);
    assert_eq!(image.get_pixel(20, 149)[3], 0);
    assert_eq!(
        h.state().status,
        t!("status-opened", path = path.display().to_string())
    );
}

#[test]
fn an_illustrator_file_opens_its_artwork_and_its_settings_apply() {
    let dir = folder("artwork");
    let path = logo(&dir, "logo.ai");
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    // Its first frame only sizes it.
    h.run_steps(3);
    let w = window(&h);
    assert_eq!((w.crop, w.width, w.height), (CropTo::Art, 150, 150));
    // On white, at 144 ppi, through the window's controls.
    h.get_by_label(&t!("app-fill-white")).click();
    h.run_steps(2);
    let fields = h.state().pdf_import.window.is_some();
    assert!(fields);
    let resolution = t!("pdf-resolution");
    h.get_by_label(&resolution).click();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text("144".into()));
    h.key_press(Key::Tab);
    h.run_steps(3);
    let w = window(&h);
    assert!(w.white);
    assert_eq!((w.ppi, w.width, w.height), (144.0, 72, 72));
    h.get_by_label(&t!("dialog-ok")).click();
    settle(&mut h, opened);
    let doc = h.state().doc.as_ref().unwrap();
    assert_eq!(
        (doc.width(), doc.height(), doc.resolution()),
        (72, 72, 144.0)
    );
    let image = doc.flatten();
    assert_eq!(image.get_pixel(36, 36).0, [255, 0, 0, 255]);
}

#[test]
fn another_page_and_box_of_a_document() {
    let dir = folder("pages");
    let square = red_square(10.0, 10.0, 20.0);
    let pages = [
        TestPage::new(100.0, 100.0, ""),
        TestPage::new(72.0, 144.0, &square),
    ];
    let path = dir.join("two.pdf");
    std::fs::write(&path, pdf(&pages)).unwrap();
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    // Its first frame only sizes it.
    h.run_steps(3);
    // The page field has the keyboard: the second page.
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text("2".into()));
    h.key_press(Key::Tab);
    h.run_steps(3);
    assert_eq!(window(&h).page, 1);
    assert_eq!((window(&h).width, window(&h).height), (300, 600));
    // Cropped to what it draws (its bounding box, once found).
    // The drop-down itself (its label text carries the same name).
    let label = t!("pdf-crop-to");
    let combo = h
        .query_all_by_label(&label)
        .max_by(|a, b| a.rect().width().total_cmp(&b.rect().width()))
        .expect("Crop To drop-down")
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
    h.get_by_label(&t!("pdf-crop-bounding-box")).click();
    settle(&mut h, |app| {
        app.pdf_import
            .window
            .as_ref()
            .is_some_and(|w| (w.width, w.height) == (83, 83))
    });
    assert_eq!(window(&h).crop, CropTo::BoundingBox);
    h.get_by_label(&t!("dialog-ok")).click();
    settle(&mut h, opened);
    let doc = h.state().doc.as_ref().unwrap();
    assert_eq!((doc.width(), doc.height()), (83, 83));
    assert_eq!(doc.flatten().get_pixel(41, 41).0, [255, 0, 0, 255]);
}

#[test]
fn cancel_leaves_nothing_open() {
    let dir = folder("cancel");
    let path = logo(&dir, "logo.pdf");
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    // Its first frame only sizes it.
    h.run_steps(3);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!h.state().pdf_import.busy());
    assert_eq!(h.state().tab_count(), 0);
}

/// A page slow to draw: a form of many triangles drawn many times.
fn heavy(dir: &Path) -> PathBuf {
    let mut form = String::new();
    for i in 0..2000 {
        let (x, y) = ((i * 37 % 480) as f64, (i * 91 % 480) as f64);
        form += &format!(
            "{} 0.5 0.2 rg {x} {y} m {} {} l {} {} l f\n",
            (i % 10) as f64 / 10.0,
            x + 30.0,
            y + 5.0,
            x + 10.0,
            y + 40.0
        );
    }
    let calls = "/Fm0 Do\n".repeat(200);
    let page = TestPage::new(500.0, 500.0, &calls);
    let mut data = pdf(&[page]);
    // The form, as object 5, its resources on the page.
    let text = String::from_utf8_lossy(&data).into_owned();
    let text = text.replace(
        "/Type /Page /Parent 2 0 R",
        "/Type /Page /Parent 2 0 R /Resources << /XObject << /Fm0 5 0 R >> >>",
    );
    let xref = text.find("xref\n").unwrap();
    let mut body = text[..xref].to_owned();
    let form_at = body.len();
    body += &format!(
        "5 0 obj\n<< /Type /XObject /Subtype /Form /BBox [0 0 500 500] /Length {} >>\nstream\n{form}\nendstream\nendobj\n",
        form.len()
    );
    // Offsets read again (the page's dictionary grew).
    let mut offsets = Vec::new();
    for n in 1..=5 {
        offsets.push(
            body.find(&format!("\n{n} 0 obj"))
                .map_or(form_at, |k| k + 1),
        );
    }
    let x = body.len();
    body += "xref\n0 6\n0000000000 65535 f \n";
    for o in offsets {
        body += &format!("{o:010} 00000 n \n");
    }
    body += &format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n");
    data = body.into_bytes();
    let path = dir.join("heavy.pdf");
    std::fs::write(&path, data).unwrap();
    path
}

#[test]
fn escape_stops_the_rendering() {
    let dir = folder("stop");
    let path = heavy(&dir);
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    // Its first frame only sizes it.
    h.run_steps(3);
    h.get_by_label(&t!("dialog-ok")).click();
    h.run_steps(1);
    assert!(h.state().pdf_import.working(), "rendering");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!h.state().pdf_import.busy());
    assert_eq!(h.state().tab_count(), 0);
    let name = files::file_name(&path);
    assert_eq!(
        h.state().status,
        t!("files6-status-open-cancelled", name = name.as_str())
    );
}

#[test]
fn a_page_needing_more_than_the_free_memory_asks_first() {
    let dir = folder("memory");
    let path = logo(&dir, "logo.pdf");
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    // Its first frame only sizes it.
    h.run_steps(3);
    crate::document::set_test_free_memory(Some(400_000));
    h.get_by_label(&t!("dialog-ok")).click();
    settle(&mut h, |app| app.open_anyway.is_some());
    h.run_steps(3);
    assert_eq!(h.state().tab_count(), 0);
    h.get_by_label(&t!("files6-open-anyway-ok")).click();
    crate::document::set_test_free_memory(None);
    settle(&mut h, opened);
    let doc = h.state().doc.as_ref().unwrap();
    assert_eq!((doc.width(), doc.height()), (600, 300));
}

#[test]
fn illustrator_files_without_their_pdf_are_refused() {
    let dir = folder("old-ai");
    let path = dir.join("old.ai");
    std::fs::write(
        &path,
        b"%!PS-Adobe-3.0\n%%Creator: Adobe Illustrator(R) 8.0\n",
    )
    .unwrap();
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, |app| !app.pdf_import.busy());
    assert_eq!(h.state().tab_count(), 0);
    let status = h.state().status.to_string();
    assert!(
        status.contains(&t!("pdf-error-not-pdf-compatible")),
        "{status}"
    );
    // Placed: refused the same way.
    let doc = Document::new(RgbaImage::from_pixel(100, 100, Rgba([255; 4])), None);
    let mut h = app(Some(doc));
    h.state_mut().place_path(&path, false);
    h.run_steps(2);
    assert_eq!(h.state().doc.as_ref().unwrap().layers.len(), 1);
    let status = h.state().status.to_string();
    assert!(
        status.contains(&t!("pdf-error-not-pdf-compatible")),
        "{status}"
    );
}

/// Columns of row `y` neither the background (white) nor red nor blue:
/// the width of the edges between them.
fn blurred(image: &RgbaImage, y: u32) -> usize {
    (0..image.width())
        .filter(|&x| {
            let p = image.get_pixel(x, y).0;
            ![[255, 255, 255, 255], [255, 0, 0, 255], [0, 0, 255, 255]].contains(&p)
        })
        .count()
}

#[test]
fn a_placed_pdf_stays_sharp_scaled_up() {
    let dir = folder("place");
    // Its left half red, its right half blue.
    let halves = "1 0 0 rg 0 0 20 40 re f 0 0 1 rg 20 0 20 40 re f";
    let page = TestPage::new(40.0, 40.0, halves);
    let path = dir.join("half.pdf");
    std::fs::write(&path, pdf(&[page])).unwrap();
    let doc = Document::new(RgbaImage::from_pixel(400, 300, Rgba([255; 4])), None);
    let mut h = app(Some(doc));
    {
        let app = h.state_mut();
        (app.zoom, app.pan, app.fit_pending) = (1.0, Vec2::ZERO, None);
    }
    h.run_steps(3);
    h.state_mut().place_path(&path, false);
    h.run_steps(2);
    assert!(h.state().transform_pending(), "{}", h.state().status);
    // Placed at the document's 72 ppi: 40 × 40, centered.
    let layer = h.state().doc.as_ref().unwrap().active_layer();
    let s = layer.smart.as_deref().expect("a smart object");
    assert_eq!(s.contents.size(), (40, 40));
    assert!(s.contents.pdf().is_some());
    // Its bottom right corner dragged 3 times as far from its top left.
    let view = h.state().last_view.expect("canvas shown");
    let from = view.to_screen(pos2(220.0, 170.0));
    let to = view.to_screen(pos2(300.0, 250.0));
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=4 {
        h.hover_at(from.lerp(to, i as f32 / 4.0));
        h.run_steps(1);
    }
    h.event(egui::Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    h.key_press(Key::Enter);
    settle(&mut h, |app| {
        !app.transform_pending() && !app.transform_busy()
    });
    let doc = h.state().doc.as_ref().unwrap();
    let layer = doc.active_layer();
    let (w, _) = (layer.image().width(), layer.image().height());
    assert!(w >= 110, "scaled up: {w}");
    // Drawn from its vectors: an edge of at most one pixel.
    let image = doc.flatten();
    assert!(blurred(&image, 200) <= 1, "{}", blurred(&image, 200));
    // Its pixels, scaled the same, blur over several.
    let raster = RgbaImage::from_fn(40, 40, |x, _| {
        if x < 20 {
            Rgba([255, 0, 0, 255])
        } else {
            Rgba([0, 0, 255, 255])
        }
    });
    let png = dir.join("half.png");
    raster.save(&png).unwrap();
    let doc = Document::new(RgbaImage::from_pixel(400, 300, Rgba([255; 4])), None);
    let mut h = app(Some(doc));
    {
        let app = h.state_mut();
        (app.zoom, app.pan, app.fit_pending) = (1.0, Vec2::ZERO, None);
    }
    h.run_steps(3);
    h.state_mut().place_path(&png, false);
    h.run_steps(2);
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=4 {
        h.hover_at(from.lerp(to, i as f32 / 4.0));
        h.run_steps(1);
    }
    h.event(egui::Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    h.key_press(Key::Enter);
    settle(&mut h, |app| {
        !app.transform_pending() && !app.transform_busy()
    });
    let image = h.state().doc.as_ref().unwrap().flatten();
    assert!(blurred(&image, 200) >= 2, "{}", blurred(&image, 200));
}

#[test]
fn a_pdf_dropped_without_a_document_asks_how_to_open_it() {
    #[derive(Debug)]
    struct Dropped(PathBuf);
    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|e| e.to_string())
        }
    }
    let dir = folder("drop");
    let path = logo(&dir, "logo.ai");
    let mut h = app(None);
    h.input_mut()
        .dropped_files
        .push(Arc::new(Dropped(path.clone())));
    settle(&mut h, window_open);
    // Its first frame only sizes it.
    h.run_steps(3);
    h.key_press(Key::Enter);
    settle(&mut h, opened);
    assert_eq!(h.state().doc.as_ref().unwrap().width(), 150);
}

/// The Import PDF window, or the page opened, to look at:
/// `ATELIER_PDF=file.ai ATELIER_CAPTURE=out.png ATELIER_LANG=fr
/// ATELIER_OPENED=1 cargo test capture_pdf_import -- --ignored`.
#[test]
#[ignore = "needs a graphics renderer"]
fn capture_pdf_import() {
    let path = PathBuf::from(std::env::var("ATELIER_PDF").expect("ATELIER_PDF"));
    if std::env::var("ATELIER_LANG").as_deref() == Ok("fr") {
        crate::i18n::set_lang(crate::i18n::Lang::Fr);
    }
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, |app| {
        app.pdf_import
            .window
            .as_ref()
            .is_some_and(|w| w.shown.is_some())
    });
    h.run_steps(3);
    if std::env::var("ATELIER_OPENED").is_ok() {
        h.key_press(Key::Enter);
        settle(&mut h, opened);
        h.run_steps(5);
    }
    let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "pdf.png".into());
    h.render().expect("a renderer").save(out).expect("written");
}

/// A placed Illustrator file: Edit Contents opens its page as pixels,
/// Export Contents offers its file first and writes it as it was placed.
#[test]
fn a_placed_illustrator_file_edits_and_exports_its_contents() {
    use super::smart_ui::Command;
    let dir = folder("contents");
    let path = logo(&dir, "logo.ai");
    let doc = Document::new(RgbaImage::from_pixel(400, 300, Rgba([255; 4])), None);
    let mut h = app(Some(doc));
    h.state_mut().place_path(&path, false);
    h.run_steps(2);
    h.key_press(Key::Enter);
    settle(&mut h, |app| !app.transform_pending() && !app.transform_busy());
    super::files::SAVE_DIALOG.with_borrow_mut(|d| {
        d.asked.clear();
        d.answer = Some(dir.join("exported.ai"));
    });
    h.state_mut().run(Action::Smart(Command::ExportContents));
    h.run_steps(2);
    let asked = super::files::SAVE_DIALOG.with_borrow_mut(|d| std::mem::take(&mut d.asked));
    assert_eq!(asked[0].1, "ai", "its own format first");
    let exported = std::fs::read(dir.join("exported.ai")).unwrap();
    assert_eq!(exported, std::fs::read(&path).unwrap());
    // Its artwork box at the document's 72 ppi, as pixels.
    h.state_mut().run(Action::Smart(Command::EditContents));
    h.run_steps(2);
    let doc = h.state().doc.as_ref().unwrap();
    assert_eq!((doc.width(), doc.height()), (36, 36));
    assert_eq!(doc.flatten().get_pixel(18, 18).0, [255, 0, 0, 255]);
}
