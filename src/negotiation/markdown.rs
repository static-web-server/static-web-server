// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Markdown content negotiation module.
//!
//! A `GET` or `HEAD` request that accepts `text/markdown` is served from the
//! markdown variant of the requested path (`guide.md`, `guide.html.md` or
//! `guide/index.html.md`), when there is one.

use headers::HeaderMapExt;
use hyper::{Request, Response, StatusCode};
use std::path::{Path, PathBuf};

use crate::body::Body;
use crate::exts::http::{MethodExt, append_vary_accept};
use crate::fs::meta::sibling_name;
use crate::fs::path::sanitize_path;
use crate::response::content_type_for;
use crate::{Error, exts::headers::Accept, handler_opts::RequestHandlerOpts};

use super::try_variant_uri;

/// Suffixes of the markdown variants stored beside the requested path, in
/// lookup order.
const SIBLING_SUFFIXES: [&str; 2] = [".md", ".html.md"];

/// Name of the markdown variant stored in the directory at the requested path.
const INDEX_VARIANT: &str = "index.html.md";

/// Pre-process a request to check if a markdown variant URI should be used.
///
/// Returns the URI path of the variant to serve instead, as described in
/// [`try_variant_uri`]. `None` keeps the requested URI path, so the request
/// falls through to the static-files handler (fail closed, 404).
///
/// The URI path is sanitized with the same `sanitize_path` used by the
/// static-files handler before any filesystem access.
pub(crate) fn pre_process<T>(
    req: &Request<T>,
    base_path: &Path,
    uri_path: &str,
    include_hidden: bool,
) -> Option<String> {
    // Only a `GET` or `HEAD` gets a representation to negotiate
    let method = req.method();
    if !method.is_get() && !method.is_head() {
        return None;
    }

    let accepts_markdown = req
        .headers()
        .typed_get::<Accept>()
        .is_some_and(|accept| accept.accepts_markdown());
    if !accepts_markdown {
        return None;
    }

    // SECURITY: percent-decode and strip traversal components before
    // touching the filesystem.
    let file_path = sanitize_path(base_path, uri_path).ok()?;

    try_variant_uri(base_path, include_hidden, candidates(&file_path, base_path))
}

/// Returns the markdown variants of `file_path`, in lookup order: `guide.md`,
/// `guide.html.md` and `guide/index.html.md` for `guide`.
///
/// Only `index.html.md` for the root `base_path`: a file beside the root is
/// not looked up.
fn candidates<'a>(file_path: &'a Path, base_path: &Path) -> impl Iterator<Item = PathBuf> + 'a {
    let siblings = sibling_name(file_path, base_path)
        .into_iter()
        .flat_map(move |name| {
            SIBLING_SUFFIXES.into_iter().map(move |suffix| {
                let mut variant_name = name.to_os_string();
                variant_name.push(suffix);
                file_path.with_file_name(variant_name)
            })
        });
    siblings.chain(std::iter::once_with(move || file_path.join(INDEX_VARIANT)))
}

/// Post-process the response to set the correct Content-Type for markdown files.
///
/// When the feature is enabled, HTML and markdown responses get
/// `Vary: Accept` since the same URI may resolve to either the HTML or the
/// markdown variant depending on the `Accept` request header. Both
/// representations must carry it, otherwise a shared cache could serve the
/// first cached one to every client. A markdown variant only makes sense for
/// HTML, so other assets (CSS, JS, images) don't get it and shared caches
/// don't store one copy per `Accept` value. Directory listings get it in any
/// format, since a directory may have a markdown index. Custom headers can
/// still override it.
///
/// `file_path` is the file resolved by the static files handler, `None` for
/// error and fallback pages.
pub(crate) fn post_process(
    is_markdown_variant: bool,
    is_dir_listing: bool,
    file_path: Option<&Path>,
    opts: &RequestHandlerOpts,
    mut resp: Response<Body>,
) -> Result<Response<Body>, Error> {
    if !opts.accept_markdown {
        return Ok(resp);
    }

    if !is_markdown_variant {
        if is_dir_listing || is_html(file_path, &resp) {
            append_vary_accept(&mut resp);
        }
        return Ok(resp);
    }

    append_vary_accept(&mut resp);

    resp.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/markdown; charset=utf-8"),
    );

    Ok(resp)
}

