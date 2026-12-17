//! File › Open of a PDF or an Illustrator file: the Import PDF window (the
//! page, the box it is cropped to, the size and resolution, the
//! background, anti-aliasing). The file is read and the page rendered off
//! the UI thread, the rendering can be cancelled, and a page larger than
//! the free memory asks first, like any file.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;

use image::RgbaImage;

use super::dialogs::{DialogSpec, block, floating_dialog, gap_between_blocks};
use super::*;
use crate::document::{FileError, MAX_RESOLUTION, MemoryUse, PdfImport};
use crate::pdf::{Area, CropTo, Look, POINTS, PdfFile, Source};

/// Side of the page's preview in the window.
const PREVIEW: f32 = 200.0;

/// Import PDF in the session: a file being read, its window, a page
/// being rendered.
#[derive(Default)]
pub(super) struct PdfImports {
    loading: Option<Loading>,
    window: Option<Box<ImportWindow>>,
    rendering: Option<Rendering>,
}

impl PdfImports {
    /// The window, a file being read or a page being rendered keep the
    /// keyboard.
    pub(super) fn busy(&self) -> bool {
        self.loading.is_some() || self.window.is_some() || self.rendering.is_some()
    }

    /// A page being rendered, not in a document yet.
    pub(super) fn working(&self) -> bool {
        self.rendering.is_some()
    }
}

struct Loading {
    path: PathBuf,
    memory: MemoryUse,
    started: f64,
    rx: mpsc::Receiver<Result<PdfFile, FileError>>,
}

struct Rendering {
    path: PathBuf,
    file: Arc<PdfFile>,
    import: PdfImport,
    started: f64,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<Option<Document>, FileError>>,
}

/// A page's preview and bounding box, made on another thread.
struct Previewed {
    page: usize,
    image: RgbaImage,
    /// What the page draws (its crop box if nothing).
    bounds: Area,
}

pub(super) struct ImportWindow {
    path: PathBuf,
    file: Arc<PdfFile>,
    memory: MemoryUse,
    pub(super) page: usize,
    pub(super) crop: CropTo,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) ppi: f32,
    pub(super) keep_ratio: bool,
    pub(super) white: bool,
    pub(super) anti_aliased: bool,
    /// Bounding boxes found, by page.
    bounds: HashMap<usize, Area>,
    shown: Option<(usize, egui::TextureHandle)>,
    asked: Option<(usize, mpsc::Receiver<Option<Previewed>>)>,
}

impl ImportWindow {
    fn new(path: PathBuf, file: Arc<PdfFile>, memory: MemoryUse) -> Self {
        let mut w = Self {
            crop: CropTo::default_for(&path),
            path,
            file,
            memory,
            page: 0,
            width: 1,
            height: 1,
            ppi: crate::pdf::DEFAULT_RESOLUTION as f32,
            keep_ratio: true,
            white: false,
            anti_aliased: true,
            bounds: HashMap::new(),
            shown: None,
            asked: None,
        };
        w.fit();
        w
    }

    /// The page's source, cropped as chosen (the bounding box once found,
    /// its crop box until then).
    fn source(&self) -> Option<Source> {
        let crop = match self.crop {
            CropTo::BoundingBox => CropTo::Crop,
            c => c,
        };
        let mut source = self.file.source(self.page, crop)?;
        if self.crop == CropTo::BoundingBox {
            if let Some(b) = self.bounds.get(&self.page) {
                source.area = *b;
            }
            source.crop = CropTo::BoundingBox;
        }
        Some(source)
    }

    /// Size in points, as shown.
    fn points(&self) -> (f64, f64) {
        self.source().map_or((1.0, 1.0), |s| s.size())
    }

    /// The pixels of the area at the resolution.
    fn fit(&mut self) {
        let (w, h) = self.points();
        let px = |v: f64| {
            (v * f64::from(self.ppi) / POINTS)
                .round()
                .clamp(1.0, f64::from(MAX_DIMENSION)) as u32
        };
        (self.width, self.height) = (px(w), px(h));
    }

