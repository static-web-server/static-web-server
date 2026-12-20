// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Streaming response body adapter that populates the in-memory cache on completion.

use bytes::{Bytes, BytesMut};
use futures_util::Stream;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use crate::mem_cache::cache::{CACHE_STORE, MemFile, MemFileTempOpts};

/// Wraps a chunk stream and, on successful completion, inserts the full file
/// body into the global in-memory cache store.
///
/// Only use this stream for **full-file** responses (no `Range` header).
/// Range requests must use [`crate::fs::stream::FileStream`] directly so
/// partial content is never cached.
///
/// Files delivered in a single chunk skip allocating `mem_buf` and share the
/// yielded [`Bytes`] buffer via reference-counted clone instead of copying.
#[derive(Debug)]
pub(crate) struct MemCacheFileStream<S> {
    inner: S,
    /// Expected total byte length of the file. The cache is populated only
    /// when the accumulated byte count matches this value, guarding against
    /// truncated reads (e.g. a file modified mid-stream).
    file_size: usize,
    /// Metadata to attach to the cache entry. Taken on completion or error.
    mem_opts: Option<MemFileTempOpts>,
    /// Accumulator for multi-chunk files. Allocated lazily so single-chunk
    /// files avoid an extra buffer and copy.
    mem_buf: Option<BytesMut>,
    /// Whether at least one chunk has already been yielded.
    received_any: bool,
}

impl<S> MemCacheFileStream<S> {
    pub(crate) fn new(inner: S, mem_opts: MemFileTempOpts, file_size: usize) -> Self {
        Self {
            inner,
            file_size,
            mem_opts: Some(mem_opts),
            mem_buf: None,
            received_any: false,
        }
    }
}

impl<S: Stream<Item = io::Result<Bytes>> + Unpin> MemCacheFileStream<S> {
    fn poll_next_with(
        &mut self,
        cx: &mut Context<'_>,
        mut on_insert: impl FnMut(&mut Option<MemFileTempOpts>, Bytes),
    ) -> Poll<Option<io::Result<Bytes>>> {
        match Pin::new(&mut self.inner).poll_next(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => {
                // Safety net for zero-byte files (one `None` poll, no chunks)
                // or streams that reach EOF with a complete accumulator.
                if !self.received_any && self.file_size == 0 {
                    on_insert(&mut self.mem_opts, Bytes::new());
                } else {
                    try_insert_buf(
                        &mut self.mem_opts,
                        &mut self.mem_buf,
                        self.file_size,
                        on_insert,
                    );
                }
                self.mem_opts = None;
                self.mem_buf = None;
                Poll::Ready(None)
            }
            Poll::Ready(Some(Err(err))) => {
                self.mem_opts = None;
                self.mem_buf = None;
                Poll::Ready(Some(Err(err)))
            }
            Poll::Ready(Some(Ok(chunk))) => {
                if !self.received_any && chunk.len() == self.file_size {
                    self.received_any = true;
                    // Single-chunk fast path: share the `Bytes` buffer via
                    // refcount clone instead of copying into `mem_buf`.
                    on_insert(&mut self.mem_opts, chunk.clone());
                    return Poll::Ready(Some(Ok(chunk)));
                }
                self.received_any = true;
                if self.mem_opts.is_some() {
                    let mem_buf = self
                        .mem_buf
                        .get_or_insert_with(|| BytesMut::with_capacity(self.file_size));
                    mem_buf.extend_from_slice(&chunk);
                    // Insert eagerly on the last chunk: hyper HTTP/1.1 may
                    // finalize a `Content-Length` response without polling for
                    // a trailing `None`.
                    if mem_buf.len() >= self.file_size {
                        try_insert_buf(
                            &mut self.mem_opts,
                            &mut self.mem_buf,
                            self.file_size,
                            on_insert,
                        );
                        self.mem_opts = None;
                        self.mem_buf = None;
                    }
                }
                Poll::Ready(Some(Ok(chunk)))
            }
        }
    }
}

impl<S: Stream<Item = io::Result<Bytes>> + Unpin> Stream for MemCacheFileStream<S> {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::into_inner(self).poll_next_with(cx, insert_entry)
    }
}

