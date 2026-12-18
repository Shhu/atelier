//! File › Export › Export As SVG…, as vector apps export: where to is
//! asked first, then the SVG Options (styling, images, object IDs,
//! decimal places, minify, responsive; the paths); the shapes, texts and
//! paths written as vectors, the pixel layers as images (see
//! `crate::svg::export`). The file is made and written off the UI
//! thread, with its progress, and can be cancelled.

use std::sync::atomic::Ordering;
use std::sync::mpsc;

use super::dialogs::{DialogSpec, block, floating_dialog, gap_between_blocks};
use super::*;
use crate::document::FileError;
use crate::svg::export::{DECIMALS, Images, Job, ObjectIds, Styling, SvgOptions};

/// Export As SVG in the session: the window, the last options, a file
/// being made.
#[derive(Default)]
pub(super) struct SvgExport {
    pub(super) dialog: Option<SvgExportDialog>,
    pub(super) last: SvgOptions,
    pub(super) running: Option<Running>,
}

impl SvgExport {
    /// The window or a file being made keep the keyboard.
    pub(super) fn busy(&self) -> bool {
        self.dialog.is_some() || self.running.is_some()
    }
}

/// What the export thread gives back: `None` if cancelled, else what the
/// file could not hold, or why it could not be written.
type Outcome = Option<Result<Vec<String>, FileError>>;

/// A file being made on another thread.
pub(super) struct Running {
    path: PathBuf,
    started: f64,
    clock: std::time::Instant,
    progress: Arc<std::sync::atomic::AtomicU32>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    rx: mpsc::Receiver<Outcome>,
}

/// The SVG Options window, for the file chosen.
pub(super) struct SvgExportDialog {
    path: PathBuf,
    pub(super) options: SvgOptions,
}

fn styling_label(s: Styling) -> String {
    match s {
        Styling::PresentationAttributes => t!("svg-styling-attributes"),
        Styling::InlineStyle => t!("svg-styling-inline"),
        Styling::InternalCss => t!("svg-styling-css"),
    }
}

fn images_label(i: Images) -> String {
    match i {
        Images::Embed => t!("svg-images-embed"),
        Images::Link => t!("svg-images-link"),
        Images::None => t!("svg-images-none"),
    }
}

fn ids_label(i: ObjectIds) -> String {
    match i {
        ObjectIds::LayerNames => t!("svg-ids-layer-names"),
        ObjectIds::Minimal => t!("svg-ids-minimal"),
        ObjectIds::Unique => t!("svg-ids-unique"),
    }
}

/// A drop-down of `all`, under its label.
fn choice<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    value: &mut T,
    all: &[T],
    name: fn(T) -> String,
) {
    block(ui, |ui| {
        ui_kit::field_label(ui, label);
        let width = ui.available_width();
        ui_kit::combo(ui, id, None, &name(*value), width, |ui| {
            for &v in all {
                ui.selectable_value(value, v, name(v));
            }
        });
    });
}

impl SvgExportDialog {
    fn body(&mut self, ui: &mut egui::Ui) {
        let o = &mut self.options;
        choice(ui, "svg_styling", &t!("svg-export-styling"), &mut o.styling, &Styling::ALL, styling_label);
        gap_between_blocks(ui);
        choice(ui, "svg_images", &t!("svg-export-images"), &mut o.images, &Images::ALL, images_label);
        gap_between_blocks(ui);
        choice(ui, "svg_ids", &t!("svg-export-ids"), &mut o.ids, &ObjectIds::ALL, ids_label);
        gap_between_blocks(ui);
        let width = ui.available_width();
        ui_kit::number_field(ui, &t!("svg-export-decimals"), &mut o.decimals, DECIMALS, "", width);
        gap_between_blocks(ui);
        ui_kit::checkbox(ui, &mut o.minify, &t!("svg-export-minify"));
        ui_kit::checkbox(ui, &mut o.responsive, &t!("svg-export-responsive"));
        ui_kit::checkbox(ui, &mut o.paths, &t!("svg-export-paths"));
    }
}

impl AtelierApp {
    /// Export As SVG: where to, then the SVG Options.
    pub(super) fn export_svg(&mut self) {
        if self.doc.is_none() {
            return;
        }
        self.commit_pending();
        let title = t!("svg-export-title");
        let filters = [("SVG", &["svg"][..])];
        let (dir, stem) = (self.current_dir(), self.file_stem());
        if let Some(path) = files::ask_save_path(&title, &filters, dir, &stem) {
            self.svg_export.dialog = Some(SvgExportDialog {
                path,
                options: self.svg_export.last.clone(),
            });
        }
    }

