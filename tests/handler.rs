#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(rust_2018_idioms)]
#![deny(dead_code)]

#[cfg(test)]
pub mod tests {
    use headers::HeaderValue;
    use hyper::{Method, Request};
    use std::net::SocketAddr;

    use static_web_server::exts::http::MethodExt;
    use static_web_server::testing::fixtures::{
        REMOTE_ADDR, fixture_req_handler, fixture_req_handler_opts, fixture_settings,
    };

    #[tokio::test]
    async fn custom_headers_apply_for_dir() {
        let opts = fixture_settings("toml/handler.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(
                    res.headers().get("content-type"),
                    Some(&HeaderValue::from_static("text/html; charset=utf-8"))
                );
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-deflate",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd"
                ))]
                #[cfg(feature = "compression")]
                assert_eq!(
                    res.headers().get("vary"),
                    Some(&HeaderValue::from_static("accept-encoding"))
                );

                assert_eq!(
                    res.headers().get("server"),
                    Some(&HeaderValue::from_static("Static Web Server"))
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn custom_headers_apply_for_file() {
        let opts = fixture_settings("toml/handler.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::new(());
        *req.method_mut() = hyper::Method::GET;
        *req.uri_mut() = "http://localhost/index.html".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(
                    res.headers().get("content-type"),
                    Some(&HeaderValue::from_static("text/html; charset=utf-8"))
                );
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-deflate",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd"
                ))]
                #[cfg(feature = "compression")]
                assert_eq!(
                    res.headers().get("vary"),
                    Some(&HeaderValue::from_static("accept-encoding"))
                );

                assert_eq!(
                    res.headers().get("cache-control"),
                    Some(&HeaderValue::from_static("no-cache"))
                );
                assert_eq!(
                    res.headers().get("server"),
                    Some(&HeaderValue::from_static("Static Web Server"))
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn check_allowed_methods() {
        let opts = fixture_settings("toml/handler.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let methods = [
            Method::CONNECT,
            Method::DELETE,
            Method::GET,
            Method::HEAD,
            Method::PATCH,
            Method::POST,
            Method::PUT,
            Method::TRACE,
        ];
        for method in methods {
            let mut req = Request::new(());
            *req.method_mut() = method.clone();
            *req.uri_mut() = "http://localhost/index.html".parse().unwrap();

            match req_handler.handle(&mut req, remote_addr).await {
                Ok(res) => {
                    if method.is_allowed() {
                        assert_eq!(res.status(), 200);
                        assert_eq!(
                            res.headers().get("content-type"),
                            Some(&HeaderValue::from_static("text/html; charset=utf-8"))
                        );

                        #[cfg(feature = "compression")]
                        assert_eq!(
                            res.headers().get("vary"),
                            Some(&HeaderValue::from_static("accept-encoding"))
                        );

                        assert_eq!(
                            res.headers().get("server"),
                            Some(&HeaderValue::from_static("Static Web Server"))
                        );
                    } else {
                        assert_eq!(res.status(), 405);
                    }
                }
                Err(err) => {
                    panic!("unexpected error: {err}")
                }
            };
        }
    }

    #[cfg(all(feature = "basic-auth", feature = "metrics"))]
    #[tokio::test]
    async fn metrics_requires_basic_auth_when_enabled() {
        let opts = fixture_settings("toml/handler.toml");
        let mut req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        req_handler_opts.basic_auth =
            "jq:$2y$05$32zazJ1yzhlDHnt26L3MFOgY0HVqPmDUvG0KUx6cjf9RDiUGp/M9q".into();
        req_handler_opts.metrics_enabled = true;
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::new(());
        *req.method_mut() = Method::GET;
        *req.uri_mut() = "http://localhost/metrics".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 401);
                assert!(res.headers().get("www-authenticate").is_some());
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[cfg(all(feature = "basic-auth", feature = "metrics"))]
    #[tokio::test]
    async fn metrics_allows_valid_basic_auth_when_enabled() {
        let opts = fixture_settings("toml/handler.toml");
        let mut req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        req_handler_opts.basic_auth =
            "jq:$2y$05$32zazJ1yzhlDHnt26L3MFOgY0HVqPmDUvG0KUx6cjf9RDiUGp/M9q".into();
        req_handler_opts.metrics_enabled = true;
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::new(());
        *req.method_mut() = Method::GET;
        *req.uri_mut() = "http://localhost/metrics".parse().unwrap();
        req.headers_mut()
            .insert("authorization", HeaderValue::from_static("Basic anE6anE="));

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(
                    res.headers().get("content-type"),
                    Some(&HeaderValue::from_static("text/plain; charset=utf-8"))
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[cfg(feature = "fallback-page")]
    #[tokio::test]
    async fn page_fallback_does_not_log_not_found_warning() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use tracing::{Event, Level, Subscriber};
        use tracing_subscriber::{Layer, layer::Context, prelude::*};

        #[derive(Clone, Default)]
        struct WarningCounter(Arc<AtomicUsize>);

        impl<S> Layer<S> for WarningCounter
        where
            S: Subscriber,
        {
            fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
                if *event.metadata().level() == Level::WARN {
                    self.0.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        let opts = fixture_settings("toml/handler.toml");
        let mut req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        req_handler_opts.page_fallback = b"fallback".to_vec();
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let warnings = WarningCounter::default();
        let subscriber = tracing_subscriber::registry().with(warnings.clone());
        let _guard = tracing::subscriber::set_default(subscriber);

        let mut req = Request::new(());
        *req.method_mut() = Method::GET;
        *req.uri_mut() = "http://localhost/missing-route".parse().unwrap();

        let resp = req_handler
            .handle(&mut req, remote_addr)
            .await
            .expect("fallback request should succeed");

        assert_eq!(resp.status(), 200);
        assert_eq!(warnings.0.load(Ordering::Relaxed), 0);
    }

    #[cfg(feature = "fallback-page")]
    #[tokio::test]
    async fn page_fallback_keeps_not_found_for_missing_assets() {
        let opts = fixture_settings("toml/handler.toml");
        let mut req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        req_handler_opts.page_fallback = b"fallback".to_vec();
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        // A browser asking for a favicon that does not exist.
        let mut req = Request::new(());
        *req.method_mut() = Method::GET;
        *req.uri_mut() = "http://localhost/favicon.ico".parse().unwrap();
        req.headers_mut().insert(
            "accept",
            HeaderValue::from_static("image/avif,image/webp,image/*,*/*;q=0.8"),
        );
        let resp = req_handler
            .handle(&mut req, remote_addr)
            .await
            .expect("missing asset request should succeed");
        assert_eq!(resp.status(), 404);

        // A browser navigating to a client-side route.
        let mut req = Request::new(());
        *req.method_mut() = Method::GET;
        *req.uri_mut() = "http://localhost/missing-route".parse().unwrap();
        req.headers_mut()
            .insert("accept", HeaderValue::from_static("text/html,*/*;q=0.8"));
        let resp = req_handler
            .handle(&mut req, remote_addr)
            .await
            .expect("fallback request should succeed");
        assert_eq!(resp.status(), 200);
    }

    #[cfg(all(feature = "basic-auth", feature = "mem-cache"))]
    #[tokio::test]
    async fn basic_auth_options_never_serves_cached_file() {
        use http_body_util::BodyExt;
        use static_web_server::cors;
        use static_web_server::mem_cache::cache;
        use static_web_server::settings::{Advanced, file::MemoryCache};

        let opts = fixture_settings("toml/handler.toml");
        let advanced = Advanced {
            memory_cache: Some(MemoryCache {
                capacity: None,
                ttl: None,
                tti: None,
                max_file_size: None,
            }),
            ..Default::default()
        };
        let mut req_handler_opts = fixture_req_handler_opts(opts.general, Some(advanced));
        req_handler_opts.basic_auth =
            "jq:$2y$05$32zazJ1yzhlDHnt26L3MFOgY0HVqPmDUvG0KUx6cjf9RDiUGp/M9q".into();
        req_handler_opts.cors = cors::new("*", "", "");
        cache::init(&mut req_handler_opts).unwrap();
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let request = |method: Method, headers: &[(&'static str, &'static str)]| {
            let mut req = Request::new(());
            *req.method_mut() = method;
            *req.uri_mut() = "http://localhost/index.html".parse().unwrap();
            for (name, value) in headers {
                req.headers_mut()
                    .insert(*name, HeaderValue::from_static(value));
            }
            req
        };
        let auth = ("authorization", "Basic anE6anE=");

        // An authenticated client caches the file
        for _ in 0..2 {
            let mut req = request(Method::GET, &[auth]);
            let resp = req_handler.handle(&mut req, remote_addr).await.unwrap();
            assert_eq!(resp.status(), 200);
            resp.into_body().collect().await.unwrap();
        }
        let mut req = request(Method::GET, &[auth]);
        let resp = req_handler.handle(&mut req, remote_addr).await.unwrap();
        assert_eq!(resp.headers()["x-cache"], "HIT");

        // A plain `OPTIONS` request must authenticate
        let mut req = request(Method::OPTIONS, &[]);
        let resp = req_handler.handle(&mut req, remote_addr).await.unwrap();
        assert_eq!(resp.status(), 401);

        // A CORS preflight skips authentication but gets no file content
        let mut req = request(
            Method::OPTIONS,
            &[
                ("origin", "https://example.com"),
                ("access-control-request-method", "GET"),
            ],
        );
        let resp = req_handler.handle(&mut req, remote_addr).await.unwrap();
        assert_eq!(resp.status(), 204);
        assert!(resp.headers().get("x-cache").is_none());
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn head_returns_empty_body_matching_get_headers() {
        use http_body::Body as _;
        use http_body_util::BodyExt;
        use hyper::Response;
        use static_web_server::body::Body;
        use static_web_server::cors;
        use static_web_server::handler::RequestHandler;
        use static_web_server::settings::cli::General;

        async fn send(
            handler: &RequestHandler,
            method: Method,
            uri: &str,
            headers: &[(&'static str, &str)],
        ) -> Response<Body> {
            let mut req = Request::new(());
            *req.method_mut() = method;
            *req.uri_mut() = format!("http://localhost{uri}").parse().unwrap();
            for (name, value) in headers {
                req.headers_mut()
                    .insert(*name, HeaderValue::from_str(value).unwrap());
            }
            handler.handle(&mut req, None).await.unwrap()
        }

        async fn assert_head_matches_get(
            handler: &RequestHandler,
            uri: &str,
            headers: &[(&'static str, &str)],
            expected_status: u16,
            label: &str,
        ) {
            let get_resp = send(handler, Method::GET, uri, headers).await;
            let head_resp = send(handler, Method::HEAD, uri, headers).await;

            assert_eq!(get_resp.status().as_u16(), expected_status, "GET {label}");
            assert_eq!(head_resp.status().as_u16(), expected_status, "HEAD {label}");
            assert_eq!(
                head_resp.headers(),
                get_resp.headers(),
                "HEAD headers differ from GET for {label}"
            );
            assert!(
                head_resp.body().is_end_stream(),
                "HEAD body must be end_stream for {label}"
            );
            let head_bytes = head_resp.into_body().collect().await.unwrap().to_bytes();
            assert!(
                head_bytes.is_empty(),
                "HEAD body must be empty for {label}, got {} bytes",
                head_bytes.len()
            );
        }

        // Standard public fixtures with CORS, security headers, custom headers, ETag, static compression.
        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            compression_static: true,
            etag: true,
            security_headers: true,
            ..opts.general
        };
        let mut handler_opts = fixture_req_handler_opts(general, opts.advanced);
        handler_opts.cors = cors::new("*", "", "");
        let handler = fixture_req_handler(handler_opts);

        // Identity disk file (with CORS + custom + security headers).
        assert_head_matches_get(
            &handler,
            "/index.htm",
            &[("origin", "https://example.com")],
            200,
            "identity disk file",
        )
        .await;

        // Pre-compressed variant (.br).
        assert_head_matches_get(
            &handler,
            "/index.htm",
            &[("accept-encoding", "br")],
            200,
            "pre-compressed brotli",
        )
        .await;

        // 206 partial content (identity and pre-compressed).
        assert_head_matches_get(
            &handler,
            "/index.htm",
            &[("range", "bytes=0-9")],
            206,
            "206 identity range",
        )
        .await;
        assert_head_matches_get(
            &handler,
            "/index.htm",
            &[("accept-encoding", "br"), ("range", "bytes=0-9")],
            206,
            "206 pre-compressed range",
        )
        .await;

        // 416 unsatisfiable range.
        assert_head_matches_get(
            &handler,
            "/index.htm",
            &[("range", "bytes=999999-")],
            416,
            "416 unsatisfiable range",
        )
        .await;

        // 304 Not Modified and 412 Precondition Failed.
        let initial = send(&handler, Method::GET, "/index.htm", &[]).await;
        let etag = initial.headers()["etag"].to_str().unwrap().to_owned();
        assert_head_matches_get(
            &handler,
            "/index.htm",
            &[("if-none-match", etag.as_str())],
            304,
            "304 If-None-Match",
        )
        .await;
        assert_head_matches_get(
            &handler,
            "/index.htm",
            &[("if-match", "\"does-not-match\"")],
            412,
            "412 If-Match",
        )
        .await;

        // 404 error page.
        assert_head_matches_get(&handler, "/does-not-exist", &[], 404, "404 error page").await;

        // Dynamic compression (file above 200-byte threshold).
        #[cfg(feature = "compression")]
        {
            let comp_opts = fixture_settings("toml/handler_fixtures.toml");
            let comp_general = General {
                root: std::path::PathBuf::from("tests/fixtures/compression"),
                compression: true,
                compression_static: false,
                ..comp_opts.general
            };
            let comp_handler =
                fixture_req_handler(fixture_req_handler_opts(comp_general, comp_opts.advanced));
            assert_head_matches_get(
                &comp_handler,
                "/large-test.html",
                &[("accept-encoding", "gzip")],
                200,
                "dynamic gzip compression",
            )
            .await;
            let comp_head = send(
                &comp_handler,
                Method::HEAD,
                "/large-test.html",
                &[("accept-encoding", "gzip")],
            )
            .await;
            assert_eq!(comp_head.headers()["content-encoding"], "gzip");
            assert!(comp_head.headers().get("content-length").is_none());
            assert!(
                comp_head
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .is_empty()
            );
        }

        // Markdown negotiation.
        let md_opts = fixture_settings("toml/markdown_enabled.toml");
        let md_handler =
            fixture_req_handler(fixture_req_handler_opts(md_opts.general, md_opts.advanced));
        assert_head_matches_get(
            &md_handler,
            "/article",
            &[("accept", "text/markdown")],
            200,
            "markdown negotiation",
        )
        .await;

        // Image negotiation.
        let img_opts = fixture_settings("toml/image_negotiation_enabled.toml");
        let img_handler = fixture_req_handler(fixture_req_handler_opts(
            img_opts.general,
            img_opts.advanced,
        ));
        assert_head_matches_get(
            &img_handler,
            "/sws.jpg",
            &[("accept", "image/avif,image/webp,*/*;q=0.8")],
            200,
            "image negotiation",
        )
        .await;

        // Fallback page configured: HEAD on missing route keeps 404 with empty body.
        #[cfg(feature = "fallback-page")]
        {
            let fb_opts = fixture_settings("toml/handler_fixtures.toml");
            let mut fb_handler_opts = fixture_req_handler_opts(fb_opts.general, fb_opts.advanced);
            fb_handler_opts.page_fallback = b"<html>fallback</html>".to_vec();
            let fb_handler = fixture_req_handler(fb_handler_opts);
            let mut req = Request::new(());
            *req.method_mut() = Method::HEAD;
            *req.uri_mut() = "http://localhost/missing-route".parse().unwrap();
            let resp = fb_handler.handle(&mut req, None).await.unwrap();
            assert_eq!(resp.status(), 404);
            assert!(resp.body().is_end_stream());
            assert!(
                resp.into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .is_empty()
            );
        }

        // Maintenance mode: HEAD returns 503 with empty body and GET's Content-Length.
        let maint_opts = fixture_settings("toml/handler_fixtures.toml");
        let maint_general = General {
            maintenance_mode: true,
            ..maint_opts.general
        };
        let maint_handler =
            fixture_req_handler(fixture_req_handler_opts(maint_general, maint_opts.advanced));
        assert_head_matches_get(&maint_handler, "/index.htm", &[], 503, "maintenance mode").await;
    }

    #[tokio::test]
    async fn head_on_directory_without_index_returns_404() {
        use http_body_util::BodyExt;
        use static_web_server::settings::cli::General;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("empty-dir")).unwrap();

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            root,
            #[cfg(feature = "directory-listing")]
            directory_listing: false,
            ..opts.general
        };
        let handler = fixture_req_handler(fixture_req_handler_opts(general, opts.advanced));

        for uri in ["http://localhost/", "http://localhost/empty-dir/"] {
            for method in [Method::GET, Method::HEAD] {
                let mut req = Request::new(());
                *req.method_mut() = method.clone();
                *req.uri_mut() = uri.parse().unwrap();
                let resp = handler.handle(&mut req, None).await.unwrap();
                assert_eq!(resp.status(), 404, "{method} {uri}");
                if method.is_head() {
                    let body = resp.into_body().collect().await.unwrap().to_bytes();
                    assert!(body.is_empty(), "HEAD {uri} body must be empty");
                }
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn head_on_unreadable_file_returns_403_matching_get() {
        use http_body_util::BodyExt;
        use static_web_server::settings::cli::General;
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let secret = root.join("secret.txt");
        let compressed_orig = root.join("item.txt");
        let compressed_br = root.join("item.txt.br");
        let index = root.join("docs/index.html");

        std::fs::write(&secret, b"top secret").unwrap();
        std::fs::write(&compressed_orig, b"plain").unwrap();
        std::fs::write(&compressed_br, b"compressed").unwrap();
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(&index, b"index").unwrap();
        let unreadable = [&secret, &compressed_br, &index];
        for path in unreadable {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let restore = || {
            for path in unreadable {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644));
            }
        };

        // Skip when running as root (or under capabilities where mode 000 stays readable).
        if std::fs::File::open(&secret).is_ok() {
            restore();
            return;
        }

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            root,
            compression_static: true,
            ..opts.general
        };
        let handler = fixture_req_handler(fixture_req_handler_opts(general, opts.advanced));

        for (uri, accept_encoding) in [
            ("http://localhost/secret.txt", None),
            ("http://localhost/item.txt", Some("br")),
            ("http://localhost/docs/", None),
        ] {
            for method in [Method::GET, Method::HEAD] {
                let mut req = Request::new(());
                *req.method_mut() = method.clone();
                *req.uri_mut() = uri.parse().unwrap();
                if let Some(ae) = accept_encoding {
                    req.headers_mut()
                        .insert("accept-encoding", HeaderValue::from_static(ae));
                }
                let resp = handler.handle(&mut req, None).await.unwrap();
                assert_eq!(resp.status(), 403, "{method} {uri}");
                if method.is_head() {
                    let body = resp.into_body().collect().await.unwrap().to_bytes();
                    assert!(body.is_empty(), "HEAD {uri} body must be empty");
                }
            }
        }

        restore();
    }

    /// Unix opens a directory like a file, so one named like an index file must not be served.
    #[cfg(unix)]
    #[tokio::test]
    async fn head_on_directory_named_as_index_file_returns_404_matching_get() {
        use http_body_util::BodyExt;
        use static_web_server::settings::cli::General;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("docs/index.html")).unwrap();

        for dir_listing in [false, true] {
            let opts = fixture_settings("toml/handler_fixtures.toml");
            let general = General {
                root: root.clone(),
                #[cfg(feature = "directory-listing")]
                directory_listing: dir_listing,
                ..opts.general
            };
            let handler = fixture_req_handler(fixture_req_handler_opts(general, opts.advanced));

            for method in [Method::GET, Method::HEAD] {
                let mut req = Request::new(());
                *req.method_mut() = method.clone();
                *req.uri_mut() = "http://localhost/docs/".parse().unwrap();
                let resp = handler.handle(&mut req, None).await.unwrap();
                assert_eq!(resp.status(), 404, "{method} dir_listing={dir_listing}");
                let body = resp.into_body().collect().await.unwrap().to_bytes();
                assert_eq!(body.is_empty(), method.is_head(), "{method} body");
            }
        }
    }

    #[tokio::test]
    async fn head_over_http2_returns_empty_body_without_protocol_error() {
        use http_body_util::{BodyExt, Empty};
        use hyper_util::rt::{TokioExecutor, TokioIo};
        use static_web_server::service::RouterService;
        use static_web_server::settings::cli::General;

        let opts = fixture_settings("toml/handler_fixtures.toml");
        let general = General {
            compression_static: true,
            etag: true,
            ..opts.general
        };
        #[cfg(feature = "mem-cache")]
        let mut handler_opts = fixture_req_handler_opts(general, opts.advanced);
        #[cfg(not(feature = "mem-cache"))]
        let handler_opts = fixture_req_handler_opts(general, opts.advanced);
        #[cfg(feature = "mem-cache")]
        {
            use static_web_server::settings::{Advanced, file::MemoryCache};
            handler_opts
                .advanced_opts
                .get_or_insert_with(Advanced::default)
                .memory_cache = Some(MemoryCache {
                capacity: Some(100),
                ttl: Some(60),
                tti: Some(30),
                max_file_size: Some(1024),
            });
            static_web_server::mem_cache::cache::init(&mut handler_opts).unwrap();
        }
        let router = RouterService::new(fixture_req_handler(handler_opts));
        let svc = router.build(None);

        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(server_io), svc)
                .await
        });

        let (mut sender, client_conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(client_io))
                .await
                .expect("HTTP/2 handshake");
        let client_task = tokio::spawn(client_conn);

        let file_len = std::fs::metadata("tests/fixtures/public/index.htm")
            .unwrap()
            .len();
        let br_len = std::fs::metadata("tests/fixtures/public/index.htm.br")
            .unwrap()
            .len();

        // 1. Identity disk file HEAD over HTTP/2.
        let req = Request::builder()
            .method(Method::HEAD)
            .uri("http://localhost/index.htm")
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let resp = sender.send_request(req).await.expect("identity HEAD");
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()["content-length"], file_len.to_string());
        let body = resp
            .into_body()
            .collect()
            .await
            .expect("identity HEAD body must not trigger PROTOCOL_ERROR")
            .to_bytes();
        assert!(body.is_empty());

        // 2. 206 byte-range HEAD over HTTP/2.
        let req = Request::builder()
            .method(Method::HEAD)
            .uri("http://localhost/index.htm")
            .header("range", "bytes=0-9")
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let resp = sender.send_request(req).await.expect("range HEAD");
        assert_eq!(resp.status(), 206);
        assert_eq!(resp.headers()["content-length"], "10");
        assert_eq!(
            resp.headers()["content-range"],
            format!("bytes 0-9/{file_len}")
        );
        let body = resp
            .into_body()
            .collect()
            .await
            .expect("range HEAD body must not trigger PROTOCOL_ERROR")
            .to_bytes();
        assert!(body.is_empty());

        // 3. Pre-compressed variant HEAD over HTTP/2.
        let req = Request::builder()
            .method(Method::HEAD)
            .uri("http://localhost/index.htm")
            .header("accept-encoding", "br")
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let resp = sender.send_request(req).await.expect("precompressed HEAD");
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()["content-encoding"], "br");
        assert_eq!(resp.headers()["content-length"], br_len.to_string());
        let body = resp
            .into_body()
            .collect()
            .await
            .expect("precompressed HEAD body must not trigger PROTOCOL_ERROR")
            .to_bytes();
        assert!(body.is_empty());

        // 4. Memory-cache hit HEAD over HTTP/2.
        #[cfg(feature = "mem-cache")]
        {
            let get_req = Request::builder()
                .method(Method::GET)
                .uri("http://localhost/index.htm")
                .body(Empty::<bytes::Bytes>::new())
                .unwrap();
            let get_resp = sender.send_request(get_req).await.expect("warm GET");
            assert_eq!(get_resp.status(), 200);
            let _ = get_resp.into_body().collect().await.unwrap();

            let head_req = Request::builder()
                .method(Method::HEAD)
                .uri("http://localhost/index.htm")
                .body(Empty::<bytes::Bytes>::new())
                .unwrap();
            let head_resp = sender.send_request(head_req).await.expect("cached HEAD");
            assert_eq!(head_resp.status(), 200);
            assert_eq!(head_resp.headers()["x-cache"], "HIT");
            assert_eq!(head_resp.headers()["content-length"], file_len.to_string());
            let body = head_resp
                .into_body()
                .collect()
                .await
                .expect("cached HEAD body must not trigger PROTOCOL_ERROR")
                .to_bytes();
            assert!(body.is_empty());
        }

        drop(sender);
        let _ = client_task.await;
        let _ = server_task.await;
    }
}
