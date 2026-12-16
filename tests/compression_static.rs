#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(rust_2018_idioms)]
#![deny(dead_code)]

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use http_body_util::BodyExt;
    use hyper::Request;
    use std::net::SocketAddr;
    use std::path::PathBuf;

    #[cfg(feature = "directory-listing")]
    use static_web_server::directory_listing::DirListFmt;
    use static_web_server::{
        settings::cli::General,
        testing::fixtures::{
            REMOTE_ADDR, fixture_req_handler, fixture_req_handler_opts, fixture_settings,
        },
    };

    #[tokio::test]
    async fn compression_static_file_exists() {
        let archive_path = PathBuf::from("tests/fixtures/public/index.htm.br");
        let archive_buf =
            std::fs::read(&archive_path).expect("unexpected error when reading archive file");
        let archive_buf = Bytes::from(archive_buf);

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            compression_static: true,
            etag: true,
            index_files: "index.htm, index.html".to_owned(),
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/index.htm".parse().unwrap();
        req.headers_mut().insert(
            http::header::ACCEPT_ENCODING,
            "gzip, deflate, br".parse().unwrap(),
        );

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                let headers = res.headers();

                assert_eq!(res.status(), 200);
                assert_eq!(headers["content-length"], archive_buf.len().to_string());
                assert_eq!(headers["content-encoding"], "br");
                assert_eq!(headers["accept-ranges"], "bytes");
                assert!(!headers["last-modified"].is_empty());
                assert_eq!(
                    &headers["content-type"], "text/html; charset=utf-8",
                    "content-type is not html"
                );
                assert_eq!(headers["vary"], "accept-encoding");

                let body = res
                    .into_body()
                    .collect()
                    .await
                    .expect("unexpected bytes error during `body` conversion")
                    .to_bytes();

                assert_eq!(
                    body, archive_buf,
                    "body and archive_buf are not equal in length"
                );
            }
            Err(err) => panic!("unexpected error: {err}"),
        };
    }

    #[tokio::test]
    async fn compression_static_suboptimal_file_exists() {
        let archive_path = PathBuf::from("tests/fixtures/public/404.html.br");
        let archive_buf =
            std::fs::read(&archive_path).expect("unexpected error when reading archive file");
        let archive_buf = Bytes::from(archive_buf);

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            compression_static: true,
            etag: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/404.html".parse().unwrap();
        req.headers_mut().insert(
            http::header::ACCEPT_ENCODING,
            "gzip, deflate, br, zstd".parse().unwrap(),
        );

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                let headers = res.headers();

                assert_eq!(res.status(), 200);
                assert_eq!(headers["content-length"], archive_buf.len().to_string());
                assert_eq!(headers["content-encoding"], "br");
                assert_eq!(headers["accept-ranges"], "bytes");
                assert!(!headers["last-modified"].is_empty());
                assert_eq!(
                    &headers["content-type"], "text/html; charset=utf-8",
                    "content-type is not html"
                );
                assert_eq!(headers["vary"], "accept-encoding");

                let body = res
                    .into_body()
                    .collect()
                    .await
                    .expect("unexpected bytes error during `body` conversion")
                    .to_bytes();

                assert_eq!(
                    body, archive_buf,
                    "body and archive_buf are not equal in length"
                );
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    #[tokio::test]
    async fn compression_static_file_does_not_exist() {
        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            etag: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/index.htm".parse().unwrap();
        req.headers_mut()
            .insert(http::header::ACCEPT_ENCODING, "br".parse().unwrap());

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                let headers = res.headers();

                assert_eq!(res.status(), 200);
                assert_eq!(headers["accept-ranges"], "bytes");
                assert_eq!(headers["content-encoding"], "br");
                assert!(!headers["last-modified"].is_empty());
                assert_eq!(
                    &headers["content-type"], "text/html; charset=utf-8",
                    "content-type is not html"
                );
                assert_eq!(headers["vary"], "accept-encoding");
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    #[tokio::test]
    #[cfg(feature = "directory-listing")]
    async fn compression_static_index_file() {
        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            etag: true,
            directory_listing: true,
            directory_listing_format: DirListFmt::Html,
            include_hidden: true,
            follow_symlinks: true,
            index_files: "index.htm, index.html".to_owned(),
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost".parse().unwrap();
        req.headers_mut()
            .insert(http::header::ACCEPT_ENCODING, "br, gzip".parse().unwrap());

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                let headers = res.headers();

                assert_eq!(res.status(), 200);
                assert_eq!(headers["accept-ranges"], "bytes");
                assert_eq!(headers["content-encoding"], "br");
                assert!(!headers["last-modified"].is_empty());
                assert_eq!(
                    &headers["content-type"], "text/html; charset=utf-8",
                    "content-type is not html"
                );
                assert_eq!(headers["vary"], "accept-encoding");
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    #[tokio::test]
    async fn compression_static_zstd_file_exists() {
        let archive_path = PathBuf::from("tests/fixtures/public/assets/main.css.zst");
        let archive_buf =
            std::fs::read(&archive_path).expect("unexpected error when reading archive file");
        let archive_buf = Bytes::from(archive_buf);

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            etag: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/assets/main.css".parse().unwrap();
        req.headers_mut().insert(
            http::header::ACCEPT_ENCODING,
            "gzip, deflate, br, zstd".parse().unwrap(),
        );

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                let headers = res.headers();

                assert_eq!(res.status(), 200);
                assert_eq!(headers["content-length"], archive_buf.len().to_string());
                assert_eq!(headers["content-encoding"], "zstd");
                assert_eq!(headers["accept-ranges"], "bytes");
                assert!(!headers["last-modified"].is_empty());
                assert_eq!(
                    &headers["content-type"], "text/css",
                    "content-type is not css"
                );
                assert_eq!(headers["vary"], "accept-encoding");

                let body = res
                    .into_body()
                    .collect()
                    .await
                    .expect("unexpected bytes error during `body` conversion")
                    .to_bytes();

                assert_eq!(
                    body, archive_buf,
                    "body and archive_buf are not equal in length"
                );
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    /// When the requested path does not exist on disk and no `.html`-suffixed
    /// sibling exists either, SWS must return 404 without probing for
    /// pre-compressed (`.br`/`.gz`/`.zst`) siblings of the missing path.
    /// See issue #617 for the rationale behind this behavior.
    #[tokio::test]
    async fn compression_static_missing_file_skips_precompressed_probes() {
        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            etag: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/this-path-does-not-exist".parse().unwrap();
        req.headers_mut().insert(
            http::header::ACCEPT_ENCODING,
            "gzip, deflate, br, zstd".parse().unwrap(),
        );

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 404);
                assert!(!res.headers().contains_key("content-encoding"));
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    /// When the requested path does not exist but its `.html`-suffixed
    /// sibling does, SWS must resolve the suffixed path and, if a
    /// pre-compressed sibling of *that* `.html` file exists, serve it.
    ///
    /// Before the issue #617 fix the pre-compressed `.html` sibling was
    /// ignored on the html-suffix fallback path.
    #[tokio::test]
    async fn compression_static_html_suffix_serves_precompressed_variant() {
        let archive_path = PathBuf::from("tests/fixtures/public/404.html.br");
        let archive_buf =
            std::fs::read(&archive_path).expect("unexpected error when reading archive file");
        let archive_buf = Bytes::from(archive_buf);

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            etag: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        // Request `/404` (no extension): SWS appends `.html`, finds
        // `404.html`, and should then serve the pre-compressed
        // `404.html.br` sibling.
        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/404".parse().unwrap();
        req.headers_mut().insert(
            http::header::ACCEPT_ENCODING,
            "gzip, deflate, br, zstd".parse().unwrap(),
        );

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                let headers = res.headers();

                assert_eq!(res.status(), 200);
                assert_eq!(headers["content-encoding"], "br");
                assert_eq!(headers["vary"], "accept-encoding");
                assert_eq!(
                    &headers["content-type"], "text/html; charset=utf-8",
                    "content-type is not html"
                );

                let body = res
                    .into_body()
                    .collect()
                    .await
                    .expect("unexpected bytes error during `body` conversion")
                    .to_bytes();

                assert_eq!(body, archive_buf, "body must equal the .html.br archive");
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    /// When a directory has no index file at all, SWS must fall back to
    /// the directory listing (or 404 when listing is disabled) without
    /// probing for pre-compressed siblings of the non-existent index.
    ///
    /// Regression for issue #617: previously the in-loop and post-loop
    /// pre-compressed probes ran even when the index file did not exist,
    /// wasting `stat(2)` syscalls per configured encoding.
    #[tokio::test]
    async fn compression_static_missing_index_skips_precompressed_probes() {
        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            etag: true,
            // Use only an index name that does not exist in `assets/` so
            // SWS exercises the no-index-found branch.
            index_files: "missing-index.html".to_owned(),
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/assets/".parse().unwrap();
        req.headers_mut().insert(
            http::header::ACCEPT_ENCODING,
            "gzip, deflate, br, zstd".parse().unwrap(),
        );

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                // Directory listing is disabled in the default fixture, so
                // the response must be a plain 404 with no content-encoding
                // header from a stray pre-compressed match.
                assert_eq!(res.status(), 404);
                assert!(!res.headers().contains_key("content-encoding"));
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    // Regression test for https://github.com/static-web-server/static-web-server/issues/721
    // The response body must be the WHOLE pre-compressed variant, even when
    // the variant is LARGER than the original file (typical for tiny files,
    // where compression overhead dominates). The body used to be truncated
    // to the original file's length.
    #[tokio::test]
    async fn compression_static_variant_larger_than_original() {
        let archive_path = PathBuf::from("tests/fixtures/public/assets/tiny.js.br");
        let archive_buf =
            std::fs::read(&archive_path).expect("unexpected error when reading archive file");
        let archive_buf = Bytes::from(archive_buf);

        let original_len = std::fs::metadata("tests/fixtures/public/assets/tiny.js")
            .expect("unexpected error when reading the original file metadata")
            .len();
        assert!(
            archive_buf.len() as u64 > original_len,
            "the fixture must keep the variant larger than the original"
        );

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            compression_static: true,
            etag: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/assets/tiny.js".parse().unwrap();
        req.headers_mut().insert(
            http::header::ACCEPT_ENCODING,
            "gzip, deflate, br".parse().unwrap(),
        );

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(res.headers()["content-encoding"], "br");

                let body = res
                    .into_body()
                    .collect()
                    .await
                    .expect("unexpected bytes error during `body` conversion")
                    .to_bytes();

                assert_eq!(
                    body, archive_buf,
                    "body must be the complete pre-compressed variant"
                );
            }
            Err(err) => panic!("unexpected error: {err}"),
        };
    }

    // Regression test for https://github.com/static-web-server/static-web-server/issues/761
    // A `.gz` file is not a valid `deflate` body, so a client that accepts
    // only `deflate` must get the original file instead of the `.gz` variant.
    #[tokio::test]
    async fn compression_static_deflate_only_skips_gzip_variant() {
        let file_buf = std::fs::read("tests/fixtures/public/assets/index.html")
            .expect("unexpected error when reading the original file");
        let file_buf = Bytes::from(file_buf);

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/assets/index.html".parse().unwrap();
        req.headers_mut()
            .insert(http::header::ACCEPT_ENCODING, "deflate".parse().unwrap());

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 200);
                assert!(!res.headers().contains_key("content-encoding"));
                assert_eq!(res.headers()["vary"], "accept-encoding");

                let body = res
                    .into_body()
                    .collect()
                    .await
                    .expect("unexpected bytes error during `body` conversion")
                    .to_bytes();

                assert_eq!(body, file_buf, "body must be the original file");
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    // When `deflate` is preferred over `gzip`, negotiation must fall through
    // to `gzip` and serve the `.gz` variant labelled as `gzip`.
    #[tokio::test]
    async fn compression_static_deflate_preferred_serves_gzip_variant() {
        let archive_buf = std::fs::read("tests/fixtures/public/assets/index.html.gz")
            .expect("unexpected error when reading archive file");
        let archive_buf = Bytes::from(archive_buf);

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        for accept_encoding in ["deflate, gzip", "deflate, gzip;q=0.5"] {
            let mut req = Request::new(());
            *req.method_mut() = hyper::Method::GET;
            *req.uri_mut() = "http://localhost/assets/index.html".parse().unwrap();
            req.headers_mut().insert(
                http::header::ACCEPT_ENCODING,
                accept_encoding.parse().unwrap(),
            );

            match req_handler.handle(&mut req, remote_addr).await {
                Ok(res) => {
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-encoding"], "gzip");
                    assert_eq!(res.headers()["vary"], "accept-encoding");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();

                    assert_eq!(body, archive_buf, "body must be the .gz variant");
                }
                Err(err) => panic!("unexpected error: {err}"),
            }
        }
    }

    // With on-the-fly compression enabled, a client that accepts only
    // `deflate` must get a body compressed on the fly, not the `.gz` variant.
    #[tokio::test]
    #[cfg(any(feature = "compression", feature = "compression-deflate"))]
    async fn compression_static_deflate_only_compresses_on_the_fly() {
        let archive_buf = std::fs::read("tests/fixtures/public/assets/index.html.gz")
            .expect("unexpected error when reading archive file");

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            compression: true,
            compression_static: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/assets/index.html".parse().unwrap();
        req.headers_mut()
            .insert(http::header::ACCEPT_ENCODING, "deflate".parse().unwrap());

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(res.headers()["content-encoding"], "deflate");

                let body = res
                    .into_body()
                    .collect()
                    .await
                    .expect("unexpected bytes error during `body` conversion")
                    .to_bytes();

                assert!(!body.is_empty(), "body must not be empty");
                assert!(
                    !body.starts_with(&[0x1f, 0x8b]),
                    "body must not be gzip data"
                );
                assert_ne!(body, archive_buf, "body must not be the .gz variant");
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    // A `304`, `412` or `416` for a pre-compressed variant has no content, so it gets
    // no `Content-Encoding` either.
    #[tokio::test]
    async fn compression_static_skips_responses_without_content() {
        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression: false,
            compression_static: true,
            etag: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let request = |name: &'static str, value: &str| {
            let mut req = Request::new(());
            *req.uri_mut() = "http://localhost/assets/index.html".parse().unwrap();
            req.headers_mut()
                .insert(http::header::ACCEPT_ENCODING, "gzip".parse().unwrap());
            req.headers_mut()
                .insert(name, value.parse::<http::HeaderValue>().unwrap());
            req
        };

        let res = req_handler
            .handle(&mut request("accept", "*/*"), remote_addr)
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["content-encoding"], "gzip");
        let etag = res.headers()["etag"].to_str().unwrap().to_owned();

        // `Range` is ignored on `HEAD`, which gets the `200` of the variant
        let (get, head) = (hyper::Method::GET, hyper::Method::HEAD);
        for (name, value, status, methods) in [
            ("if-none-match", etag.as_str(), 304, &[&get, &head][..]),
            ("if-match", "\"x\"", 412, &[&get, &head][..]),
            ("range", "bytes=99999-", 416, &[&get][..]),
        ] {
            for &method in methods {
                let mut req = request(name, value);
                *req.method_mut() = method.clone();
                let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
                assert_eq!(res.status(), status, "{method} {name}");
                assert_eq!(
                    res.headers().get("content-encoding"),
                    None,
                    "{method} {name}"
                );
            }
        }
    }

    // `tiny.js.br` is larger than `tiny.js`, so the length can't be the original's
    #[tokio::test]
    async fn compression_static_variant_has_content_length() {
        let variant_len = std::fs::metadata("tests/fixtures/public/assets/tiny.js.br")
            .expect("unexpected error when reading the variant metadata")
            .len();

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            compression_static: true,
            ..opts.general
        };
        let req_handler_opts = fixture_req_handler_opts(general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let request = |method: hyper::Method| {
            let mut req = Request::new(());
            *req.method_mut() = method;
            *req.uri_mut() = "http://localhost/assets/tiny.js".parse().unwrap();
            req.headers_mut()
                .insert(http::header::ACCEPT_ENCODING, "br".parse().unwrap());
            req
        };

        for method in [hyper::Method::GET, hyper::Method::HEAD] {
            let res = req_handler
                .handle(&mut request(method.clone()), remote_addr)
                .await
                .unwrap();
            assert_eq!(res.status(), 200, "{method}");
            assert_eq!(res.headers()["content-encoding"], "br", "{method}");
            assert_eq!(
                res.headers()["content-length"],
                variant_len.to_string(),
                "{method}"
            );
        }

        let mut req = request(hyper::Method::GET);
        req.headers_mut()
            .insert(http::header::RANGE, "bytes=0-9".parse().unwrap());
        let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
        assert_eq!(res.status(), 206);
        assert_eq!(
            res.headers()["content-range"],
            format!("bytes 0-9/{variant_len}")
        );
        assert_eq!(res.headers()["content-length"], "10");
    }
}
