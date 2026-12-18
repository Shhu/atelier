//! What reading files in the app shares. The work runs on a thread with a
//! large stack (a crafted vector file nests deeply), waited for a moment
//! (a quick file opens as it did), else shown with its progress and
//! Cancel while the window stays responsive. And the two windows opening
//! vector files (Import PDF, Rasterize SVG) share their file read, their
//! drawing rendered as asked, and what a failure says.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use crate::document::{Budget, FileError, MemoryUse};

/// How long a job is waited for before it goes on behind its progress.
#[cfg_attr(test, allow(dead_code))]
const MOMENT: Duration = Duration::from_millis(100);

#[cfg(test)]
thread_local! {
    /// Tests: [`MOMENT`] (`None`: until done, as most tests expect).
    pub(super) static TEST_MOMENT: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Tests: jobs started on this thread wait for this lock first (held
    /// by the test, to see them going on).
    pub(super) static TEST_HOLD: std::cell::RefCell<Option<Arc<std::sync::Mutex<()>>>> =
        const { std::cell::RefCell::new(None) };
}

fn moment() -> Option<Duration> {
    #[cfg(test)]
    return TEST_MOMENT.get();
    #[cfg(not(test))]
    Some(MOMENT)
}

/// How long the caller waits for a job.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Wait {
    /// Not at all: shown at once.
    Never,
    /// A moment (see [`MOMENT`]).
    Moment,
    /// Until done (Batch).
    Done,
}

/// Work going on on another thread.
pub(super) struct Job<T> {
    /// What it is about (the file's name).
    pub(super) name: String,
    started: f64,
    cancel: Arc<AtomicBool>,
    progress: Option<Arc<AtomicU32>>,
    rx: mpsc::Receiver<T>,
}

/// A job started: done already (`None` if it failed to run), or going on.
pub(super) enum Started<T> {
    Done(Option<T>),
    Running(Job<T>),
}

/// Starts `work` (given the cancel flag and the progress, in thousandths)
/// on a thread with a large stack, waiting as `wait` says.
pub(super) fn start<T: Send + 'static>(
    ctx: &egui::Context,
    name: String,
    wait: Wait,
    progress: bool,
    work: impl FnOnce(&AtomicBool, &AtomicU32) -> T + Send + 'static,
) -> Started<T> {
    let cancel = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicU32::new(0));
    let (tx, rx) = mpsc::channel();
    let (flag, count, c) = (Arc::clone(&cancel), Arc::clone(&done), ctx.clone());
    let label = name.clone();
    #[cfg(test)]
    let (hold, free) = (TEST_HOLD.with_borrow(Clone::clone), crate::document::test_free_memory());
    crate::vector_import::spawn(move || {
        #[cfg(test)]
        let _held = hold.as_ref().map(|h| h.lock());
        #[cfg(test)]
        crate::document::set_test_free_memory(free);
        let _job = crate::diag::job(label);
        let _ = tx.send(work(&flag, &count));
        c.request_repaint();
    });
    let waited = match wait {
        Wait::Never => Ok(None),
        Wait::Moment => match moment() {
            Some(d) => rx.recv_timeout(d).map(Some),
            None => rx.recv().map(Some).map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        },
        Wait::Done => rx.recv().map(Some).map_err(|_| mpsc::RecvTimeoutError::Disconnected),
    };
    match waited {
        Ok(Some(t)) => Started::Done(Some(t)),
        Err(mpsc::RecvTimeoutError::Disconnected) => Started::Done(None),
        Ok(None) | Err(mpsc::RecvTimeoutError::Timeout) => Started::Running(Job {
            name,
            started: ctx.input(|i| i.time),
            cancel,
            progress: progress.then_some(done),
            rx,
        }),
    }
}