    fn import(&self) -> PdfImport {
        PdfImport {
            page: self.page,
            crop: self.crop,
            size: (self.width, self.height),
            ppi: f64::from(self.ppi),
            look: Look {
                white: self.white,
                anti_aliased: self.anti_aliased,
            },
        }
    }

    /// The preview (and bounding box) of the page shown, asked once.
    fn update_preview(&mut self, ctx: &egui::Context) {
        if let Some((page, rx)) = &self.asked {
            match rx.try_recv() {
                Ok(done) => {
                    let page = *page;
                    self.asked = None;
                    if let Some(p) = done {
                        self.bounds.insert(p.page, p.bounds);
                        let size = [p.image.width() as usize, p.image.height() as usize];
                        let pixels = ColorImage::from_rgba_unmultiplied(size, p.image.as_raw());
                        let texture =
                            ctx.load_texture("pdf_import_page", pixels, IMAGE_TEX_OPTIONS);
                        self.shown = Some((page, texture));
                        if self.crop == CropTo::BoundingBox && page == self.page {
                            self.fit();
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.asked = None,
            }
        }
        if self.shown.as_ref().is_some_and(|(p, _)| *p == self.page) || self.asked.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (file, page) = (Arc::clone(&self.file), self.page);
        let side = PREVIEW * ctx.pixels_per_point();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Import PDF: preview");
            let done = preview(&file, page, side);
            let _ = tx.send(done);
            ctx.request_repaint();
        });
        self.asked = Some((page, rx));
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        self.preview_area(ui);
        gap_between_blocks(ui);
        let width = ui.available_width();
        let count = self.file.pages.len();
        if count > 1 {
            let mut number = self.page as u32 + 1;
            let suffix = format!(" / {count}");
            let label = t!("pdf-page");
            let max = count as u32;
            if ui_kit::number_field(ui, &label, &mut number, 1..=max, &suffix, width).changed() {
                self.page = (number.clamp(1, max) - 1) as usize;
                self.fit();
            }
            gap_between_blocks(ui);
        }
        block(ui, |ui| {
            ui_kit::field_label(ui, &t!("pdf-crop-to"));
            let shown = crop_label(self.crop);
            let mut crop = self.crop;
            ui_kit::combo(ui, "pdf_import_crop", None, &shown, width, |ui| {
                for c in CropTo::ALL {
                    ui.selectable_value(&mut crop, c, crop_label(c));
                }
            });
            if crop != self.crop {
                self.crop = crop;
                self.fit();
            }
        });
        gap_between_blocks(ui);
        block(ui, |ui| {
            ui_kit::section(ui, &t!("pdf-image-size"));
            let (pw, ph) = self.points();
            let ratio = pw / ph;
            let fit = |v: f64| (v.round() as u32).clamp(1, MAX_DIMENSION);
            let half = (ui.available_width() - 8.0) / 2.0;
            let (mut w_changed, mut h_changed) = (false, false);
            ui.horizontal(|ui| {
                let size = 1..=MAX_DIMENSION;
                let w = t!("optbar-width-short");
                let h = t!("optbar-height-short");
                w_changed =
                    ui_kit::number_field(ui, &w, &mut self.width, size.clone(), " px", half)
                        .changed();
                h_changed =
                    ui_kit::number_field(ui, &h, &mut self.height, size, " px", half).changed();
            });
            if self.keep_ratio && w_changed {
                self.height = fit(f64::from(self.width) / ratio);
            } else if self.keep_ratio && h_changed {
                self.width = fit(f64::from(self.height) * ratio);
            }
            let label = t!("pdf-resolution");
            let range = 1.0..=MAX_RESOLUTION;
            let width = ui.available_width();
            if ui_kit::number_field(ui, &label, &mut self.ppi, range, " ppi", width).changed() {
                self.fit();
            }
            let constrain = t!("dialog-image-size-constrain");
            if ui_kit::checkbox(ui, &mut self.keep_ratio, &constrain).changed() && self.keep_ratio {
                self.height = fit(f64::from(self.width) / ratio);
            }
        });
        gap_between_blocks(ui);
        block(ui, |ui| {
            ui_kit::field_label(ui, &t!("pdf-background"));
            let options = [
                (false, t!("pdf-background-transparent")),
                (true, t!("app-fill-white")),
            ];
            let options: Vec<(bool, &str)> =
                options.iter().map(|(v, l)| (*v, l.as_str())).collect();
            dialogs::full_segmented(ui, &mut self.white, &options);
        });
        gap_between_blocks(ui);
        ui_kit::checkbox(ui, &mut self.anti_aliased, &t!("pdf-anti-aliased"));
    }

    /// The page over a checkerboard, the area kept outlined.
    fn preview_area(&self, ui: &mut egui::Ui) {
        let full = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(full, PREVIEW), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 8.0, ui_kit::color::BG0);
        let Some((_, texture)) = self.shown.as_ref().filter(|(p, _)| *p == self.page) else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                icon::HOURGLASS_MEDIUM,
                egui::FontId::proportional(14.0),
                ui_kit::color::MUTED,
            );
            return;
        };
        let size = texture.size_vec2();
        let k = ((PREVIEW - 12.0) / size.x).min((PREVIEW - 12.0) / size.y);
        let shown = Rect::from_center_size(rect.center(), size * k);
        draw_checker(painter, shown);
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        painter.image(texture.id(), shown, uv, Color32::WHITE);
        // The area kept, on the page (its media box).
        if let (Some(media), Some(source)) = (self.media(), self.source()) {
            let [l, t, r, b] = media.locate(source.area).map(|v| v as f32);
            let at = |x: f32, y: f32| shown.min + vec2(x * shown.width(), y * shown.height());
            let area = Rect::from_min_max(at(l, t), at(r, b));
            let stroke = egui::Stroke::new(1.5, ui_kit::color::ACCENT);
            painter.rect_stroke(area, 0.0, stroke, egui::StrokeKind::Middle);
        }
    }

    /// The whole page (its media box), turned as shown.
    fn media(&self) -> Option<Source> {
        self.file.source(self.page, CropTo::Media)
    }
}

