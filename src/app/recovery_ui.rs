//! Crash recovery in the window: the modified documents written aside every
//! few minutes, on another thread (see `document::recovery`); what a window
//! that ended without closing them left, offered at start. Also what holds
//! the window's close: a workspace whose work is nowhere else, or work
//! under way that hasn't reached its document (or its files) yet.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use super::*;
use crate::document::recovery::{Folder, Left};

/// How often the modified documents are written aside, in seconds.
const EVERY: f64 = 10.0 * 60.0;

/// What was written aside: document, state, outcome.
type Written = Vec<(u64, u64, Result<(), String>)>;

#[derive(Default)]
pub(super) struct Recovery {
    /// This window's folder (none in tests, unless one asks).
    folder: Option<Arc<Folder>>,
    /// Document → the state written aside.
    written: HashMap<u64, u64>,
    /// When the documents were last written aside (input time).
    last: Option<f64>,
    job: Option<Receiver<Written>>,
    /// Told once that recovery files can't be written.
    failed: bool,
    /// What windows that ended without closing their documents left.
    offer: Vec<(Folder, Vec<Left>)>,
    /// Those being read back (off the UI thread).
    reading: Option<Reading>,
    /// The window's close waits for work under way.
    close_waits: bool,
}

impl Recovery {
    /// This window's folder, and what earlier ones left behind in `root`.
    pub(super) fn start(root: &Path) -> Self {
        let offer = Folder::left_in(root);
        let folder = match Folder::start(root) {
            Ok(f) => Some(Arc::new(f)),
            Err(e) => {
                crate::diag::warn(tm!(
                    "safety14-recovery-failed",
                    error = crate::i18n::Message::of(|| crate::i18n::io_error(&e))
                ));
                None
            }
        };
        let mut recovery = Self::default();
        (recovery.folder, recovery.offer) = (folder, offer);
        recovery
    }

    /// What earlier windows left is being offered, or read back.
    pub(super) fn asking(&self) -> bool {
        !self.offer.is_empty() || self.reading.is_some()
    }
}

/// The documents left behind being read back: each folder's, then each
/// one read in turn (or why not).
struct Reading {
    folders: Vec<(Folder, Vec<Left>)>,
    job: vector_import::Job<Vec<Result<crate::document::Document, crate::document::FileError>>>,
}

impl Drop for Recovery {
    /// The window closes as asked: its folder goes (every document was
    /// saved, or the user chose not to). Not after a panic: what it holds
    /// is offered at the next start.
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        if let Some(job) = self.job.take() {
            let _ = job.recv();
        }
        if let Some(folder) = self.folder.take().and_then(|f| Arc::try_unwrap(f).ok()) {
            folder.remove();
        }
    }
}

impl AtelierApp {
    /// The open documents: identity, state, modified.
    fn tab_states(&self) -> Vec<(u64, u64, bool)> {
        (0..self.tab_count())
            .filter_map(|i| self.tab(i))
            .map(|(d, _)| (d.uid(), d.state_id(), d.modified))
            .collect()
    }

    /// Each frame: what was written aside lands; the copies of documents
    /// saved or closed go; every few minutes, the modified documents are
    /// written aside again. A close waiting for work under way goes on
    /// once it is done.
    pub(super) fn recovery_frame(&mut self, ctx: &egui::Context) {
        if self.recovery.close_waits && !self.work_under_way() {
            self.recovery.close_waits = false;
            self.run(Action::Quit);
        }
        let Some(folder) = self.recovery.folder.clone() else {
            return;
        };
        let r = &mut self.recovery;
        if let Some(job) = &r.job {
            match job.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(written) => {
                    for (uid, state, outcome) in written {
                        match outcome {
                            Ok(()) => {
                                r.written.insert(uid, state);
                            }
                            Err(error) if !std::mem::replace(&mut r.failed, true) => {
                                crate::diag::warn(tm!("safety14-recovery-failed", error = error));
                            }
                            Err(_) => {}
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => {}
            }
            r.job = None;
        }
        let tabs = self.tab_states();
        let r = &mut self.recovery;
        r.written.retain(|uid, _| {
            let kept = tabs.iter().any(|&(u, _, modified)| u == *uid && modified);
            if !kept {
                folder.forget(*uid);
            }
            kept
        });
        let now = ctx.input(|i| i.time);
        let last = *r.last.get_or_insert(now);
        let due: Vec<u64> = tabs
            .iter()
            .filter(|&&(uid, state, modified)| modified && r.written.get(&uid) != Some(&state))
            .map(|&(uid, ..)| uid)
            .collect();
        if due.is_empty() {
            r.last = Some(now);
            return;
        }
        let wait = last + EVERY - now;
        // Not in the middle of a gesture, nor while work lands.
        let busy = ctx.input(|i| i.pointer.any_down()) || self.modal_open();
        if wait > 0.0 || busy {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.max(1.0)));
            return;
        }
        self.write_recovery(&due);
    }

