//! Work done aside from the frame: one shape for all of it (its name,
//! progress and Cancel shown after a moment, a panic caught and said as a
//! failure), and the pool of threads its parallel loops run on. That pool
//! is not the one the frame composites on: a long computation never makes
//! the frame wait for its tasks.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// The pool background work runs on (its parallel loops included): all
/// the cores but two, kept for the frame, at least two.
pub(super) fn pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        rayon::ThreadPoolBuilder::new()
            .num_threads(cores.saturating_sub(2).max(2))
            .thread_name(|i| format!("background-{i}"))
            .build()
            .expect("the background pool")
    })
}

#[cfg(test)]
thread_local! {
    /// Tests: tasks started on this thread wait for this lock first (held
    /// by the test, to see them going on).
    pub(super) static TEST_HOLD: std::cell::RefCell<Option<Arc<std::sync::Mutex<()>>>> =
        const { std::cell::RefCell::new(None) };
}

/// A task that ended without its result: it panicked, or its thread
/// could not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Failed;

/// Where a task runs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Runner {
    /// On the background pool (computations).
    Background,
    /// On a thread of its own with a large stack (files read: a crafted
    /// one nests deeply).
    BigStack,
}

/// Work going on aside: its result once done, its progress (thousandths)
/// and Cancel meanwhile.
pub(super) struct Task<T> {
    /// What it is about (a command, a file's name), as shown.
    pub(super) name: String,
    started: f64,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
    /// Its progress is told (else a spinner).
    told: bool,
    rx: mpsc::Receiver<Result<T, Failed>>,
}

impl<T: Send + 'static> Task<T> {
    /// Starts `work` (given the cancel flag and the progress) where `runner`
    /// says; `label` names it in the diagnostics.
    pub(super) fn start(
        ctx: &egui::Context,
        name: String,
        label: impl Into<std::borrow::Cow<'static, str>>,
        runner: Runner,
        told: bool,
        work: impl FnOnce(&AtomicBool, &AtomicU32) -> T + Send + 'static,
    ) -> Self {
        let (cancel, progress) = (Arc::default(), Arc::default());
        let (flag, count) = (Arc::clone(&cancel), Arc::clone(&progress));
        let work = move || work(&flag, &count);
        Self::start_with(ctx, name, label, runner, (cancel, told.then_some(progress)), work)
    }

    /// [`Self::start`] with the work's own cancel flag and progress (in
    /// thousandths; `None`: not told).
    pub(super) fn start_with(
        ctx: &egui::Context,
        name: String,
        label: impl Into<std::borrow::Cow<'static, str>>,
        runner: Runner,
        (cancel, progress): (Arc<AtomicBool>, Option<Arc<AtomicU32>>),
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let (flag, c, label) = (Arc::clone(&cancel), ctx.clone(), label.into());
        let group = crate::vector_import::group();
        #[cfg(test)]
        let hold = TEST_HOLD.with_borrow(Clone::clone);
        let run = move || {
            #[cfg(test)]
            let _held = hold.as_ref().map(|h| h.lock());
            let _job = crate::diag::job(label);
            // Files read and drawings rendered stop at the cancel too.
            let done = crate::vector_import::as_job(flag, group, || catch_unwind(AssertUnwindSafe(work)));
            let _ = tx.send(done.map_err(|_| Failed));
            c.request_repaint();
        };
        match runner {
            Runner::Background => pool().spawn(run),
            Runner::BigStack => crate::vector_import::spawn(run),
        }
        Self {
            name,
            started: ctx.input(|i| i.time),
            cancel,
            told: progress.is_some(),
            progress: progress.unwrap_or_default(),
            rx,
        }
    }
}

