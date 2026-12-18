//! Layers decoded side by side as far as memory allows, not as many as
//! there are cores: each decode reserves the most it can hold before it
//! starts (waiting while the others hold too much), and gives back what it
//! didn't keep once done. What all of them kept is then taken from the
//! reading's budget.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use super::{Budget, FileError};

/// Most memory the decodes going on hold at once beyond what they keep:
/// an eighth of what the reading may take, within these (one larger
/// than this still runs, alone).
const AT_ONCE: std::ops::RangeInclusive<u64> = (1 << 30)..=(4 << 30);

pub(crate) struct Decoding {
    state: Mutex<State>,
    freed: Condvar,
    /// See [`AT_ONCE`].
    at_once: u64,
    cancel: Option<Arc<AtomicBool>>,
    /// What the budget says when it can't give.
    refusal: fn(u64) -> FileError,
    memory: u64,
}

struct State {
    /// What the budget still had, less what is reserved and kept.
    left: u64,
    /// Reserved by the decodes going on.
    held: u64,
    going: usize,
    /// Kept by the decodes done.
    kept: u64,
}

impl Decoding {
    /// Decodes within what `budget` has left, holding [`AT_ONCE`] at most
    /// at once; stopped by the cancel of the job reading the file.
    pub(crate) fn new(budget: &Budget) -> Self {
        Self::with(budget, (budget.left() / 8).clamp(*AT_ONCE.start(), *AT_ONCE.end()))
    }

    pub(crate) fn with(budget: &Budget, at_once: u64) -> Self {
        let (refusal, memory) = budget.refusal();
        Self {
            state: Mutex::new(State {
                left: budget.left(),
                held: 0,
                going: 0,
                kept: 0,
            }),
            freed: Condvar::new(),
            at_once,
            cancel: crate::vector_import::job_cancel(),
            refusal,
            memory,
        }
    }

    /// See [`AT_ONCE`].
    pub(crate) fn at_once(&self) -> u64 {
        self.at_once
    }

    /// The job reading the file is cancelled.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// A decode holding `most` bytes at most, once the others leave room
    /// for it; refused when it can't fit even alone, or once cancelled.
    pub(crate) fn start(&self, most: u64) -> Result<Held<'_>, FileError> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if self.cancelled() {
                return Err(FileError::Io(std::io::ErrorKind::Interrupted.into()));
            }
            if s.going == 0 && most > s.left {
                return Err((self.refusal)(self.memory));
            }
            if most <= s.left && (s.going == 0 || s.held.saturating_add(most) <= self.at_once) {
                s.left -= most;
                s.held += most;
                s.going += 1;
                return Ok(Held {
                    decoding: self,
                    most,
                    kept: 0,
                });
            }
            // Woken when one ends (and now and then, to see a cancel).
            s = self
                .freed
                .wait_timeout(s, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// What the decodes kept, taken from `budget` (it fits: they took it
    /// out of what it had left).
    pub(crate) fn finish(self, budget: &mut Budget) -> Result<(), FileError> {
        let kept = self.state.into_inner().unwrap_or_else(|e| e.into_inner()).kept;
        budget.take_bytes(kept)
    }

    /// Kept so far by the decodes done (tests).
    #[cfg(test)]
    pub(crate) fn kept(&self) -> u64 {
        self.state.lock().unwrap().kept
    }
}

/// A decode going on (see [`Decoding::start`]).
pub(crate) struct Held<'a> {
    decoding: &'a Decoding,
    most: u64,
    kept: u64,
}

impl Held<'_> {
    /// It keeps `bytes` (at most what it holds) once done.
    pub(crate) fn keep(&mut self, bytes: u64) {
        self.kept = bytes.min(self.most);
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let d = self.decoding;
        let mut s = d.state.lock().unwrap_or_else(|e| e.into_inner());
        s.left += self.most - self.kept;
        s.held -= self.most;
        s.going -= 1;
        s.kept += self.kept;
        drop(s);
        d.freed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Decodes run side by side only as far as they fit together; one
    /// that can't fit even alone is refused; what they keep is taken.
    #[test]
    fn decodes_run_side_by_side_within_memory() {
        let mut budget = Budget::of(1000);
        let decoding = Decoding::with(&budget, 300);
        let (going, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let mut held = decoding.start(100).unwrap();
                    let now = going.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    going.fetch_sub(1, Ordering::SeqCst);
                    held.keep(10);
                });
            }
        });
        assert!(most.load(Ordering::SeqCst) <= 3);
        assert_eq!(decoding.kept(), 80);
        assert!(matches!(decoding.start(921), Err(FileError::OutOfMemory(1000))));
        decoding.finish(&mut budget).unwrap();
        assert_eq!(budget.left(), 920);
    }
}
