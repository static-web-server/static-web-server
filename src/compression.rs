// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Auto-compression module to compress responses body.
//!

// Part of the file is borrowed from <https://github.com/seanmonstar/warp/pull/513>*

#[cfg(any(feature = "compression", feature = "compression-brotli"))]
use async_compression::brotli::EncoderParams;
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
use async_compression::tokio::bufread::BrotliEncoder;
#[cfg(any(feature = "compression", feature = "compression-gzip"))]
use async_compression::tokio::bufread::GzipEncoder;
#[cfg(any(feature = "compression", feature = "compression-deflate"))]
use async_compression::tokio::bufread::ZlibEncoder;
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
use async_compression::tokio::bufread::ZstdEncoder;
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
use async_compression::zstd::CParameter;

use bytes::Bytes;
use headers::{ContentType, HeaderMap, HeaderMapExt, HeaderValue};
use http_body::{Body as _, Frame, SizeHint};
use http_body_util::BodyExt as _;
use hyper::{
    Method, Request, Response, StatusCode,
    header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE},
};
use mime_guess::Mime;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::io::{ReaderStream, StreamReader};

use crate::body::Body;
use crate::error_page;
use crate::exts::headers::{AcceptEncoding, ContentCoding};
use crate::exts::http::{MethodExt, append_vary_accept_encoding};
use crate::exts::mime::MimeExt;
use crate::handler_opts::RequestHandlerOpts;
use crate::settings::CompressionLevel;
use crate::{Error, Result};

/// Minimum response body size in bytes below which dynamic compression is skipped.
const MIN_COMPRESS_SIZE: u64 = 200;

#[cfg(any(feature = "compression", feature = "compression-brotli"))]
/// Minimum Brotli sliding window exponent (`1 KiB`, RFC 7932 §9.1).
const BROTLI_MIN_WINDOW_BITS: i32 = 10;
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
/// Maximum Brotli sliding window exponent (`4 MiB`).
const BROTLI_MAX_WINDOW_BITS: i32 = 22;
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
/// Maximum Brotli sliding window exponent of [`CompressionLevel::Default`] (`2 MiB`).
///
/// From a size hint of `1 MiB` on, Brotli takes a match table of `4 MiB` instead
/// of `512 KiB` at this level. The smaller window makes up for it.
const BROTLI_DEFAULT_LEVEL_MAX_WINDOW_BITS: i32 = 21;
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
/// Brotli sliding window exponent when `Content-Length` is absent (`256 KiB`).
const BROTLI_UNKNOWN_LEN_WINDOW_BITS: i32 = 18;
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
/// Backward distance gap reserved in a Brotli sliding window (`(1 << lgwin) - 16`, RFC 7932 §9.1).
const BROTLI_WINDOW_GAP: u64 = 16;

#[cfg(any(feature = "compression", feature = "compression-zstd"))]
/// Zstd level of [`CompressionLevel::Default`].
const ZSTD_DEFAULT_LEVEL: i32 = 3;
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
/// Minimum Zstd sliding window exponent (`1 KiB`, `ZSTD_WINDOWLOG_MIN`).
const ZSTD_MIN_WINDOW_LOG: u32 = 10;
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
/// Maximum Zstd sliding window exponent (`8 MiB`) that the HTTP `zstd` content coding allows (RFC 9659).
const ZSTD_MAX_WINDOW_LOG: u32 = 23;
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
/// Zstd sliding window exponent when `Content-Length` is absent (`256 KiB`).
const ZSTD_UNKNOWN_LEN_WINDOW_LOG: u32 = 18;

/// Limit on the number of dynamic compression encoders running at the same time.
#[derive(Clone, Debug)]
pub struct CompressionLimiter(Arc<Semaphore>);

impl CompressionLimiter {
    /// Creates a limit of `max` encoders, or `None` for no limit when `max` is `0`.
    ///
    /// Values above [`Semaphore::MAX_PERMITS`], for which [`Semaphore::new`]
    /// panics, are lowered to it.
    #[must_use]
    pub fn new(max: usize) -> Option<Self> {
        (max > 0).then(|| Self(Arc::new(Semaphore::new(max.min(Semaphore::MAX_PERMITS)))))
    }

    /// Takes a free encoder slot, which is released when the returned permit is dropped.
    fn try_acquire(&self) -> Option<OwnedSemaphorePermit> {
        self.0.clone().try_acquire_owned().ok()
    }

    /// Whether every encoder slot is taken.
    fn is_busy(&self) -> bool {
        self.0.available_permits() == 0
    }
}

/// Compressed response body that keeps its encoder slot until it is dropped.
struct PermitBody {
    // Declared first, so the encoder is freed before its slot is released
    inner: Body,
    _permit: OwnedSemaphorePermit,
}

impl http_body::Body for PermitBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// Makes a compressed response keep the encoder slot it was given, if any.
fn hold_permit(resp: Response<Body>, permit: Option<OwnedSemaphorePermit>) -> Response<Body> {
    let Some(permit) = permit else {
        return resp;
    };
    resp.map(|inner| {
        PermitBody {
            inner,
            _permit: permit,
        }
        .boxed()
    })
}

/// Parses `Content-Length` as bytes when present and valid.
fn content_length(headers: &HeaderMap<HeaderValue>) -> Option<u64> {
    headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
}

/// Smallest `n` such that `2^n >= len`.
#[cfg(any(
    feature = "compression",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
fn ceil_log2(len: u64) -> u32 {
    u64::BITS - len.saturating_sub(1).leading_zeros()
}

