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
use std::task::{Context, Poll, ready};

use crate::mem_cache::cache::{CACHE_STORE, MemFile, MemFileTempOpts};

/// Wraps a chunk stream and inserts the full file body into the global
/// in-memory cache store once all of it has been streamed.
///
/// Only use this stream for **full-file** responses (no `Range` header).
/// Range requests must use [`crate::fs::stream::FileStream`] directly so
/// partial content is never cached.
#[derive(Debug)]
pub(crate) struct MemCacheFileStream<S> {
    inner: S,
    /// Expected total byte length of the file. A body of any other length is
    /// never cached, which guards against truncated reads (e.g. a file
    /// modified mid-stream).
    file_size: usize,
    /// Metadata to attach to the cache entry. Taken once the body is inserted
    /// or can no longer be cached.
    mem_opts: Option<MemFileTempOpts>,
    /// Accumulator for files delivered in more than one chunk.
    mem_buf: BytesMut,
}

impl<S> MemCacheFileStream<S> {
    pub(crate) fn new(inner: S, mem_opts: MemFileTempOpts, file_size: usize) -> Self {
        Self {
            inner,
            file_size,
            mem_opts: Some(mem_opts),
            mem_buf: BytesMut::new(),
        }
    }

    /// Adds `chunk` to the collected body and returns the cache entry once
    /// exactly `file_size` bytes have arrived.
    fn collect(&mut self, chunk: &Bytes) -> Option<(MemFileTempOpts, Bytes)> {
        self.mem_opts.as_ref()?;

        let len = self.mem_buf.len() + chunk.len();
        if len < self.file_size {
            // Reserves the whole body on the first chunk, a no-op afterwards
            self.mem_buf.reserve(self.file_size - self.mem_buf.len());
            self.mem_buf.extend_from_slice(chunk);
            return None;
        }

        let mem_opts = self.mem_opts.take()?;
        let mut mem_buf = std::mem::take(&mut self.mem_buf);
        if len > self.file_size {
            return None;
        }
        // A file delivered in one chunk shares its buffer instead of copying it
        if mem_buf.is_empty() {
            return Some((mem_opts, chunk.clone()));
        }
        mem_buf.extend_from_slice(chunk);
        Some((mem_opts, mem_buf.freeze()))
    }
}

impl<S: Stream<Item = io::Result<Bytes>> + Unpin> Stream for MemCacheFileStream<S> {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = Pin::into_inner(self);
        let item = ready!(Pin::new(&mut this.inner).poll_next(cx));
        let entry = match &item {
            // Inserted on the last chunk: hyper HTTP/1.1 may finalize a
            // `Content-Length` response without polling for a trailing `None`
            Some(Ok(chunk)) => this.collect(chunk),
            Some(Err(_)) => {
                this.mem_opts = None;
                None
            }
            // An empty file ends without yielding a chunk
            None => this.collect(&Bytes::new()),
        };
        if let Some((mem_opts, data)) = entry {
            insert_entry(mem_opts, data);
        }
        Poll::Ready(item)
    }
}

/// Inserts `data` with its metadata into the global cache store.
fn insert_entry(opts: MemFileTempOpts, data: Bytes) {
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
        // A single chunk is inserted eagerly, before a trailing `None` poll.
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
        ensure_cache_store();
        let key = "/mem_stream_unit/errored.bin";
        // The chunks after the error add up to the file size
        let inner = futures_util::stream::iter([
            Ok(Bytes::from_static(b"part")),
            Err(io::Error::new(io::ErrorKind::UnexpectedEof, "read failed")),
            Ok(Bytes::from_static(b"tail")),
        ]);
        let mut stream = MemCacheFileStream::new(inner, temp_opts(key), 8);

        let mut items = Vec::new();
        while let Some(item) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
            items.push(item.map_err(|err| err.kind()));
        }
        assert_eq!(
            items,
            [
                Ok(Bytes::from_static(b"part")),
                Err(io::ErrorKind::UnexpectedEof),
                Ok(Bytes::from_static(b"tail")),
            ]
        );
        assert!(cached_bytes(key).await.is_none());
    }

    #[test]
    fn collect_shares_single_chunk_buffer() {
        let chunk = Bytes::from(vec![0x7Au8; 4_096]);
        let mut stream = MemCacheFileStream::new((), temp_opts("/unused"), chunk.len());

        let (_, data) = stream.collect(&chunk).expect("complete body");
        assert_eq!(data.as_ptr(), chunk.as_ptr());
        assert_eq!(data.len(), chunk.len());
    }

    mod prop_tests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig {
                cases: 256, ..ProptestConfig::default()
            })]

            #[test]
            fn prop_collect_returns_body_iff_complete(
                payload in proptest::collection::vec(any::<u8>(), 0..=4_096),
                chunk_size in 1usize..=1_024,
                file_size in 0usize..=5_000,
            ) {
                let mut stream =
                    MemCacheFileStream::new((), temp_opts("/mem_stream_prop/item.bin"), file_size);

                // The chunks of the payload, then the empty one that stands for EOF
                let chunks = payload.chunks(chunk_size).chain([&[][..]]);
                let mut streamed = 0;
                let mut entries = Vec::new();
                // Whether the body already reached `file_size` or went past it
                let mut settled = false;
                for chunk in chunks {
                    streamed += chunk.len();
                    let entry = stream.collect(&Bytes::copy_from_slice(chunk));
                    let completes = !settled && streamed == file_size;
                    settled |= streamed >= file_size;
                    prop_assert_eq!(entry.is_some(), completes);
                    entries.extend(entry);
                }

                if let Some((_, data)) = entries.first() {
                    prop_assert_eq!(&data[..], &payload[..file_size]);
                }
                prop_assert!(entries.len() <= 1);
                if settled {
                    prop_assert!(stream.mem_opts.is_none());
                    prop_assert_eq!(stream.mem_buf.capacity(), 0);
                }
            }
        }
    }
}
