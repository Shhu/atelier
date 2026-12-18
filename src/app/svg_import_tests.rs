//! Opening and placing SVG files through the app: the Rasterize SVG
//! window and its settings, Cancel, the memory question, damaged files,
//! drag and drop, placed SVGs exported again as they were.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use image::{Rgba, RgbaImage};

use super::*;
use crate::svg::tests::{red_square, svg};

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
    crate::testing::test_dir(&format!("svg-app-{name}"))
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
    let i = &a.svg_import;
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
        .svg_import
        .window
        .as_deref()
        .expect("Rasterize SVG open")
}

fn window_open(app: &AtelierApp) -> bool {
    app.svg_import.window.is_some()
}

fn opened(app: &AtelierApp) -> bool {
    app.tab_count() > 0 && !app.svg_import.busy()
}

fn logo(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, red_square()).unwrap();
    path
}

#[test]
fn opening_an_svg_asks_how_then_opens_it() {
    let dir = folder("open");
    let path = logo(&dir, "logo.svg");
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    // Its first frame only sizes it.
    h.run_steps(3);
    assert!(h.state().modal_open(), "the window keeps the keyboard");
    let w = window(&h);
    assert_eq!((w.width, w.height, w.ppi), (200, 100, 72.0));
    assert!(w.anti_aliased && w.keep_ratio);
    // At 144 ppi, through the window's field: twice as large.
    h.get_by_label(&t!("pdf-resolution")).click();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text("144".into()));
    h.key_press(Key::Tab);
    h.run_steps(3);
    assert_eq!((window(&h).width, window(&h).height), (400, 200));
    // The width typed, the height follows (proportions kept).
    h.get_by_label(&t!("optbar-width-short")).click();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text("300".into()));
    h.key_press(Key::Tab);
    h.run_steps(3);
    assert_eq!((window(&h).width, window(&h).height), (300, 150));
    h.get_by_label(&t!("dialog-ok")).click();
    settle(&mut h, opened);
    let doc = h.state().doc.as_ref().unwrap();
    assert_eq!((doc.width(), doc.height(), doc.resolution()), (300, 150, 144.0));
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.path.as_deref(), Some(path.as_path()));
    let image = doc.flatten();
    assert_eq!(image.get_pixel(40, 60).0, [255, 0, 0, 255]);
    assert_eq!(image.get_pixel(200, 60)[3], 0, "on transparency");
    assert_eq!(
        h.state().status,
        t!("status-opened", path = path.display().to_string())
    );
    // Opened again: its tab shown, nothing asked.
    h.state_mut().open_path(&path);
    h.run_steps(2);
    assert!(!h.state().svg_import.busy());
    assert_eq!(h.state().tab_count(), 1);
}

#[test]
fn cancel_and_damaged_files_leave_nothing_open() {
    let dir = folder("cancel");
    let path = logo(&dir, "logo.svgz");
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    h.run_steps(3);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!h.state().svg_import.busy());
    assert_eq!(h.state().tab_count(), 0);
    // Damaged: said so.
    let bad = dir.join("bad.svg");
    std::fs::write(&bad, b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect").unwrap();
    h.state_mut().open_path(&bad);
    settle(&mut h, |app| !app.svg_import.busy());
    assert_eq!(h.state().tab_count(), 0);
    let status = h.state().status.to_string();
    assert!(status.contains(&t!("file-error-damaged")), "{status}");
}

#[test]
fn a_drawing_needing_more_than_the_free_memory_asks_first() {
    let dir = folder("memory");
    let path = logo(&dir, "logo.svg");
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, window_open);
    h.run_steps(3);
    crate::document::set_test_free_memory(Some(100_000));
    h.get_by_label(&t!("dialog-ok")).click();
    settle(&mut h, |app| app.open_anyway.is_some());
    h.run_steps(3);
    assert_eq!(h.state().tab_count(), 0);
    h.get_by_label(&t!("files6-open-anyway-ok")).click();
    crate::document::set_test_free_memory(None);
    settle(&mut h, opened);
    let doc = h.state().doc.as_ref().unwrap();
    assert_eq!((doc.width(), doc.height()), (200, 100));
}