/// Computes the Brotli sliding window exponent (`lgwin`) for a response of
/// `content_length` bytes (`18` when unknown) compressed at `level`, clamped to
/// `10..=21` at the default level and to `10..=22` at the others.
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
fn brotli_window_bits(level: CompressionLevel, content_length: Option<u64>) -> i32 {
    let Some(len) = content_length else {
        return BROTLI_UNKNOWN_LEN_WINDOW_BITS;
    };
    let max_window_bits = match level {
        CompressionLevel::Default => BROTLI_DEFAULT_LEVEL_MAX_WINDOW_BITS,
        CompressionLevel::Fastest | CompressionLevel::Best => BROTLI_MAX_WINDOW_BITS,
    };
    ceil_log2(len.saturating_add(BROTLI_WINDOW_GAP))
        .cast_signed()
        .clamp(BROTLI_MIN_WINDOW_BITS, max_window_bits)
}

/// Returns the `windowLog`, `chainLog` and `hashLog` that Zstd uses at `level`
/// for a source of unknown size, and whether the level's strategy is a binary
/// tree (levels 1, [`ZSTD_DEFAULT_LEVEL`] and 22 of `ZSTD_defaultCParameters`).
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
fn zstd_level_params(level: CompressionLevel) -> (u32, u32, u32, bool) {
    match level {
        CompressionLevel::Fastest => (19, 13, 14, false),
        CompressionLevel::Default => (21, 16, 17, false),
        CompressionLevel::Best => (27, 27, 25, true),
    }
}

/// Computes the Zstd `windowLog`, `chainLog` and `hashLog` for a response of
/// `content_length` bytes (`256 KiB` when unknown) compressed at `level`.
///
/// Zstd fits the window and its two tables to the source only when it knows
/// the source size (`ZSTD_adjustCParams_internal`), which a streaming encoder
/// never does: every response gets what the level lists for an unbounded
/// source, `640 MiB` of tables at level 22. This applies the same rule from
/// `Content-Length`, so no value is ever above the level's own, and keeps the
/// window within [`ZSTD_MAX_WINDOW_LOG`].
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
fn zstd_params(level: CompressionLevel, content_length: Option<u64>) -> [CParameter; 3] {
    let (window_log, chain_log, hash_log, binary_tree) = zstd_level_params(level);
    let window_log = content_length
        .map_or(ZSTD_UNKNOWN_LEN_WINDOW_LOG, ceil_log2)
        .clamp(ZSTD_MIN_WINDOW_LOG, window_log.min(ZSTD_MAX_WINDOW_LOG));
    // A binary tree keeps two chain entries per position of the window
    let chain_log = chain_log.min(window_log + u32::from(binary_tree));
    let hash_log = hash_log.min(window_log + 1);
    [
        CParameter::window_log(window_log),
        CParameter::chain_log(chain_log),
        CParameter::hash_log(hash_log),
    ]
}

/// List of encodings that can be handled given enabled features.
const AVAILABLE_ENCODINGS: &[ContentCoding] = &[
    #[cfg(any(feature = "compression", feature = "compression-deflate"))]
    ContentCoding::DEFLATE,
    #[cfg(any(feature = "compression", feature = "compression-gzip"))]
    ContentCoding::GZIP,
    #[cfg(any(feature = "compression", feature = "compression-brotli"))]
    ContentCoding::BROTLI,
    #[cfg(any(feature = "compression", feature = "compression-zstd"))]
    ContentCoding::ZSTD,
];

/// Initializes dynamic compression with default unlimited size and concurrency.
pub fn init(enabled: bool, level: CompressionLevel, handler_opts: &mut RequestHandlerOpts) {
    init_with_limits(enabled, level, 0, 0, handler_opts);
}

/// Initializes dynamic compression with optional size and concurrency limits.
pub(crate) fn init_with_limits(
    enabled: bool,
    level: CompressionLevel,
    max_size: u64,
    max_concurrent: usize,
    handler_opts: &mut RequestHandlerOpts,
) {
    handler_opts.compression = enabled;
    handler_opts.compression_level = level;
    handler_opts.compression_max_size = max_size;
    handler_opts.compression_limiter = CompressionLimiter::new(max_concurrent);

    const FORMATS: &[&str] = &[
        #[cfg(any(feature = "compression", feature = "compression-deflate"))]
        "deflate",
        #[cfg(any(feature = "compression", feature = "compression-gzip"))]
        "gzip",
        #[cfg(any(feature = "compression", feature = "compression-brotli"))]
        "brotli",
        #[cfg(any(feature = "compression", feature = "compression-zstd"))]
        "zstd",
    ];
    tracing::info!(
        enabled,
        formats = %FORMATS.join(","),
        compression_level = ?level,
        max_size,
        max_concurrent,
        "auto compression"
    );
}

/// Post-processing to dynamically compress the response if necessary.
pub(crate) fn post_process<T>(
    opts: &RequestHandlerOpts,
    req: &Request<T>,
    mut resp: Response<Body>,
) -> Result<Response<Body>, Error> {
    if !opts.compression {
        return Ok(resp);
    }

    let is_precompressed = resp.headers().get(CONTENT_ENCODING).is_some();
    if is_precompressed {
        return Ok(resp);
    }

    // Compression content encoding varies so use a `Vary` header
    append_vary_accept_encoding(&mut resp);

    // Auto compression based on the `Accept-Encoding` header
    match auto_with_limits(
        req.method(),
        req.headers(),
        opts.compression_level,
        opts.compression_max_size,
        opts.compression_limiter.as_ref(),
        resp,
    ) {
        Ok(resp) => Ok(resp),
        Err(err) => {
            tracing::error!("error during body compression: {:?}", err);
            error_page::error_response(
                req.uri(),
                req.method(),
                &StatusCode::INTERNAL_SERVER_ERROR,
                &opts.page404,
                &opts.page50x,
            )
        }
    }
}

