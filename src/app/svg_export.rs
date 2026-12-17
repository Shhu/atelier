//! File › Export › Export As SVG…, as vector apps export: where to is
//! asked first, then the SVG Options (styling, images, object IDs,
//! decimal places, minify, responsive; the paths); the shapes, texts and
//! paths written as vectors, the pixel layers as images (see
//! `crate::svg::export`).

use super::dialogs::{DialogSpec, block, floating_dialog, gap_between_blocks};
use super::*;
use crate::svg::export::{DECIMALS, Images, ObjectIds, Styling, SvgOptions};

/// Export As SVG in the session: the window, the last options.
#[derive(Default)]
pub(super) struct SvgExport {
    pub(super) dialog: Option<SvgExportDialog>,
    pub(super) last: SvgOptions,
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
    /// it), and said so.
    pub(super) fn write_svg(&mut self, path: &Path, options: &SvgOptions) {
        let Some(doc) = &self.doc else { return };
        let started = std::time::Instant::now();
        let stem = path
            .file_stem()
            .map_or_else(|| "image".into(), |s| s.to_string_lossy().into_owned());
        let exported = crate::svg::export::export(doc, options, &stem);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let written = (exported.linked.iter())
            .try_for_each(|(name, png)| crate::export::write(&dir.join(name), png))
            .and_then(|_| crate::export::write(path, exported.svg.as_bytes()));
        crate::diag::record("Export: SVG".to_owned(), started.elapsed());
        let shown = path.display().to_string();
        match written {
            Ok(()) if exported.notes.is_empty() => {
                self.status.set(t!("file-status-exported", path = shown));
            }
            Ok(()) => {
                let notes = exported.notes.join(" · ");
                crate::diag::warn(tm!(
                    "svg-status-exported-simplified",
                    path = files::file_name(path),
                    notes = notes.clone()
                ));
                self.status.set(t!(
                    "svg-status-exported-simplified",
                    path = shown,
                    notes = notes
                ));
            }
            Err(e) => self.report_error(tm!(
                "file-status-export-failed",
                name = files::file_name(path),
                error = crate::i18n::Message::of(|| e.to_string())
            )),
        }
    }
}

#[cfg(test)]
#[path = "svg_export_tests.rs"]
mod tests;