#[test]
fn an_svg_dropped_asks_how_to_open_it() {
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
    let path = logo(&dir, "logo.svg");
    let mut h = app(None);
    h.input_mut()
        .dropped_files
        .push(Arc::new(Dropped(path.clone())));
    settle(&mut h, window_open);
    h.run_steps(3);
    h.key_press(Key::Enter);
    settle(&mut h, opened);
    assert_eq!(h.state().doc.as_ref().unwrap().width(), 200);
}

/// Placed: a smart object drawn from the SVG; Export Contents offers SVG
/// first and writes the file as it was placed.
#[test]
fn a_placed_svg_exports_its_contents_as_it_was() {
    use super::smart_ui::Command;
    let dir = folder("contents");
    let path = dir.join("logo.svg");
    std::fs::write(&path, svg("40", "40", "<circle cx=\"20\" cy=\"20\" r=\"20\" fill=\"#00f\"/>"))
        .unwrap();
    let doc = Document::new(RgbaImage::from_pixel(400, 300, Rgba([255; 4])), None);
    let mut h = app(Some(doc));
    h.state_mut().place_path(&path, false);
    h.run_steps(2);
    h.key_press(Key::Enter);
    settle(&mut h, |app| !app.transform_pending() && !app.transform_busy());
    let s = h.state().doc.as_ref().unwrap().active_layer().smart.as_deref().unwrap();
    assert!(s.contents.svg().is_some());
    super::files::SAVE_DIALOG.with_borrow_mut(|d| {
        d.asked.clear();
        d.answer = Some(dir.join("exported.svg"));
    });
    h.state_mut().run(Action::Smart(Command::ExportContents));
    h.run_steps(2);
    let asked = super::files::SAVE_DIALOG.with_borrow_mut(|d| std::mem::take(&mut d.asked));
    assert_eq!(asked[0].1, "svg", "its own format first");
    let exported = std::fs::read(dir.join("exported.svg")).unwrap();
    assert_eq!(exported, std::fs::read(&path).unwrap());
}

/// The Rasterize SVG window to look at:
/// `ATELIER_SVG=file.svg ATELIER_CAPTURE=out.png ATELIER_LANG=fr
/// cargo test capture_svg_import -- --ignored`.
#[test]
#[ignore = "needs a graphics renderer"]
fn capture_svg_import() {
    let path = PathBuf::from(std::env::var("ATELIER_SVG").expect("ATELIER_SVG"));
    if std::env::var("ATELIER_LANG").as_deref() == Ok("fr") {
        crate::i18n::set_lang(crate::i18n::Lang::Fr);
    }
    let mut h = app(None);
    h.state_mut().open_path(&path);
    settle(&mut h, |app| {
        app.svg_import
            .window
            .as_ref()
            .is_some_and(|w| w.shown.is_some())
    });
    h.run_steps(3);
    let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "svg.png".into());
    h.render().expect("a renderer").save(out).expect("written");
}

/// Several SVGs and PDFs opened at once (dropped together, chosen
/// together in Open): each read and its window shown in turn, none
/// dropped (the security audit's two dropped SVGs gave one tab).
#[test]
fn several_svgs_and_pdfs_all_open() {
    let dir = folder("several");
    let (a, c) = (logo(&dir, "a.svg"), logo(&dir, "c.svg"));
    let b = dir.join("b.pdf");
    let square = crate::pdf::tests::red_square(10.0, 10.0, 20.0);
    std::fs::write(&b, crate::pdf::tests::pdf(&[crate::pdf::tests::TestPage::new(72.0, 72.0, &square)])).unwrap();
    let mut h = app(None);
    for p in [&a, &b, &c] {
        h.state_mut().open_path(p);
    }
    assert_eq!(h.state().reads_queued.len(), 2);
    for n in 1..=3 {
        settle(&mut h, |a| a.svg_import.window.is_some() || a.pdf_import.window.is_some());
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        settle(&mut h, |a| a.tab_count() == n);
    }
    let names: Vec<String> = (0..3)
        .filter_map(|i| h.state().tab(i).and_then(|(d, _)| d.path.as_deref().map(files::file_name)))
        .collect();
    assert_eq!(names, ["a.svg", "b.pdf", "c.svg"]);
}
