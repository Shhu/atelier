//! Document files, like Photoshop: Open and Import, Save / Save As (Atelier
//! documents, every layer kept), drag and drop, the clipboard, and what
//! counts as unsaved. Export As is in `export_as`.

use std::sync::atomic::{AtomicBool, AtomicU32};
use std::time::Duration;

use super::file_dialog::Filter as _;
use super::*;
use crate::document::is_native;

/// What Open and Import as Layer offer.
pub(super) const OPEN_EXTENSIONS: &[&str] = &[
    "atelier", "psd", "psb", "png", "jpg", "jpeg", "jpe", "jfif", "bmp", "gif", "webp", "tif",
    "tiff", "tga", "ico", "qoi", "pdf", "ai", "svg", "svgz",
];

/// A save as a Photoshop document that can't hold everything: asked first.
pub(super) struct PsdAsk {
    path: PathBuf,
    /// What it would lose.
    notes: String,
    /// The close that asked for the save, to go on once saved.
    pub(super) then: Option<Confirm>,
}

/// A document being read off the UI thread.
pub(super) struct Opening {
    path: PathBuf,
    pub(super) job: vector_import::Job<(Result<crate::document::Opened, crate::document::FileError>, Duration)>,
}

#[cfg(test)]
thread_local! {
    /// Writes of a document started (tests).
    pub(super) static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A document being saved off the UI thread: the edits wait for it (it
/// counts as a modal window).
pub(super) struct Saving {
    path: PathBuf,
    /// The document saved, and its state then.
    uid: u64,
    state: u64,
    /// The close that asked for the save, to go on once saved.
    pub(super) then: Option<Confirm>,
    job: vector_import::Job<Result<Vec<String>, crate::document::FileError>>,
    /// Cancelled: kept until the writer ends (no second save meanwhile),
    /// said then (written already: saved).
    cancelled: bool,
}

/// A file whose opening needs more memory than is free: asked first.
pub(super) struct OpenAnyway {
    pub(super) path: PathBuf,
    /// What is free, in bytes.
    pub(super) free: u64,
    /// A PDF's page asked for in Import PDF: rendered then.
    pub(super) pdf: Option<(Arc<crate::pdf::PdfFile>, crate::document::PdfImport)>,
}

impl AtelierApp {
    pub(super) fn open_path(&mut self, path: &Path) {
        self.open_path_within(path, crate::document::MemoryUse::Free);
    }

    /// [`Self::open_path`], taking at most `memory`.
    fn open_path_within(&mut self, path: &Path, memory: crate::document::MemoryUse) {
        // Another file being read, or its window up: this one in turn
        // (none is dropped).
        if self.read_going_on() {
            let later = path.to_path_buf();
            self.reads_queued.push_back(Box::new(move |app| app.open_path_within(&later, memory)));
            return;
        }
        // A PDF opens in Import PDF first, another page of it as well
        // (Batch opens its first page as it is).
        if crate::pdf::is_pdf(path) && !self.automate.running() {
            let later = path.to_path_buf();
            if !self.crop_first(move |app| app.open_path_within(&later, memory)) {
                self.open_pdf(path, memory);
            }
            return;
        }
        // Already open: show its tab, like Photoshop.
        if let Some(i) = self.tab_of(path) {
            self.switch_tab(i);
            return;
        }
        // A crop box drawn: asked first.
        let later = path.to_path_buf();
        if self.crop_first(move |app| app.open_path_within(&later, memory)) {
            return;
        }
        // A camera RAW file opens in Camera Raw first.
        if crate::camera_raw::raw::is_raw(path) {
            self.open_raw(path, memory);
            return;
        }
        // An SVG opens in Rasterize SVG first (Batch opens it at its size).
        if crate::svg::is_svg(path) && !self.automate.running() {
            self.open_svg(path, memory);
            return;
        }
        // Read off the UI thread: a large or crafted file leaves the
        // window responsive, and can be cancelled (Batch's Stop too: it
        // goes on once read).
        let wait = match self.automate.running() {
            true => vector_import::Wait::Never,
            false => vector_import::Wait::Moment,
        };
        let file = path.to_path_buf();
        let work = move |_: &AtomicBool, _: &AtomicU32| {
            let started = std::time::Instant::now();
            (Document::open_within(&file, memory), started.elapsed())
        };
        match vector_import::start(&self.ctx, file_name(path), wait, false, work) {
            vector_import::Started::Done(Ok(read)) => self.document_read(path, read),
            vector_import::Started::Done(Err(_)) => self.file_task_failed(&file_name(path)),
            vector_import::Started::Running(job) => {
                self.opening = Some(Opening {
                    path: path.to_path_buf(),
                    job,
                });
            }
        }
    }

    /// A file is being read to be opened or placed (an SVG or a PDF until
    /// its window is done with), or one cancelled is still stopping.
    pub(super) fn read_going_on(&self) -> bool {
        self.opening.is_some()
            || self.smart.reading_going_on()
            || self.svg_import.busy()
            || self.pdf_import.busy()
            || self.camera_raw.busy()
            || self.reads_stopping.going_on()
    }

    /// The next file waiting to be opened or placed, once nothing is read
    /// and no window is up.
    fn next_read(&mut self) {
        self.reads_stopping.prune(&self.ctx);
        if !self.reads_queued.is_empty()
            && !self.modal_open()
            && !self.read_going_on()
            && let Some(next) = self.reads_queued.pop_front()
        {
            next(self);
        }
    }

    /// The document being read: shown, cancellable; opened once read.
    /// Then the next file waiting.
    pub(super) fn opening_window(&mut self, ctx: &egui::Context) {
        self.next_read();
        let Some(o) = &self.opening else { return };
        match o.job.poll() {
            Some(read) => {
                if let Some(o) = self.opening.take() {
                    match read {
                        Ok(read) => self.document_read(&o.path, read),
                        Err(jobs::Failed) => self.file_task_failed(&o.job.name),
                    }
                }
            }
            // Batch shows its own progress, and Stop.
            None if self.automate.running() => {}
            None => {
                if o.job.show(ctx, "opening_busy")
                    && let Some(o) = self.opening.take()
                {
                    let name = o.job.name.clone();
                    self.reads_stopping.push(o.job);
                    self.status.set(t!("files6-status-open-cancelled", name = name));
                }
            }
        }
    }

    /// The document at `path` read: a new tab, or why not.
    fn document_read(
        &mut self,
        path: &Path,
        (opened, took): (Result<crate::document::Opened, crate::document::FileError>, Duration),
    ) {
        let shown = path.display().to_string();
        crate::diag::record(format!("Open: {}", format_of(path)), took);
        match opened {
            // An honest file larger than what is free: asked (Batch logs it).
            Err(crate::document::FileError::LowMemory(free)) if !self.automate.running() => {
                self.open_anyway = Some(OpenAnyway {
                    path: path.to_path_buf(),
                    free,
                    pdf: None,
                });
            }
            Ok(opened) => {
                self.status.set(if opened.animated {
                    t!("file-status-opened-first-frame", path = shown)
                } else if !opened.notes.is_empty() {
                    let notes = opened.notes.join(" · ");
                    let name = file_name(path);
                    // A Photoshop file says now that Save won't replace it.
                    let (logged, shown) = if crate::document::is_psd(path) {
                        let note = notes.clone();
                        (
                            tm!("psd14-status-opened-psd-simplified", path = name, notes = note),
                            t!("psd14-status-opened-psd-simplified", path = shown, notes = notes),
                        )
                    } else {
                        let note = notes.clone();
                        (
                            tm!("xchg-status-opened-simplified", path = name, notes = note),
                            t!("xchg-status-opened-simplified", path = shown, notes = notes),
                        )
                    };
                    crate::diag::warn(logged);
                    shown
                } else {
                    t!("status-opened", path = shown)
                });
                // Batch's files don't push the user's out of Open Recent.
                if !self.automate.running() {
                    self.recent.add(path);
                }
                self.add_tab(opened.doc);
            }
            Err(e) => {
                // The name only, so that the cause stays in view.
                let name = file_name(path);
                self.report_error(tm!(
                    "status-open-failed",
                    path = name,
                    error = crate::i18n::Message::of(|| e.to_string())
                ));
            }
        }
    }

    /// "Open anyway?" for a file needing more memory than is free.
    pub(super) fn open_anyway_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = &self.open_anyway else { return };
        let name = file_name(&ask.path);
        let free = crate::i18n::memory(ask.free);
        let center = ctx.content_rect().center();
        let out = dialogs::floating_dialog(
            ctx,
            dialogs::DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 420.0,
                ok: t!("files6-open-anyway-ok"),
                first_field: false,
                ..dialogs::DialogSpec::new("open_anyway", t!("files6-open-anyway-title"), center)
            },
            |ui| {
                ui.label(t!(
                    "files6-open-anyway-text",
                    name = name.as_str(),
                    free = free
                ));
            },
        );
        if !out.ok && !out.cancel {
            return;
        }
        let Some(ask) = self.open_anyway.take() else {
            return;
        };
        // A drawing asked for in Rasterize SVG: rendered then.
        let svg = (self.svg_import.anyway.take()).filter(|(p, ..)| *p == ask.path);
        if let (true, Some((file, import))) = (out.ok, ask.pdf) {
            self.render_pdf(ask.path, file, import, crate::document::MemoryUse::Anyway);
        } else if let (true, Some((path, source, import))) = (out.ok, svg) {
            self.render_svg(path, source, import, crate::document::MemoryUse::Anyway);
        } else if out.ok {
            self.open_path_within(&ask.path, crate::document::MemoryUse::Anyway);
        } else {
            self.status.set(t!("files6-status-open-cancelled", name = name.as_str()));
        }
    }

    /// Adds the image as a layer, or opens it if there is no document yet.
    pub(super) fn pick_image(&self, title: &str) -> Option<PathBuf> {
        use crate::camera_raw::raw::EXTENSIONS as RAW;
        let mut dialog = file_dialog::new()
            .set_title(title)
            .filter(
                t!("file-filter-supported"),
                &[OPEN_EXTENSIONS, RAW].concat(),
            )
            .filter(t!("raw-file-filter"), RAW)
            .filter(t!("pdf-file-filter"), crate::pdf::EXTENSIONS)
            .filter("SVG", crate::svg::EXTENSIONS)
            .filter(t!("app-file-filter-all"), &["*"]);
        if let Some(dir) = self.current_dir() {
            dialog = dialog.set_directory(dir);
        }
        dialog.pick_file()
    }

    /// Save (Ctrl+S): to the document's file if it is an Atelier or
    /// Photoshop document, otherwise Save As (an opened PNG or JPEG becomes
    /// an Atelier document, as Photoshop makes it a PSD). A Photoshop file
    /// is never silently replaced by one holding less: Save As then
    /// proposes an Atelier document, and says why.
    pub(super) fn save(&mut self) {
        // A smart object's contents (Edit Contents) go back to it.
        if self.save_embedded() || self.save_linked_file() {
            return;
        }
        let Some(doc) = &self.doc else { return };
        match doc.path.clone() {
            Some(path) if is_native(&path) => self.save_to(&path),
            Some(path) if crate::document::is_psd(&path) => {
                let losses = doc.psd_losses();
                if losses.is_empty() {
                    self.save_to(&path);
                } else {
                    let notes = losses.join(" · ");
                    let why = t!("files3-status-psd-would-lose", notes = notes);
                    // Cancelled: the reason stays in view.
                    if !self.save_as_asked() {
                        self.status.set(why);
                    }
                }
            }
            _ => self.save_as_dialog(),
        }
    }

    /// Save As: an Atelier document, or a Photoshop document (the format
    /// of the document's file first, unless such a file would lose
    /// something).
    pub(super) fn save_as_dialog(&mut self) {
        self.save_as_asked();
    }

    /// [`Self::save_as_dialog`]; whether a file was chosen.
    fn save_as_asked(&mut self) -> bool {
        let Some(doc) = &self.doc else { return false };
        let lossy = doc.path.as_deref().is_some_and(crate::document::is_psd)
            && !doc.psd_losses().is_empty();
        let title = if lossy {
            t!("files3-dialog-save-as-lossy")
        } else {
            t!("app-dialog-save-as")
        };
        let atelier = t!("file-filter-atelier");
        let atelier = (atelier.as_str(), &["atelier"][..]);
        let psd_filter = t!("xchg-file-filter-psd");
        let photoshop = (psd_filter.as_str(), &["psd"][..]);
        let psb_filter = t!("psd14-file-filter-psb");
        let large = (psb_filter.as_str(), &["psb"][..]);
        let path = self.doc.as_ref().and_then(|d| d.path.as_deref());
        let psd = !lossy && path.is_some_and(|p| has_extension(p, "psd"));
        let psb = !lossy && path.is_some_and(|p| has_extension(p, "psb"));
        let filters = if psd {
            [photoshop, large, atelier]
        } else if psb {
            [large, photoshop, atelier]
        } else {
            [atelier, photoshop, large]
        };
        let stem = self.file_stem();
        match ask_save_path(&title, &filters, self.current_dir(), &stem) {
            Some(path) => {
                self.save_to(&path);
                true
            }
            None => false,
        }
    }

    /// Saves to `path`; as a Photoshop file that can't hold everything,
    /// asked first (see [`Self::psd_ask_window`]).
    pub(super) fn save_to(&mut self, path: &Path) {
        self.commit_pending();
        if self.psd_asks(path) {
            return;
        }
        self.write_to(path);
    }

    /// Whether saving to `path` loses something and is asked first.
    fn psd_asks(&mut self, path: &Path) -> bool {
        let Some(doc) = &self.doc else { return false };
        // Batch refuses lossy saves by itself.
        if !crate::document::is_psd(path) || self.automate.running() {
            return false;
        }
        let mut losses = doc.psd_losses();
        // What opening left out matters only over the file it came from.
        if doc.path.as_deref() != Some(path) {
            losses.retain(|n| !doc.file_notes.contains(n));
        }
        if losses.is_empty() {
            return false;
        }
        self.psd_ask = Some(PsdAsk {
            path: path.to_path_buf(),
            notes: losses.join(" · "),
            then: None,
        });
        true
    }

    /// "Save as a Photoshop document anyway?", with what it would lose.
    /// Saving anyway keeps the document modified (the file holds less);
    /// the close that asked for the save goes on.
    pub(super) fn psd_ask_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = &self.psd_ask else { return };
        let name = file_name(&ask.path);
        let center = ctx.content_rect().center();
        let out = dialogs::floating_dialog(
            ctx,
            dialogs::DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 440.0,
                ok: t!("safety14-psd-save-anyway"),
                other: Some(format!("{}…", t!("safety14-psd-save-atelier"))),
                first_field: false,
                ..dialogs::DialogSpec::new("psd_ask", t!("safety14-psd-title"), center)
            },
            |ui| {
                ui.label(t!(
                    "safety14-psd-text",
                    name = name.as_str(),
                    notes = ask.notes.as_str()
                ));
                dialogs::gap_between_blocks(ui);
                dialogs::help(ui, &t!("safety14-psd-hint"));
            },
        );
        if !out.ok && !out.other && !out.cancel {
            return;
        }
        let Some(ask) = self.psd_ask.take() else { return };
        if out.cancel {
            self.status.set(t!("safety14-status-psd-not-saved", name = name.as_str()));
            self.close_stopped();
            return;
        }
        let uid = self.doc.as_ref().map(Document::uid);
        let saved = if out.ok {
            let written = self.write_to(&ask.path);
            // Still being written: the close waits for it.
            if let Some(saving) = &mut self.saving {
                saving.then = ask.then;
                return;
            }
            written
        } else {
            self.save_as_dialog();
            match (&mut self.psd_ask, &mut self.saving) {
                // A Photoshop file chosen again: asked again.
                (Some(again), _) => {
                    again.then = ask.then;
                    false
                }
                // Still being written: the close waits for it.
                (None, Some(saving)) => {
                    saving.then = ask.then;
                    false
                }
                (None, None) => self.doc.as_ref().is_some_and(|d| !d.modified),
            }
        };
        // The close that asked for the save goes on, for that document.
        if let Some(then) = ask.then
            && saved
            && self.doc.as_ref().map(Document::uid) == uid
        {
            self.close_after_save(then);
        }
    }

    /// The document was saved for `then`: it closes (the window's close
    /// then goes on with the next unsaved document, if any).
    pub(super) fn close_after_save(&mut self, then: Confirm) {
        self.close_document();
        if let Confirm::Close = then {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// [`Self::save_to`], what a Photoshop file loses accepted: written on
    /// another thread, waited for a moment (Batch: until done), else
    /// shown with Cancel while the edits wait ([`Self::saving_window`]).
    /// Whether the file was written, or is being written.
    fn write_to(&mut self, path: &Path) -> bool {
        // One write at a time: a file already being written isn't written
        // a second time alongside (it is saved once that one ends).
        if let Some(s) = &self.saving {
            return s.path == path;
        }
        // Photoshop refuses too: the other tab would show a file that is
        // no longer its own, and its Save would overwrite this one.
        if self.tab_of(path).is_some_and(|i| i != self.active_tab) {
            self.report_error(tm!(
                "file-status-open-in-another-tab",
                name = file_name(path)
            ));
            return false;
        }
        let Some(doc) = &self.doc else { return false };
        let (uid, state) = (doc.uid(), doc.state_id());
        let write = doc.save_later(path);
        // The UI thread never waits for it: shown after a moment.
        let wait = vector_import::Wait::Aside;
        let format = format_of(path);
        #[cfg(test)]
        WRITES.with(|w| w.set(w.get() + 1));
        let work = move |cancel: &AtomicBool, _: &AtomicU32| {
            let started = std::time::Instant::now();
            let saved = write(cancel);
            crate::diag::record(format!("Save: {format}"), started.elapsed());
            saved
        };
        match vector_import::start(&self.ctx, file_name(path), wait, false, work) {
            vector_import::Started::Done(saved) => self.document_written(path, uid, state, saved),
            vector_import::Started::Running(job) => {
                self.saving = Some(Saving {
                    path: path.to_path_buf(),
                    uid,
                    state,
                    then: None,
                    job,
                    cancelled: false,
                });
                true
            }
        }
    }

    /// The document being saved: shown, cancellable (the file then stays
    /// as it was); once written, saved, and the close that asked for it
    /// goes on. Cancelled, it stays until the writer ends: a file written
    /// meanwhile is said saved.
    pub(super) fn saving_window(&mut self, ctx: &egui::Context) {
        let Some(s) = &mut self.saving else { return };
        let Some(saved) = s.job.poll() else {
            if s.cancelled {
                let name = t!("file-status-save-cancelling", name = s.job.name.as_str());
                filters_ui::cancellable_indicator(ctx, "saving_busy", &name, 0.0, None);
            } else if s.job.show(ctx, "saving_busy") {
                s.job.cancel();
                s.cancelled = true;
            }
            return;
        };
        let Some(s) = self.saving.take() else { return };
        let written = match saved {
            // Stopped before the file was replaced: as it was.
            Ok(Err(_)) if s.cancelled => {
                let name = s.job.name.as_str();
                self.status.set(t!("fix18-native-status-save-cancelled", name = name));
                false
            }
            saved => self.document_written(&s.path, s.uid, s.state, saved),
        };
        match s.then {
            Some(then)
                if written && !s.cancelled && self.doc.as_ref().map(Document::uid) == Some(s.uid) =>
            {
                self.close_after_save(then);
            }
            // Failed or cancelled: the close stops.
            Some(_) => self.close_stopped(),
            None => {}
        }
    }

    /// The document `uid` of state `state` written to `path` (`Err`: the
    /// writing failed to run): saved, or why not. Whether it was written.
    fn document_written(
        &mut self,
        path: &Path,
        uid: u64,
        state: u64,
        saved: Result<Result<Vec<String>, crate::document::FileError>, jobs::Failed>,
    ) -> bool {
        let Ok(saved) = saved else {
            self.task_failed(&file_name(path));
            return false;
        };
        let mut failed = None;
        self.status.set(match saved {
            Ok(notes) => {
                // The tabs can't change while it is written (a modal).
                if let Some(doc) = self.doc.as_mut().filter(|d| d.uid() == uid) {
                    doc.saved_as(path, &notes, state);
                    // Saved as a file of its own: no longer a smart
                    // object's contents.
                    doc.embedded_in = None;
                }
                self.recent.add(path);
                let shown = path.display().to_string();
                if notes.is_empty() {
                    t!("status-saved", path = shown)
                } else {
                    let what = notes.join(" · ");
                    crate::diag::warn(tm!(
                        "xchg-status-saved-simplified",
                        path = file_name(path),
                        notes = what
                    ));
                    t!(
                        "xchg-status-saved-simplified",
                        path = shown,
                        notes = notes.join(" · ")
                    )
                }
            }
            Err(e) => {
                let message = tm!(
                    "file-status-save-failed",
                    name = file_name(path),
                    error = crate::i18n::Message::of(|| e.to_string())
                );
                let shown = message.shown.clone();
                failed = Some(message);
                shown
            }
        });
        // Not saved: said where it can't be missed.
        if let Some(message) = failed {
            self.report_error(message);
            return false;
        }
        true
    }

    /// Name of the document without its extension, for the file dialogs.
    pub(super) fn file_stem(&self) -> String {
        self.doc
            .as_ref()
            .and_then(|d| d.path.as_deref())
            .and_then(Path::file_stem)
            .map_or_else(|| t!("doc-untitled"), |s| s.to_string_lossy().into_owned())
    }

    pub(super) fn current_dir(&self) -> Option<PathBuf> {
        self.doc
            .as_ref()?
            .path
            .as_ref()?
            .parent()
            .map(Path::to_path_buf)
    }

    /// The active document has changes not saved as an Atelier document,
    /// a transformation or crop being prepared included.
    pub(super) fn unsaved(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.modified)
            || (self.doc.is_some() && (self.canvas_rect.is_some() || self.transform_rect.is_some()))
    }

    /// Copies the visible pixels of the active layer (its targeted mask,
    /// in gray) to the clipboard. Returns whether they go to it (a
    /// clipboard that refuses them is said later: a Cut is then undone
    /// with Undo, like any other).
    pub(super) fn copy_to_clipboard(&mut self) -> bool {
        let Some(doc) = &self.doc else { return false };
        let Some((image, rect)) = doc.copied(self.selection.as_ref()) else {
            self.status_cannot(t!("status-nothing-to-copy"));
            return false;
        };
        let name = doc.active_layer().name.clone();
        self.put_on_clipboard(image, rect, t!("status-copied", name = name.as_str()))
    }

    /// Copy and Cut take the selected layers themselves: no selection, and
    /// neither a mask nor the Quick Mask targeted.
    pub(super) fn copies_layers(&self) -> bool {
        self.selection.is_none()
            && !self.in_quick_mask()
            && self.doc.as_ref().is_some_and(|d| !d.mask_targeted())
    }

    /// Copy without a selection: the selected layers as they are, for any
    /// tab, and what they show on the clipboard for other programs.
    pub(super) fn copy_layers(&mut self) -> bool {
        self.take_layers(false)
    }

    /// [`Self::copy_layers`], told as a copy or as a cut.
    fn take_layers(&mut self, cut: bool) -> bool {
        let indices = self.selected_indices();
        let Some(doc) = &self.doc else { return false };
        let Some((clip, image)) = doc.copy_layers(&indices) else {
            return false;
        };
        let done = match clip.name() {
            Some(name) if cut => t!("fix18-clip-status-cut-layer", name = name),
            Some(name) => t!("status-copied", name = name),
            None if cut => t!("fix18-clip-status-cut-layers", count = clip.count()),
            None => t!("fix18-clip-status-copied-layers", count = clip.count()),
        };
        match image {
            Some((image, rect)) => {
                self.put_on_clipboard(image, rect, done);
            }
            // Nothing that shows: no image left for other programs either.
            None => {
                self.last_copy = None;
                super::clipboard::clear(&self.ctx);
                self.status.set(done);
            }
        }
        self.layer_clip = Some(clip);
        true
    }

    /// Cut without a selection: [`Self::copy_layers`], the layers then
    /// deleted, as one Cut step. A document keeps at least one layer.
    pub(super) fn cut_layers(&mut self) {
        let indices = self.selected_indices();
        let Some(doc) = &self.doc else { return };
        let gone: std::collections::HashSet<usize> = indices.iter().flat_map(|&i| doc.block(i)).collect();
        if gone.len() >= doc.layers.len() {
            return self.status_cannot(t!("fix18-clip-status-cut-last-layer"));
        }
        if !self.take_layers(true) {
            return;
        }
        if let Some(doc) = &mut self.doc
            && doc.delete_layers(&indices)
        {
            doc.rename_last_step(t!("menu-edit-cut"));
            self.layer_set.clear();
            self.reset_pending();
            // A cut artboard no longer counts in the canvas.
            self.refit_artboards();
        }
    }

    /// Copy Merged: the visible layers together, inside the selection.
    pub(super) fn copy_merged(&mut self) -> bool {
        let Some(doc) = &self.doc else { return false };
        let Some((image, rect)) = doc.merged_pixels(self.selection.as_ref()) else {
            self.status_cannot(t!("status-nothing-to-copy"));
            return false;
        };
        self.put_on_clipboard(image, rect, t!("files3-status-copied-merged"))
    }

    /// The size of what was last copied (pixels or layers), while the
    /// clipboard may still hold it: File › New proposes it.
    pub(super) fn copied_size(&self) -> Option<(u32, u32)> {
        self.last_copy.as_ref().map(|c| c.size)
    }

    /// Puts `image`, from `rect` of the canvas, on the clipboard (aside:
    /// a failure is said by [`Self::poll_clipboard`]).
    fn put_on_clipboard(&mut self, image: image::RgbaImage, rect: PixelRect, done: String) -> bool {
        self.last_copy = Some(CopiedFrom::new(&image, (rect.x, rect.y)));
        self.layer_clip = None;
        super::clipboard::set_image(image, &self.ctx);
        self.status.set(done);
        true
    }

    /// A copy the clipboard refused, said when known.
    pub(super) fn poll_clipboard(&mut self) {
        if let Some(e) = super::clipboard::failure() {
            self.last_copy = None;
            self.status_failed(tm!("status-copy-failed", error = crate::i18n::Message::of(move || e.clone())));
        }
    }

    /// Pastes the clipboard image as a new layer (`mode`), or as a new
    /// document, unsaved, when none is open.
    pub(super) fn paste_from_clipboard(&mut self, mode: PasteMode) {
        // Files copied in the file manager: placed, like Photoshop.
        let files = super::clipboard::files();
        if !files.is_empty() && self.doc.is_some() {
            for path in files {
                self.place_path(&path, false);
            }
            return;
        }
        let image = super::clipboard::image();
        // The layers copied, while the clipboard holds what they show (or
        // no image: none could be put there).
        if mode != PasteMode::Into
            && self.doc.is_some()
            && let Some(clip) = self.layer_clip.clone()
            && image.as_ref().is_none_or(|i| self.last_copy.as_ref().is_some_and(|c| c.matches(i)))
        {
            return self.paste_layers(&clip, mode);
        }
        match image {
            Some(image) => self.paste_image(image, mode),
            None => self.status_cannot(t!("status-clipboard-no-image")),
        }
    }

    fn paste_image(&mut self, image: image::RgbaImage, mode: PasteMode) {
        let (w, h) = image.dimensions();
        if let Err(e) = crate::document::check_size(w, h) {
            self.status_failed(tm!("file-status-paste-failed", error = crate::i18n::Message::of(|| e.to_string())));
            return;
        }
        if mode == PasteMode::Into && self.selection.is_none() {
            self.status_cannot(t!("files3-status-paste-into-no-selection"));
            return;
        }
        if self.crop_box_pending() {
            self.crop_first(move |app| app.paste_image(image, mode));
            return;
        }
        self.commit_pending();
        // Paste in Place: where the same pixels were copied from (as
        // Paste otherwise): centered on the selection, else on the part
        // of the canvas in view.
        let origin = (self.last_copy.as_ref())
            .filter(|c| mode == PasteMode::InPlace && c.matches(&image))
            .map(|c| c.origin)
            .or_else(|| {
                let (cx, cy) = self.paste_center()?;
                let x = (cx - w as f32 / 2.0).round() as i64;
                Some((x, (cy - h as f32 / 2.0).round() as i64))
            });
        let step = match mode {
            PasteMode::Centered => t!("menu-edit-paste"),
            PasteMode::InPlace => t!("files3-menu-paste-in-place"),
            PasteMode::Into => t!("files3-menu-paste-into"),
        };
        let name = t!("app-pasted-layer-name");
        match &mut self.doc {
            Some(doc) => match (mode, &self.selection, origin) {
                (PasteMode::Into, Some(sel), _) => doc.paste_into(step, name, image, sel),
                (_, _, Some(origin)) => doc.paste_at(step, name, image, origin),
                _ => doc.add_centered_layer(step, name, image),
            },
            None => {
                let mut doc = Document::new(image, None);
                doc.mark_modified();
                self.add_tab(doc);
            }
        }
        // Paste Into works inside the selection: it ends, as in Photoshop.
        if mode == PasteMode::Into {
            self.deselect();
        }
        self.status.set(t!("status-pasted", width = w, height = h));
        self.reset_pending();
    }

    /// Pastes layers copied: centered as an image is (Paste), or where they
    /// were (Paste in Place).
    fn paste_layers(&mut self, clip: &crate::document::LayerClip, mode: PasteMode) {
        if self.crop_box_pending() {
            let clip = clip.clone();
            self.crop_first(move |app| app.paste_layers(&clip, mode));
            return;
        }
        self.commit_pending();
        let shift = match (mode, clip.bounds()) {
            (PasteMode::Centered, Some(b)) => self
                .paste_center()
                .or_else(|| {
                    let c = self.doc.as_ref()?.full_rect();
                    Some((c.x as f32 + c.w as f32 / 2.0, c.y as f32 + c.h as f32 / 2.0))
                })
                .map_or((0, 0), |(cx, cy)| {
                    let x = (cx - b.w as f32 / 2.0).round() as i64;
                    (x - b.x, (cy - b.h as f32 / 2.0).round() as i64 - b.y)
                }),
            _ => (0, 0),
        };
        let step = match mode {
            PasteMode::InPlace => t!("files3-menu-paste-in-place"),
            _ => t!("menu-edit-paste"),
        };
        let Some(doc) = &mut self.doc else { return };
        let top = doc.paste_layers(step, clip, shift);
        self.layer_set = if top.len() > 1 { top } else { Vec::new() };
        self.status.set(t!("fix18-clip-status-pasted-layers", count = clip.count()));
        self.reset_pending();
        self.refit_artboards();
    }

    /// Where Paste centers an image (canvas coordinates): on the
    /// selection, else on the part of the canvas in view. `None` before
    /// the canvas is shown (then the canvas center).
    pub(super) fn paste_center(&self) -> Option<(f32, f32)> {
        let doc = self.doc.as_ref()?;
        let canvas = doc.full_rect();
        if let Some(r) = self.selection.as_ref().and_then(|s| s.bounds(canvas)) {
            return Some((r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0));
        }
        let view = self.last_view?;
        let area = (self.ctx).data(|d| d.get_temp::<Rect>(egui::Id::new(DROP_AREA)))?;
        // The window on the image, turned: its part inside the canvas.
        let seen = [
            area.left_top(),
            area.right_top(),
            area.right_bottom(),
            area.left_bottom(),
        ]
        .map(|p| view.to_image(self.view_turn.to_upright(p)));
        let center = view_turn::center_within(&seen, to_rect(canvas))?;
        Some((center.x, center.y))
    }

    /// Files dropped on the window: placed as smart objects (Place
    /// Embedded), or each opened in its own tab when no document is open
    /// (Atelier documents always open). They wait while a modal window is
    /// open. Where they are dropped can't count: no platform tells where an
    /// OS drag ends (and the pointer is unknown during it), so the rule is
    /// one, said while they are dragged over the window.
    pub(super) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let (hovering, paths) = ctx.input(|i| {
            let paths: Vec<PathBuf> = i
                .raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect();
            (!i.raw.hovered_files.is_empty(), paths)
        });
        self.dropped.extend(paths);
        if hovering && self.doc.is_some() {
            self.drop_hint(ctx);
        }
        if self.dropped.is_empty() || self.modal_open() {
            return;
        }
        let open = self.doc.is_none();
        for path in std::mem::take(&mut self.dropped) {
            if open || is_native(&path) {
                self.open_path(&path);
            } else {
                self.place_path(&path, false);
            }
        }
    }

    /// Files the system asks to open (the Finder, the Dock icon), opened as
    /// tabs once no dialog is up; and Quit asked from outside the window.
    pub(super) fn handle_system_requests(&mut self) {
        if !self.modal_open() {
            for path in crate::system::take_open() {
                self.open_path(&path);
            }
        }
        if crate::system::take_quit() {
            self.run(Action::Quit);
        }
    }

    /// Over the canvas while files are dragged in: they will be placed, and
    /// how to open them instead.
    fn drop_hint(&self, ctx: &egui::Context) {
        let Some(area) = ctx.data(|d| d.get_temp::<Rect>(egui::Id::new(DROP_AREA))) else {
            return;
        };
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("drop-hint"),
        ));
        use ui_kit::color;
        painter.rect_filled(area, 0.0, color::BG0.gamma_multiply(0.6));
        painter.rect_stroke(
            area.shrink(6.0),
            8.0,
            egui::Stroke::new(2.0, color::ACCENT),
            egui::StrokeKind::Inside,
        );
        let key = super::keys::shortcut(ctx, &SHORTCUT_OPEN);
        // Atelier documents open in a tab: said when the paths are known
        // (Windows, X11).
        let native: Vec<bool> = ctx.input(|i| {
            let paths = i.raw.hovered_files.iter().filter_map(|f| f.path.as_deref());
            paths.map(is_native).collect()
        });
        let text = if !native.is_empty() && native.iter().all(|&n| n) {
            t!("ui6-drop-open-hint")
        } else if native.contains(&true) {
            t!("ui6-drop-mixed-hint")
        } else {
            t!("ui5-drop-place-hint", key = key)
        };
        let galley = painter.layout(
            text,
            egui::FontId::proportional(15.0),
            color::TEXT,
            (area.width() - 80.0).max(120.0),
        );
        let at = area.center() - galley.size() / 2.0;
        painter.rect_filled(
            Rect::from_min_size(at, galley.size()).expand2(vec2(16.0, 12.0)),
            8.0,
            color::BG2,
        );
        painter.galley(at, galley, color::TEXT);
    }
}

