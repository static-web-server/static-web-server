// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! File body stream and buffer sizing helpers.

use bytes::Bytes;
use futures_util::Stream;
use std::fs::Metadata;
use std::io::{self, Read};
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

/// Time off the CPU after which reading a chunk counts as slow. From the page cache it takes a
/// few microseconds.
const SLOW_READ: Duration = Duration::from_micros(500);

/// Chunks read on the blocking thread pool after the first slow read.
///
/// With readahead only every few chunks wait for the storage, so one fast read doesn't mean
/// that the next one is fast too. A cached read can also look slow when its thread is
/// preempted, so the stream returns to the polling thread after this many fast reads.
const POOL_READS: u32 = 8;

/// Most chunks read on the blocking thread pool after a slow read.
///
/// A stream that is slow again on the polling thread left the pool too early, so it stays
/// twice as long the next time, up to this many chunks (4 MiB of 64 KiB chunks).
const MAX_POOL_READS: u32 = 64;

/// Read chunk size (64 KiB) for most filesystems, and for platforms that
/// report no block size.
const MIN_READ_BUF_SIZE: usize = 64 * 1024;

/// Read chunk size (128 KiB) for filesystems that prefer large blocks, such as
/// ZFS (`recordsize`) and NFS (`rsize`). Caps the 1 MiB and larger block sizes
/// that NFS and FUSE can report.
const MAX_READ_BUF_SIZE: usize = 128 * 1024;

/// Streams up to `remaining` bytes from a [`Read`] source in chunks of up to
/// `buf_size` bytes.
///
/// Each chunk is read into the spare capacity of a `Vec<u8>` with
/// `Read::take(n).read_to_end`, the only safe `std` API that fills
/// uninitialized memory, and moves into [`Bytes`] without a copy.
/// `read_to_end` starts at 8 KiB and doubles on every full read, so a 64 KiB
/// chunk costs four `read(2)` calls. This still measured faster than one
/// `read(2)` into a zero-filled buffer.
///
/// Reads run on the polling thread, which is the fastest way to stream a cached file.
/// After a slow read (see [`SLOW_READ`]) the next chunks, at least [`POOL_READS`], are read on
/// the blocking thread pool, so slow storage doesn't keep stalling the other connections of a
/// worker. The first chunk is always read on the polling thread.
#[derive(Debug)]
pub(crate) struct FileStream<T> {
    /// Taken while `task` reads from it.
    reader: Option<T>,
    buf_size: usize,
    remaining: u64,
    /// Chunks left to read on the blocking thread pool.
    pool_reads: u32,
    /// Value of `pool_reads` after a slow read.
    pool_budget: u32,
    task: Option<JoinHandle<(T, TimedRead)>>,
}

impl<T> FileStream<T> {
    /// Creates a new stream reading at most `remaining` bytes in chunks of up
    /// to `buf_size` bytes.
    pub(crate) fn new(reader: T, buf_size: usize, remaining: u64) -> Self {
        Self {
            reader: Some(reader),
            // A zero-sized chunk reads nothing and would end the stream early
            buf_size: buf_size.max(1),
            remaining,
            pool_reads: 0,
            pool_budget: 0,
            task: None,
        }
    }
}