/// Create a wrapping handler that compresses the Body of a [`hyper::Response`]
/// using gzip, `deflate`, `brotli` or `zstd` if is specified in the `Accept-Encoding` header, adding
/// `content-encoding: <coding>` to the Response's [`HeaderMap`].
/// It also provides the ability to apply compression for text-based MIME types only.
pub fn auto(
    method: &Method,
    headers: &HeaderMap<HeaderValue>,
    level: CompressionLevel,
    resp: Response<Body>,
) -> Result<Response<Body>> {
    auto_with_limits(method, headers, level, 0, None, resp)
}

/// Dynamically compresses a response body while enforcing optional size and
/// concurrency bounds.
///
/// Responses whose known `Content-Length` exceeds `max_size` (when `max_size > 0`)
/// or that arrive while all `limiter` slots are occupied are returned uncompressed.
/// A `HEAD` response takes no slot.
pub fn auto_with_limits(
    method: &Method,
    headers: &HeaderMap<HeaderValue>,
    level: CompressionLevel,
    max_size: u64,
    limiter: Option<&CompressionLimiter>,
    resp: Response<Body>,
) -> Result<Response<Body>> {
    // Skip compression for OPTIONS requests
    if method.is_options() {
        return Ok(resp);
    }

    // Skip compression for partial content: `Content-Range` counts bytes of the
    // identity representation, so the selected range must be sent unencoded
    if resp.status() == StatusCode::PARTIAL_CONTENT || resp.headers().contains_key(CONTENT_RANGE) {
        return Ok(resp);
    }

    // A `Content-Encoding` on a response without content describes nothing,
    // and caches merge the header fields of a `304` into the stored response
    if !has_content(method, &resp) {
        return Ok(resp);
    }

    // Compress response based on Accept-Encoding header
    if let Some(encoding) = get_preferred_encoding(headers) {
        tracing::trace!(
            "preferred encoding selected from the accept-encoding header: {:?}",
            encoding
        );

        // Skip compression for non-text-based MIME types
        if let Some(content_type) = resp.headers().typed_get::<ContentType>()
            && !Mime::from(content_type).is_compressible()
        {
            return Ok(resp);
        }

        // Skip compression for responses outside the configured size range
        if let Some(len) = content_length(resp.headers()) {
            if len < MIN_COMPRESS_SIZE {
                tracing::trace!(
                    "skipping compression: content-length ({len}) below minimum ({MIN_COMPRESS_SIZE})",
                );
                return Ok(resp);
            }
            if max_size > 0 && len > max_size {
                tracing::trace!(
                    "skipping compression: content-length ({len}) above maximum ({max_size})",
                );
                return Ok(resp);
            }
        }

        // A HEAD response has no content: send the header fields of the GET
        // response (RFC 9110, section 9.3.2) without encoding a body. The body
        // is dropped too, or hyper derives the identity length from its size.
        // It takes no encoder slot, but its GET response isn't encoded while
        // they are all busy
        if method.is_head() {
            if limiter.is_some_and(CompressionLimiter::is_busy) {
                tracing::debug!("skipping compression: all encoder slots are busy");
                return Ok(resp);
            }
            let (mut head, _) = resp.into_parts();
            let header = create_encoding_header(head.headers.remove(CONTENT_ENCODING), encoding);
            head.headers.remove(CONTENT_LENGTH);
            head.headers.insert(CONTENT_ENCODING, header);
            return Ok(Response::from_parts(head, crate::body::empty()));
        }

        let permit = match limiter.map(CompressionLimiter::try_acquire) {
            Some(None) => {
                tracing::debug!("skipping compression: all encoder slots are busy");
                return Ok(resp);
            }
            permit => permit.flatten(),
        };

        #[cfg(any(feature = "compression", feature = "compression-gzip"))]
        if encoding == ContentCoding::GZIP {
            let (head, body) = resp.into_parts();
            return Ok(hold_permit(gzip(head, body, level), permit));
        }

        #[cfg(any(feature = "compression", feature = "compression-deflate"))]
        if encoding == ContentCoding::DEFLATE {
            let (head, body) = resp.into_parts();
            return Ok(hold_permit(deflate(head, body, level), permit));
        }

        #[cfg(any(feature = "compression", feature = "compression-brotli"))]
        if encoding == ContentCoding::BROTLI {
            let (head, body) = resp.into_parts();
            return Ok(hold_permit(brotli(head, body, level), permit));
        }

        #[cfg(any(feature = "compression", feature = "compression-zstd"))]
        if encoding == ContentCoding::ZSTD {
            let (head, body) = resp.into_parts();
            return Ok(hold_permit(zstd(head, body, level), permit));
        }

        tracing::trace!(
            "no compression feature matched the preferred encoding, probably not enabled or unsupported"
        );
    }

    Ok(resp)
}

/// Whether the response has content to encode. `1xx`, `204` and `304` never
/// have any. A `HEAD` body is always empty, so it counts as content only when
/// it declares the length of its `GET` counterpart.
fn has_content(method: &Method, resp: &Response<Body>) -> bool {
    let status = resp.status();
    if status.is_informational()
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED
    {
        return false;
    }
    if method.is_head() {
        return resp.headers().contains_key(CONTENT_LENGTH);
    }
    !resp.body().is_end_stream()
}

/// Create a wrapping handler that compresses the Body of a [`Response`].
/// using gzip, adding `content-encoding: gzip` to the Response's [`HeaderMap`].
#[cfg(any(feature = "compression", feature = "compression-gzip"))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(feature = "compression", feature = "compression-gzip")))
)]
pub fn gzip(
    mut head: http::response::Parts,
    body: Body,
    level: CompressionLevel,
) -> Response<Body> {
    const DEFAULT_COMPRESSION_LEVEL: i32 = 4;

    tracing::trace!("compressing response body on the fly using GZIP");

    let level = level.into_algorithm_level(DEFAULT_COMPRESSION_LEVEL);
    let body = crate::body::stream(ReaderStream::new(GzipEncoder::with_quality(
        StreamReader::new(body.into_data_stream()),
        level,
    )));
    let header = create_encoding_header(head.headers.remove(CONTENT_ENCODING), ContentCoding::GZIP);
    head.headers.remove(CONTENT_LENGTH);
    head.headers.insert(CONTENT_ENCODING, header);
    Response::from_parts(head, body)
}

