// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Keeps one thread in the Tokio blocking pool while the server runs.
//!
//! `spawn_blocking`, which `tokio::fs` also calls, panics when the OS refuses a new thread
//! and the pool has none, and a panic aborts a release build. While the pool has a thread
//! and the refusal is `EAGAIN`, Tokio queues the task instead. A pool thread that becomes
//! free runs it, or one that a later call starts.

use std::io;
use std::sync::mpsc::{self, Sender};
use tokio::runtime::{Builder, Runtime};

/// A thread of a runtime's blocking pool that is held until this value is dropped.
///
/// The runtime waits for the thread when it is dropped, so drop this value first.
#[derive(Debug)]
pub(crate) struct PoolThread {
    _release: Sender<()>,
}

/// Builds a runtime that runs blocking tasks on up to `max_blocking_threads` threads and
/// holds one more.
pub(crate) fn build_runtime(
    builder: &mut Builder,
    max_blocking_threads: usize,
) -> io::Result<(Runtime, PoolThread)> {
    let rt = builder
        .max_blocking_threads(max_blocking_threads.saturating_add(1))
        .build()?;
    let (release, released) = mpsc::channel::<()>();
    // `recv` returns once `release` is dropped
    rt.spawn_blocking(move || released.recv());
    Ok((rt, PoolThread { _release: release }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    const WORKER_THREADS: usize = 1;
    const KEEP_ALIVE: Duration = Duration::from_millis(10);

    /// Builds a runtime whose idle pool threads exit after [`KEEP_ALIVE`], and counts its
    /// threads, which include the workers.
    fn build_counted_runtime(
        max_blocking_threads: usize,
    ) -> (Runtime, PoolThread, Arc<AtomicUsize>) {
        let threads = Arc::new(AtomicUsize::new(0));
        let (started, stopped) = (threads.clone(), threads.clone());
        let mut builder = Builder::new_multi_thread();
        builder
            .worker_threads(WORKER_THREADS)
            .thread_keep_alive(KEEP_ALIVE)
            .enable_time()
            .on_thread_start(move || {
                started.fetch_add(1, Ordering::SeqCst);
            })
            .on_thread_stop(move || {
                stopped.fetch_sub(1, Ordering::SeqCst);
            });
        let (rt, pool_thread) = build_runtime(&mut builder, max_blocking_threads).unwrap();
        (rt, pool_thread, threads)
    }

    /// Waits up to 10 seconds for the runtime to have `expected` threads.
    fn has_threads(threads: &AtomicUsize, expected: usize) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while threads.load(Ordering::SeqCst) != expected {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    #[test]
    fn pool_thread_outlives_the_keep_alive() {
        let (_rt, _pool_thread, threads) = build_counted_runtime(1);
        assert!(has_threads(&threads, WORKER_THREADS + 1));

        std::thread::sleep(KEEP_ALIVE * 20);

        assert_eq!(threads.load(Ordering::SeqCst), WORKER_THREADS + 1);
    }

    #[test]
    fn pool_thread_exits_when_dropped() {
        let (rt, pool_thread, threads) = build_counted_runtime(1);
        assert!(has_threads(&threads, WORKER_THREADS + 1));

        drop(pool_thread);
        let has_exited = has_threads(&threads, WORKER_THREADS);

        // Dropping the runtime would wait for a thread that is still held
        rt.shutdown_background();
        assert!(has_exited);
    }

    #[test]
    fn pool_thread_leaves_max_blocking_threads_for_tasks() {
        let (rt, _pool_thread, _) = build_counted_runtime(1);

        let task = rt.spawn_blocking(|| ());
        let joined =
            rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), task).await });

        joined.expect("task runs while a thread is held").unwrap();
    }
}
