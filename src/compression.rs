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
/// Brotli sliding window exponent when `Content-Length` is absent (`256 KiB`).
const BROTLI_UNKNOWN_LEN_WINDOW_BITS: i32 = 18;
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
/// Backward distance gap reserved in a Brotli sliding window (`(1 << lgwin) - 16`, RFC 7932 §9.1).
const BROTLI_WINDOW_GAP: u64 = 16;

#[cfg(any(feature = "compression", feature = "compression-zstd"))]
/// Minimum Zstd sliding window exponent (`1 KiB`, `ZSTD_WINDOWLOG_MIN`).
const ZSTD_MIN_WINDOW_LOG: u32 = 10;
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
/// Maximum Zstd sliding window exponent (`1 MiB`), bounding encoder memory and staying within RFC 9659.
const ZSTD_MAX_WINDOW_LOG: u32 = 20;
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
/// Zstd sliding window exponent when `Content-Length` is absent (`256 KiB`).
const ZSTD_UNKNOWN_LEN_WINDOW_LOG: u32 = 18;

/// Shared concurrency limiter for simultaneous dynamic compression encoders.
#[derive(Clone, Debug)]
pub struct CompressionLimiter {
    slots: Arc<Semaphore>,
    max: usize,
}

impl CompressionLimiter {
    /// Creates a concurrency limiter allowing at most `max` active encoders,
    /// or `None` when `max` is `0` (no limit).
    ///
    /// Values above [`Semaphore::MAX_PERMITS`] are clamped so this constructor
    /// cannot panic when called directly.
    #[must_use]
    pub fn new(max: usize) -> Option<Self> {
        if max == 0 {
            return None;
        }
        let max = max.min(Semaphore::MAX_PERMITS);
        Some(Self {
            slots: Arc::new(Semaphore::new(max)),
            max,
        })
    }

    /// Maximum number of concurrent dynamic encoders permitted.
    #[must_use]
    pub fn max(&self) -> usize {
        self.max
    }

    /// Number of currently available encoder slots.
    #[must_use]
    pub fn available(&self) -> usize {
        self.slots.available_permits()
    }

    /// Attempts to acquire an encoder permit without waiting.
    pub(crate) fn try_acquire(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.slots).try_acquire_owned().ok()
    }
}

/// Response body wrapper that holds a concurrency permit until the encoded
/// stream finishes, errors, or is dropped.
struct PermitBody {
    // Declared before `permit` so the encoder is dropped before the slot returns.
    inner: Body,
    permit: Option<OwnedSemaphorePermit>,
}

impl http_body::Body for PermitBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let this = self.get_mut();
        let poll = Pin::new(&mut this.inner).poll_frame(cx);
        if matches!(poll, Poll::Ready(None | Some(Err(_)))) {
            // Free the encoder before releasing the permit so active memory stays bounded
            this.inner = crate::body::empty();
            this.permit = None;
        }
        poll
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// Attaches a concurrency permit to a compressed response body, if one was acquired.
fn attach_permit(resp: Response<Body>, permit: Option<OwnedSemaphorePermit>) -> Response<Body> {
    match permit {
        Some(permit) => resp.map(|inner| {
            PermitBody {
                inner,
                permit: Some(permit),
            }
            .boxed()
        }),
        None => resp,
    }
}

/// Parses `Content-Length` as bytes when present and valid.
fn content_length(headers: &HeaderMap<HeaderValue>) -> Option<u64> {
    headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
}

/// Computes the Brotli sliding window exponent (`lgwin`) for a response of
/// `content_length` bytes, clamped to `10..=22` (`18` when unknown).
#[cfg(any(feature = "compression", feature = "compression-brotli"))]
fn brotli_window_bits(content_length: Option<u64>) -> i32 {
    let Some(len) = content_length else {
        return BROTLI_UNKNOWN_LEN_WINDOW_BITS;
    };
    let needed = len.saturating_add(BROTLI_WINDOW_GAP);
    let bits = match needed.checked_next_power_of_two() {
        Some(pow2) => pow2.trailing_zeros() as i32,
        None => BROTLI_MAX_WINDOW_BITS,
    };
    bits.clamp(BROTLI_MIN_WINDOW_BITS, BROTLI_MAX_WINDOW_BITS)
}