/// Create a wrapping handler that compresses the Body of a [`Response`].
/// using the zlib format (the HTTP deflate coding, RFC 1950), adding `content-encoding: deflate`
/// to the Response's [`HeaderMap`].
#[cfg(any(feature = "compression", feature = "compression-deflate"))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(feature = "compression", feature = "compression-deflate")))
)]
pub fn deflate(
    mut head: http::response::Parts,
    body: Body,
    level: CompressionLevel,
) -> Response<Body> {
    const DEFAULT_COMPRESSION_LEVEL: i32 = 4;

    tracing::trace!("compressing response body on the fly using DEFLATE (zlib)");

    let level = level.into_algorithm_level(DEFAULT_COMPRESSION_LEVEL);
    let body = crate::body::stream(ReaderStream::new(ZlibEncoder::with_quality(
        StreamReader::new(body.into_data_stream()),
        level,
    )));
    let header = create_encoding_header(
        head.headers.remove(CONTENT_ENCODING),
        ContentCoding::DEFLATE,
    );
    head.headers.remove(CONTENT_LENGTH);
    head.headers.insert(CONTENT_ENCODING, header);
    Response::from_parts(head, body)
}

/// Create a wrapping handler that compresses the Body of a [`Response`].
/// using brotli, adding `content-encoding: br` to the Response's [`HeaderMap`].
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(feature = "compression", feature = "compression-brotli")))
)]
pub fn brotli(
    mut head: http::response::Parts,
    body: Body,
    level: CompressionLevel,
) -> Response<Body> {
    const DEFAULT_COMPRESSION_LEVEL: i32 = 4;

    tracing::trace!("compressing response body on the fly using BROTLI");

    let len = content_length(&head.headers);
    let window_bits = brotli_window_bits(level, len);
    let level = level.into_algorithm_level(DEFAULT_COMPRESSION_LEVEL);
    let mut params = EncoderParams::default()
        .quality(level)
        .window_size(window_bits);
    if let Some(len) = len {
        params = params.size_hint(usize::try_from(len).unwrap_or(usize::MAX));
    }
    let body = crate::body::stream(ReaderStream::new(BrotliEncoder::with_params(
        StreamReader::new(body.into_data_stream()),
        params,
    )));
    let header =
        create_encoding_header(head.headers.remove(CONTENT_ENCODING), ContentCoding::BROTLI);
    head.headers.remove(CONTENT_LENGTH);
    head.headers.insert(CONTENT_ENCODING, header);
    Response::from_parts(head, body)
}

/// Create a wrapping handler that compresses the Body of a [`Response`].
/// using zstd, adding `content-encoding: zstd` to the Response's [`HeaderMap`].
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(feature = "compression", feature = "compression-zstd")))
)]
pub fn zstd(
    mut head: http::response::Parts,
    body: Body,
    level: CompressionLevel,
) -> Response<Body> {
    tracing::trace!("compressing response body on the fly using ZSTD");

    let params = zstd_params(level, content_length(&head.headers));
    let level = level.into_algorithm_level(ZSTD_DEFAULT_LEVEL);
    let body = crate::body::stream(ReaderStream::new(ZstdEncoder::with_quality_and_params(
        StreamReader::new(body.into_data_stream()),
        level,
        &params,
    )));
    let header = create_encoding_header(head.headers.remove(CONTENT_ENCODING), ContentCoding::ZSTD);
    head.headers.remove(CONTENT_LENGTH);
    head.headers.insert(CONTENT_ENCODING, header);
    Response::from_parts(head, body)
}

/// Given an optional existing encoding header, appends to the existing or creates a new one.
pub fn create_encoding_header(existing: Option<HeaderValue>, coding: ContentCoding) -> HeaderValue {
    if let Some(val) = existing
        && let Ok(str_val) = val.to_str()
    {
        return HeaderValue::from_str(&[str_val, ", ", coding.as_str()].concat())
            .unwrap_or_else(|_| coding.into());
    }
    coding.into()
}

/// Try to get the preferred `content-encoding` via the `accept-encoding` header.
#[inline(always)]
pub fn get_preferred_encoding(headers: &HeaderMap<HeaderValue>) -> Option<ContentCoding> {
    if let Some(ref accept_encoding) = headers.typed_get::<AcceptEncoding>() {
        tracing::trace!("request with accept-encoding header: {:?}", accept_encoding);

        for encoding in accept_encoding.sorted_encodings() {
            if AVAILABLE_ENCODINGS.contains(&encoding) {
                return Some(encoding);
            }
        }
    }
    None
}

/// Get the `content-encodings` via the `accept-encoding` header.
#[inline(always)]
pub fn get_encodings(headers: &HeaderMap<HeaderValue>) -> Vec<ContentCoding> {
    if let Some(ref accept_encoding) = headers.typed_get::<AcceptEncoding>() {
        tracing::trace!("request with accept-encoding header: {:?}", accept_encoding);

        return accept_encoding
            .sorted_encodings()
            .filter(|encoding| AVAILABLE_ENCODINGS.contains(encoding))
            .collect::<Vec<_>>();
    }
    vec![]
}

#[cfg(test)]
#[cfg(any(feature = "compression", feature = "compression-gzip"))]
mod tests {
    use super::*;
    use crate::body;
    use crate::settings::CompressionLevel;
    use http::header::{ACCEPT_ENCODING, CONTENT_TYPE};
    use hyper::{Method, Response};

