//! File › Open of an SVG file: the Rasterize SVG window (the size and
//! resolution, proportions kept, anti-aliasing), the drawing on
//! transparency. The file is read and drawn off the UI thread, the
//! rendering can be cancelled, and a drawing larger than the free memory
//! asks first, like any file.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;

use image::RgbaImage;

use super::dialogs::{DialogSpec, block, floating_dialog, gap_between_blocks};
use super::*;
use crate::document::{FileError, MAX_RESOLUTION, MemoryUse, SvgImport};
use crate::pdf::POINTS;
use crate::svg::Source;

/// Side of the drawing's preview in the window.
const PREVIEW: f32 = 200.0;

/// Rasterize SVG in the session: a file being read, its window, a
/// drawing being rendered.
#[derive(Default)]
pub(super) struct SvgImports {
    loading: Option<Loading>,
    window: Option<Box<ImportWindow>>,
    rendering: Option<Rendering>,
    /// A drawing past the free memory, asked about (Open Anyway).
    pub(super) anyway: Option<(PathBuf, Arc<Source>, SvgImport)>,
}

impl SvgImports {
    /// The window, a file being read or a drawing being rendered keep the
    /// keyboard.
    pub(super) fn busy(&self) -> bool {
        self.loading.is_some() || self.window.is_some() || self.rendering.is_some()
    }

    /// A drawing being rendered, not in a document yet.
    pub(super) fn working(&self) -> bool {
        self.rendering.is_some()
    }
}

struct Loading {
    path: PathBuf,
    memory: MemoryUse,
    started: f64,
    rx: mpsc::Receiver<Result<Source, FileError>>,
}

struct Rendering {
    path: PathBuf,
    source: Arc<Source>,
    import: SvgImport,
    started: f64,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<Option<Document>, FileError>>,
}

pub(super) struct ImportWindow {
    path: PathBuf,
    source: Arc<Source>,
    memory: MemoryUse,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) ppi: f32,
    pub(super) keep_ratio: bool,
    pub(super) anti_aliased: bool,
    shown: Option<egui::TextureHandle>,
    asked: Option<mpsc::Receiver<Option<RgbaImage>>>,
}

impl ImportWindow {
    fn new(path: PathBuf, source: Arc<Source>, memory: MemoryUse) -> Self {
        let mut w = Self {
            path,
            source,
            memory,
            width: 1,
            height: 1,
            ppi: crate::svg::DEFAULT_RESOLUTION as f32,
            keep_ratio: true,
            anti_aliased: true,
            shown: None,
            asked: None,
        };
        w.fit();
        w
    }

    /// The pixels of the drawing at the resolution.
    fn fit(&mut self) {
        let (w, h) = self.source.size();
        let px = |v: f64| {
            (v * f64::from(self.ppi) / POINTS)
                .round()
                .clamp(1.0, f64::from(MAX_DIMENSION)) as u32
        };
        (self.width, self.height) = (px(w), px(h));
    }

    fn import(&self) -> SvgImport {
        SvgImport {
            size: (self.width, self.height),
            ppi: f64::from(self.ppi),
            anti_aliased: self.anti_aliased,
        }
    }

