// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Module to transition files into HTTP responses.
//!

use headers::{ContentRange, ETag, HeaderMap, HeaderMapExt, LastModified};
use hyper::header::{ACCEPT_RANGES, CONTENT_TYPE, ETAG, HeaderName, HeaderValue};
use hyper::{Method, Response, StatusCode};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{Seek, SeekFrom};
use std::path::Path;

use crate::body::Body;
use crate::conditional_headers::{ConditionalBody, ConditionalHeaders, Validators};
use crate::fs::stream::{FileStream, optimal_buf_size};

pub(crate) use range::{BadRangeError, bytes_range};
pub(crate) mod range;

/// Pre-computed `HeaderValue` for `Accept-Ranges: bytes`.
///
/// Reused across all responses, avoids the per-request encode work that
/// `typed_insert(AcceptRanges::bytes())` would otherwise pay.
static ACCEPT_RANGES_BYTES: HeaderValue = HeaderValue::from_static("bytes");

/// Fallback content type used when `mime_guess` returns nothing.
static OCTET_STREAM: HeaderValue = HeaderValue::from_static("application/octet-stream");

thread_local! {
    /// Per-worker-thread cache mapping a file extension to its
    /// `Content-Type` `HeaderValue`.
    ///
    /// Profiling showed `mime_guess::from_path` (an extension lookup using
    /// case-insensitive comparison) plus the per-response
    /// `HeaderValue` construction were a noticeable hot spot on the
    /// no-cache path. Static-file workloads reuse a small set of
    /// extensions, so a thread-local hash map gives a high hit rate
    /// without any locking. `HeaderValue::clone` is cheap (it is either
    /// inline or `Arc`-backed internally).
    static CONTENT_TYPE_CACHE: RefCell<HashMap<Box<str>, HeaderValue>> =
        RefCell::new(HashMap::with_capacity(32));
}

/// Returns the `Content-Type` `HeaderValue` for the given file path,
/// using a per-thread cache keyed by the file extension.
pub(crate) fn content_type_for(path: &Path) -> HeaderValue {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    CONTENT_TYPE_CACHE.with(|cache| {
        if let Some(hv) = cache.borrow().get(ext) {
            return hv.clone();
        }
        let mime = mime_guess::from_ext(ext).first_or_octet_stream();
        let hv = HeaderValue::from_str(mime.essence_str()).unwrap_or_else(|_| OCTET_STREAM.clone());
        cache
            .borrow_mut()
            .insert(ext.to_owned().into_boxed_str(), hv.clone());
        hv
    })
}

/// Inserts a `HeaderName: HeaderValue` pair without the round-trip through
/// `HeaderMapExt::typed_insert`. The `typed_insert` helper internally builds
/// a transient `Vec<HeaderValue>` via the `Header::encode` trait method;
/// for headers we already have as a `HeaderValue` this is wasted work.
#[inline]
fn insert_raw(headers: &mut hyper::HeaderMap, name: HeaderName, value: HeaderValue) {
    headers.insert(name, value);
}

#[cfg(feature = "mem-cache")]
use crate::mem_cache::{
    cache::{MemCacheOpts, MemFileTempOpts, Representation},
    stream::MemCacheFileStream,
};

/// The file a [`response_body`] answers with.
///
/// `open` runs only when the response has content: a `304`, `412` or `416`
/// is decided from the metadata and never opens the file.
pub(crate) struct FileBody<F> {
    /// Opens the file, or fails with the status to answer.
    pub(crate) open: F,
    /// Emit the same status and headers as `GET` with an empty response
    /// body. The file is still opened so its errors match `GET`.
    pub(crate) head_only: bool,
}