    /// Build a `Response<Body>` with a text content-type header,
    /// a content-length header, and a body of `size` bytes.
    fn text_response_with_size(size: u64) -> Response<Body> {
        let body = body::full(vec![b'x'; usize::try_from(size).unwrap()]);
        let mut resp = Response::new(body);
        resp.headers_mut()
            .insert(CONTENT_TYPE, "text/html".parse().unwrap());
        resp.headers_mut()
            .insert(CONTENT_LENGTH, size.to_string().parse().unwrap());
        resp
    }

    /// Build a `Response<Body>` without any `Content-Length` header.
    fn text_response_without_length() -> Response<Body> {
        let body = body::full(b"hello world".as_slice());
        let mut resp = Response::new(body);
        resp.headers_mut()
            .insert(CONTENT_TYPE, "text/html".parse().unwrap());
        resp
    }

    /// Build a simple GET `HeaderMap` with an Accept-Encoding: gzip header.
    fn accept_gzip_headers() -> HeaderMap<HeaderValue> {
        let mut h = HeaderMap::new();
        h.insert(ACCEPT_ENCODING, "gzip".parse().unwrap());
        h
    }

    // Minimum-size threshold tests

    #[test]
    fn small_response_below_threshold_is_not_compressed() {
        let resp = text_response_with_size(MIN_COMPRESS_SIZE - 1);
        let headers = accept_gzip_headers();
        let result = auto(&Method::GET, &headers, CompressionLevel::Default, resp).unwrap();
        // no content-encoding should be set
        assert!(
            result.headers().get(CONTENT_ENCODING).is_none(),
            "responses below {MIN_COMPRESS_SIZE} bytes must not be compressed"
        );
    }

    #[test]
    fn response_at_threshold_is_compressed() {
        let resp = text_response_with_size(MIN_COMPRESS_SIZE);
        let headers = accept_gzip_headers();
        let result = auto(&Method::GET, &headers, CompressionLevel::Default, resp).unwrap();
        assert!(
            result.headers().get(CONTENT_ENCODING).is_some(),
            "responses at exactly {MIN_COMPRESS_SIZE} bytes must be compressed"
        );
    }

    #[test]
    fn response_above_threshold_is_compressed() {
        let resp = text_response_with_size(MIN_COMPRESS_SIZE + 1);
        let headers = accept_gzip_headers();
        let result = auto(&Method::GET, &headers, CompressionLevel::Default, resp).unwrap();
        assert!(
            result.headers().get(CONTENT_ENCODING).is_some(),
            "responses above {MIN_COMPRESS_SIZE} bytes must be compressed"
        );
    }

    #[test]
    fn response_without_content_length_is_compressed() {
        let resp = text_response_without_length();
        let headers = accept_gzip_headers();
        let result = auto(&Method::GET, &headers, CompressionLevel::Default, resp).unwrap();
        assert!(
            result.headers().get(CONTENT_ENCODING).is_some(),
            "responses without Content-Length must still be compressed (safe default)"
        );
    }

    #[test]
    fn small_response_head_method_is_not_compressed() {
        let resp = text_response_with_size(MIN_COMPRESS_SIZE - 1);
        let headers = accept_gzip_headers();
        let result = auto(&Method::HEAD, &headers, CompressionLevel::Default, resp).unwrap();
        assert!(
            result.headers().get(CONTENT_ENCODING).is_none(),
            "a HEAD response below the size threshold gets no content-encoding, as its GET response"
        );
    }

    #[test]
    fn response_without_content_is_not_compressed() {
        let headers = accept_gzip_headers();
        for method in [Method::GET, Method::HEAD] {
            for status in [
                StatusCode::CONTINUE,
                StatusCode::NO_CONTENT,
                StatusCode::NOT_MODIFIED,
            ] {
                let mut resp = text_response_with_size(MIN_COMPRESS_SIZE);
                *resp.status_mut() = status;
                let result = auto(&method, &headers, CompressionLevel::Default, resp).unwrap();
                assert!(
                    result.headers().get(CONTENT_ENCODING).is_none(),
                    "{method} {status}"
                );
            }

            // An empty body without a length, like a `308` or `412`
            let mut resp = Response::new(body::empty());
            *resp.status_mut() = StatusCode::PERMANENT_REDIRECT;
            let result = auto(&method, &headers, CompressionLevel::Default, resp).unwrap();
            assert!(result.headers().get(CONTENT_ENCODING).is_none(), "{method}");
        }
    }

    #[test]
    fn head_response_with_content_length_is_compressed() {
        // A full body, as the memory cache gives, has an exact size hint that
        // hyper would send as the `Content-Length` of the identity content
        let resp = text_response_with_size(MIN_COMPRESS_SIZE);
        let headers = accept_gzip_headers();
        let result = auto(&Method::HEAD, &headers, CompressionLevel::Default, resp).unwrap();
        assert_eq!(result.headers()[CONTENT_ENCODING], "gzip");
        assert!(result.headers().get(CONTENT_LENGTH).is_none());
        assert!(result.body().is_end_stream());
    }

    #[test]
    fn non_compressible_content_type_is_not_compressed() {
        let size = MIN_COMPRESS_SIZE + 100;
        let body = body::full(vec![b'x'; usize::try_from(size).unwrap()]);
        let mut resp = Response::new(body);
        resp.headers_mut()
            .insert(CONTENT_TYPE, "image/png".parse().unwrap());
        resp.headers_mut()
            .insert(CONTENT_LENGTH, size.to_string().parse().unwrap());
        let headers = accept_gzip_headers();
        let result = auto(&Method::GET, &headers, CompressionLevel::Default, resp).unwrap();
        assert!(
            result.headers().get(CONTENT_ENCODING).is_none(),
            "non-compressible content-types are never compressed"
        );
    }

