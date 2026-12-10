//! A fixed pool of threads that run one parallel loop at a time.
//!
//! `run(n, f)` calls `f(task, worker)` for every task in `0..n`, spread over
//! the pool's threads and the calling thread, and returns when all are done.
//! Tasks are handed out from one atomic counter, so a fast thread takes more
//! of them. A network runs a few hundred such loops per image, so between
//! loops the threads spin for a moment before they sleep: the next layer
//! usually starts while they are still awake.
//!
//! In WebAssembly the threads come from `std::thread` on
//! `wasm32-wasip1-threads`, whose `thread-spawn` the loader answers with a
//! worker of its pool (see `wasm/matte/matte-worker.js`). Where threads
//! cannot be made (`wasm32-unknown-unknown`), the pool is the calling
//! thread alone.
#![allow(unsafe_code)]

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

type Task<'a> = dyn Fn(usize, usize) + Sync + 'a;

/// The job being run, with its lifetime erased. Sound because `run` does
/// not return before every worker has finished with it.
#[derive(Clone, Copy)]
struct JobPtr(*const Task<'static>);
// SAFETY: the pointee is `Sync`, and it outlives every use (see `run`).
unsafe impl Send for JobPtr {}

struct Shared {
    job: Mutex<Option<JobPtr>>,
    wake: Condvar,
    generation: AtomicU32,
    shutdown: AtomicBool,
    next: AtomicUsize,
    tasks: AtomicUsize,
    /// Workers that have not yet finished the current job.
    active: AtomicUsize,
    done: Mutex<()>,
    done_cv: Condvar,
}

/// See the module documentation.
pub struct Pool {
    shared: Arc<Shared>,
    handles: Vec<JoinHandle<()>>,
}

/// How long an idle thread spins before it sleeps (iterations of a load).
const SPIN: u32 = 1 << 15;

impl Pool {
    /// A pool of `threads` threads in all, the caller's included. Fewer are
    /// made when the platform refuses (then possibly just the caller).
    pub fn new(threads: usize) -> Pool {
        let shared = Arc::new(Shared {
            job: Mutex::new(None),
            wake: Condvar::new(),
            generation: AtomicU32::new(0),
            shutdown: AtomicBool::new(false),
            next: AtomicUsize::new(0),
            tasks: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            done: Mutex::new(()),
            done_cv: Condvar::new(),
        });
        let mut handles = Vec::new();
        for id in 1..threads.max(1) {
            let s = Arc::clone(&shared);
            match std::thread::Builder::new()
                .stack_size(256 << 10)
                .spawn(move || worker(&s, id))
            {
                Ok(h) => handles.push(h),
                Err(_) => break,
            }
        }
        Pool { shared, handles }
    }

    /// Threads in all, the caller's included.
    pub fn threads(&self) -> usize {
        self.handles.len() + 1
    }

    /// Calls `f(task, worker)` for each task in `0..n`; `worker` is in
    /// `0..self.threads()` and no two calls with one `worker` overlap.
    pub fn run(&self, n: usize, f: &(dyn Fn(usize, usize) + Sync)) {
        if n == 0 {
            return;
        }
        if self.handles.is_empty() || n == 1 {
            for t in 0..n {
                f(t, 0);
            }
            return;
        }
        let s = &*self.shared;
        // SAFETY: only the lifetime is changed. The pointer is dropped from
        // the slot and every worker is done with it before this returns.
        let ptr: *const Task<'static> = unsafe {
            core::mem::transmute::<*const Task<'_>, *const Task<'static>>(f as *const Task<'_>)
        };
        {
            let mut slot = s.job.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(JobPtr(ptr));
            s.next.store(0, Ordering::Relaxed);
            s.tasks.store(n, Ordering::Relaxed);
            s.active.store(self.handles.len(), Ordering::Relaxed);
            s.generation.fetch_add(1, Ordering::Release);
        }
        s.wake.notify_all();
        loop {
            let t = s.next.fetch_add(1, Ordering::Relaxed);
            if t >= n {
                break;
            }
            f(t, 0);
        }
        let mut spins = 0u32;
        while s.active.load(Ordering::Acquire) != 0 {
            if spins < SPIN {
                spins += 1;
                std::hint::spin_loop();
                continue;
            }
            let guard = s.done.lock().unwrap_or_else(|e| e.into_inner());
            if s.active.load(Ordering::Acquire) != 0 {
                drop(s.done_cv.wait(guard).unwrap_or_else(|e| e.into_inner()));
            }
        }
        *s.job.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn worker(s: &Shared, id: usize) {
    let mut seen = 0u32;
    loop {
        // Wait for a new generation: spin, then sleep.
        let mut spins = 0u32;
        let job = loop {
            if s.shutdown.load(Ordering::Acquire) {
                return;
            }
            if s.generation.load(Ordering::Acquire) != seen {
                let slot = s.job.lock().unwrap_or_else(|e| e.into_inner());
                seen = s.generation.load(Ordering::Acquire);
                match *slot {
                    Some(job) => break job,
                    None => continue,
                }
            }
            if spins < SPIN {
                spins += 1;
                std::hint::spin_loop();
                continue;
            }
            let slot = s.job.lock().unwrap_or_else(|e| e.into_inner());
            if s.generation.load(Ordering::Acquire) == seen && !s.shutdown.load(Ordering::Acquire) {
                drop(s.wake.wait(slot).unwrap_or_else(|e| e.into_inner()));
            }
        };
        let n = s.tasks.load(Ordering::Relaxed);
        // SAFETY: the job is alive until `active` reaches zero, which
        // happens only after this worker's decrement below.
        let f = unsafe { &*job.0 };
        loop {
            let t = s.next.fetch_add(1, Ordering::Relaxed);
            if t >= n {
                break;
            }
            f(t, id);
        }
        if s.active.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _g = s.done.lock().unwrap_or_else(|e| e.into_inner());
            s.done_cv.notify_all();
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        {
            let _slot = self.shared.job.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.shutdown.store(true, Ordering::Release);
        }
        self.shared.wake.notify_all();
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

/// A raw pointer that may cross threads: kernels write disjoint parts of
/// one buffer from several tasks. Every use says why its writes do not
/// overlap.
#[derive(Clone, Copy)]
pub struct SyncPtr(pub *mut f32);

impl SyncPtr {
    /// The pointer (a method, so closures capture the whole `SyncPtr`).
    #[inline(always)]
    pub fn get(self) -> *mut f32 {
        self.0
    }
}
// SAFETY: see the type's documentation; users guarantee disjoint writes.
unsafe impl Send for SyncPtr {}
// SAFETY: as above.
unsafe impl Sync for SyncPtr {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_task_runs_once() {
        for threads in [1, 2, 5] {
            let pool = Pool::new(threads);
            for n in [0, 1, 3, 100, 1000] {
                let hits: Vec<AtomicUsize> = (0..n).map(|_| AtomicUsize::new(0)).collect();
                pool.run(n, &|t, w| {
                    assert!(w < pool.threads());
                    hits[t].fetch_add(1, Ordering::Relaxed);
                });
                assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1));
            }
        }
    }

    #[test]
    fn many_short_jobs() {
        let pool = Pool::new(4);
        let total = AtomicUsize::new(0);
        for _ in 0..2000 {
            pool.run(7, &|t, _| {
                total.fetch_add(t, Ordering::Relaxed);
            });
        }
        assert_eq!(total.load(Ordering::Relaxed), 2000 * 21);
    }
}