impl<T: Read + Send + 'static> FileStream<T> {
    /// Reads the next chunk, which is empty at the end of the file.
    fn poll_chunk(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Vec<u8>>> {
        if let Some(mut reader) = self.reader.take() {
            let len = self.remaining.min(self.buf_size as u64) as usize;
            // Without a runtime there is no pool, and no other task to stall
            let pool = (self.pool_reads > 0).then(Handle::try_current);
            let Some(Ok(pool)) = pool else {
                let read = TimedRead::new(&mut reader, len);
                return Poll::Ready(self.finish_read(reader, read));
            };
            self.task = Some(pool.spawn_blocking(move || {
                let read = TimedRead::new(&mut reader, len);
                (reader, read)
            }));
        }

        let Some(task) = self.task.as_mut() else {
            return Poll::Ready(Ok(Vec::new()));
        };
        let joined = ready!(Pin::new(task).poll(cx));
        self.task = None;
        Poll::Ready(match joined {
            Ok((reader, read)) => self.finish_read(reader, read),
            Err(err) => Err(io::Error::other(err)),
        })
    }

    /// Takes the reader back and decides where the next chunk is read.
    fn finish_read(&mut self, reader: T, read: TimedRead) -> io::Result<Vec<u8>> {
        self.reader = Some(reader);
        if !read.is_slow {
            self.pool_reads = self.pool_reads.saturating_sub(1);
            return read.res;
        }
        let left_pool_too_early = self.pool_reads == 0;
        if left_pool_too_early {
            self.pool_budget = (self.pool_budget * 2).clamp(POOL_READS, MAX_POOL_READS);
        }
        self.pool_reads = self.pool_budget;
        read.res
    }
}

impl<T> Drop for FileStream<T> {
    fn drop(&mut self) {
        // A read still queued on the pool would run for a response that nobody waits for
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

/// Result of reading one chunk.
#[derive(Debug)]
struct TimedRead {
    res: io::Result<Vec<u8>>,
    is_slow: bool,
}

impl TimedRead {
    /// Reads up to `len` bytes, fewer only at the end of the file.
    fn new(reader: &mut impl Read, len: usize) -> Self {
        let start = Instant::now();
        let cpu_start = thread_cpu_time();
        let mut buf = Vec::with_capacity(len);
        let res = reader.take(len as u64).read_to_end(&mut buf);
        // Only time spent waiting counts: a read that keeps the CPU busy (a preempted thread
        // aside) gains nothing from another thread.
        let cpu_time = thread_cpu_time().saturating_sub(cpu_start);
        Self {
            res: res.map(|_| buf),
            is_slow: start.elapsed().saturating_sub(cpu_time) > SLOW_READ,
        }
    }
}

/// CPU time used by the current thread. On Linux this is a system call, not a vDSO call.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn thread_cpu_time() -> Duration {
    use rustix::time::{ClockId, clock_gettime};
    let ts = clock_gettime(ClockId::ThreadCPUTime);
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

/// Without a thread CPU clock, all of a read's time counts as waiting.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn thread_cpu_time() -> Duration {
    Duration::ZERO
}

impl<T: Read + Send + Unpin + 'static> Stream for FileStream<T> {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = Pin::into_inner(self);
        if this.remaining == 0 {
            return Poll::Ready(None);
        }

        let res = ready!(this.poll_chunk(cx));
        this.remaining = match &res {
            Ok(buf) if !buf.is_empty() => this.remaining.saturating_sub(buf.len() as u64),
            _ => 0,
        };
        Poll::Ready(match res {
            Ok(buf) if buf.is_empty() => None,
            res => Some(res.map(Bytes::from)),
        })
    }
}

/// Returns the read chunk size for a file: 128 KiB on a filesystem whose block
/// size is at least that, 64 KiB otherwise.
///
/// [`FileStream`] never allocates more than the bytes left to read, so the
/// result needs no cap for small files and narrow byte ranges.
pub(crate) fn optimal_buf_size(metadata: &Metadata) -> usize {
    clamp_buf_size(block_size(metadata))
}

fn clamp_buf_size(blksize: u64) -> usize {
    if blksize >= MAX_READ_BUF_SIZE as u64 {
        MAX_READ_BUF_SIZE
    } else {
        MIN_READ_BUF_SIZE
    }
}

#[cfg(unix)]
fn block_size(metadata: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.blksize()
}