    // Max-size limit tests

    #[test]
    fn max_size_zero_disables_upper_bound() {
        let resp = text_response_with_size(64 * 1024);
        let headers = accept_gzip_headers();
        let result = auto_with_limits(
            &Method::GET,
            &headers,
            CompressionLevel::Default,
            0,
            None,
            resp,
        )
        .unwrap();
        assert_eq!(result.headers()[CONTENT_ENCODING], "gzip");
    }

    #[test]
    fn response_above_max_size_is_not_compressed() {
        let max_size = 1024u64;
        let headers = accept_gzip_headers();
        for method in [Method::GET, Method::HEAD] {
            let resp = text_response_with_size(max_size + 1);
            let result = auto_with_limits(
                &method,
                &headers,
                CompressionLevel::Default,
                max_size,
                None,
                resp,
            )
            .unwrap();
            assert!(
                result.headers().get(CONTENT_ENCODING).is_none(),
                "{method} response above max_size must not be compressed"
            );
            assert_eq!(
                result.headers()[CONTENT_LENGTH],
                (max_size + 1).to_string(),
                "{method} response must keep identity Content-Length"
            );
        }
    }

    #[test]
    fn response_at_max_size_is_compressed() {
        let max_size = 1024u64;
        let headers = accept_gzip_headers();
        for method in [Method::GET, Method::HEAD] {
            let resp = text_response_with_size(max_size);
            let result = auto_with_limits(
                &method,
                &headers,
                CompressionLevel::Default,
                max_size,
                None,
                resp,
            )
            .unwrap();
            assert_eq!(
                result.headers()[CONTENT_ENCODING],
                "gzip",
                "{method} response at exact max_size must be compressed"
            );
            assert!(result.headers().get(CONTENT_LENGTH).is_none());
        }
    }

    #[test]
    fn response_without_content_length_is_compressed_even_with_max_size() {
        let resp = text_response_without_length();
        let headers = accept_gzip_headers();
        let result = auto_with_limits(
            &Method::GET,
            &headers,
            CompressionLevel::Default,
            512,
            None,
            resp,
        )
        .unwrap();
        assert_eq!(result.headers()[CONTENT_ENCODING], "gzip");
    }

    // Concurrency limiter tests

    #[test]
    fn compression_limiter_zero_means_unlimited() {
        assert!(CompressionLimiter::new(0).is_none());
    }

    #[tokio::test]
    async fn compression_limiter_bypasses_when_saturated_and_releases_on_drain() {
        let limiter = CompressionLimiter::new(1).unwrap();
        let headers = accept_gzip_headers();
        assert_eq!(limiter.0.available_permits(), 1);

        let first = auto_with_limits(
            &Method::GET,
            &headers,
            CompressionLevel::Default,
            0,
            Some(&limiter),
            text_response_with_size(1024),
        )
        .unwrap();
        assert_eq!(first.headers()[CONTENT_ENCODING], "gzip");
        assert_eq!(limiter.0.available_permits(), 0);

        // Second GET while the first encoder is active falls back to identity
        let second = auto_with_limits(
            &Method::GET,
            &headers,
            CompressionLevel::Default,
            0,
            Some(&limiter),
            text_response_with_size(1024),
        )
        .unwrap();
        assert!(second.headers().get(CONTENT_ENCODING).is_none());
        assert_eq!(second.headers()[CONTENT_LENGTH], "1024");
        let second_bytes = second.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(second_bytes.len(), 1024);

        // HEAD has the header fields of that GET response
        let head = auto_with_limits(
            &Method::HEAD,
            &headers,
            CompressionLevel::Default,
            0,
            Some(&limiter),
            text_response_with_size(1024),
        )
        .unwrap();
        assert!(head.headers().get(CONTENT_ENCODING).is_none());
        assert_eq!(head.headers()[CONTENT_LENGTH], "1024");

        // Draining the first response releases the encoder and its permit
        let first_bytes = first.into_body().collect().await.unwrap().to_bytes();
        assert!(!first_bytes.is_empty());
        assert_eq!(limiter.0.available_permits(), 1);

        // HEAD is encoded again, and takes no slot
        let head = auto_with_limits(
            &Method::HEAD,
            &headers,
            CompressionLevel::Default,
            0,
            Some(&limiter),
            text_response_with_size(1024),
        )
        .unwrap();
        assert_eq!(head.headers()[CONTENT_ENCODING], "gzip");
        assert!(head.headers().get(CONTENT_LENGTH).is_none());
        assert!(head.body().is_end_stream());
        assert_eq!(limiter.0.available_permits(), 1);

        // Subsequent GET compresses again
        let third = auto_with_limits(
            &Method::GET,
            &headers,
            CompressionLevel::Default,
            0,
            Some(&limiter),
            text_response_with_size(1024),
        )
        .unwrap();
        assert_eq!(third.headers()[CONTENT_ENCODING], "gzip");
        drop(third);
        assert_eq!(limiter.0.available_permits(), 1);
    }

    #[test]
    fn compression_limiter_releases_slot_when_body_dropped_early() {
        let limiter = CompressionLimiter::new(1).unwrap();
        let headers = accept_gzip_headers();
        let resp = auto_with_limits(
            &Method::GET,
            &headers,
            CompressionLevel::Default,
            0,
            Some(&limiter),
            text_response_with_size(1024),
        )
        .unwrap();
        assert_eq!(limiter.0.available_permits(), 0);
        drop(resp);
        assert_eq!(limiter.0.available_permits(), 1);
    }
}

