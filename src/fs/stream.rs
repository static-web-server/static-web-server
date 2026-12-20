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

/// Minimum read chunk size (64 KiB): LCM of common OS page sizes (4/16/64 KiB)
/// and Windows `dwAllocationGranularity`, used as both floor and non-Unix fallback.
const MIN_READ_BUF_SIZE: u64 = 64 * 1024;

/// Maximum read chunk size (128 KiB): honors ZFS 128 KiB `recordsize`, NFS
/// `rsize`, and Linux 128 KiB readahead while capping runaway NFS/FUSE values
/// and preventing 32-bit `usize` truncation.
const MAX_READ_BUF_SIZE: u64 = 128 * 1024;

/// Streams up to `remaining` bytes from a [`Read`] source in bounded chunks.
///
/// Reads directly into a pre-sized `Vec<u8>` via `Read::take(to_read).read_to_end`
/// so `std::fs::File` fills spare capacity through `BorrowedBuf` without
/// zero-filling or an intermediate `BufReader` copy, then transfers ownership
/// to [`Bytes`] with zero copies.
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
        let buf_size = if remaining == 0 { 0 } else { buf_size.max(1) };
        Self {
            reader,
            buf_size,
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

/// Computes the read buffer size for streaming `sub_len` bytes of a file.
///
/// Clamps the filesystem block size into `[MIN_READ_BUF_SIZE, MAX_READ_BUF_SIZE]`
/// aligned to `MIN_READ_BUF_SIZE` (64 KiB) in `u64`, then caps the result at
/// `sub_len` so small files and narrow byte ranges do not over-allocate.
pub(crate) fn optimal_buf_size(metadata: &Metadata, sub_len: u64) -> usize {
    clamp_buf_size(block_size(metadata), sub_len)
}

fn clamp_buf_size(blksize: u64, sub_len: u64) -> usize {
    let clamped = blksize.clamp(MIN_READ_BUF_SIZE, MAX_READ_BUF_SIZE);
    let aligned = clamped - (clamped % MIN_READ_BUF_SIZE);
    // `aligned <= MAX_READ_BUF_SIZE` (128 KiB), so narrowing to `usize` cannot truncate.
    aligned.min(sub_len) as usize
}

#[cfg(unix)]
fn block_size(metadata: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.blksize()
}

#[cfg(not(unix))]
fn block_size(_metadata: &Metadata) -> u64 {
    MIN_READ_BUF_SIZE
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
    fn clamp_buf_size_caps_and_aligns_large_blksize() {
        let one_mib = 1024 * 1024;
        assert_eq!(clamp_buf_size(128 * 1024, one_mib), 128 * 1024);
        assert_eq!(clamp_buf_size(256 * 1024, one_mib), 128 * 1024);
        assert_eq!(clamp_buf_size(1024 * 1024, one_mib), 128 * 1024);
        assert_eq!(clamp_buf_size(1u64 << 32, one_mib), 128 * 1024);
        assert_eq!(clamp_buf_size(u64::MAX, one_mib), 128 * 1024);
    }

    #[test]
    fn clamp_buf_size_raises_small_and_aligns_odd_blksize() {
        let one_mib = 1024 * 1024;
        assert_eq!(clamp_buf_size(0, one_mib), 64 * 1024);
        assert_eq!(clamp_buf_size(512, one_mib), 64 * 1024);
        assert_eq!(clamp_buf_size(4_096, one_mib), 64 * 1024);
        assert_eq!(clamp_buf_size(8_192, one_mib), 64 * 1024);
        assert_eq!(clamp_buf_size(64 * 1024, one_mib), 64 * 1024);
        // Non-multiple values (e.g. odd FUSE blksize) align down to 64 KiB.
        assert_eq!(clamp_buf_size(64 * 1024 + 1, one_mib), 64 * 1024);
        assert_eq!(clamp_buf_size(96 * 1024, one_mib), 64 * 1024);
        assert_eq!(clamp_buf_size(128 * 1024 - 1, one_mib), 64 * 1024);
    }

    #[test]
    fn clamp_buf_size_caps_at_sub_len_and_handles_boundaries() {
        assert_eq!(clamp_buf_size(4_096, 0), 0);
        assert_eq!(clamp_buf_size(1024 * 1024, 0), 0);
        assert_eq!(clamp_buf_size(4_096, 1), 1);
        assert_eq!(clamp_buf_size(1024 * 1024, 512), 512);
        assert_eq!(clamp_buf_size(4_096, 64 * 1024 - 1), 64 * 1024 - 1);
        assert_eq!(clamp_buf_size(4_096, 64 * 1024), 64 * 1024);
        assert_eq!(clamp_buf_size(4_096, 64 * 1024 + 1), 64 * 1024);
        assert_eq!(clamp_buf_size(128 * 1024, 100 * 1024), 100 * 1024);
        assert_eq!(clamp_buf_size(128 * 1024, 128 * 1024), 128 * 1024);
        assert_eq!(clamp_buf_size(128 * 1024, 128 * 1024 + 1), 128 * 1024);
    }

    #[test]
    fn optimal_buf_size_caps_range_to_sub_len() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.bin");
        std::fs::write(&path, vec![0xABu8; 256 * 1024]).unwrap();
        let meta = std::fs::metadata(&path).unwrap();

        let full = optimal_buf_size(&meta, meta.len());
        assert!(
            full == 64 * 1024 || full == 128 * 1024,
            "expected page-aligned 64 KiB or 128 KiB buffer, got {full}"
        );
        assert_eq!(optimal_buf_size(&meta, 500), 500);
        assert_eq!(optimal_buf_size(&meta, 0), 0);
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
            fn prop_clamp_buf_size_invariants(blksize in any::<u64>(), sub_len in any::<u64>()) {
                let size = clamp_buf_size(blksize, sub_len);
                let size_u64 = size as u64;
                prop_assert!(size_u64 <= sub_len);
                prop_assert!(size_u64 <= MAX_READ_BUF_SIZE);
                prop_assert_eq!(size == 0, sub_len == 0);
                if sub_len >= MIN_READ_BUF_SIZE {
                    prop_assert!(size_u64 >= MIN_READ_BUF_SIZE);
                    prop_assert_eq!(size_u64 % MIN_READ_BUF_SIZE, 0);
                } else {
                    prop_assert_eq!(size_u64, sub_len);
                }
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