#[cfg(not(unix))]
fn block_size(_metadata: &Metadata) -> u64 {
    MIN_READ_BUF_SIZE as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::future::poll_fn;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};
    use std::thread::ThreadId;

    async fn collect_stream<S>(mut stream: S) -> io::Result<Vec<Bytes>>
    where
        S: Stream<Item = io::Result<Bytes>> + Unpin,
    {
        let mut chunks = Vec::new();
        while let Some(item) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
            chunks.push(item?);
        }
        Ok(chunks)
    }

    #[test]
    fn clamp_buf_size_caps_large_blksize() {
        assert_eq!(clamp_buf_size(128 * 1024), 128 * 1024);
        assert_eq!(clamp_buf_size(256 * 1024), 128 * 1024);
        assert_eq!(clamp_buf_size(1024 * 1024), 128 * 1024);
        assert_eq!(clamp_buf_size(1u64 << 32), 128 * 1024);
        assert_eq!(clamp_buf_size(u64::MAX), 128 * 1024);
    }

    #[test]
    fn clamp_buf_size_raises_small_and_odd_blksize() {
        assert_eq!(clamp_buf_size(0), 64 * 1024);
        assert_eq!(clamp_buf_size(512), 64 * 1024);
        assert_eq!(clamp_buf_size(4_096), 64 * 1024);
        assert_eq!(clamp_buf_size(8_192), 64 * 1024);
        assert_eq!(clamp_buf_size(64 * 1024), 64 * 1024);
        assert_eq!(clamp_buf_size(64 * 1024 + 1), 64 * 1024);
        assert_eq!(clamp_buf_size(96 * 1024), 64 * 1024);
        assert_eq!(clamp_buf_size(128 * 1024 - 1), 64 * 1024);
    }

    #[test]
    fn optimal_buf_size_ignores_file_len() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.bin");
        std::fs::write(&path, b"tiny").unwrap();
        let meta = std::fs::metadata(&path).unwrap();

        let size = optimal_buf_size(&meta);
        assert!(
            size == 64 * 1024 || size == 128 * 1024,
            "expected a 64 KiB or 128 KiB buffer, got {size}"
        );
    }

    #[tokio::test]
    async fn file_stream_allocates_no_more_than_remaining() {
        let payload = vec![0x5Au8; 100_000];
        let stream = FileStream::new(Cursor::new(payload), 64 * 1024, 70_000);
        let chunks = collect_stream(stream).await.unwrap();
        let sizes: Vec<_> = chunks.iter().map(Bytes::len).collect();
        assert_eq!(sizes, [64 * 1024, 70_000 - 64 * 1024]);

        // A `Bytes` built from a `Vec` keeps its allocation, so a unique
        // handle converts back without a copy and exposes the capacity.
        for chunk in chunks {
            let len = chunk.len();
            assert_eq!(Vec::from(chunk).capacity(), len);
        }
    }

    #[tokio::test]
    async fn file_stream_reads_full_and_partial_ranges() {
        let payload: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
        let stream = FileStream::new(
            Cursor::new(payload.clone()),
            64 * 1024,
            payload.len() as u64,
        );
        let chunks = collect_stream(stream).await.unwrap();
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[0].len(), 64 * 1024);
        assert_eq!(chunks[1].len(), 64 * 1024);
        assert_eq!(chunks[2].len(), 64 * 1024);
        assert_eq!(chunks[3].len(), 200_000 - 3 * 64 * 1024);
        let combined: Vec<u8> = chunks.into_iter().flat_map(|c| c.to_vec()).collect();
        assert_eq!(combined, payload);

        // Partial range stops strictly at `remaining` even when reader has more bytes.
        let mut cursor = Cursor::new(payload.clone());
        cursor.set_position(1_000);
        let range_stream = FileStream::new(cursor, 512, 1_200);
        let range_chunks = collect_stream(range_stream).await.unwrap();
        let range_bytes: Vec<u8> = range_chunks.into_iter().flat_map(|c| c.to_vec()).collect();
        assert_eq!(range_bytes, &payload[1_000..2_200]);
    }

    #[tokio::test]
    async fn file_stream_zero_remaining_never_reads() {
        struct PanicReader;
        impl Read for PanicReader {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                panic!("reader must not be called when remaining == 0");
            }
        }

        let stream = FileStream::new(PanicReader, 0, 0);
        let chunks = collect_stream(stream).await.unwrap();
        assert!(chunks.is_empty());
    }

    #[tokio::test]
    async fn file_stream_stops_cleanly_on_early_eof() {
        let data = b"short".to_vec();
        let stream = FileStream::new(Cursor::new(data.clone()), 1024, 4096);
        let chunks = collect_stream(stream).await.unwrap();
        assert_eq!(chunks.len(), 1);
        assert_eq!(&chunks[0][..], &data[..]);
    }

    #[tokio::test]
    async fn file_stream_handles_short_reads_and_eintr() {
        struct ShortInterruptedReader {
            data: Vec<u8>,
            pos: usize,
            step: usize,
            interrupt_next: bool,
        }
        impl Read for ShortInterruptedReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.interrupt_next {
                    self.interrupt_next = false;
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "eintr"));
                }
                self.interrupt_next = true;
                let end = (self.pos + self.step).min(self.data.len());
                let n = (end - self.pos).min(buf.len());
                buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }

        let payload: Vec<u8> = (0..10_000).map(|i| (i % 256) as u8).collect();
        let reader = ShortInterruptedReader {
            data: payload.clone(),
            pos: 0,
            step: 1_500,
            interrupt_next: true,
        };
        let stream = FileStream::new(reader, 64 * 1024, payload.len() as u64);
        let chunks = collect_stream(stream).await.unwrap();
        let combined: Vec<u8> = chunks.into_iter().flat_map(|c| c.to_vec()).collect();
        assert_eq!(combined, payload);
    }

    #[tokio::test]
    async fn file_stream_propagates_error_and_fuses() {
        struct FailingReader {
            emitted_first: bool,
        }
        impl Read for FailingReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.emitted_first {
                    self.emitted_first = true;
                    buf[..4].copy_from_slice(b"head");
                    return Ok(4);
                }
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "disk error"))
            }
        }

        let mut stream = FileStream::new(
            FailingReader {
                emitted_first: false,
            },
            4,
            1024,
        );
        let first = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&first[..], b"head");

        let err = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);

        // Stream is fused after returning an error.
        let after = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await;
        assert!(after.is_none());
    }

    /// Records the thread of the last read. The first `slow_reads` reads are slow.
    struct ThreadReader {
        inner: Cursor<Vec<u8>>,
        slow_reads: usize,
        thread: Arc<Mutex<Option<ThreadId>>>,
    }

    impl Read for ThreadReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.slow_reads > 0 {
                self.slow_reads -= 1;
                std::thread::sleep(SLOW_READ * 2);
            }
            *self.thread.lock().unwrap() = Some(std::thread::current().id());
            self.inner.read(buf)
        }
    }

    /// Streams a file one byte per chunk, and returns for each chunk whether it was read on
    /// the blocking pool. That must match `pool_reads` even if a fast read takes long.
    async fn pooled_reads(len: usize, slow_reads: usize) -> Vec<bool> {
        let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let thread = Arc::new(Mutex::new(None));
        let reader = ThreadReader {
            inner: Cursor::new(payload.clone()),
            slow_reads,
            thread: thread.clone(),
        };
        let mut stream = FileStream::new(reader, 1, len as u64);
        let (mut body, mut pooled) = (Vec::new(), Vec::new());
        loop {
            let expected = stream.pool_reads > 0;
            let Some(chunk) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await else {
                break;
            };
            body.extend_from_slice(&chunk.unwrap());
            let is_pooled = *thread.lock().unwrap() != Some(std::thread::current().id());
            assert_eq!(is_pooled, expected);
            pooled.push(is_pooled);
        }
        assert_eq!(body, payload);
        pooled
    }

    #[tokio::test]
    async fn file_stream_reads_first_chunk_on_polling_thread() {
        assert_eq!(pooled_reads(1, 0).await, [false]);
    }

    #[tokio::test]
    async fn file_stream_moves_to_blocking_pool_while_slow() {
        let pooled = pooled_reads(20, usize::MAX).await;
        assert!(!pooled[0]);
        assert!(pooled[1..].iter().all(|&is_pooled| is_pooled));
    }

    #[tokio::test]
    async fn file_stream_returns_to_polling_thread_after_fast_reads() {
        let pooled = pooled_reads(2_000, 1).await;
        assert!(pooled[1..=POOL_READS as usize].iter().all(|&p| p));
        assert!(pooled[2..].contains(&false));
    }

    #[tokio::test]
    async fn file_stream_propagates_error_from_blocking_pool() {
        struct SlowFailingReader(bool);
        impl Read for SlowFailingReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                std::thread::sleep(SLOW_READ * 2);
                if std::mem::replace(&mut self.0, true) {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "disk error"));
                }
                buf[..4].copy_from_slice(b"head");
                Ok(4)
            }
        }

        let mut stream = FileStream::new(SlowFailingReader(false), 4, 1024);
        let mut next = async || poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await;
        assert_eq!(&next().await.unwrap().unwrap()[..], b"head");
        let err = next().await.unwrap().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        assert!(next().await.is_none());
    }

    /// Sleeps before the reads for which `is_slow` returns true, and records their threads.
    struct PatternReader<F> {
        inner: Cursor<Vec<u8>>,
        reads: usize,
        is_slow: F,
        slow_threads: Arc<Mutex<Vec<ThreadId>>>,
    }

    impl<F: Fn(usize) -> bool> Read for PatternReader<F> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if (self.is_slow)(self.reads) {
                std::thread::sleep(SLOW_READ * 2);
                let thread = std::thread::current().id();
                self.slow_threads.lock().unwrap().push(thread);
            }
            self.reads += 1;
            self.inner.read(buf)
        }
    }

    #[tokio::test]
    async fn file_stream_stays_on_blocking_pool_longer_when_slow_again() {
        // The storage is waited for once every `period` chunks, as with a large readahead
        for period in [2, 9, 16, 32, 64] {
            let len = period * 20;
            let slow_threads = Arc::new(Mutex::new(Vec::new()));
            let reader = PatternReader {
                inner: Cursor::new(vec![0; len]),
                reads: 0,
                is_slow: move |read| read % period == 0,
                slow_threads: slow_threads.clone(),
            };
            collect_stream(FileStream::new(reader, 1, len as u64))
                .await
                .unwrap();

            let polling_thread = std::thread::current().id();
            let slow_threads = slow_threads.lock().unwrap();
            let on_polling_thread = slow_threads.iter().filter(|&&t| t == polling_thread);
            // One more each time the stream needs to stay twice as long
            let doublings = period
                .div_ceil(POOL_READS as usize)
                .next_power_of_two()
                .ilog2();
            assert_eq!(slow_threads.len(), 20);
            assert!(
                on_polling_thread.count() <= 1 + doublings as usize,
                "period {period}"
            );
        }
    }

    #[test]
    fn file_stream_reads_on_polling_thread_without_runtime() {
        let reader = ThreadReader {
            inner: Cursor::new(vec![1, 2, 3]),
            slow_reads: usize::MAX,
            thread: Arc::default(),
        };
        let mut stream = FileStream::new(reader, 1, 3);
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let mut body = Vec::new();
        while let Poll::Ready(Some(chunk)) = Pin::new(&mut stream).poll_next(&mut cx) {
            body.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(body, [1, 2, 3]);
    }

    #[test]
    fn file_stream_drop_cancels_queued_read() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let slow_threads = Arc::new(Mutex::new(Vec::new()));
        let reader = PatternReader {
            inner: Cursor::new(vec![0; 3]),
            reads: 0,
            is_slow: |_| true,
            slow_threads: slow_threads.clone(),
        };
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        rt.block_on(async {
            let pool_thread = tokio::task::spawn_blocking(move || blocked.recv().unwrap());
            let mut stream = FileStream::new(reader, 1, 3);
            let next = poll_fn(|cx| Poll::Ready(Pin::new(&mut stream).poll_next(cx)));
            assert!(matches!(next.await, Poll::Ready(Some(Ok(_)))));
            let next = poll_fn(|cx| Poll::Ready(Pin::new(&mut stream).poll_next(cx)));
            assert!(next.await.is_pending(), "second read waits for the pool");
            drop(stream);
            release.send(()).unwrap();
            pool_thread.await.unwrap();
        });
        drop(rt);
        assert_eq!(slow_threads.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn file_stream_stops_at_remaining_on_blocking_pool() {
        let reader = ThreadReader {
            inner: Cursor::new(vec![7; 100]),
            slow_reads: usize::MAX,
            thread: Arc::default(),
        };
        let chunks = collect_stream(FileStream::new(reader, 8, 12))
            .await
            .unwrap();
        let lens: Vec<usize> = chunks.iter().map(Bytes::len).collect();
        assert_eq!(lens, [8, 4]);
    }

    #[tokio::test]
    async fn file_stream_fails_when_blocking_pool_read_panics() {
        struct PanickingReader(bool);
        impl Read for PanickingReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                std::thread::sleep(SLOW_READ * 2);
                assert!(!std::mem::replace(&mut self.0, true), "second read");
                buf[0] = 1;
                Ok(1)
            }
        }

        let mut stream = FileStream::new(PanickingReader(false), 1, 2);
        let mut next = async || poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await;
        assert!(next().await.unwrap().is_ok());
        assert!(next().await.unwrap().is_err());
        assert!(next().await.is_none());
    }

    mod prop_tests {
        use super::*;
        use proptest::prelude::*;

        struct SteppedReader {
            data: Vec<u8>,
            pos: usize,
            step: usize,
        }

        impl Read for SteppedReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let end = (self.pos + self.step).min(self.data.len());
                let n = (end - self.pos).min(buf.len());
                buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }

        proptest! {
            #![proptest_config(ProptestConfig {
                cases: 256, ..ProptestConfig::default()
            })]

            #[test]
            fn prop_clamp_buf_size_invariants(blksize in any::<u64>()) {
                let size = clamp_buf_size(blksize);
                prop_assert!(size == MIN_READ_BUF_SIZE || size == MAX_READ_BUF_SIZE);
                prop_assert_eq!(size == MAX_READ_BUF_SIZE, blksize >= MAX_READ_BUF_SIZE as u64);
            }

            #[test]
            fn prop_file_stream_yields_exact_prefix_and_terminates(
                payload in proptest::collection::vec(any::<u8>(), 0..=4_096),
                buf_size in 0usize..=1_024,
                remaining in 0u64..=5_000,
                step in 1usize..=512,
            ) {
                let reader = SteppedReader {
                    data: payload.clone(),
                    pos: 0,
                    step,
                };
                // A slow read continues on the blocking pool, which needs a runtime
                let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
                let mut stream = FileStream::new(reader, buf_size, remaining);
                let chunks = rt.block_on(collect_stream(&mut stream)).unwrap();
                prop_assert!(chunks.iter().all(|chunk| !chunk.is_empty()));

                let expected_len = (remaining as usize).min(payload.len());
                prop_assert_eq!(chunks.concat(), &payload[..expected_len]);
                // Subsequent poll stays fused at None.
                prop_assert!(rt.block_on(collect_stream(&mut stream)).unwrap().is_empty());
            }
        }
    }
}