/// Page `page`'s media box rendered to fit `side` pixels, and what it
/// draws (found on a rendering of its crop box).
fn preview(file: &PdfFile, page: usize, side: f32) -> Option<Previewed> {
    let media = file.source(page, CropTo::Media)?;
    let (w, h) = media.size();
    let k = f64::from(side) / w.max(h);
    let size = (
        (w * k).round().max(1.0) as u32,
        (h * k).round().max(1.0) as u32,
    );
    let image = media.render(size, Look::default(), None, None)?;
    let bounds = file.source(page, CropTo::BoundingBox)?.area;
    Some(Previewed {
        page,
        image,
        bounds,
    })
}

fn crop_label(c: CropTo) -> String {
    match c {
        CropTo::BoundingBox => t!("pdf-crop-bounding-box"),
        CropTo::Media => t!("pdf-crop-media-box"),
        CropTo::Crop => t!("pdf-crop-crop-box"),
        CropTo::Bleed => t!("pdf-crop-bleed-box"),
        CropTo::Trim => t!("pdf-crop-trim-box"),
        CropTo::Art => t!("pdf-crop-art-box"),
    }
}

impl AtelierApp {
    /// Opens a PDF or Illustrator file: read on another thread within
    /// `memory`, then the Import PDF window.
    pub(super) fn open_pdf(&mut self, path: &Path, memory: MemoryUse) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        let file = path.to_path_buf();
        // What is free now, told here (the reading thread takes it).
        let mut budget = memory.budget();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Import PDF: read");
            let read = PdfFile::read(&file, &mut budget);
            let _ = tx.send(read);
            ctx.request_repaint();
        });
        self.pdf_import.loading = Some(Loading {
            path: path.to_path_buf(),
            memory,
            started: self.ctx.input(|i| i.time),
            rx,
        });
    }

    /// The file being read, the window, the page being rendered.
    pub(super) fn pdf_import_window(&mut self, ctx: &egui::Context) {
        self.poll_pdf_loading();
        self.poll_pdf_rendering();
        if let Some(l) = &self.pdf_import.loading {
            filters_ui::busy_indicator(ctx, &files::file_name(&l.path), l.started);
            return;
        }
        if let Some(r) = &self.pdf_import.rendering {
            let fraction = r.progress.load(Ordering::Relaxed) as f32 / 1000.0;
            let name = files::file_name(&r.path);
            if filters_ui::cancellable_indicator(
                ctx,
                "pdf_import_busy",
                &name,
                r.started,
                Some(fraction),
            ) {
                self.cancel_pdf_rendering();
            }
            return;
        }
        let Some(mut window) = self.pdf_import.window.take() else {
            return;
        };
        window.update_preview(ctx);
        let title = format!("{} — {}", t!("pdf-title"), files::file_name(&window.path));
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 340.0,
                ..DialogSpec::new("pdf_import", title, ctx.content_rect().center())
            },
            |ui| window.body(ui),
        );
        if out.ok {
            let import = window.import();
            self.render_pdf(window.path, window.file, import, window.memory);
        } else if !out.cancel {
            self.pdf_import.window = Some(window);
        }
    }

    /// The page rendered as asked, on another thread (`memory`: past what
    /// is free, asked first).
    pub(super) fn render_pdf(
        &mut self,
        path: PathBuf,
        file: Arc<PdfFile>,
        import: PdfImport,
        memory: MemoryUse,
    ) {
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        let (done, flag) = (Arc::clone(&progress), Arc::clone(&cancel));
        let (f, p, i) = (Arc::clone(&file), path.clone(), import.clone());
        let mut budget = memory.budget();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Import PDF: render");
            let doc = Document::from_pdf(&f, &p, &i, &mut budget, Some(&flag), Some(&done));
            let _ = tx.send(doc);
            ctx.request_repaint();
        });
        self.pdf_import.rendering = Some(Rendering {
            path,
            file,
            import,
            started: self.ctx.input(|i| i.time),
            progress,
            cancel,
            rx,
        });
    }

    /// The file is read: the window opens (a file that could not be read
    /// says why).
    fn poll_pdf_loading(&mut self) {
        let Some(loading) = &self.pdf_import.loading else {
            return;
        };
        let result = match loading.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(FileError::Damaged),
        };
        let Some(Loading { path, memory, .. }) = self.pdf_import.loading.take() else {
            return;
        };
        match result {
            Ok(file) => {
                let window = ImportWindow::new(path, Arc::new(file), memory);
                self.pdf_import.window = Some(Box::new(window));
            }
            Err(e) => self.pdf_failed(path, None, e),
        }
    }

    /// The page is rendered: a new document.
    fn poll_pdf_rendering(&mut self) {
        let Some(rendering) = &self.pdf_import.rendering else {
            return;
        };
        let result = match rendering.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(FileError::Damaged),
        };
        let Some(r) = self.pdf_import.rendering.take() else {
            return;
        };
        match result {
            Ok(Some(doc)) => {
                let shown = r.path.display().to_string();
                self.status.set(t!("status-opened", path = shown));
                if !self.automate.running() {
                    self.recent.add(&r.path);
                }
                self.add_tab(doc);
            }
            // Cancelled: said then.
            Ok(None) => {}
            Err(e) => self.pdf_failed(r.path, Some((r.file, r.import)), e),
        }
    }

    /// A file that could not be read or rendered: why; past the free
    /// memory, asked whether to go on anyway.
    fn pdf_failed(
        &mut self,
        path: PathBuf,
        asked: Option<(Arc<PdfFile>, PdfImport)>,
        e: FileError,
    ) {
        if let FileError::LowMemory(free) = e {
            self.open_anyway = Some(files::OpenAnyway {
                path,
                free,
                pdf: asked,
            });
            return;
        }
        let name = files::file_name(&path);
        self.report_error(tm!(
            "status-open-failed",
            path = name,
            error = crate::i18n::Message::of(|| e.to_string())
        ));
    }

    /// Cancel of the rendering: nothing opens.
    fn cancel_pdf_rendering(&mut self) {
        let Some(r) = self.pdf_import.rendering.take() else {
            return;
        };
        r.cancel.store(true, Ordering::Relaxed);
        let name = files::file_name(&r.path);
        self.status
            .set(t!("retouch-status-cancelled", name = name.as_str()));
    }
}

#[cfg(test)]
#[path = "pdf_import_tests.rs"]
mod tests;