#[cfg(test)]
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
mod brotli_tests {
    use super::*;
    use crate::body;
    use async_compression::tokio::bufread::BrotliDecoder;
    use http::header::CONTENT_TYPE;
    use hyper::Response;
    use tokio::io::AsyncReadExt as _;

    const LEVELS: [CompressionLevel; 3] = [
        CompressionLevel::Fastest,
        CompressionLevel::Default,
        CompressionLevel::Best,
    ];

    /// Decodes the RFC 7932 §9.1 `WBITS` (`lgwin`) header from the start of a Brotli stream.
    fn parse_brotli_wbits(encoded: &[u8]) -> i32 {
        let first = encoded[0];
        if first & 1 == 0 {
            return 16;
        }
        let n = (first >> 1) & 0x7;
        if n != 0 {
            return 17 + i32::from(n);
        }
        let m = (first >> 4) & 0x7;
        if m == 0 {
            return 17;
        }
        8 + i32::from(m)
    }

    async fn brotli_decode(encoded: &[u8]) -> Vec<u8> {
        let mut decoded = Vec::new();
        BrotliDecoder::new(encoded)
            .read_to_end(&mut decoded)
            .await
            .expect("brotli stream must decode cleanly");
        decoded
    }

    fn sample_bytes(len: usize) -> Vec<u8> {
        let pattern =
            b"function render(id) { return `<section data-id=\"${id}\">hello</section>`; }\n";
        pattern.iter().copied().cycle().take(len).collect()
    }

    #[test]
    fn brotli_window_bits_derives_from_content_length() {
        for level in LEVELS {
            assert_eq!(brotli_window_bits(level, None), 18);
            assert_eq!(brotli_window_bits(level, Some(0)), 10);
            assert_eq!(brotli_window_bits(level, Some(200)), 10);
            assert_eq!(brotli_window_bits(level, Some(1008)), 10);
            assert_eq!(brotli_window_bits(level, Some(1009)), 11);
            assert_eq!(brotli_window_bits(level, Some(4096)), 13);
            assert_eq!(brotli_window_bits(level, Some(65_536)), 17);
            assert_eq!(brotli_window_bits(level, Some((1 << 21) - 16)), 21);
        }
    }

    #[test]
    fn brotli_window_bits_max_depends_on_the_level() {
        for len in [1 << 21, 1 << 22, u64::MAX] {
            assert_eq!(brotli_window_bits(CompressionLevel::Fastest, Some(len)), 22);
            assert_eq!(brotli_window_bits(CompressionLevel::Default, Some(len)), 21);
            assert_eq!(brotli_window_bits(CompressionLevel::Best, Some(len)), 22);
        }
    }

    #[tokio::test]
    async fn brotli_round_trip_every_window_size() {
        let payload = sample_bytes(8 * 1024);

        let default_level = (BROTLI_MIN_WINDOW_BITS..=BROTLI_DEFAULT_LEVEL_MAX_WINDOW_BITS)
            .map(|lgwin| (CompressionLevel::Default, lgwin));
        let best_level = (BROTLI_MIN_WINDOW_BITS..=BROTLI_MAX_WINDOW_BITS)
            .map(|lgwin| (CompressionLevel::Best, lgwin));

        for (level, expected_lgwin) in default_level.chain(best_level) {
            let declared_len = (1u64 << expected_lgwin) - BROTLI_WINDOW_GAP;
            assert_eq!(
                brotli_window_bits(level, Some(declared_len)),
                expected_lgwin
            );

            let mut resp = Response::new(body::full(payload.clone()));
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
            resp.headers_mut().insert(
                CONTENT_LENGTH,
                HeaderValue::from_str(&declared_len.to_string()).unwrap(),
            );
            let (head, body) = resp.into_parts();

            let encoded_resp = brotli(head, body, level);
            assert_eq!(encoded_resp.headers()[CONTENT_ENCODING], "br");
            assert!(encoded_resp.headers().get(CONTENT_LENGTH).is_none());

            let encoded = encoded_resp.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                parse_brotli_wbits(&encoded),
                expected_lgwin,
                "encoded Brotli WBITS header must match lgwin={expected_lgwin} ({level:?})"
            );
            assert_eq!(
                brotli_decode(&encoded).await,
                payload,
                "Brotli decode mismatch at lgwin={expected_lgwin} ({level:?})"
            );
        }
    }

    #[tokio::test]
    async fn brotli_round_trip_unknown_content_length_and_all_levels() {
        let payload = sample_bytes(4 * 1024);

        for level in LEVELS {
            let mut resp = Response::new(body::full(payload.clone()));
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
            let (head, body) = resp.into_parts();

            let encoded_resp = brotli(head, body, level);
            let encoded = encoded_resp.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                parse_brotli_wbits(&encoded),
                BROTLI_UNKNOWN_LEN_WINDOW_BITS,
                "unknown Content-Length must use lgwin=18 ({level:?})"
            );
            assert_eq!(brotli_decode(&encoded).await, payload, "{level:?}");
        }
    }
}

#[cfg(test)]
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
mod zstd_tests {
    use super::*;
    use crate::body;
    use async_compression::tokio::bufread::ZstdDecoder;
    use http::header::CONTENT_TYPE;
    use hyper::Response;
    use tokio::io::AsyncReadExt as _;

    const LEVELS: [CompressionLevel; 3] = [
        CompressionLevel::Fastest,
        CompressionLevel::Default,
        CompressionLevel::Best,
    ];

    /// Decodes the `windowLog` of a frame header's `Window_Descriptor` (RFC 8878 §3.1.1.1.2).
    fn parse_zstd_window_log(encoded: &[u8]) -> u32 {
        assert_eq!(
            encoded[4] & 0x20,
            0,
            "a single-segment frame has no window descriptor"
        );
        10 + u32::from(encoded[5] >> 3)
    }