/// Where the canvas was last drawn (below the tabs): files dropped there
/// are placed.
pub(super) const DROP_AREA: &str = "canvas-drop-area";

/// Where a pasted image goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PasteMode {
    /// Centered on the canvas (Paste).
    Centered,
    /// Where it was copied from, when it is the last copy (Paste in Place).
    InPlace,
    /// Into the selection, through a layer mask (Paste Into).
    Into,
}

/// The last image copied, to know it again on the clipboard: its origin
/// on the canvas, its size, and a fingerprint of its transparency (what
/// survives every clipboard).
pub(super) struct CopiedFrom {
    origin: (i64, i64),
    size: (u32, u32),
    print: u64,
}

impl CopiedFrom {
    fn new(image: &image::RgbaImage, origin: (i64, i64)) -> Self {
        Self {
            origin,
            size: image.dimensions(),
            print: print(image),
        }
    }

    fn matches(&self, image: &image::RgbaImage) -> bool {
        self.size == image.dimensions() && self.print == print(image)
    }
}

/// Fingerprint of an image's alpha, and of the colors of its opaque
/// pixels (the others may come back premultiplied), from a few thousand
/// samples (fast on any size).
fn print(image: &image::RgbaImage) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let n = (image.width() as usize * image.height() as usize).max(1);
    for p in image.as_raw().chunks_exact(4).step_by(n.div_ceil(4096)) {
        match p[3] {
            255 => p.hash(&mut h),
            a => a.hash(&mut h),
        }
    }
    h.finish()
}

