//! What reading files in the app shares. The work runs on a thread with a
//! large stack (a crafted vector file nests deeply), waited for a moment
//! (a quick file opens as it did), else shown with its progress and
//! Cancel while the window stays responsive. And the two windows opening
//! vector files (Import PDF, Rasterize SVG) share their file read, their
//! drawing rendered as asked, and what a failure says.

use std::sync::atomic::{AtomicBool, AtomicU32};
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

/// Tests: jobs started on this thread wait for this lock first.
#[cfg(test)]
pub(super) use super::jobs::TEST_HOLD;

/// How long a job is waited for (`None`: until done).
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
    /// Not at all, the UI thread never waits (tests: as [`Wait::Moment`],
    /// their moment).
    Aside,
    /// Until done (Batch).
    Done,
}

/// Work going on on another thread.
pub(super) type Job<T> = jobs::Task<T>;

/// A job started: done already (`Err` if it failed to run), or going on.
pub(super) enum Started<T> {
    Done(Result<T, jobs::Failed>),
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
    #[cfg(test)]
    let free = crate::document::test_free_memory();
    let label = name.clone();
    let work = move |cancel: &AtomicBool, done: &AtomicU32| {
        #[cfg(test)]
        crate::document::set_test_free_memory(free);
        work(cancel, done)
    };
    let job = jobs::Task::start(ctx, name, label, jobs::Runner::BigStack, progress, work);
    let waited = match wait {
        Wait::Never => None,
        Wait::Moment => job.wait(moment()),
        #[cfg(test)]
        Wait::Aside => job.wait(moment()),
        #[cfg(not(test))]
        Wait::Aside => None,
        Wait::Done => job.wait(None),
    };
    match waited {
        Some(done) => Started::Done(done),
        None => Started::Running(job),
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
    let file = path.to_path_buf();
    // Taken there: what other reads going on took counts.
    let work = move |_: &AtomicBool, _: &AtomicU32| read(&file, &mut memory.budget());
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
    let work = move |cancel: &AtomicBool, progress: &AtomicU32| {
        render(&mut memory.budget(), cancel, progress)
    };
    let job = match start(ctx, files::file_name(&path), Wait::Never, true, work) {
        Started::Running(job) => job,
        Started::Done(_) => unreachable!("never waited for"),
    };
    Rendering { path, asked, job }
}

impl AtelierApp {
    /// The file read in `slot` (shown meanwhile, cancellable): its path,
    /// its memory and what was read, once done.
    pub(super) fn poll_reading<F: 'static>(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        slot: fn(&mut Self) -> &mut Option<Reading<F>>,
    ) -> Option<(PathBuf, MemoryUse, Result<F, FileError>)> {
        let r = slot(self).as_ref()?;
        match r.job.poll() {
            Some(Ok(done)) => {
                let r = slot(self).take()?;
                Some((r.path, r.memory, done))
            }
            Some(Err(jobs::Failed)) => {
                let r = slot(self).take()?;
                self.file_task_failed(&r.job.name);
                None
            }
            None => {
                if r.job.show(ctx, id)
                    && let Some(r) = slot(self).take()
                {
                    let name = r.job.name.clone();
                    self.reads_stopping.push(r.job);
                    self.status.set(t!("files6-status-open-cancelled", name = name));
                }
                None
            }
        }
    }