/// Builds an HTTP response from file metadata and a [`FileBody`].
///
/// A `GET` streams the file contents (and populates the in-memory cache when
/// eligible); a `HEAD` emits the same headers with an empty body without
/// seeking or reading the file.
///
/// `representation` describes the bytes served (the file at `path` itself
/// or one of its pre-compressed variants) for the cache entry.
pub(crate) fn response_body(
    file_body: FileBody<impl FnOnce() -> Result<File, StatusCode>>,
    path: &Path,
    meta: &Metadata,
    conditionals: ConditionalHeaders,
    etag_enabled: bool,
    #[cfg(feature = "mem-cache")] memory_cache: Option<&MemCacheOpts>,
    #[cfg(feature = "mem-cache")] representation: Representation,
) -> Result<Response<Body>, StatusCode> {
    let mut len = meta.len();
    let (modified, etag) = file_validators(meta, etag_enabled);
    let (etag_typed, etag_value) = match etag.as_ref() {
        Some((t, v)) => (Some(t), Some(v)),
        None => (None, None),
    };

    let validators = Validators {
        last_modified: modified,
        etag: etag_typed,
        etag_value,
    };

    let range = match conditionals.check(validators) {
        ConditionalBody::NoBody(resp) => return Ok(resp),
        ConditionalBody::WithBody(range) => range,
    };

    let (start, end) = match bytes_range(range, len) {
        Ok(range) => range,
        Err(BadRangeError) => return Ok(range_not_satisfiable(len)),
    };

    let sub_len = end - start;
    let content_range = if sub_len != len {
        match ContentRange::bytes(start..end, len) {
            Ok(range) => Some(range),
            Err(err) => {
                tracing::error!("invalid content range error: {:?}", err);
                return Ok(range_not_satisfiable(len));
            }
        }
    } else {
        None
    };

    let content_type = content_type_for(path);
    let mut file = (file_body.open)()?;
    let body = if file_body.head_only {
        drop(file);
        crate::body::empty()
    } else {
        #[cfg(feature = "mem-cache")]
        let mem_opts = (sub_len == len)
            .then(|| {
                build_mem_cache_opts(
                    len,
                    path,
                    &content_type,
                    modified,
                    etag_value,
                    memory_cache,
                    representation,
                )
            })
            .flatten();

        if start > 0
            && let Err(err) = file.seek(SeekFrom::Start(start))
        {
            tracing::error!("seek file from start error: {:?}", err);
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        let stream = FileStream::new(file, optimal_buf_size(meta), sub_len);

        #[cfg(feature = "mem-cache")]
        let body = match mem_opts.zip(usize::try_from(len).ok()) {
            Some((mem_opts, file_size)) => {
                tracing::debug!(
                    "preparing `{}` to be inserted in-memory cache store",
                    mem_opts.file_path.as_str(),
                );
                crate::body::stream(MemCacheFileStream::new(stream, mem_opts, file_size))
            }
            None => crate::body::stream(stream),
        };

        #[cfg(not(feature = "mem-cache"))]
        let body = crate::body::stream(stream);

        body
    };

    let mut resp = Response::new(body);
    if let Some(content_range) = content_range {
        *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
        resp.headers_mut().typed_insert(content_range);
        len = sub_len;
    }

    resp.headers_mut()
        .insert(hyper::header::CONTENT_LENGTH, HeaderValue::from(len));
    insert_raw(resp.headers_mut(), CONTENT_TYPE, content_type);
    insert_raw(
        resp.headers_mut(),
        ACCEPT_RANGES,
        ACCEPT_RANGES_BYTES.clone(),
    );

    if let Some(last_modified) = modified {
        resp.headers_mut().typed_insert(last_modified);
    }
    if let Some(hv) = etag_value {
        insert_raw(resp.headers_mut(), ETAG, hv.clone());
    }

    Ok(resp)
}

/// Whether the conditional headers answer a request for the file with `meta`
/// without content (`304` or `412`), so that the file is never opened.
pub(crate) fn is_answered_without_content(
    method: &Method,
    headers: &HeaderMap<HeaderValue>,
    meta: &Metadata,
    etag_enabled: bool,
) -> bool {
    let (last_modified, etag) = file_validators(meta, etag_enabled);
    let validators = Validators {
        last_modified,
        etag: etag.as_ref().map(|(etag, _)| etag),
        etag_value: etag.as_ref().map(|(_, value)| value),
    };
    let conditionals = ConditionalHeaders::new(method, headers);
    matches!(conditionals.check(validators), ConditionalBody::NoBody(_))
}

/// Returns the `Last-Modified` and the weak `ETag` (built from `(mtime, size)`
/// when enabled) that a file is revalidated against.
fn file_validators(
    meta: &Metadata,
    etag_enabled: bool,
) -> (Option<LastModified>, Option<(ETag, HeaderValue)>) {
    // If the file's modified time is the UNIX epoch, then it's likely not valid and should
    // not be included in the Last-Modified header to avoid cache revalidation issues.
    let modified = meta
        .modified()
        .ok()
        .filter(|&t| t != std::time::UNIX_EPOCH)
        .map(LastModified::from);
    let etag = if etag_enabled {
        crate::etag::build_from_meta(meta)
    } else {
        None
    };
    (modified, etag)
}

#[cfg(feature = "mem-cache")]
fn build_mem_cache_opts(
    len: u64,
    path: &Path,
    content_type: &HeaderValue,
    modified: Option<LastModified>,
    etag_value: Option<&HeaderValue>,
    memory_cache: Option<&MemCacheOpts>,
    representation: Representation,
) -> Option<MemFileTempOpts> {
    let (Some(opts), Some(path_str)) = (memory_cache, path.to_str()) else {
        return None;
    };
    if len > opts.max_file_size {
        return None;
    }
    Some(MemFileTempOpts::new(
        path_str.to_owned(),
        content_type.clone(),
        modified,
        etag_value.cloned(),
        representation.content_encoding,
        if representation.compression_static {
            crate::compression_static::precompressed_variants(path)
        } else {
            Box::default()
        },
    ))
}

#[cold]
fn range_not_satisfiable(len: u64) -> Response<Body> {
    let mut resp = Response::new(crate::body::empty());
    *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
    resp.headers_mut()
        .typed_insert(ContentRange::unsatisfied_bytes(len));
    resp
}