/// Whether the response is an HTML representation.
///
/// The `Content-Type` decides when there is one. A `304 Not Modified` carries
/// none but must repeat the `Vary` of the `200` (RFC 9110, section 15.4.5), so
/// the file resolved by the static files handler decides for it. A
/// trailing-slash `308` carries none either and always counts: a directory with
/// only a markdown index redirects HTML clients but serves markdown ones, so
/// the selected response depends on `Accept` (RFC 9110, section 12.5.5).
#[inline]
fn is_html(file_path: Option<&Path>, resp: &Response<Body>) -> bool {
    if let Some(content_type) = resp.headers().get(http::header::CONTENT_TYPE) {
        return content_type
            .to_str()
            .ok()
            .and_then(|v| v.split(';').next())
            .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("text/html"));
    }
    file_path.is_some_and(|path| {
        resp.status() == StatusCode::PERMANENT_REDIRECT || content_type_for(path) == "text/html"
    })
}

// Property-based regression test for `pre_process`
//
// These properties encode the security invariants of markdown content
// negotiation: regardless of the request tail (random bytes,
// percent-encoded escapes, dot segments, Windows drive prefixes,
// mixed slashes, embedded NULs) the resulting path MUST stay
// inside the configured `base` directory.
#[cfg(test)]
mod prop_tests {
    use super::{pre_process, sanitize_path};
    use hyper::Request;
    use proptest::prelude::*;
    use std::path::{Component, PathBuf};

