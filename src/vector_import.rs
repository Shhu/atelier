//! What reading and rendering vector files (PDF, SVG) share. Their
//! parsers and renderers recurse as deeply as a file nests: they run on
//! threads with a large stack, a panic on a crafted file caught. A
//! drawing is rendered in tiles on a small pool of its own, only as many
//! tiles at once as the memory allows (each tile's cost estimated by the
//! format), put together as they come, cancellable between tiles.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use image::RgbaImage;

/// Stack of the threads parsing and rendering vector files (reserved,
/// not committed: only what a file's nesting uses is).
pub const STACK: usize = 64 << 20;

/// Most threads rendering tiles.
const MAX_THREADS: usize = 8;

thread_local! {
    /// This thread has a [`STACK`]-sized stack.
    static BIG: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f`, a panic of a parser or a renderer on a crafted file giving
/// `None` (also a [`too_complex`] stop).
pub fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

/// What stops a parser or a renderer midway (see [`too_complex`]).
struct Stop;

/// Stops the parser or renderer this is called from (through its
/// callbacks): unwinds to [`guarded`] without being reported as a panic.
pub fn too_complex() -> ! {
    std::panic::resume_unwind(Box::new(Stop))
}

/// Runs `f` (guarded) on a thread with a [`STACK`]-sized stack, waiting
/// for it: here if this thread is one. `None` if it panicked or no thread
/// could be started.
pub fn big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> Option<T> {
    if BIG.get() {
        return guarded(f);
    }
    std::thread::scope(|s| {
        let thread = std::thread::Builder::new()
            .name("vector-file".into())
            .stack_size(STACK)
            .spawn_scoped(s, || {
                BIG.set(true);
                guarded(f)
            })
            .ok()?;
        thread.join().ok().flatten()
    })
}

/// Starts `f` on a thread of its own with a [`STACK`]-sized stack (a file
/// read or rendered off the UI thread). Dropped unrun if no thread can be
/// started: whoever waits for it sees it gone.
pub fn spawn(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("vector-file".into())
        .stack_size(STACK)
        .spawn(move || {
            BIG.set(true);
            f();
        });
}

/// A job reading or rendering a file off the UI thread: its cancel, and
/// the bytes its budgets took.
struct JobState {
    cancel: Arc<AtomicBool>,
    taken: AtomicU64,
    /// Who started it (see [`group`]).
    group: u64,
}

/// The jobs going on (a cancelled one may still be finishing its step).
static JOBS: Mutex<Vec<Weak<JobState>>> = Mutex::new(Vec::new());

thread_local! {
    /// The job this thread runs.
    static JOB: RefCell<Option<Arc<JobState>>> = const { RefCell::new(None) };
}

/// Runs `f` as a job `cancel` stops: the budgets it takes are refused
/// once it is set, the drawings it renders stop between tiles, and what
/// it takes counts against the others' budgets while it runs.
/// `group`: [`group`] where it was started.
pub fn as_job<T>(cancel: Arc<AtomicBool>, group: u64, f: impl FnOnce() -> T) -> T {
    let state = Arc::new(JobState {
        cancel,
        taken: AtomicU64::new(0),
        group,
    });
    if let Ok(mut jobs) = JOBS.lock() {
        jobs.retain(|j| j.strong_count() > 0);
        jobs.push(Arc::downgrade(&state));
    }
    let outer = JOB.replace(Some(state));
    let out = f();
    JOB.set(outer);
    out
}

/// The cancel of the job this thread runs.
pub fn job_cancel() -> Option<Arc<AtomicBool>> {
    JOB.with_borrow(|j| j.as_ref().map(|j| Arc::clone(&j.cancel)))
}

/// The job this thread runs is cancelled.
pub fn job_cancelled() -> bool {
    JOB.with_borrow(|j| j.as_ref().is_some_and(|j| j.cancel.load(Ordering::Relaxed)))
}

/// `bytes` taken by the job this thread runs.
pub fn job_took(bytes: u64) {
    JOB.with_borrow(|j| {
        if let Some(j) = j {
            j.taken.fetch_add(bytes, Ordering::Relaxed);
        }
    });
}

/// Whose jobs share their memory: the application's (tests: each test's
/// own, run side by side).
pub fn group() -> u64 {
    #[cfg(test)]
    {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::thread::current().id().hash(&mut h);
        h.finish()
    }
    #[cfg(not(test))]
    0
}

/// What the other jobs going on took (out of the same free memory).
pub fn taken_by_others() -> u64 {
    let (mine, group) = JOB.with_borrow(|j| match j {
        Some(j) => (Some(Arc::as_ptr(j)), j.group),
        None => (None, group()),
    });
    let Ok(jobs) = JOBS.lock() else { return 0 };
    jobs.iter()
        .filter_map(Weak::upgrade)
        .filter(|j| Some(Arc::as_ptr(j)) != mine && j.group == group)
        .map(|j| j.taken.load(Ordering::Relaxed))
        .sum()
}

/// Threads rendering tiles: the cores, at most [`MAX_THREADS`].
pub fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, MAX_THREADS)
}

/// The pool tiles are rendered on (its threads with large stacks).
fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads())
            .stack_size(STACK)
            .thread_name(|i| format!("vector-tile-{i}"))
            .start_handler(|_| BIG.set(true))
            .build()
            .ok()
    })
    .as_ref()
}

/// `ppi`, or less if a drawing of `size` points would be wider or taller
/// than a document may be at it (opened or placed without asking: a
/// large page then comes at the most it can).
pub fn fitting_ppi(ppi: f64, (w, h): (f64, f64)) -> f64 {
    let most = f64::from(crate::document::MAX_DIMENSION) * crate::pdf::POINTS / w.max(h);
    if most.is_finite() && most > 0.0 { ppi.min(most) } else { ppi }
}

/// Why a rendering gave no image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Halt {
    Cancelled,
    /// The renderer failed (a damaged file).
    Failed,
    /// Even one tile at a time would need more memory than is free.
    Memory,
    /// More work than any file needs (see [`too_complex`]).
    TooComplex,
}

impl Halt {
    /// The error a document opened or placed gives.
    pub fn file_error(self) -> crate::document::FileError {
        use crate::document::FileError;
        match self {
            // What is free, as the budget tells it.
            Halt::Memory => FileError::LowMemory(crate::document::free_memory() / 3 * 5),
            Halt::TooComplex => FileError::TooComplex,
            Halt::Cancelled | Halt::Failed => FileError::Damaged,
        }
    }
}

/// How a drawing is cut: tiles of `w` × `h` pixels (at most), `at_once`
/// rendered together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tiling {
    pub w: u32,
    pub h: u32,
    pub at_once: usize,
}

impl Tiling {
    /// The largest tiles of `sizes` (`w`, `h`, largest first) whose cost
    /// (`cost(w, h)`, in bytes, for one tile being rendered) fits in
    /// `room` bytes, as many at once as fit; [`Halt::Memory`] if none
    /// does.
    pub fn fitting(
        sizes: &[(u32, u32)],
        room: u64,
        cost: impl Fn(u32, u32) -> u64,
    ) -> Result<Self, Halt> {
        sizes
            .iter()
            .find_map(|&(w, h)| {
                let one = cost(w, h).max(1);
                let at_once = (room / one).min(threads() as u64) as usize;
                (at_once >= 1).then_some(Self { w, h, at_once })
            })
            .ok_or(Halt::Memory)
    }

    /// The tiles of a `w` × `h` drawing: x, y, width, height.
    pub fn tiles(&self, (w, h): (u32, u32)) -> Vec<(u32, u32, u32, u32)> {
        let (tw, th) = (self.w.max(1), self.h.max(1));
        (0..h.div_ceil(th))
            .flat_map(|j| {
                (0..w.div_ceil(tw)).map(move |i| {
                    let (x, y) = (i * tw, j * th);
                    (x, y, tw.min(w - x), th.min(h - y))
                })
            })
            .collect()
    }
}

/// Memory a rendering may use for its tiles, beside the image it makes:
/// a share of what is free now (told on the calling thread).
pub fn room() -> u64 {
    crate::document::free_memory()
}

/// A `w` × `h` drawing rendered tile by tile as `tiling` says (`tile(x,
/// y, w, h)` renders one), on the vector pool; `progress` in thousandths
/// as tiles are done; stopped between tiles once `cancel` is set.
pub fn render_tiles(
    (w, h): (u32, u32),
    tiling: Tiling,
    cancel: Option<&AtomicBool>,
    progress: Option<&AtomicU32>,
    tile: impl Fn(u32, u32, u32, u32) -> Option<RgbaImage> + Sync,
) -> Result<RgbaImage, Halt> {
    if w == 0 || h == 0 {
        return Err(Halt::Failed);
    }
    let tiles = tiling.tiles((w, h));
    // The job's cancel too (a file read and rendered for Open or Place).
    let job = job_cancel();
    let stopped = || {
        cancel.is_some_and(|c| c.load(Ordering::Relaxed))
            || job.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
    };
    if let [(x, y, tw, th)] = tiles[..] {
        let image = big_stack(|| tile(x, y, tw, th)).flatten();
        return match (stopped(), image) {
            (true, _) => Err(Halt::Cancelled),
            (false, Some(image)) => {
                if let Some(p) = progress {
                    p.store(1000, Ordering::Relaxed);
                }
                Ok(image)
            }
            (false, None) => Err(Halt::Failed),
        };
    }
    let out = Mutex::new(RgbaImage::new(w, h));
    let next = AtomicUsize::new(0);
    let done = AtomicU32::new(0);
    let failed = AtomicBool::new(false);
    let total = tiles.len() as u32;
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(&(x, y, tw, th)) = tiles.get(i) else {
                break;
            };
            if stopped() || failed.load(Ordering::Relaxed) {
                break;
            }
            let Some(image) = guarded(|| tile(x, y, tw, th)).flatten() else {
                failed.store(true, Ordering::Relaxed);
                break;
            };
            if let Ok(mut out) = out.lock() {
                image::imageops::replace(&mut *out, &image, i64::from(x), i64::from(y));
            }
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(p) = progress {
                p.store(n * 1000 / total, Ordering::Relaxed);
            }
        }
    };
    let workers = tiling.at_once.clamp(1, tiles.len());
    match pool() {
        Some(pool) => pool.scope(|s| {
            for _ in 0..workers {
                s.spawn(|_| work());
            }
        }),
        None => {
            big_stack(work);
        }
    }
    if stopped() {
        return Err(Halt::Cancelled);
    }
    if failed.load(Ordering::Relaxed) || done.load(Ordering::Relaxed) != total {
        return Err(Halt::Failed);
    }
    out.into_inner().map_err(|_| Halt::Failed)
}

