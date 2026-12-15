#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(rust_2018_idioms)]
#![deny(dead_code)]

#[cfg(test)]
pub mod tests {
    use hyper::Request;
    use std::net::SocketAddr;

    use static_web_server::testing::fixtures::{
        REMOTE_ADDR, fixture_req_handler, fixture_req_handler_opts, fixture_settings,
    };

    #[tokio::test]
    async fn rewrites_skipped() {
        let mut opts = fixture_settings("toml/rewrites.toml");
        opts.general.index_files = "index.htm".to_owned();
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://development".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn rewrites_glob_groups_1() {
        let opts = fixture_settings("toml/rewrites.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/some/error-page.html".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(mut res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                let body = hyper::body::to_bytes(res.body_mut())
                    .await
                    .expect("unexpected bytes error during `body` conversion");
                let body_str = std::str::from_utf8(&body).unwrap();
                assert!(body_str.contains("404 Content"))
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn rewrites_glob_groups_2() {
        let opts = fixture_settings("toml/rewrites.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/error-page/50x.html".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(mut res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                let body = hyper::body::to_bytes(res.body_mut())
                    .await
                    .expect("unexpected bytes error during `body` conversion");
                let body_str = std::str::from_utf8(&body).unwrap();
                assert!(body_str.contains("50x Service Unavailable"))
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn rewrites_glob_groups_3() {
        let opts = fixture_settings("toml/rewrites.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/errors/50x.html".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(mut res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                let body = hyper::body::to_bytes(res.body_mut())
                    .await
                    .expect("unexpected bytes error during `body` conversion");
                let body_str = std::str::from_utf8(&body).unwrap();
                assert!(body_str.contains("50x Service Unavailable"))
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn rewrites_glob_groups_4() {
        let opts = fixture_settings("toml/rewrites.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/scripts/main.js".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(mut res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(res.headers()["content-type"], "text/javascript");

                let body = hyper::body::to_bytes(res.body_mut())
                    .await
                    .expect("unexpected bytes error during `body` conversion");
                let body_str = std::str::from_utf8(&body).unwrap();
                assert!(body_str.contains("Static Web Server"))
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn rewrites_glob_groups_recursive_1() {
        let opts = fixture_settings("toml/rewrites.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/recursive/assets/main.css"
            .parse()
            .unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 200);
                assert_eq!(res.headers()["content-type"], "text/css");
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn rewrites_glob_groups_5() {
        let opts = fixture_settings("toml/rewrites.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/images/icon.ico".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 302);
                assert_eq!(res.headers()["location"], "/assets/favicon.ico");
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn rewrites_glob_groups_6() {
        let opts = fixture_settings("toml/rewrites.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/old/fonts/text.ttf".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 302);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-fonts/text.woff"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn rewrites_glob_groups_generic_1() {
        let opts = fixture_settings("toml/rewrites.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/generic-page.html".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-generic/generic-page.html"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    /// `/assets/` padded with `./` and `/` segments up to `len` bytes, ending in `main.js`.
    fn padded_main_js(len: usize) -> String {
        let fixed = "/assets/".len() + "main.js".len();
        let pad = len - fixed;
        format!(
            "/assets/{}{}main.js",
            "./".repeat(pad / 2),
            "/".repeat(pad % 2)
        )
    }

    #[tokio::test]
    async fn rewrites_path_over_limit_is_rejected() {
        let opts = fixture_settings("toml/rewrites_path_limit.toml");
        let req_handler =
            fixture_req_handler(fixture_req_handler_opts(opts.general, opts.advanced));
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = padded_main_js(8192).parse().unwrap();
        let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
        assert_eq!(res.status(), 200, "a path at the limit is still rewritten");
        assert_eq!(req.uri(), "/404.html");

        let mut req = Request::default();
        *req.uri_mut() = padded_main_js(8193).parse().unwrap();
        let mut res = req_handler.handle(&mut req, remote_addr).await.unwrap();
        assert_eq!(
            res.status(),
            414,
            "a path over the limit must not be served without the rules"
        );
        let body = hyper::body::to_bytes(res.body_mut()).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("Static Web Server running"));
    }

    async fn location(fixture: &str, uri: &str) -> (u16, String) {
        let opts = fixture_settings(fixture);
        let req_handler =
            fixture_req_handler(fixture_req_handler_opts(opts.general, opts.advanced));
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        let mut req = Request::default();
        *req.uri_mut() = uri.parse().unwrap();
        let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
        let loc = res
            .headers()
            .get("location")
            .map(|l| l.to_str().unwrap().to_owned())
            .unwrap_or_default();
        (res.status().as_u16(), loc)
    }

    #[tokio::test]
    async fn rewrites_redirect_placeholder_cannot_name_another_host() {
        let toml = "toml/rewrites_network_path.toml";
        for (uri, expected) in [
            ("/blog/post", "/post"),
            ("/blog//evil.example/x", "/evil.example/x"),
        ] {
            assert_eq!(
                location(toml, uri).await,
                (301, expected.to_owned()),
                "{uri}"
            );
        }
        // How the `\` is spelled in `Location` is not checked, only that the redirect
        // stays a path on the same host
        let (status, loc) = location(toml, "/blog/\\evil.example").await;
        assert_eq!(status, 301);
        assert!(
            loc.starts_with('/') && !loc[1..].starts_with(['/', '\\']),
            "{loc}"
        );
    }

    #[tokio::test]
    async fn rewrites_redirect_capture_ahead_of_the_path_keeps_the_host() {
        let toml = "toml/rewrites_network_path.toml";
        for (uri, expected) in [
            ("/old/x", (301, "https://new.example.com/x")),
            (
                "/old@evil.example",
                (301, "https://new.example.com/@evil.example"),
            ),
            ("/t/eu", (302, "https://eu.example.com/")),
        ] {
            let (status, loc) = location(toml, uri).await;
            assert_eq!((status, loc.as_str()), expected, "{uri}");
        }
        // Windows serves no path segment with a `\`, which separates segments there, so
        // this path matches no rule and names no file: `404`
        let (status, loc) = location(toml, "/t/evil.example\\").await;
        let rejected: &[u16] = if cfg!(windows) { &[400, 404] } else { &[400] };
        assert!(rejected.contains(&status), "{status}");
        assert_eq!(loc, "");
    }

    /// Spellings of `/assets/main.js` that the file layer resolves to the same file.
    const MAIN_JS_SPELLINGS: [&str; 8] = [
        "/assets/main.js",
        "/assets/./main.js",
        "//assets/main.js",
        "/assets//main.js",
        "/assets/%6Dain.js",
        "/assets%2Fmain.js",
        "/assets/%2e/main.js",
        "/./assets/%2E%2F/main.js",
    ];

    #[tokio::test]
    async fn rewrites_match_every_spelling_of_a_path() {
        let opts = fixture_settings("toml/rewrites_path_equivalence.toml");
        let req_handler =
            fixture_req_handler(fixture_req_handler_opts(opts.general, opts.advanced));
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        for uri in MAIN_JS_SPELLINGS {
            let mut req = Request::default();
            *req.uri_mut() = uri.parse().unwrap();
            let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
            assert_eq!(res.status(), 200, "{uri}");
            assert_eq!(
                req.uri(),
                "/404.html",
                "{uri} is the same file as /assets/main.js"
            );
        }
    }

    /// Ways to ask for a file as if it were a directory.
    const DIRECTORY_SPELLINGS: [&str; 8] = ["/", "//", "/.", "/..", "%2F", "%2f", "/%2e", "%2F."];

    #[tokio::test]
    async fn rewrites_on_a_file_are_not_skipped_by_a_directory_spelling() {
        let opts = fixture_settings("toml/rewrites_path_equivalence.toml");
        let req_handler =
            fixture_req_handler(fixture_req_handler_opts(opts.general, opts.advanced));
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        for spelling in DIRECTORY_SPELLINGS {
            let uri = ["/assets/main.js", spelling].concat();
            let mut req = Request::default();
            *req.uri_mut() = uri.parse().unwrap();
            let mut res = req_handler.handle(&mut req, remote_addr).await.unwrap();
            assert_eq!(res.status(), 404, "{uri}");
            assert_eq!(req.uri(), uri.as_str(), "{uri} must not be rewritten");
            let body = hyper::body::to_bytes(res.body_mut()).await.unwrap();
            assert!(!String::from_utf8_lossy(&body).contains("Static Web Server running"));
        }
    }
}