impl<T> Task<T> {
    /// Its result once done (`None`: still going on).
    pub(super) fn poll(&self) -> Option<Result<T, Failed>> {
        match self.rx.try_recv() {
            Ok(done) => Some(done),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Failed)),
        }
    }

    /// Its result, waited for at most `wait` (`None`: until done).
    pub(super) fn wait(&self, wait: Option<Duration>) -> Option<Result<T, Failed>> {
        let done = match wait {
            Some(d) => self.rx.recv_timeout(d).map_err(|e| e == mpsc::RecvTimeoutError::Disconnected),
            None => self.rx.recv().map_err(|_| true),
        };
        match done {
            Ok(done) => Some(done),
            Err(true) => Some(Err(Failed)),
            Err(false) => None,
        }
    }

    /// Its progress and Cancel (Esc too), after a moment; true when
    /// cancelled.
    pub(super) fn show(&self, ctx: &egui::Context, id: &str) -> bool {
        let fraction = self.told.then(|| self.fraction());
        filters_ui::cancellable_indicator(ctx, id, &self.name, self.started, fraction)
    }

    /// Done, from 0 to 1.
    pub(super) fn fraction(&self) -> f32 {
        self.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// Tells the work to stop (it stops at its next check; what it gives
    /// is dropped).
    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// A task cancelled whose thread may still be finishing its step (what
/// it gives is dropped): waited for before the next file is read.
pub(super) trait Stopping {
    /// Its thread is done.
    fn ended(&self) -> bool;
}

impl<T> Stopping for Task<T> {
    fn ended(&self) -> bool {
        // Received (dropped), or the sender gone: done either way.
        self.poll().is_some()
    }
}

/// Reads cancelled and still stopping.
#[derive(Default)]
pub(super) struct Stopped {
    tasks: Vec<(Box<dyn Stopping>, std::time::Instant)>,
}

impl Stopped {
    /// Longest a cancelled read is waited for: one that does not stop
    /// (a parser with no check within its step) holds the next no longer
    /// (what it took still counts against the next one's memory).
    const PATIENCE: Duration = Duration::from_secs(10);

    /// `task` cancelled, waited for until it ends.
    pub(super) fn push<T: 'static>(&mut self, task: Task<T>) {
        task.cancel();
        self.tasks.push((Box::new(task), std::time::Instant::now()));
    }

    /// One is still stopping (and still waited for).
    pub(super) fn going_on(&self) -> bool {
        self.tasks.iter().any(|(t, at)| !t.ended() && at.elapsed() < Self::PATIENCE)
    }

    /// Those done forgotten; `ctx` asked to look again when the longest
    /// wait ends (their threads ask when they end).
    pub(super) fn prune(&mut self, ctx: &egui::Context) {
        self.tasks.retain(|(t, at)| !t.ended() && at.elapsed() < Self::PATIENCE);
        if let Some(at) = self.tasks.iter().map(|(_, at)| *at).min() {
            ctx.request_repaint_after(Self::PATIENCE.saturating_sub(at.elapsed()));
        }
    }
}

impl AtelierApp {
    /// A task that failed: said, with nothing changed.
    pub(super) fn task_failed(&mut self, name: &str) {
        self.status_failed(tm!("jobs-status-failed", name = name));
    }

    /// A task on the file `name` (opening, placing, exporting it) that
    /// failed: said like the other file messages, with nothing changed.
    pub(super) fn file_task_failed(&mut self, name: &str) {
        self.status_failed(tm!("jobs-status-file-failed", name = name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;

    /// A computation running aside, however long its tasks, leaves the
    /// frame's pool free: the frame composites while every one of its
    /// tasks is held.
    #[test]
    fn background_work_leaves_the_frames_pool_free() {
        let ctx = egui::Context::default();
        let hold = Arc::new(std::sync::Mutex::new(()));
        let guard = hold.lock().unwrap();
        let theirs = Arc::clone(&hold);
        let task = Task::start(&ctx, "Long".into(), "Long", Runner::Background, false, move |_, _| {
            (0..256).into_par_iter().for_each(|_| drop(theirs.lock()));
            7
        });
        // The frame, on another thread to see it end (or not).
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            for _ in 0..5 {
                crate::compose::parallel(64, |_| std::hint::black_box(()));
            }
            let _ = tx.send(());
        });
        let composited = rx.recv_timeout(Duration::from_secs(30));
        drop(guard);
        assert!(composited.is_ok(), "the frame waited for the background tasks");
        assert_eq!(task.wait(None), Some(Ok(7)));
    }

    /// A panic is a failure (said), never a silent end.
    #[test]
    fn a_panic_is_a_failure() {
        let ctx = egui::Context::default();
        let task: Task<()> =
            Task::start(&ctx, "Boom".into(), "Boom", Runner::Background, false, |_, _| panic!("boom"));
        assert_eq!(task.wait(None), Some(Err(Failed)));
        let task: Task<()> =
            Task::start(&ctx, "Boom".into(), "Boom", Runner::BigStack, false, |_, _| panic!("boom"));
        assert_eq!(task.wait(None), Some(Err(Failed)));
    }

    /// The cancel reaches the work, and what it reads: a budget taken
    /// after it is refused.
    #[test]
    fn the_cancel_reaches_reads() {
        let ctx = egui::Context::default();
        let hold = Arc::new(std::sync::Mutex::new(()));
        let guard = hold.lock().unwrap();
        let theirs = Arc::clone(&hold);
        let task = Task::start(&ctx, "Read".into(), "Read", Runner::BigStack, false, move |c, _| {
            drop(theirs.lock());
            (c.load(Ordering::Relaxed), crate::document::Budget::new().take(1, 1, 4).is_err())
        });
        task.cancel();
        drop(guard);
        assert_eq!(task.wait(None), Some(Ok((true, true))));
    }
}
