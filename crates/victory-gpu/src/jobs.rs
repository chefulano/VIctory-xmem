//! Threads kept for work that comes as a count of jobs: a caller hands a
//! pool `count` and a function, works on the jobs itself beside the pool's
//! threads, and has every number below `count` called once when it returns
//! ([`Pool::each`]).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

/// Threads kept, and the work they are at.
struct Pool {
    state: Mutex<State>,
    more: Condvar,
    idle: Condvar,
    /// One batch at a time.
    turn: Mutex<()>,
    /// Lock-free work index pulled by the caller and woken helpers.
    next: AtomicUsize,
    /// Lock-free mirror of `state.running` for short bounded spins in `each`.
    active: AtomicUsize,
    /// Set if the caller or any helper panics so remaining work stops promptly.
    stop: AtomicBool,
    threads: usize,
}

struct State {
    /// What to do with each number below `count`.
    work: Option<Work>,
    generation: u64,
    count: usize,
    /// Helpers inside the current batch.
    running: usize,
    panicked: bool,
}

#[derive(Clone, Copy)]
struct Work(*const (dyn Fn(usize) + Sync));

// SAFETY: the closure may be called from any thread (`Sync`), and
// `Pool::each` keeps it alive until no helper is inside a call.
unsafe impl Send for Work {}

impl Pool {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn new(name: &'static str, threads: usize) -> &'static Pool {
        let pool: &'static Pool = Box::leak(Box::new(Pool {
            state: Mutex::new(State {
                work: None,
                generation: 0,
                count: 0,
                running: 0,
                panicked: false,
            }),
            more: Condvar::new(),
            idle: Condvar::new(),
            turn: Mutex::new(()),
            next: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            threads,
        }));
        for i in 1..threads {
            // (A helper that is not there is only missed.)
            let _ = std::thread::Builder::new()
                .name(format!("{name}-{i}"))
                // (Title write faults' exception frames land here too.)
                .stack_size(16 << 20)
                .spawn(move || pool.help());
        }
        pool
    }

    fn help(&self) {
        let mut seen = 0u64;
        let mut state = self.state();
        loop {
            while state.generation == seen || state.work.is_none() {
                state = self.more.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            seen = state.generation;
            let Some(work) = state.work else {
                continue;
            };
            let count = state.count;
            let first = self.next.fetch_add(1, Ordering::Relaxed);
            if first >= count || self.stop.load(Ordering::Relaxed) {
                continue;
            }
            state.running += 1;
            self.active.fetch_add(1, Ordering::Relaxed);
            drop(state);
            let mut panicked = false;
            let mut i = first;
            while i < count && !self.stop.load(Ordering::Relaxed) {
                let working = crate::timeline::span("a landing's job");
                // SAFETY: counted in `running`, so `each` has not returned.
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                    (*work.0)(i)
                }));
                working.end();
                if ran.is_err() {
                    self.stop.store(true, Ordering::Relaxed);
                    panicked = true;
                    break;
                }
                i = self.next.fetch_add(1, Ordering::Relaxed);
            }
            state = self.state();
            state.running -= 1;
            self.active.fetch_sub(1, Ordering::Release);
            state.panicked |= panicked;
            if state.running == 0 {
                self.idle.notify_all();
            }
        }
    }

    /// Calls `f` with every number below `count`, on the pool's threads and
    /// this one, and returns when every call has.
    fn each(&self, count: usize, f: &(dyn Fn(usize) + Sync)) {
        if count < 2 || self.threads < 2 {
            (0..count).for_each(f);
            return;
        }
        let _spread = crate::timeline::span("landing: spread over threads");
        let _turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the lifetime is left out only until this call returns, and
        // it does not before no helper is inside `f` and none can enter.
        let work = Work(unsafe {
            std::mem::transmute::<
                *const (dyn Fn(usize) + Sync + '_),
                *const (dyn Fn(usize) + Sync + 'static),
            >(f)
        });
        self.next.store(0, Ordering::Relaxed);
        self.stop.store(false, Ordering::Relaxed);
        let mut state = self.state();
        state.work = Some(work);
        state.count = count;
        state.panicked = false;
        state.generation = state.generation.wrapping_add(1);
        drop(state);
        if count >= self.threads {
            self.more.notify_all();
        } else {
            (1..count).for_each(|_| self.more.notify_one());
        }
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            while !self.stop.load(Ordering::Relaxed) {
                let i = self.next.fetch_add(1, Ordering::Relaxed);
                if i >= count {
                    break;
                }
                f(i);
            }
        }));
        if ran.is_err() {
            self.stop.store(true, Ordering::Relaxed);
        }
        let mut state = self.state();
        // (After a panic here: nothing more is begun.)
        state.work = None;
        if state.running > 0 {
            drop(state);
            let spin = crate::clock::Instant::now();
            while self.active.load(Ordering::Acquire) > 0
                && spin.elapsed() < std::time::Duration::from_micros(100)
            {
                std::hint::spin_loop();
            }
            state = self.state();
            while state.running > 0 {
                state = self.idle.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        }
        let panicked = state.panicked;
        drop(state);
        if let Err(panic) = ran {
            std::panic::resume_unwind(panic);
        }
        assert!(!panicked, "a job of landing panicked");
    }
}

/// [`Pool::each`] on threads kept for a submission's own steps: what goes up
/// to copies in the card's memory, the slots of steps done on the card.
pub(crate) fn each_under(count: usize, f: &(dyn Fn(usize) + Sync)) {
    static POOL: OnceLock<&'static Pool> = OnceLock::new();
    POOL.get_or_init(|| Pool::new("victory-under", 6))
        .each(count, f);
}

/// Calls `f` with every number below `count`, on this thread and on threads
/// kept for making descriptors. Those for `records`, the heaps' records copied
/// as bytes, are others than those for the views picked by index: submissions
/// wait for the first, lists for the second, and each kept the other waiting.
pub(crate) fn each_view(records: bool, count: usize, f: &(dyn Fn(usize) + Sync)) {
    static POOLS: [OnceLock<&'static Pool>; 2] = [const { OnceLock::new() }; 2];
    POOLS[usize::from(records)]
        .get_or_init(|| {
            let threads: usize = if records { 6 } else { 4 };
            Pool::new(
                if records {
                    "victory-records"
                } else {
                    "victory-views"
                },
                threads.clamp(1, 16),
            )
        })
        .each(count, f);
}

#[cfg(test)]
mod tests;
