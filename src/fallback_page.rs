// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Fallback page module useful for a custom page default.
//!

use headers::HeaderMapExt;
use hyper::{Request, Response, StatusCode};
use std::path::{Path, PathBuf};

use crate::body::Body;
use crate::custom_headers;
use crate::error_page::build_html_response;
use crate::exts::headers::Accept;
use crate::fs::path::is_path_within_base;
use crate::{
    Error, Result, bail, exts::http::MethodExt, handler_opts::RequestHandlerOpts, helpers,
};

/// Initializes fallback page processing.
///
/// A missing page leaves the feature off. A page that resolves outside the
/// root directory, after following `..` and symlinks, fails startup.
pub(crate) fn init(file_path: &Path, handler_opts: &mut RequestHandlerOpts) -> Result {
    let found = file_path.is_file();
    if found {
        if !is_path_within_base(file_path, &handler_opts.root_dir) {
            bail!(
                "fallback page {} must be inside the root directory {}",
                file_path.display(),
                handler_opts.root_dir.display()
            );
        }
        handler_opts.page_fallback = helpers::read_text_default(file_path).into_bytes();
        handler_opts.page_fallback_uri_path =
            uri_path_under_root(file_path, &handler_opts.root_dir);
    } else {
        tracing::debug!("fallback page path not found or not a regular file");
    }

    tracing::info!(
        "fallback page: enabled={}, value=\"{}\"",
        found,
        file_path.display()
    );

    Ok(())
}

/// Returns the rule path of `file_path` under `root_dir`, like `/assets/index.html`.
///
/// The page keeps its own name, as a request for it does: only its directory is resolved,
/// so a symlinked page is matched by the name it is configured with. A page that is under
/// the root only once resolved is matched by its resolved path. `None` if neither can be
/// resolved, which leaves custom headers matching the request path only.
fn uri_path_under_root(file_path: &Path, root_dir: &Path) -> Option<String> {
    let root = root_dir.canonicalize().ok()?;
    named_path(file_path)
        .and_then(|file| custom_headers::rule_path_under(&file, &root))
        .or_else(|| custom_headers::rule_path_under(&file_path.canonicalize().ok()?, &root))
}

/// Returns `file_path` with its directory resolved and its file name as written.
fn named_path(file_path: &Path) -> Option<PathBuf> {
    let dir = file_path.parent().filter(|dir| !dir.as_os_str().is_empty());
    let dir = dir.unwrap_or(Path::new(".")).canonicalize().ok()?;
    Some(dir.join(file_path.file_name()?))
}

/// Replace 404 Not Found by the configured fallback page
pub(crate) fn post_process<T>(
    opts: &RequestHandlerOpts,
    req: &Request<T>,
    resp: Response<Body>,
) -> Result<Response<Body>, Error> {
    Ok(if can_serve(opts, req, resp.status()) {
        fallback_response(&opts.page_fallback)
    } else {
        resp
    })
}

/// Returns whether the request and status will be replaced by a fallback page.
pub(crate) fn can_serve<T>(
    opts: &RequestHandlerOpts,
    req: &Request<T>,
    status: StatusCode,
) -> bool {
    req.method().is_get()
        && status == StatusCode::NOT_FOUND
        && !opts.page_fallback.is_empty()
        && !is_missing_asset(req)
}

/// Returns whether the request is for a missing asset (like `/favicon.ico`) rather than a page.
///
/// When the client sends `Sec-Fetch-Dest`, any destination other than a document or a frame
/// is an asset. Otherwise, it is a path with a known non-HTML file extension, sent by a client
/// that did not explicitly ask for HTML. A wildcard like `*/*` does not count as asking for
/// HTML, because browsers append it to the `Accept` header of image and script requests.
fn is_missing_asset<T>(req: &Request<T>) -> bool {
    if let Some(dest) = req.headers().get("sec-fetch-dest") {
        return !matches!(dest.as_bytes(), b"document" | b"iframe" | b"frame");
    }

    let names_non_html_file = mime_guess::from_path(req.uri().path())
        .first()
        .is_some_and(|mime| !matches!(mime.essence_str(), "text/html" | "application/xhtml+xml"));

    names_non_html_file
        && !req.headers().typed_get::<Accept>().is_some_and(|accept| {
            accept
                .preferred_media_type(&["text/html", "application/xhtml+xml"])
                .is_some()
        })
}

/// Checks if a fallback response can be generated, i.e. if it is a `GET` request
/// that would result in a `404` error and a fallback page is configured.
/// If a response can be generated then is returned otherwise `None`.
pub fn fallback_response(page_fallback: &[u8]) -> Response<Body> {
    build_html_response(page_fallback.to_owned(), StatusCode::OK, None)
}

#[cfg(test)]
mod tests {
    use super::post_process;
    use crate::body::Body;
    use crate::{Error, error_page, handler_opts::RequestHandlerOpts};
    use hyper::{Method, Request, Response, StatusCode, Uri};
    use std::path::PathBuf;