/// Tests: `f` on threads with the stacks the app's own have (the UI
/// thread's 1 MB on Windows and 8 MB on Linux, a spawned thread's 2 MB).
#[cfg(test)]
pub fn on_app_stacks(f: impl Fn() + Sync) {
    std::thread::scope(|s| {
        for stack in [1 << 20, 2 << 20, 8 << 20] {
            let thread = std::thread::Builder::new().stack_size(stack);
            let run = thread.spawn_scoped(s, &f).unwrap().join();
            if let Err(e) = run {
                std::panic::resume_unwind(e);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parsers' recursion has the room a deeply nested file needs,
    /// on any thread (the UI thread's stack is 1 MB on Windows).
    #[test]
    fn big_stacks_hold_deep_recursion() {
        fn deep(n: u32) -> u32 {
            let pad = std::hint::black_box([0u8; 1024]);
            if n == 0 { u32::from(pad[0]) } else { deep(n - 1) + 1 }
        }
        // 20 000 levels of 1 KB: 20 MB, past any default stack.
        let small = std::thread::Builder::new().stack_size(1 << 20);
        let r = small.spawn(|| big_stack(|| deep(20_000))).unwrap().join().unwrap();
        assert_eq!(r, Some(20_000));
        // A stop unwinds quietly to the guard.
        assert_eq!(big_stack(|| too_complex()), None::<()>);
    }

    /// Tiles at most as many at once as the room allows, the largest
    /// that fit; none fitting is said.
    #[test]
    fn tilings_fit_the_room() {
        let sizes = [(2048, 2048), (1024, 1024), (512, 512)];
        let cost = |w: u32, h: u32| u64::from(w) * u64::from(h) * 8;
        let t = Tiling::fitting(&sizes, 100 << 20, cost).unwrap();
        assert_eq!((t.w, t.at_once), (2048, 3.min(threads())));
        let t = Tiling::fitting(&sizes, 20 << 20, cost).unwrap();
        assert_eq!((t.w, t.at_once), (1024, 2.min(threads())));
        assert_eq!(Tiling::fitting(&sizes, 1 << 20, cost), Err(Halt::Memory));
        let t = Tiling { w: 100, h: 30, at_once: 1 };
        assert_eq!(t.tiles((250, 30)), [(0, 0, 100, 30), (100, 0, 100, 30), (200, 0, 50, 30)]);
    }

    /// Put together as they come, progress tile by tile, a cancel
    /// between tiles, a failed tile failing the whole.
    #[test]
    fn tiles_put_together() {
        let tiling = Tiling { w: 10, h: 10, at_once: 2 };
        let progress = AtomicU32::new(0);
        let image = render_tiles((25, 12), tiling, None, Some(&progress), |x, y, w, h| {
            Some(RgbaImage::from_pixel(w, h, image::Rgba([x as u8, y as u8, 0, 255])))
        })
        .unwrap();
        assert_eq!(progress.load(Ordering::Relaxed), 1000);
        assert_eq!(image.get_pixel(24, 11).0, [20, 10, 0, 255]);
        assert_eq!(image.get_pixel(9, 9).0, [0, 0, 0, 255]);
        let cancel = AtomicBool::new(false);
        let r = render_tiles((25, 12), tiling, Some(&cancel), None, |_, _, w, h| {
            cancel.store(true, Ordering::Relaxed);
            Some(RgbaImage::new(w, h))
        });
        assert_eq!(r.err(), Some(Halt::Cancelled));
        let r = render_tiles((25, 12), tiling, None, None, |x, _, w, h| {
            (x == 0).then(|| RgbaImage::new(w, h))
        });
        assert_eq!(r.err(), Some(Halt::Failed));
    }
}