    /// Writes the documents `due` aside, on another thread.
    fn write_recovery(&mut self, due: &[u64]) {
        let Some(folder) = self.recovery.folder.clone() else {
            return;
        };
        let copies: Vec<_> = (0..self.tab_count())
            .filter_map(|i| self.tab(i))
            .map(|(d, _)| d)
            .filter(|d| due.contains(&d.uid()))
            .map(|d| (d.uid(), d.state_id(), d.recovery_later()))
            .collect();
        let (send, receive) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Recovery");
            let written = copies
                .into_iter()
                .map(|(uid, state, later)| {
                    let outcome = folder.write(uid, later).map_err(|e| e.to_string());
                    (uid, state, outcome)
                })
                .collect();
            let _ = send.send(written);
            ctx.request_repaint();
        });
        self.recovery.job = Some(receive);
        self.recovery.last = Some(self.ctx.input(|i| i.time));
    }

    /// At start: "Recover documents?" for what earlier windows left.
    pub(super) fn recovery_window(&mut self, ctx: &egui::Context) {
        self.recovery_read(ctx);
        if self.recovery.offer.is_empty() {
            return;
        }
        let names: Vec<String> = self
            .recovery
            .offer
            .iter()
            .flat_map(|(_, left)| left.iter().map(|l| l.about.name.clone()))
            .collect();
        let center = ctx.content_rect().center();
        let out = dialogs::floating_dialog(
            ctx,
            dialogs::DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 420.0,
                ok: t!("safety14-recovery-open"),
                other: Some(t!("safety14-recovery-discard")),
                first_field: false,
                ..dialogs::DialogSpec::new("recovery", t!("safety14-recovery-title"), center)
            },
            |ui| {
                ui.label(t!("safety14-recovery-text", count = names.len()));
                dialogs::gap_between_blocks(ui);
                for name in &names {
                    ui.label(format!("• {name}"));
                }
                dialogs::gap_between_blocks(ui);
                dialogs::help(ui, &t!("safety14-recovery-hint"));
            },
        );
        if !out.ok && !out.other && !out.cancel {
            return;
        }
        let offer = std::mem::take(&mut self.recovery.offer);
        if out.ok {
            self.recover(offer);
        } else if out.other {
            for (folder, _) in offer {
                folder.remove();
            }
        }
        // Cancelled: offered again at the next start (unlocked).
    }

    /// Reads the documents the folders left, off the UI thread (shown,
    /// cancellable, as Open); they open as modified documents once read.
    fn recover(&mut self, folders: Vec<(Folder, Vec<Left>)>) {
        let left: Vec<Left> = folders.iter().flat_map(|(_, l)| l.iter().cloned()).collect();
        let name = match left.as_slice() {
            [one] => one.about.name.clone(),
            _ => t!("safety14-recovery-title"),
        };
        let wait = match self.automate.running() {
            true => vector_import::Wait::Done,
            false => vector_import::Wait::Moment,
        };
        let count = left.len().max(1) as u32;
        let work = move |cancel: &AtomicBool, done: &AtomicU32| {
            let mut read = Vec::with_capacity(left.len());
            for (i, l) in left.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                read.push(crate::document::Document::recovered(l));
                done.store((i as u32 + 1) * 1000 / count, Ordering::Relaxed);
            }
            read
        };
        match vector_import::start(&self.ctx, name, wait, true, work) {
            vector_import::Started::Done(read) => self.recovered(folders, read),
            vector_import::Started::Running(job) => {
                self.recovery.reading = Some(Reading { folders, job });
            }
        }
    }

    /// The documents left behind being read: shown, cancellable; opened
    /// once read. Cancelled, they are offered again at the next start.
    fn recovery_read(&mut self, ctx: &egui::Context) {
        let Some(r) = &self.recovery.reading else { return };
        match r.job.poll() {
            Some(read) => {
                if let Some(r) = self.recovery.reading.take() {
                    self.recovered(r.folders, read);
                }
            }
            None => {
                if r.job.show(ctx, "recovery_busy")
                    && let Some(r) = self.recovery.reading.take()
                {
                    r.job.cancel();
                    self.status.set(t!("recovery-status-cancelled"));
                }
            }
        }
    }

    /// The documents the folders left, read: opened as modified documents,
    /// which become this window's recovery files. A folder goes once all
    /// of its documents are back (else it is offered again at the next
    /// start).
    fn recovered(
        &mut self,
        folders: Vec<(Folder, Vec<Left>)>,
        read: Result<Vec<Result<crate::document::Document, crate::document::FileError>>, jobs::Failed>,
    ) {
        let Ok(read) = read else {
            self.task_failed(&t!("safety14-recovery-title"));
            return;
        };
        let mut read = read.into_iter();
        let mut count = 0;
        for (folder, left) in folders {
            let mut all = true;
            for l in &left {
                match read.next() {
                    Some(Ok(doc)) => {
                        let (uid, state) = (doc.uid(), doc.state_id());
                        if let Some(own) = &self.recovery.folder {
                            own.take(l, uid);
                            self.recovery.written.insert(uid, state);
                        }
                        self.add_tab(doc);
                        count += 1;
                    }
                    Some(Err(e)) => {
                        all = false;
                        self.report_error(tm!(
                            "status-open-failed",
                            path = l.about.name.clone(),
                            error = crate::i18n::Message::of(|| e.to_string())
                        ));
                    }
                    None => all = false,
                }
            }
            if all {
                folder.remove();
            }
        }
        self.status.set(t!("safety14-status-recovered", count = count));
    }

    /// Work that lands in a document, or writes files, still under way
    /// (a document being saved among them: the window's close waits for
    /// it rather than asking about changes that are being saved).
    pub(super) fn work_under_way(&self) -> bool {
        self.saving.is_some()
            || self.liquify.applying()
            || self.camera_raw.working()
            || self.pdf_import.working()
            || self.svg_import.working()
            || self.retouch.busy()
            || self.filters.working()
            || self.artboards.exporting()
            || self.svg_export.exporting()
            || self.vop.applying()
            || self.image_trace.applying()
    }

    /// The window's close asked while a workspace holds work found nowhere
    /// else (Liquify, Camera Raw): refused, saying why.
    pub(super) fn close_refused(&mut self) -> bool {
        let why = if self.liquify.open() {
            tm!("safety14-close-liquify-open")
        } else if self.camera_raw.open() {
            tm!("safety14-close-camera-raw-open")
        } else {
            return false;
        };
        self.report_warning(why);
        self.close_stopped();
        true
    }

    /// The window's close asked while work under way hasn't reached its
    /// document or its files: it waits for it, then goes on as Quit does
    /// (asking about unsaved changes).
    pub(super) fn close_waits(&mut self) -> bool {
        if !self.work_under_way() {
            return false;
        }
        if !std::mem::replace(&mut self.recovery.close_waits, true) {
            self.status.set(t!("safety14-status-close-waits"));
        }
        true
    }

    /// Recovery files written into `root`, for tests.
    #[cfg(test)]
    pub(super) fn recover_into(&mut self, root: &Path) {
        self.recovery = Recovery::start(root);
    }

    /// As after a crash: this window's folder is left as it is.
    #[cfg(test)]
    pub(super) fn crash_recovery(&mut self) {
        self.recovery.folder = None;
    }

    /// The modified documents written aside now, waited for (tests).
    #[cfg(test)]
    pub(super) fn write_recovery_now(&mut self) {
        let due: Vec<u64> = self
            .tab_states()
            .into_iter()
            .filter(|&(_, _, modified)| modified)
            .map(|(uid, ..)| uid)
            .collect();
        self.write_recovery(&due);
        let written = self.recovery.job.as_ref().and_then(|j| j.recv().ok());
        self.recovery.job = None;
        for (uid, state, outcome) in written.into_iter().flatten() {
            outcome.unwrap();
            self.recovery.written.insert(uid, state);
        }
    }
}