impl<T> Job<T> {
    /// Its result once done (`Some(None)`: it failed to run).
    pub(super) fn poll(&self) -> Option<Option<T>> {
        match self.rx.try_recv() {
            Ok(t) => Some(Some(t)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        }
    }

    /// Its progress and Cancel (Esc too), after a moment; true when
    /// cancelled.
    pub(super) fn show(&self, ctx: &egui::Context, id: &str) -> bool {
        let fraction = (self.progress.as_ref()).map(|p| p.load(Ordering::Relaxed) as f32 / 1000.0);
        filters_ui::cancellable_indicator(ctx, id, &self.name, self.started, fraction)
    }

    /// Tells the work to stop (it stops at its next check; what it gives
    /// is dropped).
    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// A vector file being read for its window.
pub(super) struct Reading<F> {
    pub(super) path: PathBuf,
    pub(super) memory: MemoryUse,
    pub(super) job: Job<Result<F, FileError>>,
}

/// A drawing being rendered as asked in its window (`asked`: what is
/// rendered again if the user opens it anyway).
pub(super) struct Rendering<A> {
    pub(super) path: PathBuf,
    pub(super) asked: A,
    pub(super) job: Job<Result<Option<Document>, FileError>>,
}

/// Reads the vector file at `path` with `read` on another thread, within
/// `memory` (what is free told here: the thread takes it).
pub(super) fn read<F: Send + 'static>(
    ctx: &egui::Context,
    path: &Path,
    memory: MemoryUse,
    read: impl FnOnce(&Path, &mut Budget) -> Result<F, FileError> + Send + 'static,
) -> Reading<F> {
    let mut budget = memory.budget();
    let file = path.to_path_buf();
    let work = move |_: &AtomicBool, _: &AtomicU32| read(&file, &mut budget);
    let job = match start(ctx, files::file_name(path), Wait::Never, false, work) {
        Started::Running(job) => job,
        Started::Done(_) => unreachable!("never waited for"),
    };
    Reading {
        path: path.to_path_buf(),
        memory,
        job,
    }
}

/// Renders the drawing of the file at `path` with `render` (given the
/// budget, the cancel flag and the progress) on another thread.
pub(super) fn render<A>(
    ctx: &egui::Context,
    path: PathBuf,
    asked: A,
    memory: MemoryUse,
    render: impl FnOnce(&mut Budget, &AtomicBool, &AtomicU32) -> Result<Option<Document>, FileError>
    + Send
    + 'static,
) -> Rendering<A> {
    let mut budget = memory.budget();
    let work = move |cancel: &AtomicBool, progress: &AtomicU32| render(&mut budget, cancel, progress);
    let job = match start(ctx, files::file_name(&path), Wait::Never, true, work) {
        Started::Running(job) => job,
        Started::Done(_) => unreachable!("never waited for"),
    };
    Rendering { path, asked, job }
}

impl AtelierApp {
    /// The file read in `slot` (shown meanwhile, cancellable): its path,
    /// its memory and what was read, once done.
    pub(super) fn poll_reading<F>(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        slot: fn(&mut Self) -> &mut Option<Reading<F>>,
    ) -> Option<(PathBuf, MemoryUse, Result<F, FileError>)> {
        let r = slot(self).as_ref()?;
        match r.job.poll() {
            Some(done) => {
                let r = slot(self).take()?;
                Some((r.path, r.memory, done.unwrap_or(Err(FileError::Damaged))))
            }
            None => {
                if r.job.show(ctx, id)
                    && let Some(r) = slot(self).take()
                {
                    r.job.cancel();
                    let name = r.job.name;
                    self.status.set(t!("files6-status-open-cancelled", name = name.as_str()));
                }
                None
            }
        }
    }

    /// The drawing rendered in `slot` (shown meanwhile with its progress,
    /// cancellable): what it was asked with and the document, once done.
    pub(super) fn poll_rendering<A>(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        slot: fn(&mut Self) -> &mut Option<Rendering<A>>,
    ) -> Option<(PathBuf, A, Result<Option<Document>, FileError>)> {
        let r = slot(self).as_ref()?;
        match r.job.poll() {
            Some(done) => {
                let r = slot(self).take()?;
                Some((r.path, r.asked, done.unwrap_or(Err(FileError::Damaged))))
            }
            None => {
                if r.job.show(ctx, id) {
                    self.cancel_rendering(slot);
                }
                None
            }
        }
    }

    /// Cancel of the rendering in `slot`: nothing opens.
    pub(super) fn cancel_rendering<A>(&mut self, slot: fn(&mut Self) -> &mut Option<Rendering<A>>) {
        let Some(r) = slot(self).take() else {
            return;
        };
        r.job.cancel();
        let name = r.job.name;
        self.status.set(t!("files6-status-open-cancelled", name = name.as_str()));
    }

