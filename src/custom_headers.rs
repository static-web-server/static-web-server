// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Module to append custom HTTP headers via TOML config file.
//!
//! A `[[advanced.headers]]` source is matched against the path of the request and against
//! the path of the file the response serves, both in the spelling of
//! `fs::path::rule_path`. So the headers written for a file reach every request that is
//! answered with it: `/dir/` for `/dir/index.html`, `/page` for `/page.html`, or any
//! other spelling of its path.

use hyper::{Body, Request, Response, StatusCode};
use percent_encoding::percent_encode;
use std::{ffi::OsStr, path::Path};

use crate::fs::path::{RULE_PATH_ENCODE, rule_path};
use crate::{Error, handler::RequestHandlerOpts, settings::Headers};

/// Appends the custom HTTP headers of every entry that applies to a response.
///
/// `file_path` is the file that `resp` serves, which lies under the root `base_path`.
pub(crate) fn post_process<T>(
    opts: &RequestHandlerOpts,
    req: &Request<T>,
    mut resp: Response<Body>,
    file_path: Option<&Path>,
    base_path: &Path,
) -> Result<Response<Body>, Error> {
    let entries = opts
        .advanced_opts
        .as_ref()
        .and_then(|advanced| advanced.headers.as_deref());
    if let Some(entries) = entries {
        let uri_path = req.uri().path();
        // The redirect that adds a trailing slash to a directory serves no file
        let served_path = file_path
            .filter(|_| resp.status() != StatusCode::PERMANENT_REDIRECT)
            .and_then(|file_path| rule_path_under(file_path, base_path));
        let index_path = index_path(uri_path, file_path, opts.redirect_trailing_slash);
        append_headers(
            uri_path,
            served_path.as_deref(),
            index_path.as_deref(),
            entries,
            &mut resp,
        );
    }
    Ok(resp)
}

/// Returns the rule path of `file_path` under `base_path`, like `/dir/index.html`.
///
/// `None` when `file_path` is not under `base_path`, or is `base_path` itself.
fn rule_path_under(file_path: &Path, base_path: &Path) -> Option<String> {
    let tail = file_path.strip_prefix(base_path).ok()?;
    let mut path = String::new();
    for segment in tail {
        path.push('/');
        path.extend(percent_encode(segment.as_encoded_bytes(), RULE_PATH_ENCODE));
    }
    (!path.is_empty()).then_some(path)
}

/// Returns the path that sources were matched against for a directory request before
/// they were matched against the file served: the request path as sent, a `/` and the
/// name of the file, as in `/dir//index.html` for `/dir/`.
///
/// It is still matched, so that a source written for it keeps its headers.
fn index_path(
    uri_path: &str,
    file_path: Option<&Path>,
    redirect_trailing_slash: bool,
) -> Option<String> {
    let name = file_path
        .filter(|_| uri_path.ends_with('/') || !redirect_trailing_slash)
        .and_then(Path::file_name)
        .and_then(OsStr::to_str)?;
    Some(match uri_path {
        "/" => ["/", name].concat(),
        _ => [uri_path, "/", name].concat(),
    })
}

/// Sets the headers of every entry whose source matches the request path `uri_path` as
/// sent or in its [`rule_path`] spelling, `served_path`, the rule path of the file
/// served, or `index_path` (see [`index_path`]).
fn append_headers(
    uri_path: &str,
    served_path: Option<&str>,
    index_path: Option<&str>,
    entries: &[Headers],
    resp: &mut Response<Body>,
) {
    let rule_path = rule_path(uri_path);
    // What was matched before: `index_path`, or else the request path as sent
    let sent_path = Some(index_path.unwrap_or(uri_path));
    let candidates = [Some(&*rule_path), served_path, sent_path];
    for entry in entries {
        if candidates
            .iter()
            .flatten()
            .any(|path| entry.source.is_match(path))
        {
            for (name, value) in &entry.headers {
                resp.headers_mut().insert(name, value.to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{index_path, rule_path_under};
    use std::path::Path;

    #[test]
    fn rule_path_under_spells_the_served_file() {
        let base = Path::new("/root");
        for (file_path, expected) in [
            ("/root/index.html", Some("/index.html")),
            ("/root/dir/index.html", Some("/dir/index.html")),
            (
                "/root/my docs/caf\u{e9}.html",
                Some("/my%20docs/caf%C3%A9.html"),
            ),
            ("/root", None),
            ("/elsewhere/index.html", None),
        ] {
            let path = rule_path_under(Path::new(file_path), base);
            assert_eq!(path.as_deref(), expected, "{file_path}");
        }
    }

    #[test]
    fn index_path_is_the_one_matched_before() {
        let file = Some(Path::new("/root/dir/index.html"));
        assert_eq!(index_path("/", file, true).as_deref(), Some("/index.html"));
        assert_eq!(
            index_path("/dir/", file, true).as_deref(),
            Some("/dir//index.html")
        );
        assert_eq!(index_path("/dir", file, true), None);
        assert_eq!(
            index_path("/dir", file, false).as_deref(),
            Some("/dir/index.html")
        );
        assert_eq!(index_path("/dir/", None, true), None);
    }
}