    /// The preview, asked once.
    fn update_preview(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.asked {
            match rx.try_recv() {
                Ok(done) => {
                    self.asked = None;
                    if let Some(image) = done {
                        let size = [image.width() as usize, image.height() as usize];
                        let pixels = ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                        let texture = ctx.load_texture("svg_import", pixels, IMAGE_TEX_OPTIONS);
                        self.shown = Some(texture);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.asked = None,
            }
            return;
        }
        if self.shown.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let source = Arc::clone(&self.source);
        let side = f64::from(PREVIEW * ctx.pixels_per_point());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Rasterize SVG: preview");
            let (w, h) = source.size();
            let k = side / w.max(h);
            let size = (
                (w * k).round().max(1.0) as u32,
                (h * k).round().max(1.0) as u32,
            );
            let _ = tx.send(source.render(size, true, None, None));
            ctx.request_repaint();
        });
        self.asked = Some(rx);
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        self.preview_area(ui);
        gap_between_blocks(ui);
        block(ui, |ui| {
            ui_kit::section(ui, &t!("pdf-image-size"));
            let (pw, ph) = self.source.size();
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
        ui_kit::checkbox(ui, &mut self.anti_aliased, &t!("pdf-anti-aliased"));
    }

    /// The drawing over a checkerboard.
    fn preview_area(&self, ui: &mut egui::Ui) {
        let full = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(full, PREVIEW), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 8.0, ui_kit::color::BG0);
        let Some(texture) = &self.shown else {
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
    }
}

impl AtelierApp {
    /// Opens an SVG file: read on another thread within `memory`, then
    /// the Rasterize SVG window.
    pub(super) fn open_svg(&mut self, path: &Path, memory: MemoryUse) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        let file = path.to_path_buf();
        // What is free now, told here (the reading thread takes it).
        let mut budget = memory.budget();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Rasterize SVG: read");
            let read = Source::read(&file, &mut budget);
            let _ = tx.send(read);
            ctx.request_repaint();
        });
        self.svg_import.loading = Some(Loading {
            path: path.to_path_buf(),
            memory,
            started: self.ctx.input(|i| i.time),
            rx,
        });
    }

    /// The file being read, the window, the drawing being rendered.
    pub(super) fn svg_import_window(&mut self, ctx: &egui::Context) {
        self.poll_svg_loading();
        self.poll_svg_rendering();
        if let Some(l) = &self.svg_import.loading {
            filters_ui::busy_indicator(ctx, &files::file_name(&l.path), l.started);
            return;
        }
        if let Some(r) = &self.svg_import.rendering {
            let fraction = r.progress.load(Ordering::Relaxed) as f32 / 1000.0;
            let name = files::file_name(&r.path);
            if filters_ui::cancellable_indicator(
                ctx,
                "svg_import_busy",
                &name,
                r.started,
                Some(fraction),
            ) {
                self.cancel_svg_rendering();
            }
            return;
        }
        let Some(mut window) = self.svg_import.window.take() else {
            return;
        };
        window.update_preview(ctx);
        let title = format!("{} — {}", t!("svg-title"), files::file_name(&window.path));
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 340.0,
                ..DialogSpec::new("svg_import", title, ctx.content_rect().center())
            },
            |ui| window.body(ui),
        );
        if out.ok {
            let import = window.import();
            self.render_svg(window.path, window.source, import, window.memory);
        } else if !out.cancel {
            self.svg_import.window = Some(window);
        }
    }

    /// The drawing rendered as asked, on another thread (`memory`: past
    /// what is free, asked first).
    pub(super) fn render_svg(
        &mut self,
        path: PathBuf,
        source: Arc<Source>,
        import: SvgImport,
        memory: MemoryUse,
    ) {
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        let (done, flag) = (Arc::clone(&progress), Arc::clone(&cancel));
        let (s, p, i) = (Arc::clone(&source), path.clone(), import.clone());
        let mut budget = memory.budget();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Rasterize SVG: render");
            let doc = Document::from_svg(&s, &p, &i, &mut budget, Some(&flag), Some(&done));
            let _ = tx.send(doc);
            ctx.request_repaint();
        });
        self.svg_import.rendering = Some(Rendering {
            path,
            source,
            import,
            started: self.ctx.input(|i| i.time),
            progress,
            cancel,
            rx,
        });
    }

    /// The file is read: the window opens (a file that could not be read
    /// says why).
    fn poll_svg_loading(&mut self) {
        let Some(loading) = &self.svg_import.loading else {
            return;
        };
        let result = match loading.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(FileError::Damaged),
        };
        let Some(Loading { path, memory, .. }) = self.svg_import.loading.take() else {
            return;
        };
        match result {
            Ok(source) => {
                let window = ImportWindow::new(path, Arc::new(source), memory);
                self.svg_import.window = Some(Box::new(window));
            }
            Err(e) => self.svg_failed(path, None, e),
        }
    }

    /// The drawing is rendered: a new document.
    fn poll_svg_rendering(&mut self) {
        let Some(rendering) = &self.svg_import.rendering else {
            return;
        };
        let result = match rendering.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(FileError::Damaged),
        };
        let Some(r) = self.svg_import.rendering.take() else {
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
            Err(e) => self.svg_failed(r.path, Some((r.source, r.import)), e),
        }
    }

    /// A file that could not be read or rendered: why; past the free
    /// memory, asked whether to go on anyway.
    fn svg_failed(
        &mut self,
        path: PathBuf,
        asked: Option<(Arc<Source>, SvgImport)>,
        e: FileError,
    ) {
        if let FileError::LowMemory(free) = e {
            self.svg_import.anyway = asked.map(|(s, i)| (path.clone(), s, i));
            self.open_anyway = Some(files::OpenAnyway {
                path,
                free,
                pdf: None,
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
    fn cancel_svg_rendering(&mut self) {
        let Some(r) = self.svg_import.rendering.take() else {
            return;
        };
        r.cancel.store(true, Ordering::Relaxed);
        let name = files::file_name(&r.path);
        self.status
            .set(t!("retouch-status-cancelled", name = name.as_str()));
    }
}

#[cfg(test)]
#[path = "svg_import_tests.rs"]
mod tests;