    /// A drawing rendered: a new document; one that could not be read or
    /// rendered says why, and one past the free memory asks (`anyway`
    /// keeps what to render then, given what is free).
    pub(super) fn vector_opened(
        &mut self,
        path: PathBuf,
        result: Result<Option<Document>, FileError>,
        anyway: impl FnOnce(&mut Self, PathBuf, u64),
    ) {
        match result {
            Ok(Some(doc)) => {
                let shown = path.display().to_string();
                self.status.set(t!("status-opened", path = shown));
                if !self.automate.running() {
                    self.recent.add(&path);
                }
                self.add_tab(doc);
            }
            // Cancelled: said then.
            Ok(None) => {}
            Err(FileError::LowMemory(free)) => anyway(self, path, free),
            Err(e) => {
                let name = files::file_name(&path);
                self.report_error(tm!(
                    "status-open-failed",
                    path = name,
                    error = crate::i18n::Message::of(|| e.to_string())
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    type H = Harness<'static, AtelierApp>;

    fn app() -> H {
        i18n::set_lang(Lang::En);
        let mut h = Harness::builder().with_size([1400.0, 900.0]).build_eframe(|cc| {
            let mut app = AtelierApp::new(cc, None);
            let image = image::RgbaImage::from_pixel(200, 150, image::Rgba([90, 120, 200, 255]));
            app.doc = Some(Document::new(image, None));
            app.tool = Tool::Brush;
            app
        });
        h.run_steps(3);
        h
    }

    /// Jobs started by the app on this thread wait for the lock returned
    /// (and the app waits for none of them).
    fn held() -> Arc<std::sync::Mutex<()>> {
        TEST_MOMENT.set(Some(Duration::ZERO));
        let hold = Arc::new(std::sync::Mutex::new(()));
        TEST_HOLD.set(Some(Arc::clone(&hold)));
        hold
    }

    fn released() {
        TEST_MOMENT.set(None);
        TEST_HOLD.set(None);
    }

    fn png(name: &str) -> PathBuf {
        let path = crate::testing::test_dir(&format!("open-off-ui-{name}")).join(name);
        image::RgbaImage::from_pixel(30, 20, image::Rgba([255, 0, 0, 255])).save(&path).unwrap();
        path
    }

    /// Open (Ctrl+O, the file chosen in the dialog) reads on another
    /// thread: the window keeps drawing, shows the read with Cancel,
    /// which leaves everything as it was; read through, a new tab.
    #[test]
    fn open_reads_off_the_ui_thread() {
        let mut h = app();
        let path = png("slow.png");
        let hold = held();
        let guard = hold.lock().unwrap();
        file_dialog::answer(Some(path.clone()));
        h.key_press_modifiers(Modifiers::COMMAND, Key::O);
        // Frames go on: the indicator shows after its delay.
        for _ in 0..30 {
            h.step();
        }
        assert!(h.state().opening.is_some());
        assert!(h.query_by_label("slow.png…").is_some());
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(h.state().opening.is_none());
        assert_eq!(h.state().status, "\"slow.png\" was not opened.");
        assert_eq!(h.state().doc.as_ref().unwrap().layers.len(), 1);
        drop(guard);
        // Again, let through.
        file_dialog::answer(Some(path));
        h.key_press_modifiers(Modifiers::COMMAND, Key::O);
        for () in crate::testing::patience() {
            h.step();
            if h.state().opening.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        released();
        h.run_steps(2);
        assert!(h.state().opening.is_none());
        let doc = h.state().doc.as_ref().unwrap();
        assert_eq!((doc.width(), doc.height()), (30, 20));
        assert_eq!(file_dialog::asked(), ["file", "file"]);
    }

    /// Place Embedded (Ctrl+Shift+O) too: read on another thread, then
    /// placed and Free Transform shown; cancelled, nothing placed.
    #[test]
    fn place_reads_off_the_ui_thread() {
        let mut h = app();
        let path = png("placed.png");
        let hold = held();
        let guard = hold.lock().unwrap();
        file_dialog::answer(Some(path.clone()));
        h.key_press_modifiers(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::O);
        for _ in 0..30 {
            h.step();
        }
        assert!(h.state().smart.busy());
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(!h.state().smart.busy());
        assert_eq!(h.state().doc.as_ref().unwrap().layers.len(), 1);
        drop(guard);
        file_dialog::answer(Some(path));
        h.key_press_modifiers(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::O);
        for () in crate::testing::patience() {
            h.step();
            if !h.state().smart.busy() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        released();
        h.run_steps(2);
        let doc = h.state().doc.as_ref().unwrap();
        assert_eq!(doc.layers.len(), 2);
        assert!(doc.layers[1].smart.is_some());
        assert!(h.state().transform_pending());
    }

    /// Rasterize SVG's read of the file: shown with Cancel (Esc), which
    /// stops it, the window never opened.
    #[test]
    fn vector_reads_can_be_cancelled() {
        let mut h = app();
        let path = crate::testing::test_dir("open-off-ui-svg").join("slow.svg");
        std::fs::write(&path, crate::svg::tests::red_square()).unwrap();
        let hold = held();
        let guard = hold.lock().unwrap();
        h.state_mut().open_path(&path);
        for _ in 0..30 {
            h.step();
        }
        assert!(h.state().svg_import.loading.is_some());
        assert!(h.query_by_label("slow.svg…").is_some());
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(h.state().svg_import.loading.is_none());
        assert_eq!(h.state().status, "\"slow.svg\" was not opened.");
        drop(guard);
        released();
        h.run_steps(3);
        assert!(h.state().svg_import.window.is_none());
    }
}
