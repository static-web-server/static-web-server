// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! HTTP response construction for the static-files handler.
//!
//! Each builder produces a `Response<Body>`; the orchestrator in
//! [`super`](super) pairs the response with the file path it relates to.

use headers::{AcceptRanges, HeaderMapExt, HeaderValue};
use hyper::{Response, StatusCode, header::CONTENT_ENCODING};
use std::fs::{File, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use crate::body::Body;
use crate::conditional_headers::ConditionalHeaders;
use crate::exts::headers::ContentCoding;
use crate::exts::http::{HTTP_SUPPORTED_METHODS, MethodExt};
#[cfg(feature = "mem-cache")]
use crate::mem_cache::cache::Representation;
use crate::response::{FileBody, response_body};

use super::opts::HandleOpts;

/// Produces a `308 Permanent Redirect` to the redirect path suffixed with `/`
/// when the resolved path is a directory and the redirect path doesn't end
/// with `/`. Returns `Ok(None)` otherwise.
///
/// The redirect path is the client's when a rewrite applied and keeps the
/// same directory with `/` appended (see
/// [`HandleOpts::redirect_path_and_query`]).
pub(super) fn trailing_slash_redirect(
    is_dir: bool,
    opts: &HandleOpts<'_>,
) -> Result<Option<Response<Body>>, StatusCode> {
    if !(is_dir && opts.redirect_trailing_slash) {
        return Ok(None);
    }
    let (path, query) = opts.redirect_path_and_query();
    if path.ends_with('/') {
        return Ok(None);
    }

    let loc = HeaderValue::from_str(&redirect_location(path, query)).map_err(|err| {
        tracing::error!("invalid header value from current uri: {:?}", err);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let mut resp = Response::new(crate::body::empty());
    resp.headers_mut().insert(hyper::header::LOCATION, loc);
    *resp.status_mut() = StatusCode::PERMANENT_REDIRECT;
    tracing::trace!("uri doesn't end with a slash so redirecting permanently");

    Ok(Some(resp))
}

/// Appends `/` to `path`, followed by the `query` if any.
///
/// Leading slashes collapse into one and backslashes are percent-encoded,
/// since browsers read a `Location` starting with `//` or `/\` as a URL on
/// another host, and any `\` as `/`.
fn redirect_location(path: &str, query: Option<&str>) -> String {
    let rest = path.trim_start_matches('/');
    let root = if rest.len() < path.len() { "/" } else { "" };
    let rest = rest.replace('\\', "%5C");
    match query {
        Some(query) => [root, &rest, "/?", query].concat(),
        None => [root, &rest, "/"].concat(),
    }
}

/// Builds the `204 No Content` response used to answer `OPTIONS` requests.
pub(super) fn options_reply() -> Response<Body> {
    let mut resp = Response::new(crate::body::empty());
    *resp.status_mut() = StatusCode::NO_CONTENT;
    resp.headers_mut()
        .typed_insert(headers::Allow::from_iter(HTTP_SUPPORTED_METHODS.clone()));
    resp.headers_mut().typed_insert(AcceptRanges::bytes());
    resp
}

/// Serves the resolved file, transparently picking the pre-compressed
/// variant on disk when one was located by [`super::resolve`].
///
/// `pre_opened` is an optional, already-open `File` handle for `file_path`
/// that was opened by the resolver to avoid a redundant `open(2)` syscall
/// on the hot path. It is ignored when a precompressed variant is being
/// served (the precomp file is opened on demand).
pub(super) fn file_or_precompressed(
    opts: &HandleOpts<'_>,
    file_path: &Path,
    metadata: &Metadata,
    precompressed_variant: Option<(PathBuf, ContentCoding)>,
    pre_opened: Option<File>,
) -> Result<Response<Body>, StatusCode> {
    if let Some((precomp_path, precomp_encoding)) = precompressed_variant {
        // Pre-opened handle (if any) refers to the original file we are
        // about to replace with the precompressed variant; just drop it.
        drop(pre_opened);
        return precompressed_reply(opts, file_path, metadata, precomp_path, precomp_encoding);
    }

    file_reply(opts, file_path, metadata, None, pre_opened)
}

/// Serves a pre-compressed variant with its `Content-Encoding`. `metadata`
/// is the variant's, so `Content-Length` is the variant's length. Responses
/// without content such as `304`, `412` and `416` are left as they are.
fn precompressed_reply(
    opts: &HandleOpts<'_>,
    file_path: &Path,
    metadata: &Metadata,
    precomp_path: PathBuf,
    precomp_encoding: ContentCoding,
) -> Result<Response<Body>, StatusCode> {
    let mut resp = file_reply(
        opts,
        file_path,
        metadata,
        Some((precomp_path, precomp_encoding)),
        None,
    )?;

    if !resp.status().is_success() {
        return Ok(resp);
    }

    let encoding = HeaderValue::from_str(precomp_encoding.as_str()).map_err(|err| {
        tracing::error!(
            "unable to parse header value from content encoding: {:?}",
            err
        );
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    resp.headers_mut().insert(CONTENT_ENCODING, encoding);

    Ok(resp)
}

/// Answers with `path` (or the `precompressed` variant when present): checks
/// the conditional headers against `meta`, then opens the file only when the
/// response has content, and builds a streaming body for `GET` or an empty
/// body for `HEAD`.
///
/// When `pre_opened` is `Some(file)` and no precompressed variant is being
/// served, the existing handle is reused instead of re-opening the file. For
/// `HEAD`, the file is still opened so permission and missing-file errors match
/// `GET`, then dropped without seeking or streaming. A `304`, `412` or `416`
/// never opens the file, so one that can't be opened still gets it.
///
/// When a directory resolved to no index file, `meta` is still the directory's
/// and `path` its index path: a missing one fails with `404`, an unreadable
/// one with `403`, and one that is a directory itself with `404`.
fn file_reply(
    opts: &HandleOpts<'_>,
    path: &Path,
    meta: &Metadata,
    precompressed: Option<(PathBuf, ContentCoding)>,
    pre_opened: Option<File>,
) -> Result<Response<Body>, StatusCode> {
    // Reuse the pre-opened handle when serving the original file. For
    // precompressed variants the open target differs, so open the variant
    // directly (the caller dropped `pre_opened`).
    let open_path = precompressed
        .as_ref()
        .map_or(path, |(precomp_path, _)| precomp_path.as_path());
    let open = || match (&precompressed, pre_opened) {
        (None, Some(file)) => Ok(file),
        _ => File::open(open_path).map_err(|err| open_error_to_status(err, open_path)),
    };

    // Unix opens a directory like a file, such as one named like an index file,
    // but reading it fails. Its validators aren't the index file's, so it
    // answers no conditional request.
    if meta.is_dir() {
        open()?;
        tracing::debug!(
            "directory can't be served as a file: {:?}",
            open_path.display()
        );
        return Err(StatusCode::NOT_FOUND);
    }

    let conditionals = ConditionalHeaders::new(opts.method, opts.headers);
    let body = FileBody {
        open,
        head_only: opts.method.is_head(),
    };

    #[cfg(feature = "mem-cache")]
    {
        let representation = Representation {
            content_encoding: precompressed
                .as_ref()
                .map_or(ContentCoding::IDENTITY, |(_, encoding)| *encoding),
            compression_static: opts.compression_static,
        };
        response_body(
            body,
            path,
            meta,
            conditionals,
            opts.etag,
            opts.memory_cache,
            representation,
        )
    }

    #[cfg(not(feature = "mem-cache"))]
    {
        response_body(body, path, meta, conditionals, opts.etag)
    }
}

/// Maps a `File::open` failure to an HTTP status code with the
/// appropriate log level.
fn open_error_to_status(err: io::Error, path: &Path) -> StatusCode {
    match err.kind() {
        io::ErrorKind::NotFound => {
            tracing::debug!("file can't be opened or not found: {:?}", path.display());
            StatusCode::NOT_FOUND
        }
        io::ErrorKind::PermissionDenied => {
            tracing::warn!("file permission denied: {:?}", path.display());
            StatusCode::FORBIDDEN
        }
        _ => {
            tracing::error!("file open error (path={:?}): {} ", path.display(), err);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

#[cfg(test)]
mod tests {
    use super::redirect_location;

    #[test]
    fn redirect_location_appends_slash_and_query() {
        assert_eq!(redirect_location("/dir", None), "/dir/");
        assert_eq!(redirect_location("dir", None), "dir/");
        assert_eq!(redirect_location("/dir", Some("a=1")), "/dir/?a=1");
        assert_eq!(redirect_location("/dir", Some("")), "/dir/?");
    }

    #[test]
    fn redirect_location_stays_on_host() {
        assert_eq!(redirect_location("//host", None), "/host/");
        assert_eq!(redirect_location("///host", None), "/host/");
        assert_eq!(redirect_location("/\\host", None), "/%5Chost/");
        assert_eq!(redirect_location("/\\/host", None), "/%5C/host/");
        assert_eq!(redirect_location("/\\", None), "/%5C/");
        assert_eq!(redirect_location("/a\\b", None), "/a%5Cb/");
    }
}
