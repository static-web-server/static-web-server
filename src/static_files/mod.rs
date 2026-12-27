// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! The static file module which powers the web server.
//!
//! The request pipeline is intentionally linear and reads top-to-bottom in
//! [`handle`]:
//!
//! 1. **Method check** — `GET`, `HEAD` and `OPTIONS` only.
//! 2. **Path sanitization** — strip traversal components from the URI path.
//! 3. **In-memory cache lookup** — short-circuit hot files.
//! 4. **File resolution** — directory → index, `.html` fallback,
//!    pre-compressed variant detection (see [`resolve`]).
//! 5. **Security checks** — containment, symlink and hidden-file policy
//!    (see [`security`]).
//! 6. **Short-circuit responses** — trailing-slash redirect, `OPTIONS`,
//!    directory listing or archive download.
//! 7. **File reply** — stream the resolved file or its pre-compressed
//!    variant (see [`reply`]).

// Part of the module is borrowed and adapted at a convenience from
// https://github.com/seanmonstar/warp/blob/master/src/filters/fs.rs

mod opts;
mod reply;
mod resolve;
mod security;

#[cfg(feature = "directory-listing")]
mod listing;

#[cfg(feature = "directory-listing-download")]
pub use opts::RequestRules;
pub use opts::{HandleOpts, RewrittenFrom, StaticFileResponse};

// Re-export for benches/fuzzers/external integration tests that exercise
// the path-sanitisation invariant directly.
#[doc(hidden)]
pub use crate::fs::path::sanitize_path;

use hyper::StatusCode;

use crate::Result;
use crate::exts::http::MethodExt;
use crate::fs::meta::FileMetadata;
use crate::fs::path::names_dir;

#[cfg(feature = "mem-cache")]
use crate::mem_cache::cache;
#[cfg(feature = "mem-cache")]
use opts::DEFAULT_INDEX_FILES;

/// The server entry point to handle incoming requests which map to specific files
/// on file system and return a file response.
pub async fn handle(opts: &HandleOpts<'_>) -> Result<StaticFileResponse, StatusCode> {
    if !opts.method.is_allowed() {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }

    // Answered before the path is resolved, so the reply doesn't tell whether
    // a path exists, is a directory, or is denied
    if opts.method.is_options() {
        return Ok(StaticFileResponse {
            resp: reply::options_reply(),
            file_path: None,
            is_dir_listing: false,
        });
    }

    let mut file_path = sanitize_path(opts.base_path, opts.uri_path)?;
    let names_dir = names_dir(opts.uri_path);

    // In-memory file cache lookup. A hit short-circuits the pipeline.
    // On miss, the file is read from disk and the streaming pipeline
    // populates the cache opportunistically (see `mem_cache::stream`).
    // With `compression-static`, the cached representation is negotiated
    // from the pre-compressed variants recorded in the cache entries.
    #[cfg(feature = "mem-cache")]
    if let Some(resp) = try_memory_cache(opts, &file_path, names_dir) {
        return Ok(resp);
    }

    let FileMetadata {
        file_path,
        metadata,
        is_dir,
        precompressed_variant,
        file,
    } = resolve::file_metadata(
        &mut file_path,
        opts.base_path,
        opts.headers,
        opts.compression_static,
        opts.index_files,
        names_dir,
    )?;

    // A directory request is served from its index file (or `.html` sibling)
    // when one was resolved, so that file is checked. Only a directory
    // listing, where `metadata` still describes the directory, checks the
    // directory itself.
    let is_dir_listing = is_dir && metadata.is_dir();
    security::enforce(file_path, is_dir_listing, opts)?;

    // A pre-compressed variant is served instead of `file_path`, so it must
    // pass the same checks before it is opened.
    if let Some((precomp_path, _)) = &precompressed_variant {
        security::enforce(precomp_path, false, opts)?;
    }

    let resp_file_path = file_path.to_owned();

    if let Some(resp) = reply::trailing_slash_redirect(is_dir, opts)? {
        return Ok(StaticFileResponse::new(resp, resp_file_path));
    }

    #[cfg(feature = "directory-listing")]
    if let Some(resp) = listing::try_listing(file_path, is_dir, opts)? {
        return Ok(StaticFileResponse {
            is_dir_listing: true,
            ..StaticFileResponse::new(resp, resp_file_path)
        });
    }

    let resp =
        reply::file_or_precompressed(opts, file_path, &metadata, precompressed_variant, file)?;
    Ok(StaticFileResponse::new(resp, resp_file_path))
}

/// Tries to satisfy the request from the in-memory cache.
///
/// Returns `Some(response)` on a cache hit, `None` otherwise (cache disabled
/// in the runtime config, no entry yet, or a non-UTF-8 path).
///
/// With trailing-slash redirect on and both the request path and the
/// redirect path ending in `/`, only the first `--index-files` entry joined
/// to the request path is looked up. Any other file is served only when that
/// entry doesn't exist, which takes a disk check, so a directory served by a
/// later entry or by its `.html` sibling never hits the cache. A redirect
/// path without the `/` goes to disk for the redirect. Any other request
/// path that `names_dir` goes to disk too: an entry for `file_path` is a
/// regular file, which such a path doesn't serve.
#[cfg(feature = "mem-cache")]
fn try_memory_cache(
    opts: &HandleOpts<'_>,
    file_path: &std::path::Path,
    names_dir: bool,
) -> Option<StaticFileResponse> {
    // Runtime gate: if `[advanced.memory-cache]` is not configured in TOML,
    // `opts.memory_cache` is `None` and we skip the lookup entirely.
    opts.memory_cache.as_ref()?;

    // A hit returns the file content, which only `GET` and `HEAD` may get
    if !opts.method.is_get() && !opts.method.is_head() {
        return None;
    }

    let index_path = (opts.redirect_trailing_slash
        && opts.uri_path.ends_with('/')
        && opts.redirect_path_and_query().0.ends_with('/'))
    .then(|| {
        let index = opts.index_files.first().unwrap_or(&DEFAULT_INDEX_FILES[0]);
        file_path.join(index)
    });
    let cache_path = match index_path.as_deref() {
        Some(index_path) => index_path,
        None if names_dir => return None,
        None => file_path,
    };

    let result = cache::lookup(
        cache_path,
        opts.method,
        opts.headers,
        opts.compression_static,
    )?;
    match result {
        Ok(resp) => {
            let resp_file_path = index_path.unwrap_or_else(|| file_path.to_path_buf());
            Some(StaticFileResponse::new(resp, resp_file_path))
        }
        // Hit, but the cached entry returned an error status (e.g. malformed Range).
        // Fall through to the regular pipeline so the error path is consistent.
        Err(_) => None,
    }
}