/// Inserts `data` and `mem_opts` into the global cache store.
///
/// Calling this after `mem_opts` has already been taken is a no-op.
fn insert_entry(mem_opts: &mut Option<MemFileTempOpts>, data: Bytes) {
    let Some(opts) = mem_opts.take() else { return };
    let file_path = opts.file_path.as_str();
    tracing::debug!("file `{file_path}` inserted into in-memory cache store");
    let mem_file = Arc::new(MemFile::new(
        data,
        opts.content_type,
        opts.last_modified,
        opts.etag,
        opts.content_encoding,
        opts.variants,
    ));
    if let Some(store) = CACHE_STORE.get() {
        store.insert((file_path.into(), opts.content_encoding), mem_file);
    }
}

/// Freezes `mem_buf` and inserts it into the global cache store when its length
/// matches `file_size`. A different length indicates a truncated or mismatched
/// read and must not be cached.
fn try_insert_buf(
    mem_opts: &mut Option<MemFileTempOpts>,
    mem_buf: &mut Option<BytesMut>,
    file_size: usize,
    mut on_insert: impl FnMut(&mut Option<MemFileTempOpts>, Bytes),
) {
    let Some(buf) = mem_buf.as_ref() else { return };
    if buf.len() != file_size {
        return;
    }
    if let Some(buf) = mem_buf.take() {
        on_insert(mem_opts, buf.freeze());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exts::headers::ContentCoding;
    use crate::fs::stream::FileStream;
    use crate::handler_opts::RequestHandlerOpts;
    use crate::mem_cache::cache;
    use crate::settings::{Advanced, file::MemoryCache};
    use futures_util::future::poll_fn;
    use http::{HeaderMap, HeaderValue, Method};
    use http_body_util::BodyExt;
    use std::io::Cursor;
    use std::path::Path;

    fn ensure_cache_store() {
        let mut handler_opts = RequestHandlerOpts {
            advanced_opts: Some(Advanced {
                memory_cache: Some(MemoryCache {
                    capacity: Some(100),
                    ttl: Some(60),
                    tti: Some(60),
                    max_file_size: Some(1024),
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        cache::init(&mut handler_opts).unwrap();
    }

    fn temp_opts(path: &str) -> MemFileTempOpts {
        MemFileTempOpts::new(
            path.to_owned(),
            HeaderValue::from_static("application/octet-stream"),
            None,
            None,
            ContentCoding::IDENTITY,
            Box::default(),
        )
    }

    async fn drain_stream<S>(mut stream: S) -> io::Result<Vec<u8>>
    where
        S: Stream<Item = io::Result<Bytes>> + Unpin,
    {
        let mut out = Vec::new();
        while let Some(item) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
            out.extend_from_slice(&item?);
        }
        Ok(out)
    }

    async fn cached_bytes(path: &str) -> Option<Bytes> {
        let resp = cache::lookup(Path::new(path), &Method::GET, &HeaderMap::new(), false)?
            .expect("cached response");
        Some(resp.into_body().collect().await.unwrap().to_bytes())
    }

    #[tokio::test]
    async fn single_chunk_populates_cache_without_allocating_accumulator() {
        ensure_cache_store();
        let key = "/mem_stream_unit/single_chunk.bin";
        let payload = vec![0x7Au8; 4_096];
        let inner = FileStream::new(
            Cursor::new(payload.clone()),
            64 * 1024,
            payload.len() as u64,
        );
        let mut stream = MemCacheFileStream::new(inner, temp_opts(key), payload.len());

        let first = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&first[..], &payload[..]);
        // Single-chunk fast path never allocates `mem_buf` and inserts eagerly
        // before a trailing `None` poll.
        assert!(stream.mem_buf.is_none());
        assert_eq!(cached_bytes(key).await.as_deref(), Some(payload.as_slice()));

        assert!(
            poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn multi_chunk_accumulates_and_inserts_eagerly_on_last_chunk() {
        ensure_cache_store();
        let key = "/mem_stream_unit/multi_chunk.bin";
        let payload: Vec<u8> = (0..150_000).map(|i| (i % 251) as u8).collect();
        let inner = FileStream::new(
            Cursor::new(payload.clone()),
            64 * 1024,
            payload.len() as u64,
        );
        let mut stream = MemCacheFileStream::new(inner, temp_opts(key), payload.len());

        let mut received = Vec::new();
        for _ in 0..3 {
            let chunk = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
                .await
                .unwrap()
                .unwrap();
            received.extend_from_slice(&chunk);
        }
        assert_eq!(received, payload);
        // Inserted eagerly on the third chunk without requiring a 4th EOF poll.
        assert_eq!(cached_bytes(key).await.as_deref(), Some(payload.as_slice()));
    }

    #[tokio::test]
    async fn zero_byte_file_populates_cache_on_eof() {
        ensure_cache_store();
        let key = "/mem_stream_unit/empty.bin";
        let inner = FileStream::new(Cursor::new(Vec::<u8>::new()), 0, 0);
        let stream = MemCacheFileStream::new(inner, temp_opts(key), 0);

        let body = drain_stream(stream).await.unwrap();
        assert!(body.is_empty());
        assert_eq!(cached_bytes(key).await.as_deref(), Some(&[][..]));
    }

    #[tokio::test]
    async fn truncated_stream_is_not_cached() {
        ensure_cache_store();
        let key = "/mem_stream_unit/truncated.bin";
        let inner = FileStream::new(Cursor::new(b"partial".to_vec()), 1024, 1024);
        let stream = MemCacheFileStream::new(inner, temp_opts(key), 1024);

        let body = drain_stream(stream).await.unwrap();
        assert_eq!(body, b"partial");
        assert!(cached_bytes(key).await.is_none());
    }

    #[tokio::test]
    async fn errored_stream_is_not_cached() {
        struct ErrStream {
            sent_first: bool,
        }
        impl Stream for ErrStream {
            type Item = io::Result<Bytes>;
            fn poll_next(
                mut self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<Option<Self::Item>> {
                if !self.sent_first {
                    self.sent_first = true;
                    return Poll::Ready(Some(Ok(Bytes::from_static(b"part"))));
                }
                Poll::Ready(Some(Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "read failed",
                ))))
            }
        }

        ensure_cache_store();
        let key = "/mem_stream_unit/errored.bin";
        let stream = MemCacheFileStream::new(ErrStream { sent_first: false }, temp_opts(key), 8);

        let err = drain_stream(stream).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        assert!(cached_bytes(key).await.is_none());
    }

    mod prop_tests {
        use super::*;
        use proptest::prelude::*;
        use std::io::Read;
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
            fn prop_mem_cache_stream_inserts_iff_complete(
                payload in proptest::collection::vec(any::<u8>(), 0..=4_096),
                buf_size in 1usize..=1_024,
                file_size in 0usize..=5_000,
                step in 1usize..=512,
            ) {
                let reader = SteppedReader {
                    data: payload.clone(),
                    pos: 0,
                    step,
                };
                let inner = FileStream::new(reader, buf_size, file_size as u64);
                let mut stream = MemCacheFileStream::new(
                    inner,
                    temp_opts("/mem_stream_prop/item.bin"),
                    file_size,
                );
                let mut cx = Context::from_waker(Waker::noop());
                let mut emitted = Vec::new();
                let mut inserted: Option<Bytes> = None;
                let mut insert_count = 0usize;

                loop {
                    match stream.poll_next_with(&mut cx, |opts, data| {
                        if opts.take().is_some() {
                            insert_count += 1;
                            inserted = Some(data);
                        }
                    }) {
                        Poll::Ready(Some(Ok(chunk))) => emitted.extend_from_slice(&chunk),
                        Poll::Ready(Some(Err(err))) => {
                            prop_assert!(false, "unexpected error: {err}");
                        }
                        Poll::Ready(None) => break,
                        Poll::Pending => prop_assert!(false, "unexpected Pending"),
                    }
                }

                let expected_len = file_size.min(payload.len());
                prop_assert_eq!(&emitted, &payload[..expected_len]);

                if emitted.len() == file_size {
                    prop_assert_eq!(insert_count, 1);
                    prop_assert_eq!(inserted.as_deref(), Some(emitted.as_slice()));
                } else {
                    prop_assert_eq!(insert_count, 0);
                    prop_assert!(inserted.is_none());
                }
            }
        }
    }
}