/// Computes the Zstd `windowLog` exponent for a response of `content_length`
/// bytes, clamped to `10..=20` (`18` when unknown).
#[cfg(any(feature = "compression", feature = "compression-zstd"))]
fn zstd_window_log(content_length: Option<u64>) -> u32 {
    let Some(len) = content_length else {
        return ZSTD_UNKNOWN_LEN_WINDOW_LOG;
    };
    let bits = match len.checked_next_power_of_two() {
        Some(pow2) => pow2.trailing_zeros(),
        None => ZSTD_MAX_WINDOW_LOG,
    };
    bits.clamp(ZSTD_MIN_WINDOW_LOG, ZSTD_MAX_WINDOW_LOG)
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
        // is dropped too, or hyper derives the identity length from its size
        if method.is_head() {
            let (mut head, _) = resp.into_parts();
            let header = create_encoding_header(head.headers.remove(CONTENT_ENCODING), encoding);
            head.headers.remove(CONTENT_LENGTH);
            head.headers.insert(CONTENT_ENCODING, header);
            return Ok(Response::from_parts(head, crate::body::empty()));
        }

        let permit = match limiter {
            Some(limiter) => match limiter.try_acquire() {
                Some(permit) => Some(permit),
                None => {
                    tracing::debug!(
                        max_concurrent = limiter.max(),
                        "skipping dynamic compression: concurrent encoder limit reached"
                    );
                    return Ok(resp);
                }
            },
            None => None,
        };

        #[cfg(any(feature = "compression", feature = "compression-gzip"))]
        if encoding == ContentCoding::GZIP {
            let (head, body) = resp.into_parts();
            return Ok(attach_permit(gzip(head, body, level), permit));
        }

        #[cfg(any(feature = "compression", feature = "compression-deflate"))]
        if encoding == ContentCoding::DEFLATE {
            let (head, body) = resp.into_parts();
            return Ok(attach_permit(deflate(head, body, level), permit));
        }

        #[cfg(any(feature = "compression", feature = "compression-brotli"))]
        if encoding == ContentCoding::BROTLI {
            let (head, body) = resp.into_parts();
            return Ok(attach_permit(brotli(head, body, level), permit));
        }

        #[cfg(any(feature = "compression", feature = "compression-zstd"))]
        if encoding == ContentCoding::ZSTD {
            let (head, body) = resp.into_parts();
            return Ok(attach_permit(zstd(head, body, level), permit));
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
    let window_bits = brotli_window_bits(len);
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
    const DEFAULT_COMPRESSION_LEVEL: i32 = 3;

    tracing::trace!("compressing response body on the fly using ZSTD");

    let window_log = zstd_window_log(content_length(&head.headers));
    let level = level.into_algorithm_level(DEFAULT_COMPRESSION_LEVEL);
    let body = crate::body::stream(ReaderStream::new(ZstdEncoder::with_quality_and_params(
        StreamReader::new(body.into_data_stream()),
        level,
        &[CParameter::window_log(window_log)],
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
        assert_eq!(limiter.max(), 1);
        assert_eq!(limiter.available(), 1);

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
        assert_eq!(limiter.available(), 0);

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

        // HEAD does not allocate an encoder and does not consume a concurrency slot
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
        assert!(head.body().is_end_stream());
        assert_eq!(limiter.available(), 0);

        // Draining the first response releases the encoder and its permit
        let first_bytes = first.into_body().collect().await.unwrap().to_bytes();
        assert!(!first_bytes.is_empty());
        assert_eq!(limiter.available(), 1);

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
        assert_eq!(limiter.available(), 1);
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
        assert_eq!(limiter.available(), 0);
        drop(resp);
        assert_eq!(limiter.available(), 1);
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
        assert_eq!(brotli_window_bits(None), 18);
        assert_eq!(brotli_window_bits(Some(0)), 10);
        assert_eq!(brotli_window_bits(Some(200)), 10);
        assert_eq!(brotli_window_bits(Some(1008)), 10);
        assert_eq!(brotli_window_bits(Some(1009)), 11);
        assert_eq!(brotli_window_bits(Some(4096)), 13);
        assert_eq!(brotli_window_bits(Some(65_536)), 17);
        assert_eq!(brotli_window_bits(Some((1 << 22) - 16)), 22);
        assert_eq!(brotli_window_bits(Some(1 << 22)), 22);
        assert_eq!(brotli_window_bits(Some(u64::MAX)), 22);
    }

    #[tokio::test]
    async fn brotli_round_trip_every_window_size() {
        let payload = sample_bytes(8 * 1024);

        for expected_lgwin in BROTLI_MIN_WINDOW_BITS..=BROTLI_MAX_WINDOW_BITS {
            let declared_len = (1u64 << expected_lgwin) - BROTLI_WINDOW_GAP;
            assert_eq!(brotli_window_bits(Some(declared_len)), expected_lgwin);

            let mut resp = Response::new(body::full(payload.clone()));
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
            resp.headers_mut().insert(
                CONTENT_LENGTH,
                HeaderValue::from_str(&declared_len.to_string()).unwrap(),
            );
            let (head, body) = resp.into_parts();

            let encoded_resp = brotli(head, body, CompressionLevel::Default);
            assert_eq!(encoded_resp.headers()[CONTENT_ENCODING], "br");
            assert!(encoded_resp.headers().get(CONTENT_LENGTH).is_none());

            let encoded = encoded_resp.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                parse_brotli_wbits(&encoded),
                expected_lgwin,
                "encoded Brotli WBITS header must match lgwin={expected_lgwin}"
            );
            assert_eq!(
                brotli_decode(&encoded).await,
                payload,
                "Brotli decode mismatch at lgwin={expected_lgwin}"
            );
        }
    }

    #[tokio::test]
    async fn brotli_round_trip_unknown_content_length_and_all_levels() {
        let payload = sample_bytes(4 * 1024);

        for level in [
            CompressionLevel::Fastest,
            CompressionLevel::Default,
            CompressionLevel::Best,
        ] {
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

    #[test]
    fn zstd_window_log_derives_from_content_length() {
        assert_eq!(zstd_window_log(None), 18);
        assert_eq!(zstd_window_log(Some(0)), 10);
        assert_eq!(zstd_window_log(Some(200)), 10);
        assert_eq!(zstd_window_log(Some(1024)), 10);
        assert_eq!(zstd_window_log(Some(1025)), 11);
        assert_eq!(zstd_window_log(Some(4096)), 12);
        assert_eq!(zstd_window_log(Some(65_536)), 16);
        assert_eq!(zstd_window_log(Some(1 << 20)), 20);
        assert_eq!(zstd_window_log(Some(1 << 24)), 20);
        assert_eq!(zstd_window_log(Some(u64::MAX)), 20);
    }

    #[tokio::test]
    async fn zstd_round_trip_every_window_log() {
        let payload = sample_bytes(8 * 1024);

        for expected_log in ZSTD_MIN_WINDOW_LOG..=ZSTD_MAX_WINDOW_LOG {
            let declared_len = 1u64 << expected_log;
            assert_eq!(zstd_window_log(Some(declared_len)), expected_log);

            let mut resp = Response::new(body::full(payload.clone()));
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            resp.headers_mut().insert(
                CONTENT_LENGTH,
                HeaderValue::from_str(&declared_len.to_string()).unwrap(),
            );
            let (head, body) = resp.into_parts();

            let encoded_resp = zstd(head, body, CompressionLevel::Default);
            assert_eq!(encoded_resp.headers()[CONTENT_ENCODING], "zstd");
            assert!(encoded_resp.headers().get(CONTENT_LENGTH).is_none());

            let encoded = encoded_resp.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                zstd_decode(&encoded).await,
                payload,
                "Zstd decode mismatch at window_log={expected_log}"
            );
        }
    }

    #[tokio::test]
    async fn zstd_round_trip_unknown_content_length_and_all_levels() {
        let payload = sample_bytes(4 * 1024);

        for level in [
            CompressionLevel::Fastest,
            CompressionLevel::Default,
            CompressionLevel::Best,
        ] {
            let mut resp = Response::new(body::full(payload.clone()));
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            let (head, body) = resp.into_parts();

            let encoded_resp = zstd(head, body, level);
            let encoded = encoded_resp.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(zstd_decode(&encoded).await, payload, "{level:?}");
        }
    }
}