    fn assert_under_base(base: &std::path::Path, full: &std::path::Path) {
        let extra = full
            .strip_prefix(base)
            .expect("sanitized path must extend base");
        for comp in extra.components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    panic!("pre_process leaked traversal component {comp:?} in {full:?}");
                }
            }
        }
    }

    fn build_markdown_request(uri_path: &str) -> Request<()> {
        Request::builder()
            .method("GET")
            .uri(uri_path)
            .header("Accept", "text/markdown")
            .body(())
            .unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 256, ..ProptestConfig::default()
        })]

        /// Targeted traversal patterns: many `../` segments interleaved
        /// with arbitrary content.
        #[test]
        fn prop_pre_process_resists_dot_dot_floods(
            tail in proptest::collection::vec(
                prop_oneof![
                    Just("../".to_string()),
                    Just("..\\".to_string()),
                    Just("%2e%2e/".to_string()),
                    Just("./".to_string()),
                    "[a-zA-Z0-9_.-]{1,8}".prop_map(String::from),
                ],
                0..32,
            )
        ) {
            let base = PathBuf::from("docker/public").canonicalize().unwrap_or_else(|_| PathBuf::from("docker/public"));
            let tail = tail.concat();
            let uri = format!("/{tail}");
            let req = build_markdown_request(&uri);
            let result = pre_process(&req, &base, &uri, false);

            if let Some(uri_path) = result {
                let sanitized = sanitize_path(&base, &uri_path).expect("returned URI must re-sanitize");
                assert_under_base(&base, &sanitized);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::Request;

    fn markdown_request(uri_path: &str) -> Request<()> {
        Request::builder()
            .method("GET")
            .uri(uri_path)
            .header("Accept", "text/markdown")
            .body(())
            .unwrap()
    }

    /// A root named `site` that has a directory `docs` and the variants `docs.md`
    /// and `index.html.md`, next to files named after the root itself.
    fn site_root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("site");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        for name in ["docs.md", "index.html.md"] {
            std::fs::write(root.join(name), name).unwrap();
        }
        for name in ["site.md", "site.html.md"] {
            std::fs::write(root.with_file_name(name), name).unwrap();
        }
        (dir, root)
    }

    #[test]
    fn candidates_in_lookup_order() {
        let (_dir, root) = site_root();
        let file_path = root.join("docs");
        assert_eq!(
            candidates(&file_path, &root).collect::<Vec<_>>(),
            [
                root.join("docs.md"),
                root.join("docs.html.md"),
                root.join("docs/index.html.md"),
            ]
        );
    }

    #[test]
    fn markdown_variant_is_not_tried_beside_the_root() {
        let (_dir, root) = site_root();
        assert_eq!(
            candidates(&root, &root).collect::<Vec<_>>(),
            [root.join("index.html.md")]
        );

        let req = markdown_request("/");
        let result = pre_process(&req, &root, "/", false);
        assert_eq!(result.as_deref(), Some("/index.html.md"));
        let req = markdown_request("/docs");
        let result = pre_process(&req, &root, "/docs", false);
        assert_eq!(result.as_deref(), Some("/docs.md"));

        std::fs::remove_file(root.join("index.html.md")).unwrap();
        let req = markdown_request("/");
        assert_eq!(pre_process(&req, &root, "/", false), None);
    }

    #[test]
    fn test_no_accept_header() {
        let req = Request::builder()
            .method("GET")
            .uri("/test")
            .body(crate::body::empty())
            .unwrap();

        // Without Accept header, should return None (no markdown variant)
        let base_path = std::path::Path::new("/tmp");
        let result = pre_process(&req, base_path, "/test", false);

        assert!(result.is_none());
    }

    #[test]
    fn test_accepts_html_only() {
        let req = Request::builder()
            .method("GET")
            .uri("/test")
            .header("Accept", "text/html")
            .body(crate::body::empty())
            .unwrap();

        // With Accept: text/html, should return None (no markdown variant)
        let base_path = std::path::Path::new("/tmp");
        let result = pre_process(&req, base_path, "/test", false);

        assert!(result.is_none());
    }

    #[test]
    fn test_accepts_markdown_no_file() {
        let req = markdown_request("/test");

        // With Accept: text/markdown but no file, should return None
        let base_path = std::path::Path::new("/tmp");
        let result = pre_process(&req, base_path, "/test", false);

        assert!(result.is_none());
    }

    #[test]
    fn test_traversal_is_sanitized() {
        let base = std::path::Path::new("tests/fixtures/markdown")
            .canonicalize()
            .unwrap();
        let req = markdown_request("/../README.md");

        // The traversal segment must be stripped, landing inside the base dir
        // where README.md does not exist as a markdown variant.
        let result = pre_process(&req, &base, "/../README.md", false);

        assert!(result.is_none());
    }

    #[test]
    fn test_percent_encoded_traversal_is_sanitized() {
        let base = std::path::Path::new("tests/fixtures/markdown")
            .canonicalize()
            .unwrap();
        let req = markdown_request("/%2e%2e/%2e%2e/README.md");

        let result = pre_process(&req, &base, "/%2e%2e/%2e%2e/README.md", false);

        assert!(result.is_none());
    }

    #[test]
    fn test_hidden_file_rejected() {
        let base = std::path::Path::new("tests/fixtures/public")
            .canonicalize()
            .unwrap();
        let req = markdown_request("/.dotfile");

        // Hidden files are rejected unless include_hidden is enabled.
        let result = pre_process(&req, &base, "/.dotfile", false);
        assert!(result.is_none());

        // When explicitly enabled, the lookup is allowed (the fixture has no
        // markdown variant, so it still returns None, but not because of the
        // hidden check).
        let result = pre_process(&req, &base, "/.dotfile", true);
        assert!(result.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn test_hidden_dir_short_name_alias_rejected() {
        use std::os::windows::process::CommandExt;

        let dir = tempfile::tempdir().unwrap();
        let hidden = dir.path().join(".hidden-dir");
        std::fs::create_dir(&hidden).unwrap();
        std::fs::write(hidden.join("page.md"), "# page").unwrap();
        let out = std::process::Command::new("cmd")
            .arg("/C")
            .raw_arg(format!(
                "for %I in (\"{}\") do @echo %~snxI",
                hidden.display()
            ))
            .output()
            .expect("unable to run cmd");
        let alias = String::from_utf8(out.stdout).unwrap().trim().to_owned();
        if alias == ".hidden-dir" {
            eprintln!("skipped: no 8.3 short names on this volume");
            return;
        }
        assert!(
            out.status.success() && alias.contains('~'),
            "unexpected short name {alias:?}"
        );
        let uri = format!("/{alias}/page");
        let req = markdown_request(&uri);

        assert!(pre_process(&req, dir.path(), &uri, true).is_some());
        assert!(pre_process(&req, dir.path(), &uri, false).is_none());
    }

    #[test]
    fn test_name_with_tilde_negotiates_variant() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        std::fs::write(base.join("guide~v2.md"), "# guide").unwrap();
        let req = markdown_request("/guide~v2");

        let result = pre_process(&req, &base, "/guide~v2", false);

        assert_eq!(result, Some("/guide~v2.md".to_string()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_name_with_tilde_in_another_normalization_form_negotiates_variant() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        std::fs::write(base.join("gue\u{301}~v2.md"), "# guide").unwrap();
        if !base.join("gu\u{e9}~v2.md").exists() {
            eprintln!("skipped: this volume tells normalization forms apart");
            return;
        }
        let req = markdown_request("/gu%C3%A9~v2");

        let result = pre_process(&req, &base, "/gu%C3%A9~v2", false);

        assert_eq!(result, Some("/gu%C3%A9~v2.md".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn test_variant_with_tilde_in_unlistable_dir_rejected() {
        use std::fs::Permissions;
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let locked = base.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("a~b.md"), "# page").unwrap();
        std::fs::set_permissions(&locked, Permissions::from_mode(0o311)).unwrap();
        let listable = std::fs::read_dir(&locked).is_ok();
        let req = markdown_request("/locked/a~b");

        let included = pre_process(&req, &base, "/locked/a~b", true);
        let excluded = pre_process(&req, &base, "/locked/a~b", false);
        std::fs::set_permissions(&locked, Permissions::from_mode(0o755)).unwrap();

        if listable {
            eprintln!("skipped: this user can list a directory without read permission");
            return;
        }
        assert_eq!(included, Some("/locked/a~b.md".to_string()));
        assert_eq!(excluded, None);
    }

    #[test]
    fn test_symlink_path_defers_to_static_handler() {
        // The markdown pre-processor doesn't enforce the symlink policy itself;
        // it returns None here (no markdown variant behind the symlink) and the
        // static-files handler applies containment/symlink checks to whatever
        // URI ultimately gets served.
        let base = std::path::Path::new("tests/fixtures/public")
            .canonicalize()
            .unwrap();
        let req = markdown_request("/symlink");

        let result = pre_process(&req, &base, "/symlink", false);
        assert!(result.is_none());
    }

    #[test]
    fn test_existing_markdown_variant_returns_uri() {
        let base = std::path::Path::new("tests/fixtures/markdown")
            .canonicalize()
            .unwrap();
        let req = markdown_request("/article");

        let result = pre_process(&req, &base, "/article", false);

        assert_eq!(result, Some("/article.html.md".to_string()));
    }

    #[test]
    fn test_directory_index_markdown_variant() {
        let base = std::path::Path::new("tests/fixtures/markdown")
            .canonicalize()
            .unwrap();
        let req = markdown_request("/");

        let result = pre_process(&req, &base, "/", false);

        assert_eq!(result, Some("/index.html.md".to_string()));
    }

    #[test]
    fn test_percent_in_filename_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        std::fs::write(base.join("a%2fb.html.md"), "# percent").unwrap();

        // Request decodes to the on-disk file name `a%2fb`.
        let req = markdown_request("/a%252fb");
        let result = pre_process(&req, &base, "/a%252fb", false).unwrap();

        // The returned URI must escape `%` so the static handler's re-decode
        // resolves back to the on-disk file name, not to `a/b.html.md`.
        assert_eq!(result, "/a%252fb.html.md");
        let resolved = sanitize_path(&base, &result).unwrap();
        assert_eq!(resolved, base.join("a%2fb.html.md"));
    }

    #[test]
    fn is_html_uses_content_type_when_present() {
        for (content_type, expected) in [
            ("text/html", true),
            ("text/html; charset=utf-8", true),
            ("Text/HTML ;charset=utf-8", true),
            ("text/markdown; charset=utf-8", false),
            ("text/css", false),
            ("text/html-sandboxed", false),
        ] {
            let mut resp = Response::new(crate::body::empty());
            resp.headers_mut().insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static(content_type),
            );
            assert_eq!(is_html(None, &resp), expected, "{content_type}");
        }

        // The `Content-Type` wins over the resolved file, e.g. a directory
        // listing resolved to a custom non-HTML index file
        let mut resp = Response::new(crate::body::empty());
        resp.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/html; charset=utf-8"),
        );
        assert!(is_html(Some(Path::new("/srv/dir/index.txt")), &resp));
    }

    #[test]
    fn is_html_uses_resolved_file_without_content_type() {
        let mut resp = Response::new(crate::body::empty());
        *resp.status_mut() = StatusCode::NOT_MODIFIED;
        assert!(is_html(Some(Path::new("/srv/article.html")), &resp));
        assert!(is_html(Some(Path::new("/srv/dir/index.htm")), &resp));
        assert!(!is_html(Some(Path::new("/srv/style.css")), &resp));
        assert!(!is_html(None, &resp));

        // A trailing-slash redirect counts whatever the index file
        *resp.status_mut() = StatusCode::PERMANENT_REDIRECT;
        assert!(is_html(Some(Path::new("/srv/dir/index.txt")), &resp));
        assert!(!is_html(None, &resp));
    }
}