    pub(super) fn svg_export_window(&mut self, ctx: &egui::Context) {
        self.poll_svg_export();
        if let Some(r) = &self.svg_export.running {
            let fraction = r.progress.load(Ordering::Relaxed) as f32 / 1000.0;
            let name = files::file_name(&r.path);
            let id = "svg_export_busy";
            if filters_ui::cancellable_indicator(ctx, id, &name, r.started, Some(fraction)) {
                self.cancel_svg_export();
            }
            return;
        }
        let Some(mut d) = self.svg_export.dialog.take() else {
            return;
        };
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 300.0,
                first_field: false,
                ..DialogSpec::new("svg_export", t!("svg-export-title"), ctx.content_rect().center())
            },
            |ui| d.body(ui),
        );
        if !out.ok && !out.cancel {
            self.svg_export.dialog = Some(d);
            return;
        }
        if out.ok {
            self.svg_export.last = d.options.clone();
            self.write_svg(&d.path, &d.options);
        }
    }

    /// The document written as SVG at `path` (its linked images beside
    /// it) on another thread; said when done.
    pub(super) fn write_svg(&mut self, path: &Path, options: &SvgOptions) {
        let Some(doc) = &self.doc else { return };
        // The type on a path is laid out here: the engine is this thread's.
        let texts: Vec<(u64, crate::text::TextData)> = (doc.layers.iter())
            .filter_map(|l| Some((l.id, l.text.as_ref().filter(|t| t.path.is_some())?.clone())))
            .collect();
        let doc = doc.duplicate();
        let mut job = Job::default();
        for (id, text) in texts {
            job.layouts.insert(id, self.text_engine().layout(&text));
        }
        let (progress, cancel) = (Arc::clone(&job.progress), Arc::clone(&job.cancel));
        let stem = path
            .file_stem()
            .map_or_else(|| "image".into(), |s| s.to_string_lossy().into_owned());
        let (file, options) = (path.to_path_buf(), options.clone());
        let lang = i18n::lang();
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Export: SVG");
            let outcome = i18n::in_lang(lang, || {
                let exported = crate::svg::export::export_with(&doc, &options, &stem, &job)?;
                drop(doc);
                if job.cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
                let written = (exported.linked.iter())
                    .try_for_each(|(name, png)| crate::export::write(&dir.join(name), png))
                    .and_then(|()| crate::export::write(&file, exported.svg.as_bytes()));
                Some(written.map(|()| exported.notes))
            });
            let _ = tx.send(outcome);
            ctx.request_repaint();
        });
        self.svg_export.running = Some(Running {
            path: path.to_path_buf(),
            started: self.ctx.input(|i| i.time),
            clock: std::time::Instant::now(),
            progress,
            cancel,
            rx,
        });
    }

    /// The file is written: said so, with what it could not hold.
    fn poll_svg_export(&mut self) {
        let Some(running) = &self.svg_export.running else {
            return;
        };
        let outcome = match running.rx.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(FileError::Damaged)),
        };
        let Some(r) = self.svg_export.running.take() else {
            return;
        };
        crate::diag::record("Export: SVG".to_owned(), r.clock.elapsed());
        let path = r.path;
        let shown = path.display().to_string();
        match outcome {
            // Cancelled: said then.
            None => {}
            Some(Ok(notes)) if notes.is_empty() => {
                self.status.set(t!("file-status-exported", path = shown));
            }
            Some(Ok(notes)) => {
                let notes = notes.join(" · ");
                crate::diag::warn(tm!(
                    "svg-status-exported-simplified",
                    path = files::file_name(&path),
                    notes = notes.clone()
                ));
                self.status.set(t!(
                    "svg-status-exported-simplified",
                    path = shown,
                    notes = notes
                ));
            }
            Some(Err(e)) => self.report_error(tm!(
                "file-status-export-failed",
                name = files::file_name(&path),
                error = crate::i18n::Message::of(|| e.to_string())
            )),
        }
    }

    /// Cancel of the export: nothing written.
    fn cancel_svg_export(&mut self) {
        let Some(r) = self.svg_export.running.take() else {
            return;
        };
        r.cancel.store(true, Ordering::Relaxed);
        let name = files::file_name(&r.path);
        self.status.set(t!("file-status-export-cancelled", name = name.as_str()));
    }
}

#[cfg(test)]
#[path = "svg_export_tests.rs"]
mod tests;