    /// The drawing rendered in `slot` (shown meanwhile with its progress,
    /// cancellable): what it was asked with and the document, once done.
    pub(super) fn poll_rendering<A: 'static>(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        slot: fn(&mut Self) -> &mut Option<Rendering<A>>,
    ) -> Option<(PathBuf, A, Result<Option<Document>, FileError>)> {
        let r = slot(self).as_ref()?;
        match r.job.poll() {
            Some(Ok(done)) => {
                let r = slot(self).take()?;
                Some((r.path, r.asked, done))
            }
            Some(Err(jobs::Failed)) => {
                let r = slot(self).take()?;
                self.file_task_failed(&r.job.name);
                None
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
    pub(super) fn cancel_rendering<A: 'static>(&mut self, slot: fn(&mut Self) -> &mut Option<Rendering<A>>) {
        let Some(r) = slot(self).take() else {
            return;
        };
        let name = r.job.name.clone();
        self.reads_stopping.push(r.job);
        self.status.set(t!("files6-status-open-cancelled", name = name));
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
        // Again, let through (once the cancelled read has stopped).
        file_dialog::answer(Some(path));
        h.key_press_modifiers(Modifiers::COMMAND, Key::O);
        for () in crate::testing::patience() {
            h.step();
            let s = h.state();
            if s.opening.is_none() && !s.read_going_on() && s.reads_queued.is_empty() {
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
            let s = h.state();
            if !s.smart.busy() && !s.read_going_on() && s.reads_queued.is_empty() {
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

    /// A read cancelled while its thread still works (held here): the
    /// next file waits for it to stop rather than reading beside it, then
    /// opens.
    #[test]
    fn the_next_read_waits_for_a_cancelled_one() {
        let mut h = app();
        let (a, b) = (png("stopping-a.png"), png("stopping-b.png"));
        let tabs = h.state().tab_count();
        let hold = held();
        let guard = hold.lock().unwrap();
        h.state_mut().open_path(&a);
        assert!(h.state().opening.is_some());
        for _ in 0..30 {
            h.step();
        }
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(h.state().opening.is_none());
        h.state_mut().open_path(&b);
        h.run_steps(5);
        // Queued: the cancelled read's thread is still in its step.
        assert!(h.state().opening.is_none());
        assert_eq!(h.state().reads_queued.len(), 1);
        drop(guard);
        released();
        for () in crate::testing::patience() {
            h.step();
            if h.state().tab_count() == tabs + 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(h.state().reads_queued.is_empty());
        assert!(h.state().tab_of(&b).is_some());
        assert!(h.state().tab_of(&a).is_none());
    }

    /// Cancel reaches the read: what it takes is refused from then on
    /// (it stops, not only its result dropped).
    #[test]
    fn a_cancelled_read_stops() {
        let h = app();
        let path = png("cancelled.png");
        let hold = held();
        let guard = hold.lock().unwrap();
        let work = move |_: &AtomicBool, _: &AtomicU32| {
            Document::open_within(&path, crate::document::MemoryUse::Free).map(|o| o.doc.width())
        };
        let Started::Running(job) = start(&h.ctx, "cancelled.png".into(), Wait::Never, false, work) else {
            panic!("never waited for");
        };
        job.cancel();
        drop(guard);
        released();
        let read = job.wait(None).unwrap().unwrap();
        assert!(
            matches!(&read, Err(FileError::Io(e)) if e.kind() == std::io::ErrorKind::Interrupted),
            "{read:?}"
        );
    }

    /// What a read going on took counts against the budget of another
    /// started meanwhile (a cancelled one still finishing too).
    #[test]
    fn reads_share_the_free_memory() {
        crate::document::set_test_free_memory(Some(10 << 30));
        let alone = Budget::new().left();
        let (took, done) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let (took_tx, took_rx) = took;
        let (done_tx, done_rx) = done;
        let group = crate::vector_import::group();
        let reader = std::thread::spawn(move || {
            crate::document::set_test_free_memory(Some(10 << 30));
            crate::vector_import::as_job(Arc::default(), group, || {
                let mut budget = Budget::new();
                budget.take_bytes(1 << 30).unwrap();
                took_tx.send(()).unwrap();
                done_rx.recv().unwrap();
            });
        });
        took_rx.recv().unwrap();
        assert_eq!(Budget::new().left(), alone - (1 << 30));
        done_tx.send(()).unwrap();
        reader.join().unwrap();
        assert_eq!(Budget::new().left(), alone);
        crate::document::set_test_free_memory(None);
    }

    fn big_svg(name: &str) -> PathBuf {
        let path = crate::testing::test_dir(&format!("place-off-ui-{name}")).join(name);
        let body = r##"<rect x="10" y="10" width="700" height="500" fill="#0a0"/>"##;
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600" viewBox="0 0 800 600">{body}</svg>"#
        );
        std::fs::write(&path, svg).unwrap();
        path
    }

    /// A placed SVG larger than the canvas (drawn again at the size it
    /// shows) is drawn on the read's thread, never on the UI thread; its
    /// Free Transform applied draws it aside too.
    #[test]
    fn placed_drawings_render_off_the_ui_thread() {
        let mut h = app();
        let path = big_svg("big.svg");
        let drawn = crate::document::VECTOR_DRAWS.get();
        h.state_mut().place_path(&path, false);
        h.run_steps(2);
        let doc = h.state().doc.as_ref().unwrap();
        assert_eq!(doc.layers.len(), 2);
        assert!(doc.layers[1].size().0 > 0, "rendered");
        assert_eq!(crate::document::VECTOR_DRAWS.get(), drawn, "drawn on the UI thread");
        assert!(h.state().transform_pending());
        // Its transform's rendering: the kind computed aside.
        let job = doc.smart_job(1).unwrap();
        assert!(job.has_filters());
    }

    /// Several files dropped or opened at once, each slow: all open, all
    /// place (in turn), none dropped.
    #[test]
    fn several_slow_files_all_open_and_place() {
        let mut h = app();
        let (a, b, c) = (png("qa-a.png"), png("qa-b.png"), png("qa-c.png"));
        let hold = held();
        let guard = hold.lock().unwrap();
        let tabs = h.state().tab_count();
        h.state_mut().open_path(&a);
        h.state_mut().open_path(&b);
        drop(guard);
        let settled = |h: &mut H| {
            for () in crate::testing::patience() {
                h.step();
                let s = h.state();
                if !s.read_going_on() && s.reads_queued.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            h.run_steps(3);
        };
        settled(&mut h);
        assert_eq!(h.state().tab_count(), tabs + 2);
        let guard = hold.lock().unwrap();
        let layers = h.state().doc.as_ref().unwrap().layers.len();
        h.state_mut().place_path(&b, false);
        h.state_mut().place_path(&c, false);
        drop(guard);
        settled(&mut h);
        released();
        assert_eq!(h.state().doc.as_ref().unwrap().layers.len(), layers + 2);
    }
}