    async fn zstd_decode(encoded: &[u8]) -> Vec<u8> {
        let mut decoded = Vec::new();
        ZstdDecoder::new_for_http(encoded)
            .read_to_end(&mut decoded)
            .await
            .expect("zstd stream must decode within HTTP window limit");
        decoded
    }

    fn sample_bytes(len: usize) -> Vec<u8> {
        let pattern = b"{\"service\":\"static-web-server\",\"compression\":\"zstd\",\"ok\":true}\n";
        pattern.iter().copied().cycle().take(len).collect()
    }

    /// Encodes `payload` with [`zstd`] as a response that declares `content_length`.
    async fn zstd_encode(
        payload: &[u8],
        content_length: Option<u64>,
        level: CompressionLevel,
    ) -> Bytes {
        let mut resp = Response::new(body::full(payload.to_vec()));
        resp.headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(len) = content_length {
            resp.headers_mut().insert(CONTENT_LENGTH, len.into());
        }
        let (head, body) = resp.into_parts();

        let encoded_resp = zstd(head, body, level);
        assert_eq!(encoded_resp.headers()[CONTENT_ENCODING], "zstd");
        assert!(encoded_resp.headers().get(CONTENT_LENGTH).is_none());
        encoded_resp.into_body().collect().await.unwrap().to_bytes()
    }

    fn params(window_log: u32, chain_log: u32, hash_log: u32) -> [CParameter; 3] {
        [
            CParameter::window_log(window_log),
            CParameter::chain_log(chain_log),
            CParameter::hash_log(hash_log),
        ]
    }

    #[test]
    fn ceil_log2_rounds_up_to_the_next_power_of_two() {
        assert_eq!(ceil_log2(0), 0);
        assert_eq!(ceil_log2(1), 0);
        assert_eq!(ceil_log2(2), 1);
        assert_eq!(ceil_log2(1024), 10);
        assert_eq!(ceil_log2(1025), 11);
        assert_eq!(ceil_log2(1 << 63), 63);
        assert_eq!(ceil_log2(u64::MAX), 64);
    }

    #[test]
    fn zstd_params_fit_content_length_within_the_level() {
        use CompressionLevel::{Best, Default, Fastest};

        // The smallest window, with tables no larger than it needs
        assert_eq!(zstd_params(Fastest, Some(0)), params(10, 10, 11));
        assert_eq!(zstd_params(Default, Some(1024)), params(10, 10, 11));
        assert_eq!(zstd_params(Best, Some(1024)), params(10, 11, 11));

        assert_eq!(zstd_params(Fastest, Some(4608)), params(13, 13, 14));
        assert_eq!(zstd_params(Default, Some(4608)), params(13, 13, 14));
        assert_eq!(zstd_params(Best, Some(4608)), params(13, 14, 14));
        assert_eq!(zstd_params(Best, Some(65_536)), params(16, 17, 17));
        assert_eq!(zstd_params(Best, Some(65_537)), params(17, 18, 18));

        // Unknown length
        assert_eq!(zstd_params(Fastest, None), params(18, 13, 14));
        assert_eq!(zstd_params(Default, None), params(18, 16, 17));
        assert_eq!(zstd_params(Best, None), params(18, 19, 19));

        // Never above the level's own values, nor the window of the HTTP coding
        for len in [1 << 24, u64::MAX] {
            assert_eq!(zstd_params(Fastest, Some(len)), params(19, 13, 14));
            assert_eq!(zstd_params(Default, Some(len)), params(21, 16, 17));
            assert_eq!(zstd_params(Best, Some(len)), params(23, 24, 24));
        }
    }

    #[tokio::test]
    async fn zstd_level_params_match_the_encoder_defaults() {
        let payload = sample_bytes(4 * 1024);
        // The smallest tables: the level's own take 640 MiB at `Best`
        let tables = [CParameter::chain_log(6), CParameter::hash_log(6)];

        for level in LEVELS {
            let mut encoded = Vec::new();
            ZstdEncoder::with_quality_and_params(
                payload.as_slice(),
                level.into_algorithm_level(ZSTD_DEFAULT_LEVEL),
                &tables,
            )
            .read_to_end(&mut encoded)
            .await
            .unwrap();

            let (window_log, ..) = zstd_level_params(level);
            assert_eq!(
                parse_zstd_window_log(&encoded),
                window_log,
                "Zstd no longer uses this window at {level:?}, update `zstd_level_params`"
            );
        }
    }

    #[tokio::test]
    async fn zstd_round_trip_every_window_log_and_level() {
        let payload = sample_bytes(8 * 1024);

        for level in LEVELS {
            let (level_window_log, ..) = zstd_level_params(level);

            for declared_log in ZSTD_MIN_WINDOW_LOG..=ZSTD_MAX_WINDOW_LOG + 1 {
                let encoded = zstd_encode(&payload, Some(1 << declared_log), level).await;
                assert_eq!(
                    parse_zstd_window_log(&encoded),
                    declared_log.min(level_window_log).min(ZSTD_MAX_WINDOW_LOG),
                    "{level:?} window for a content-length of 2^{declared_log}"
                );
                assert_eq!(
                    zstd_decode(&encoded).await,
                    payload,
                    "{level:?} decode mismatch for a content-length of 2^{declared_log}"
                );
            }
        }
    }

    #[tokio::test]
    async fn zstd_round_trip_unknown_content_length_and_all_levels() {
        let payload = sample_bytes(4 * 1024);

        for level in LEVELS {
            let encoded = zstd_encode(&payload, None, level).await;
            assert_eq!(
                parse_zstd_window_log(&encoded),
                ZSTD_UNKNOWN_LEN_WINDOW_LOG,
                "{level:?}"
            );
            assert_eq!(zstd_decode(&encoded).await, payload, "{level:?}");
        }
    }
}
