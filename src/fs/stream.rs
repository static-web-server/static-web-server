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
use std::task::{Context, Poll};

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
#[derive(Debug)]
pub(crate) struct FileStream<T> {
    reader: T,
    buf_size: usize,
    remaining: u64,
}

impl<T> FileStream<T> {
    /// Creates a new stream reading at most `remaining` bytes in chunks of up
    /// to `buf_size` bytes.
    pub(crate) fn new(reader: T, buf_size: usize, remaining: u64) -> Self {
        Self {
            reader,
            // A zero-sized chunk reads nothing and would end the stream early
            buf_size: buf_size.max(1),
            remaining,
        }
    }
}

impl<T: Read + Unpin> Stream for FileStream<T> {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = Pin::into_inner(self);
        if this.remaining == 0 {
            return Poll::Ready(None);
        }

        let to_read = this.remaining.min(this.buf_size as u64) as usize;
        let mut buf = Vec::with_capacity(to_read);
        match (&mut this.reader)
            .take(to_read as u64)
            .read_to_end(&mut buf)
        {
            Ok(0) => {
                this.remaining = 0;
                Poll::Ready(None)
            }
            Ok(n) => {
                this.remaining = this.remaining.saturating_sub(n as u64);
                Poll::Ready(Some(Ok(Bytes::from(buf))))
            }
            Err(err) => {
                this.remaining = 0;
                Poll::Ready(Some(Err(err)))
            }
        }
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

    mod prop_tests {
        use super::*;
        use proptest::prelude::*;
        use std::task::{Context, Poll, Waker};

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
                let mut stream = FileStream::new(reader, buf_size, remaining);
                let mut cx = Context::from_waker(Waker::noop());
                let mut out = Vec::new();
                let max_polls = payload.len() + 4;
                let mut polls = 0;

                loop {
                    polls += 1;
                    prop_assert!(polls <= max_polls, "stream did not terminate");
                    match Pin::new(&mut stream).poll_next(&mut cx) {
                        Poll::Ready(Some(Ok(chunk))) => {
                            prop_assert!(!chunk.is_empty());
                            out.extend_from_slice(&chunk);
                        }
                        Poll::Ready(Some(Err(err))) => {
                            prop_assert!(false, "unexpected error: {err}");
                        }
                        Poll::Ready(None) => break,
                        Poll::Pending => prop_assert!(false, "sync FileStream must not yield Pending"),
                    }
                }

                let expected_len = (remaining as usize).min(payload.len());
                prop_assert_eq!(out, &payload[..expected_len]);
                // Subsequent poll stays fused at None.
                prop_assert!(matches!(
                    Pin::new(&mut stream).poll_next(&mut cx),
                    Poll::Ready(None)
                ));
            }
        }
    }
}
