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

/// Time after which reading a chunk counts as slow. From the page cache it takes a few
/// microseconds.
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

/// Read chunk size (16 KiB) for 32-bit musl, whose builds use musl's allocator.
/// It maps and unmaps memory for each chunk above about 25 KiB, which costs
/// more than the reads that a larger chunk saves.
const MUSL_32_READ_BUF_SIZE: usize = 16 * 1024;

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
    pool_reads: PoolReads,
    task: Option<JoinHandle<TimedRead<T>>>,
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
            pool_reads: PoolReads::default(),
            task: None,
        }
    }
}

impl<T: Read + Send + 'static> FileStream<T> {
    /// Reads the next chunk, which is empty at the end of the file.
    fn poll_chunk(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Vec<u8>>> {
        if let Some(reader) = self.reader.take() {
            let len = usize::try_from(self.remaining)
                .map_or(self.buf_size, |remaining| remaining.min(self.buf_size));
            // Without a runtime there is no pool, and no other task to stall
            let pool = (self.pool_reads.left > 0).then(Handle::try_current);
            let Some(Ok(pool)) = pool else {
                return Poll::Ready(self.finish_read(read_chunk(reader, len)));
            };
            self.task = Some(pool.spawn_blocking(move || read_chunk(reader, len)));
        }

        let Some(task) = self.task.as_mut() else {
            // A read that panicked took the reader with it, and its error ended the stream
            return Poll::Ready(Ok(Vec::new()));
        };
        let joined = ready!(Pin::new(task).poll(cx));
        self.task = None;
        Poll::Ready(self.finish_read(joined.map_err(io::Error::other)?))
    }

    /// Takes the reader back and counts the read.
    fn finish_read(&mut self, read: TimedRead<T>) -> io::Result<Vec<u8>> {
        self.reader = Some(read.reader);
        self.pool_reads.record(read.is_slow);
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

/// Chunks that a [`FileStream`] reads on the blocking thread pool before it returns to the
/// polling thread.
#[derive(Debug, Default)]
struct PoolReads {
    /// Chunks left to read on the pool.
    left: u32,
    /// Value of `left` after a slow read.
    budget: u32,
}

impl PoolReads {
    /// Counts a read, which ran on the polling thread if no chunks were left.
    fn record(&mut self, is_slow: bool) {
        if !is_slow {
            self.left = self.left.saturating_sub(1);
            return;
        }
        let left_pool_too_early = self.left == 0;
        if left_pool_too_early {
            self.budget = (self.budget * 2).clamp(POOL_READS, MAX_POOL_READS);
        }
        self.left = self.budget;
    }
}

/// A reader and the result of reading one chunk from it.
#[derive(Debug)]
struct TimedRead<T> {
    reader: T,
    res: io::Result<Vec<u8>>,
    is_slow: bool,
}

/// Reads up to `len` bytes, fewer only at the end of the file.
fn read_chunk<T: Read>(mut reader: T, len: usize) -> TimedRead<T> {
    let mut buf = Vec::with_capacity(len);
    let start = Instant::now();
    let res = reader.by_ref().take(len as u64).read_to_end(&mut buf);
    let is_slow = start.elapsed() > SLOW_READ;
    TimedRead {
        reader,
        res: res.map(|_| buf),
        is_slow,
    }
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
/// size is at least that, 64 KiB otherwise. Always 16 KiB on 32-bit musl.
///
/// [`FileStream`] never allocates more than the bytes left to read, so the
/// result needs no cap for small files and narrow byte ranges.
pub(crate) fn optimal_buf_size(metadata: &Metadata) -> usize {
    if cfg!(all(target_env = "musl", target_pointer_width = "32")) {
        return MUSL_32_READ_BUF_SIZE;
    }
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
        if cfg!(all(target_env = "musl", target_pointer_width = "32")) {
            assert_eq!(size, 16 * 1024);
        } else {
            assert!(
                size == 64 * 1024 || size == 128 * 1024,
                "expected a 64 KiB or 128 KiB buffer, got {size}"
            );
        }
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

    #[test]
    fn pool_reads_follow_slow_reads() {
        let mut pool_reads = PoolReads::default();
        pool_reads.record(false);
        assert_eq!(pool_reads.left, 0);
        pool_reads.record(true);
        assert_eq!(pool_reads.left, POOL_READS);
        pool_reads.record(false);
        assert_eq!(pool_reads.left, POOL_READS - 1);
        pool_reads.record(true);
        assert_eq!(pool_reads.left, POOL_READS);
    }

    #[test]
    fn pool_reads_double_until_they_span_the_slow_reads() {
        // The storage is waited for once every `period` chunks, as with a large readahead.
        // Past `MAX_POOL_READS` every wait is on the polling thread.
        let on_polling_thread = [
            (1, 1),
            (8, 1),
            (9, 2),
            (16, 2),
            (17, 3),
            (32, 3),
            (33, 4),
            (64, 4),
            (65, 20),
        ];
        for (period, expected) in on_polling_thread {
            let mut pool_reads = PoolReads::default();
            let mut slow_on_polling_thread = 0;
            for read in 0..period * 20 {
                let is_slow = read % period == 0;
                slow_on_polling_thread += u32::from(is_slow && pool_reads.left == 0);
                pool_reads.record(is_slow);
            }
            assert_eq!(slow_on_polling_thread, expected, "period {period}");
        }
    }

    /// Records the thread of each read. The first `slow_reads` reads are slow.
    struct ThreadReader {
        inner: Cursor<Vec<u8>>,
        slow_reads: usize,
        threads: Arc<Mutex<Vec<ThreadId>>>,
    }

    impl ThreadReader {
        fn new(payload: Vec<u8>, slow_reads: usize) -> Self {
            Self {
                inner: Cursor::new(payload),
                slow_reads,
                threads: Arc::default(),
            }
        }
    }

    impl Read for ThreadReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.slow_reads > 0 {
                self.slow_reads -= 1;
                std::thread::sleep(SLOW_READ * 2);
            }
            let thread = std::thread::current().id();
            self.threads.lock().unwrap().push(thread);
            self.inner.read(buf)
        }
    }

    /// Streams a file one byte per chunk, and returns for each chunk whether it was read on
    /// the blocking pool. That must match `pool_reads` even if a fast read takes long.
    async fn pooled_reads(len: usize, slow_reads: usize) -> Vec<bool> {
        let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let reader = ThreadReader::new(payload.clone(), slow_reads);
        let threads = reader.threads.clone();
        let mut stream = FileStream::new(reader, 1, len as u64);
        let (mut body, mut pooled) = (Vec::new(), Vec::new());
        loop {
            let expected = stream.pool_reads.left > 0;
            let Some(chunk) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await else {
                break;
            };
            body.extend_from_slice(&chunk.unwrap());
            let is_pooled = threads.lock().unwrap().last() != Some(&std::thread::current().id());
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

    #[test]
    fn file_stream_reads_on_polling_thread_without_runtime() {
        let reader = ThreadReader::new(vec![1, 2, 3], usize::MAX);
        let threads = reader.threads.clone();
        let mut stream = FileStream::new(reader, 1, 3);
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let mut body = Vec::new();
        while let Poll::Ready(Some(chunk)) = Pin::new(&mut stream).poll_next(&mut cx) {
            body.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(body, [1, 2, 3]);
        assert_eq!(*threads.lock().unwrap(), [std::thread::current().id(); 3]);
    }

    #[test]
    fn file_stream_drop_cancels_queued_read() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let reader = ThreadReader::new(vec![0; 3], usize::MAX);
        let threads = reader.threads.clone();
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
        assert_eq!(threads.lock().unwrap().len(), 1);
        assert_eq!(Arc::strong_count(&threads), 1, "reader is dropped");
    }

    async fn chunk_lens_on_blocking_pool(len: usize, remaining: u64) -> Vec<usize> {
        let reader = ThreadReader::new(vec![7; len], usize::MAX);
        let chunks = collect_stream(FileStream::new(reader, 8, remaining))
            .await
            .unwrap();
        chunks.iter().map(Bytes::len).collect()
    }

    #[tokio::test]
    async fn file_stream_stops_at_remaining_on_blocking_pool() {
        assert_eq!(chunk_lens_on_blocking_pool(100, 12).await, [8, 4]);
    }

    #[tokio::test]
    async fn file_stream_stops_on_early_eof_on_blocking_pool() {
        assert_eq!(chunk_lens_on_blocking_pool(20, 40).await, [8, 8, 4]);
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
                // After a read that happens to be slow, the runtime's blocking pool reads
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