    fn make_request(method: &str) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri("/")
            .body(crate::body::empty())
            .unwrap()
    }

    fn make_request_to(uri: &str, accept: Option<&str>, dest: Option<&str>) -> Request<Body> {
        let mut builder = Request::builder().method("GET").uri(uri);
        if let Some(accept) = accept {
            builder = builder.header("Accept", accept);
        }
        if let Some(dest) = dest {
            builder = builder.header("Sec-Fetch-Dest", dest);
        }
        builder.body(crate::body::empty()).unwrap()
    }

    fn fallback_status(uri: &str, accept: Option<&str>) -> StatusCode {
        fallback_status_with_dest(uri, accept, None)
    }

    fn fallback_status_with_dest(
        uri: &str,
        accept: Option<&str>,
        dest: Option<&str>,
    ) -> StatusCode {
        let opts = RequestHandlerOpts {
            page_fallback: vec![1, 2, 3],
            ..Default::default()
        };
        let req = make_request_to(uri, accept, dest);
        let resp = make_response(&StatusCode::NOT_FOUND);
        post_process(&opts, &req, resp).unwrap().status()
    }

    fn make_response(status: &StatusCode) -> Response<Body> {
        error_page::error_response(
            &Uri::try_from("/").unwrap(),
            &Method::GET,
            status,
            &PathBuf::new(),
            &PathBuf::new(),
        )
        .unwrap()
    }

    #[test]
    fn test_success_code() -> Result<(), Error> {
        let opts = RequestHandlerOpts {
            page_fallback: vec![1, 2, 3],
            ..Default::default()
        };
        let req = make_request("GET");
        let resp = make_response(&StatusCode::OK);

        let resp = post_process(&opts, &req, resp)?;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_ne!(
            resp.headers()
                .get("Content-Length")
                .map(|v| v.to_str().unwrap())
                .unwrap_or("3"),
            "3"
        );

        Ok(())
    }

    #[test]
    fn test_wrong_error() -> Result<(), Error> {
        let opts = RequestHandlerOpts {
            page_fallback: vec![1, 2, 3],
            ..Default::default()
        };
        let req = make_request("GET");
        let resp = make_response(&StatusCode::INTERNAL_SERVER_ERROR);

        let resp = post_process(&opts, &req, resp)?;
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_ne!(
            resp.headers()
                .get("Content-Length")
                .map(|v| v.to_str().unwrap())
                .unwrap_or("3"),
            "3"
        );

        Ok(())
    }

    #[test]
    fn test_wrong_method() -> Result<(), Error> {
        let opts = RequestHandlerOpts {
            page_fallback: vec![1, 2, 3],
            ..Default::default()
        };
        let req = make_request("POST");
        let resp = make_response(&StatusCode::NOT_FOUND);

        let resp = post_process(&opts, &req, resp)?;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_ne!(
            resp.headers()
                .get("Content-Length")
                .map(|v| v.to_str().unwrap())
                .unwrap_or("3"),
            "3"
        );

        Ok(())
    }

    #[test]
    fn test_unconfigured() -> Result<(), Error> {
        let opts = RequestHandlerOpts {
            page_fallback: Vec::new(),
            ..Default::default()
        };
        let req = make_request("GET");
        let resp = make_response(&StatusCode::NOT_FOUND);

        let resp = post_process(&opts, &req, resp)?;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        Ok(())
    }

    #[test]
    fn test_fallback() -> Result<(), Error> {
        let opts = RequestHandlerOpts {
            page_fallback: vec![1, 2, 3],
            ..Default::default()
        };
        let req = make_request("GET");
        let resp = make_response(&StatusCode::NOT_FOUND);

        let resp = post_process(&opts, &req, resp)?;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("Content-Length")
                .map(|v| v.to_str().unwrap())
                .unwrap_or("3"),
            "3"
        );

        Ok(())
    }

    #[test]
    fn test_missing_asset_keeps_not_found() {
        // Browsers ask for the favicon with an image `Accept` list that ends in `*/*`.
        let accept = "image/avif,image/webp,image/png,image/svg+xml,image/*;q=0.8,*/*;q=0.5";
        assert_eq!(
            fallback_status("/favicon.ico", Some(accept)),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            fallback_status("/assets/app.js", Some("*/*")),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            fallback_status("/img/logo.png", None),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn test_html_navigation_still_falls_back() {
        let accept = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
        // A client-side route.
        assert_eq!(fallback_status("/users/42", Some(accept)), StatusCode::OK);
        assert_eq!(fallback_status("/users/42", Some("*/*")), StatusCode::OK);
        assert_eq!(fallback_status("/users/42", None), StatusCode::OK);
        // A route that happens to end in a file-like segment, requested as a page.
        assert_eq!(
            fallback_status("/files/report.pdf", Some(accept)),
            StatusCode::OK
        );
    }

    #[test]
    fn test_html_and_unknown_extensions_still_fall_back() {
        assert_eq!(fallback_status("/missing.html", None), StatusCode::OK);
        assert_eq!(
            fallback_status("/user/john.doe", Some("*/*")),
            StatusCode::OK
        );
    }

    #[test]
    fn test_dotted_route_without_html_accept_keeps_not_found() {
        // `.com` is a known extension, so non-browser clients get a 404 for such routes.
        assert_eq!(
            fallback_status("/search/example.com", Some("*/*")),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            fallback_status("/search/example.com", Some("text/html,*/*;q=0.8")),
            StatusCode::OK
        );
    }

    #[test]
    fn test_sec_fetch_dest_decides_when_present() {
        // Extensionless asset URLs are still detected.
        assert_eq!(
            fallback_status_with_dest("/assets/chunk-abc", Some("*/*"), Some("script")),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            fallback_status_with_dest("/api/users", Some("*/*"), Some("empty")),
            StatusCode::NOT_FOUND
        );
        // Navigations fall back regardless of the extension.
        for dest in ["document", "iframe", "frame"] {
            assert_eq!(
                fallback_status_with_dest("/search/example.com", Some("*/*"), Some(dest)),
                StatusCode::OK
            );
        }
    }

    #[test]
    fn test_zero_quality_html_does_not_count_as_requested() {
        assert_eq!(
            fallback_status("/favicon.ico", Some("text/html;q=0, */*")),
            StatusCode::NOT_FOUND
        );
    }

    fn init_from(file_path: &str) -> crate::Result<RequestHandlerOpts> {
        let mut opts = RequestHandlerOpts {
            root_dir: PathBuf::from("tests/fixtures/public"),
            ..Default::default()
        };
        super::init(&PathBuf::from(file_path), &mut opts)?;
        Ok(opts)
    }

    #[test]
    fn init_enables_a_page_inside_the_root() {
        let opts = init_from("tests/fixtures/public/assets/index.html").unwrap();
        assert!(!opts.page_fallback.is_empty());

        // `..` is fine as long as the page still ends up inside the root
        let opts = init_from("tests/fixtures/public/../public/assets/index.html").unwrap();
        assert!(!opts.page_fallback.is_empty());
    }

    #[test]
    fn init_leaves_a_missing_page_disabled() {
        let opts = init_from("tests/fixtures/public/missing.html").unwrap();
        assert!(opts.page_fallback.is_empty());
    }

    #[test]
    fn init_keeps_the_page_path_under_the_root() {
        let opts = init_from("tests/fixtures/public/assets/index.html").unwrap();
        assert_eq!(
            opts.page_fallback_uri_path.as_deref(),
            Some("/assets/index.html")
        );
        let opts = init_from("tests/fixtures/public/../public/assets/index.html").unwrap();
        assert_eq!(
            opts.page_fallback_uri_path.as_deref(),
            Some("/assets/index.html")
        );
        // In the spelling custom header sources are matched in
        let opts = init_from("tests/fixtures/public/spécial-directöry.net/spécial file.txt~");
        assert_eq!(
            opts.unwrap().page_fallback_uri_path.as_deref(),
            Some("/sp%C3%A9cial-direct%C3%B6ry.net/sp%C3%A9cial%20file.txt~")
        );
        let opts = init_from("tests/fixtures/public/missing.html").unwrap();
        assert!(opts.page_fallback_uri_path.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn init_keeps_the_name_of_a_symlinked_page() {
        use std::os::unix::fs::symlink;

        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        std::fs::create_dir_all(root.join("releases")).unwrap();
        std::fs::write(root.join("releases/app.html"), "page").unwrap();
        symlink("releases/app.html", root.join("index.html")).unwrap();
        symlink(
            root.join("releases/app.html"),
            base.path().join("link.html"),
        )
        .unwrap();

        let uri_path = |file_path: PathBuf| {
            let mut opts = RequestHandlerOpts {
                root_dir: root.clone(),
                ..Default::default()
            };
            super::init(&file_path, &mut opts).unwrap();
            opts.page_fallback_uri_path
        };

        // By the link, as a request for `/index.html` is, not by its target
        assert_eq!(
            uri_path(root.join("index.html")).as_deref(),
            Some("/index.html")
        );
        // A link outside the root has no path under it, so by its target
        assert_eq!(
            uri_path(base.path().join("link.html")).as_deref(),
            Some("/releases/app.html")
        );
    }

    #[test]
    fn init_rejects_a_page_outside_the_root() {
        assert!(init_from("tests/fixtures/public/../markdown/article.html").is_err());
        assert!(init_from("Cargo.toml").is_err());
        // `readme.md` is a symlink inside the root that points out of it
        assert!(init_from("tests/fixtures/public/readme.md").is_err());
    }
}