/// Asks where to save with the system dialog, proposing `stem` with the
/// first of `extensions`. A name typed without one of them gets it.
/// Where to save: the system dialog with `filters` (name, extensions),
/// the first one's first extension given to a name typed without one.
pub(super) fn ask_save_path(
    title: &str,
    filters: &[(&str, &[&str])],
    dir: Option<PathBuf>,
    stem: &str,
) -> Option<PathBuf> {
    #[cfg(test)]
    {
        let _ = (dir, stem);
        SAVE_DIALOG.with_borrow_mut(|d| {
            d.asked
                .push((title.to_string(), filters[0].1[0].to_string()));
            d.answer.take()
        })
    }
    #[cfg(not(test))]
    system_save_dialog(title, filters, dir, stem)
}

#[cfg(not(test))]
fn system_save_dialog(
    title: &str,
    filters: &[(&str, &[&str])],
    mut dir: Option<PathBuf>,
    stem: &str,
) -> Option<PathBuf> {
    let extensions: Vec<&str> = filters.iter().flat_map(|f| f.1.iter().copied()).collect();
    let mut name = format!("{stem}.{}", extensions[0]);
    loop {
        let mut dialog = file_dialog::new().set_title(title).set_file_name(&name);
        for (filter, exts) in filters {
            dialog = dialog.filter(*filter, exts);
        }
        if let Some(dir) = &dir {
            dialog = dialog.set_directory(dir);
        }
        let path = dialog.save_file()?;
        let Some(completed) = with_extension(&path, &extensions) else {
            return Some(path);
        };
        if !completed.exists() {
            return Some(completed);
        }
        // The system dialog (GTK) only checked the name as typed: ask again
        // with the full name, for it to confirm replacing that file.
        name = completed.file_name()?.to_string_lossy().into_owned();
        dir = completed.parent().map(Path::to_path_buf);
    }
}

/// The save dialog in tests: never shown; what it was asked (title, first
/// extension), and its answer.
#[cfg(test)]
#[derive(Default)]
pub(super) struct SaveDialog {
    pub(super) asked: Vec<(String, String)>,
    pub(super) answer: Option<PathBuf>,
}

#[cfg(test)]
thread_local! {
    pub(super) static SAVE_DIALOG: std::cell::RefCell<SaveDialog> = Default::default();
}

/// A file's format, as measured: its extension ("png"), lowercase.
pub(super) fn format_of(path: &Path) -> String {
    path.extension()
        .map_or_else(|| "?".to_owned(), |e| e.to_string_lossy().to_lowercase())
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// `path` with the first of `extensions` added, if it has none of them.
pub(super) fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn with_extension(path: &Path, extensions: &[&str]) -> Option<PathBuf> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if extensions.iter().any(|x| x.eq_ignore_ascii_case(ext)) {
        return None;
    }
    let mut completed = path.as_os_str().to_owned();
    completed.push(".");
    completed.push(extensions[0]);
    Some(completed.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_names_get_the_format_extension() {
        let atelier = &["atelier"];
        assert_eq!(
            with_extension(Path::new("/a/photo"), atelier),
            Some("/a/photo.atelier".into())
        );
        assert_eq!(with_extension(Path::new("/a/photo.ATELIER"), atelier), None);
        assert_eq!(
            with_extension(Path::new("/a/photo.png"), atelier),
            Some("/a/photo.png.atelier".into())
        );
        let jpeg = crate::document::ExportFormat::Jpeg.extensions();
        assert_eq!(with_extension(Path::new("x.jpeg"), jpeg), None);
        assert_eq!(with_extension(Path::new("x.jfif"), jpeg), None);
        assert_eq!(with_extension(Path::new("x"), jpeg), Some("x.jpg".into()));
    }

    use egui_kittest::Harness;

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

    fn harness(docs: Vec<Document>) -> Harness<'static, AtelierApp> {
        let mut harness = Harness::builder()
            .with_size([1400.0, 1000.0])
            .build_eframe(move |cc| {
                let mut app = AtelierApp::new(cc, None);
                app.recent = crate::recent::Recent::with_paths(Vec::new());
                for doc in docs {
                    app.add_tab(doc);
                }
                app
            });
        harness.run_steps(2);
        harness
    }

    fn folder(name: &str) -> PathBuf {
        crate::testing::test_dir(&format!("files-{name}"))
    }

    fn image(color: [u8; 4]) -> image::RgbaImage {
        image::RgbaImage::from_pixel(16, 16, image::Rgba(color))
    }

    fn drop_file(harness: &mut Harness<'_, AtelierApp>, path: &Path) {
        let file = std::sync::Arc::new(Dropped(path.to_path_buf()));
        harness.input_mut().dropped_files.push(file);
    }

    fn close_window(harness: &mut Harness<'_, AtelierApp>) {
        let viewport = harness.input_mut().viewports.entry(egui::ViewportId::ROOT);
        viewport
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
    }

    /// Files the system sends (the Finder, the Dock icon, the files after
    /// the first on the command line) open as tabs, also those sent before
    /// the window was up; a dialog open keeps them waiting.
    #[test]
    fn files_the_system_sends_open_as_tabs() {
        let dir = folder("system-open");
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        image([255, 0, 0, 255]).save(&a).unwrap();
        image([0, 0, 255, 255]).save(&b).unwrap();
        crate::system::open([a.clone()]);
        let mut harness = harness(Vec::new());
        assert_eq!(harness.state().tab_count(), 1);
        harness.state_mut().open_anyway = Some(OpenAnyway {
            path: dir.join("other.png"),
            free: 1,
            pdf: None,
        });
        crate::system::open([b.clone()]);
        harness.run_steps(2);
        assert_eq!(harness.state().tab_count(), 1);
        harness.state_mut().open_anyway = None;
        harness.run_steps(2);
        assert_eq!(harness.state().tab_count(), 2);
        assert!(harness.state().tab_of(&a).is_some() && harness.state().tab_of(&b).is_some());
    }

    /// Quit from outside the window (macOS: Cmd+Q, the Dock, a logout)
    /// closes the window the way its close button does, asking first.
    #[test]
    fn quit_from_the_system_closes_like_the_window() {
        let mut harness = harness(vec![Document::new(image([9, 9, 9, 255]), None)]);
        crate::system::quit();
        harness.step();
        let closes = harness.output().viewport_output.values().any(|v| {
            v.commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::Close))
        });
        assert!(closes);
    }

    #[test]
    fn a_pasted_document_asks_before_closing() {
        let mut harness = harness(Vec::new());
        harness
            .state_mut()
            .paste_image(image([1, 2, 3, 255]), PasteMode::Centered);
        harness.run_steps(2);
        assert!(harness.state().doc.as_ref().is_some_and(|d| d.modified));
        close_window(&mut harness);
        harness.run_steps(1);
        assert!(matches!(harness.state().confirm, Some(Confirm::Close)));
    }

    #[test]
    fn a_pending_transformation_asks_before_closing() {
        let mut harness = harness(vec![Document::new(image([9, 9, 9, 255]), None)]);
        let app = harness.state_mut();
        app.transform_rect = Some(Rect::from_min_size(pos2(2.0, 2.0), vec2(8.0, 8.0)));
        app.run(Action::CloseDocument);
        assert!(matches!(app.confirm, Some(Confirm::CloseDocument)));
        assert_eq!(app.first_modified_tab(), Some(0));
    }

    #[test]
    fn save_as_onto_a_document_open_in_another_tab_is_refused() {
        let dir = folder("save-onto-tab");
        let shared = dir.join("shared.atelier");
        let mut a = Document::new(image([0, 0, 255, 255]), None);
        a.save(&shared).unwrap();
        let before = std::fs::read(&shared).unwrap();
        let mut b = Document::new(image([255, 0, 0, 255]), None);
        b.modified = true;
        let mut harness = harness(vec![a, b]);
        let app = harness.state_mut();
        app.save_to(&shared);
        assert_eq!(std::fs::read(&shared).unwrap(), before);
        assert!(
            app.doc
                .as_ref()
                .is_some_and(|d| d.modified && d.path.is_none())
        );
        // The document's own file is saved as usual.
        app.switch_tab(0);
        app.save_to(&shared);
        assert!(app.doc.as_ref().is_some_and(|d| !d.modified));
    }

    #[test]
    fn ctrl_s_saves_an_atelier_document_in_place() {
        let dir = folder("save-in-place");
        let path = dir.join("doc.atelier");
        let mut doc = Document::new(image([0, 0, 255, 255]), None);
        doc.save(&path).unwrap();
        doc.add_empty_layer();
        assert!(doc.modified);
        let mut harness = harness(vec![doc]);
        harness.state_mut().save();
        assert!(harness.state().doc.as_ref().is_some_and(|d| !d.modified));
        assert_eq!(Document::open(&path).unwrap().doc.layers.len(), 2);
    }

    /// Ctrl+S writes on another thread: the window keeps drawing, the edits
    /// wait (a modal), the save shows with Cancel, which leaves the file
    /// as it was and the document unsaved; let through, the document is
    /// saved, and a close that asked for the save goes on once written.
    #[test]
    fn saving_runs_off_the_ui_thread_and_can_be_cancelled() {
        use super::super::vector_import::{TEST_HOLD, TEST_MOMENT};
        use egui_kittest::kittest::Queryable;
        crate::i18n::set_lang(crate::i18n::Lang::En);
        let dir = folder("save-off-ui");
        let path = dir.join("doc.atelier");
        let mut doc = Document::new(image([0, 0, 255, 255]), None);
        doc.save(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        doc.add_empty_layer();
        let mut h = harness(vec![doc]);
        TEST_MOMENT.set(Some(Duration::ZERO));
        let hold = Arc::new(std::sync::Mutex::new(()));
        TEST_HOLD.set(Some(Arc::clone(&hold)));
        let guard = hold.lock().unwrap();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
        for _ in 0..30 {
            h.step();
        }
        assert!(h.state().saving.is_some());
        assert!(h.state().modal_open());
        assert!(h.query_by_label("doc.atelier…").is_some());
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        // Kept until the writer ends: no second save meanwhile.
        assert!(h.state().saving.as_ref().is_some_and(|s| s.cancelled));
        assert!(h.state().modal_open());
        let cancelling = t!("file-status-save-cancelling", name = "doc.atelier");
        assert!(h.query_by_label(&format!("{cancelling}…")).is_some());
        drop(guard);
        for () in crate::testing::patience() {
            h.step();
            if h.state().saving.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(h.state().saving.is_none());
        assert_eq!(h.state().status, "\"doc.atelier\" was not saved.");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(h.state().doc.as_ref().unwrap().modified);
        // Cancelled once the writer is past its last check: the file is
        // replaced, so said saved.
        h.state_mut().save();
        for () in crate::testing::patience() {
            if std::fs::read(&path).is_ok_and(|b| b != before) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // The writer answers just after its rename.
        std::thread::sleep(Duration::from_millis(200));
        assert!(h.state().saving.is_some(), "not polled yet");
        let s = h.state_mut().saving.as_mut().unwrap();
        s.job.cancel();
        s.cancelled = true;
        h.run_steps(2);
        assert!(h.state().saving.is_none());
        assert!(!h.state().doc.as_ref().unwrap().modified, "saved");
        assert!(h.state().status.to_string().contains("doc.atelier"));
        assert_ne!(std::fs::read(&path).unwrap(), before);
        h.state_mut().doc.as_mut().unwrap().add_empty_layer();
        // Again, let through, for a close that asked for it.
        let guard = hold.lock().unwrap();
        h.state_mut().save();
        h.state_mut().saving.as_mut().unwrap().then = Some(Confirm::CloseDocument);
        assert_eq!(h.state().tab_count(), 1);
        drop(guard);
        for () in crate::testing::patience() {
            h.step();
            if h.state().saving.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        TEST_MOMENT.set(None);
        TEST_HOLD.set(None);
        assert!(h.state().saving.is_none());
        assert_eq!(Document::open(&path).unwrap().doc.layers.len(), 3);
        assert!(h.state().doc.is_none());
    }

    /// A save whose writer panicked says so as every other job does, in
    /// the user's language; the document stays unsaved.
    #[test]
    fn a_save_that_failed_to_run_says_so_as_the_jobs() {
        let dir = folder("save-panicked");
        let path = dir.join("doc.atelier");
        let mut doc = Document::new(image([0, 0, 255, 255]), None);
        doc.mark_modified();
        let (uid, state) = (doc.uid(), doc.state_id());
        let mut h = harness(vec![doc]);
        let written = h.state_mut().document_written(&path, uid, state, Err(jobs::Failed));
        assert!(!written);
        assert_eq!(h.state().status, t!("fix18-jobs-failed", name = "doc.atelier"));
        assert!(h.state().doc.as_ref().unwrap().modified);
    }

    #[test]
    fn several_files_dropped_without_a_document_open_in_tabs() {
        let dir = folder("drop-several");
        let mut harness = harness(Vec::new());
        for (i, color) in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]
            .iter()
            .enumerate()
        {
            let path = dir.join(format!("{i}.png"));
            image(*color).save(&path).unwrap();
            drop_file(&mut harness, &path);
        }
        harness.run_steps(2);
        let app = harness.state();
        assert_eq!(app.tab_count(), 3);
        assert!((0..3).all(|i| {
            app.tab(i)
                .is_some_and(|(d, _)| d.layers.len() == 1 && !d.modified)
        }));
    }

    /// No platform says where an OS drag ends: one rule, wherever the
    /// pointer was last seen (here over the tabs), and with none known.
    #[test]
    fn a_file_dropped_on_an_open_document_is_placed_wherever_it_lands() {
        let dir = folder("drop-anywhere");
        let path = dir.join("layer.png");
        image([0, 0, 255, 255]).save(&path).unwrap();
        let mut harness = harness(vec![Document::new(image([9, 9, 9, 255]), None)]);
        harness.run_steps(2);
        harness.hover_at(pos2(300.0, 52.0));
        drop_file(&mut harness, &path);
        harness.run_steps(2);
        harness.input_mut().events.push(egui::Event::PointerGone);
        drop_file(&mut harness, &path);
        harness.run_steps(2);
        let app = harness.state();
        assert_eq!(app.tab_count(), 1);
        assert_eq!(app.doc.as_ref().unwrap().layers.len(), 3);
    }

    #[test]
    fn files_dropped_during_a_modal_window_wait_for_it() {
        let dir = folder("drop-modal");
        let path = dir.join("layer.png");
        image([0, 0, 255, 255]).save(&path).unwrap();
        let mut harness = harness(vec![Document::new(image([9, 9, 9, 255]), None)]);
        harness
            .state_mut()
            .run(Action::Adjust(AdjustKind::BrightnessContrast));
        harness.run_steps(1);
        drop_file(&mut harness, &path);
        harness.run_steps(2);
        assert_eq!(harness.state().doc.as_ref().unwrap().layers.len(), 1);
        harness.state_mut().adjust = None;
        harness.run_steps(2);
        assert_eq!(harness.state().doc.as_ref().unwrap().layers.len(), 2);
    }

    #[test]
    fn ctrl_s_never_overwrites_a_psd_with_less() {
        let dir = folder("lossy-psd");
        let path = dir.join("gray16.psd");
        // 16-bit grayscale: opened as 8-bit RGB.
        let mut w = Vec::new();
        w.extend(b"8BPS");
        w.extend(1u16.to_be_bytes());
        w.extend([0; 6]);
        w.extend(1u16.to_be_bytes());
        w.extend(1u32.to_be_bytes());
        w.extend(2u32.to_be_bytes());
        w.extend(16u16.to_be_bytes());
        w.extend(1u16.to_be_bytes());
        w.extend([0; 12]);
        w.extend(0u16.to_be_bytes());
        w.extend([0xff, 0xff, 0x80, 0x00]);
        std::fs::write(&path, &w).unwrap();
        let mut harness = harness(Vec::new());
        let app = harness.state_mut();
        app.open_path(&path);
        app.doc.as_mut().unwrap().add_empty_layer();
        SAVE_DIALOG.with_borrow_mut(|d| d.asked.clear());
        app.save();
        // Save As instead, an Atelier document first, and why.
        let asked = SAVE_DIALOG.with_borrow_mut(|d| std::mem::take(&mut d.asked));
        assert_eq!(
            asked,
            [(t!("files3-dialog-save-as-lossy"), "atelier".to_string())]
        );
        assert_eq!(std::fs::read(&path).unwrap(), w);
        let losses = app.doc.as_ref().unwrap().psd_losses();
        assert!(losses.contains(&t!("xchg-psd-note-depth", bits = 16)));
        let why = t!("files3-status-psd-would-lose", notes = losses.join(" · "));
        assert_eq!(app.status, why);
        assert!(app.doc.as_ref().is_some_and(|d| d.modified));
        // Saved as an Atelier document: done.
        let atelier = dir.join("gray16.atelier");
        SAVE_DIALOG.with_borrow_mut(|d| d.answer = Some(atelier.clone()));
        app.save();
        let doc = app.doc.as_ref().unwrap();
        assert_eq!(doc.path.as_deref(), Some(atelier.as_path()));
        assert!(!doc.modified);
    }

    #[test]
    fn paste_in_place_and_paste_into() {
        let mut harness = harness(vec![Document::new(image([9, 9, 9, 255]), None)]);
        let app = harness.state_mut();
        let copied = image::RgbaImage::from_fn(4, 3, |x, _| image::Rgba([x as u8 * 60, 0, 0, 255]));
        app.last_copy = Some(CopiedFrom::new(&copied, (5, 6)));
        // The same pixels go back where they came from.
        app.paste_image(copied.clone(), PasteMode::InPlace);
        assert_eq!(app.doc.as_ref().unwrap().active_layer().offset, (5, 6));
        // Others are centered.
        let other = image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]));
        app.paste_image(other.clone(), PasteMode::InPlace);
        assert_eq!(app.doc.as_ref().unwrap().active_layer().offset, (6, 6));
        // Into the selection: masked by it, the selection ended.
        let rect = PixelRect {
            x: 2,
            y: 2,
            w: 6,
            h: 6,
        };
        app.paste_image(other.clone(), PasteMode::Into);
        assert!(
            app.status
                .contains(&t!("files3-status-paste-into-no-selection"))
        );
        app.selection = Some(rect.into());
        let layers = app.doc.as_ref().unwrap().layers.len();
        app.paste_image(other, PasteMode::Into);
        let doc = app.doc.as_ref().unwrap();
        assert_eq!(doc.layers.len(), layers + 1);
        let layer = doc.active_layer();
        assert_eq!(layer.offset, (3, 3));
        let mask = layer.mask.as_ref().expect("a layer mask");
        assert_eq!(mask.value_at(4, 4, layer.offset), 1.0);
        assert_eq!(mask.value_at(0, 0, layer.offset), 0.0);
        assert!(app.selection.is_none());
        // One step.
        app.doc.as_mut().unwrap().undo();
        assert_eq!(app.doc.as_ref().unwrap().layers.len(), layers);
    }

    /// Paste in Place knows its copy by its colors too: another opaque
    /// image of the same size is not it.
    #[test]
    fn paste_in_place_knows_its_copy_by_its_colors() {
        let copy =
            image::RgbaImage::from_fn(40, 30, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        let from = CopiedFrom::new(&copy, (5, 6));
        assert!(from.matches(&copy));
        let shot = image::RgbaImage::from_pixel(40, 30, image::Rgba([1, 2, 3, 255]));
        assert!(!from.matches(&shot));
    }

    /// Paste centers the image on the selection, else on the part of the
    /// canvas in view (zoomed into a corner, it lands there).
    #[test]
    fn paste_lands_on_the_selection_or_in_view() {
        let canvas = image::RgbaImage::from_pixel(1000, 800, image::Rgba([9, 9, 9, 255]));
        let mut harness = harness(vec![Document::new(canvas, None)]);
        let pasted = image::RgbaImage::from_pixel(10, 10, image::Rgba([1, 2, 3, 255]));
        let app = harness.state_mut();
        app.selection = Some(
            PixelRect {
                x: 100,
                y: 100,
                w: 20,
                h: 20,
            }
            .into(),
        );
        app.paste_image(pasted.clone(), PasteMode::Centered);
        assert_eq!(app.doc.as_ref().unwrap().active_layer().offset, (105, 105));
        app.selection = None;
        // Zoomed into the top left corner.
        app.zoom = 8.0;
        app.pan = Vec2::splat(2000.0);
        harness.run_steps(2);
        let app = harness.state_mut();
        app.paste_image(pasted, PasteMode::Centered);
        let (x, y) = app.doc.as_ref().unwrap().active_layer().offset;
        let view = app.last_view.unwrap();
        let area = (app.ctx)
            .data(|d| d.get_temp::<Rect>(egui::Id::new(DROP_AREA)))
            .unwrap();
        let seen = Rect::from_min_max(view.to_image(area.min), view.to_image(area.max));
        let center = egui::pos2(x as f32 + 5.0, y as f32 + 5.0);
        assert!(
            seen.contains(center) && x < 300 && y < 300,
            "{x}, {y} in {seen:?}"
        );
    }

    /// A document needing more memory than is free asks first: Cancel
    /// leaves it, Open Anyway opens it.
    #[test]
    fn a_file_needing_more_than_the_free_memory_asks_first() {
        use egui_kittest::kittest::Queryable as _;
        let dir = folder("open-anyway");
        let path = dir.join("big.atelier");
        Document::new(image([9, 9, 9, 255]), None)
            .save(&path)
            .unwrap();
        let mut harness = harness(Vec::new());
        crate::document::set_test_free_memory(Some(1000));
        harness.state_mut().open_path(&path);
        harness.run_steps(2);
        assert!(harness.state().open_anyway.is_some());
        assert_eq!(harness.state().tab_count(), 0);
        harness.get_by_label(&t!("dialog-cancel")).click();
        harness.run_steps(2);
        assert!(harness.state().open_anyway.is_none());
        assert_eq!(harness.state().tab_count(), 0);
        harness.state_mut().open_path(&path);
        harness.run_steps(2);
        harness.get_by_label(&t!("files6-open-anyway-ok")).click();
        harness.run_steps(2);
        crate::document::set_test_free_memory(None);
        assert!(harness.state().open_anyway.is_none());
        assert_eq!(harness.state().tab_count(), 1);
    }
}
