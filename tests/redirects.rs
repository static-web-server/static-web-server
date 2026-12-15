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
    async fn redirects_skipped() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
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
    async fn redirects_host() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://127.0.0.1:1234".parse().unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(res.headers()["location"], "http://localhost:1234/");
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_query() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/pages/testing.html?q=query-string"
            .parse()
            .unwrap();

        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost:1234/?p=testing&q=query-string"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_1() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/assets/main.css".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-styles/style.css"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_2() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/style.css".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-styles/style.min.css"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_3() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/rust-lang.rs".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 302);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-languages/rust.lang.rs"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_4() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/assets/main.js".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 302);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-scripts/main.js"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_5() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/old/images/avatar.jpeg".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 302);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-images/avatar.jpeg"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_6() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/old/fonts/title.ttf".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 302);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-fonts/title.woff"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_generic_1() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/generic-page.html".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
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

    #[tokio::test]
    async fn redirects_glob_groups_generic_2() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/2024/11/".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/archive/2024/11/"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_generic_2_literal_separator() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/archive/2024/11/".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 404);
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_ranges_1() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/2/a/random/".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-range/random/"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_ranges_2() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/crop-x/image.png".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-crop/x/image.png"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_recursive_1() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/recursive/nested/deep/page"
            .parse()
            .unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(
                    res.headers()["location"],
                    "http://localhost/new-recursive/nested/deep/page"
                );
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_recursive_2() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/nocross/some-page".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 301);
                assert_eq!(res.headers()["location"], "http://localhost/new-nocross/");
            }
            Err(err) => {
                panic!("unexpected error: {err}")
            }
        };
    }

    #[tokio::test]
    async fn redirects_glob_groups_recursive_2_literal_separator() {
        let opts = fixture_settings("toml/redirects.toml");
        let req_handler_opts = fixture_req_handler_opts(opts.general, opts.advanced);
        let req_handler = fixture_req_handler(req_handler_opts);

        let mut req = Request::default();
        *req.uri_mut() = "http://localhost/nocross/some/nested-page".parse().unwrap();

        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        match req_handler.handle(&mut req, remote_addr).await {
            Ok(res) => {
                assert_eq!(res.status(), 404);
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
    async fn redirects_path_over_limit_is_rejected() {
        let opts = fixture_settings("toml/redirects_path_limit.toml");
        let req_handler =
            fixture_req_handler(fixture_req_handler_opts(opts.general, opts.advanced));
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());

        let mut req = Request::default();
        *req.uri_mut() = padded_main_js(8192).parse().unwrap();
        let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
        assert_eq!(res.status(), 302, "a path at the limit is still matched");
        assert_eq!(res.headers()["location"], "/login");

        let mut req = Request::default();
        *req.uri_mut() = padded_main_js(8193).parse().unwrap();
        let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
        assert_eq!(
            res.status(),
            414,
            "a path over the limit must not be served without the rules"
        );
        assert!(res.headers().get("location").is_none());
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

    /// Whether `location` is a path on the host that answered: `//host` is a network-path
    /// reference (RFC 3986 §4.2), and browsers read `\` as `/`.
    fn is_same_host_path(location: &str) -> bool {
        location.starts_with('/') && !location[1..].starts_with(['/', '\\'])
    }

    /// Whether a response can't send the client to another host than the one that answered
    /// or `origin`: it is no redirect, or its `Location` lies under `origin`, or has neither
    /// a scheme nor an authority.
    fn stays_on_host(status: u16, location: &str, origin: &str) -> bool {
        if !(300..400).contains(&status) {
            return location.is_empty();
        }
        let is_under_origin = location == origin || location.starts_with(&[origin, "/"].concat());
        if !origin.is_empty() && is_under_origin {
            return true;
        }
        let first_segment = location.split(['/', '?', '#']).next().unwrap_or_default();
        let names_authority = location
            .chars()
            .take(2)
            .filter(|c| matches!(c, '/' | '\\'))
            .count()
            == 2;
        !first_segment.contains(':') && !names_authority
    }

    #[test]
    fn stays_on_host_tells_hostile_locations_apart() {
        let origin = "https://new.example.com";
        // What Windows answers for the requests below, and other harmless responses
        for (status, location, origin) in [
            (308, "/old:x@evil.example/", origin),
            (301, "a", ""),
            (404, "", ""),
            (400, "", origin),
            (301, "https://new.example.com", origin),
            (301, "https://new.example.com/@evil.example", origin),
            (301, "/evil.example/x", ""),
            (301, "evil.example", ""),
            (301, "a/b:c", ""),
        ] {
            assert!(
                stays_on_host(status, location, origin),
                "{status} {location}"
            );
        }
        for (status, location, origin) in [
            (301, "https://new.example.com@evil.example", origin),
            (301, "https://new.example.com.evil.example", origin),
            (301, "https://evil.example", origin),
            (301, "https://evil.example", ""),
            (301, "//evil.example/x", ""),
            (301, "//evil.example/x", origin),
            (301, "/\\evil.example", ""),
            (301, "\\\\evil.example", ""),
            (301, "javascript:alert(1)", ""),
            (200, "https://evil.example", ""),
        ] {
            assert!(
                !stays_on_host(status, location, origin),
                "{status} {location}"
            );
        }
    }

    /// Asserts the response to `uri`. Windows serves no path segment with a `:` or a `\`,
    /// which separates segments there, so a request with one reaches no rule, or reaches
    /// it without that segment: there, only [`stays_on_host`] is asserted.
    async fn assert_location_or_on_host(
        toml: &str,
        uri: &str,
        expected: (u16, &str),
        origin: &str,
    ) {
        let (status, loc) = location(toml, uri).await;
        if cfg!(windows) {
            assert!(
                stays_on_host(status, &loc, origin),
                "{uri} -> {status} {loc}"
            );
        } else {
            assert_eq!((status, loc.as_str()), expected, "{uri}");
        }
    }

    #[tokio::test]
    async fn redirects_placeholder_cannot_name_another_host() {
        let toml = "toml/redirects_network_path.toml";
        for (uri, expected) in [
            ("/blog/post", "/post"),
            ("/docs//evil.example/x", "/evil.example/x"),
            ("/docs///evil.example/x?q=1", "/evil.example/x?q=1"),
        ] {
            assert_eq!(
                location(toml, uri).await,
                (301, expected.to_owned()),
                "{uri}"
            );
        }
        // How a `\` or an inner `//` of the request is spelled in `Location` is not
        // checked here, only that it can't lead to another host
        for uri in [
            "/blog/\\evil.example",
            "/blog/\\\\evil.example",
            "/docs/\\/evil.example/x",
            "/docs/a//b",
        ] {
            let (status, loc) = location(toml, uri).await;
            assert_eq!(status, 301, "{uri}");
            assert!(is_same_host_path(&loc), "{uri} -> {loc}");
        }
        let (status, loc) = location(toml, "/abs//evil.example/x").await;
        assert_eq!(status, 301);
        assert!(loc.starts_with("https://www.example.com/"), "{loc}");
    }

    #[tokio::test]
    async fn redirects_capture_after_the_host_is_path() {
        let toml = "toml/redirects_network_path.toml";
        let origin = "https://new.example.com";
        for (uri, expected) in [
            ("/old/x", "https://new.example.com/x"),
            ("/old", "https://new.example.com"),
            ("/old@evil.example", "https://new.example.com/@evil.example"),
            ("/old.evil.example", "https://new.example.com/.evil.example"),
        ] {
            assert_eq!(
                location(toml, uri).await,
                (301, expected.to_owned()),
                "{uri}"
            );
        }
        let expected = (301, "https://new.example.com/:x@evil.example");
        assert_location_or_on_host(toml, "/old:x@evil.example", expected, origin).await;

        let (status, loc) = location(toml, "/old//evil.example").await;
        assert_eq!(status, 301);
        assert!(loc.starts_with("https://new.example.com/"), "{loc}");
    }

    #[tokio::test]
    async fn redirects_leading_capture_stays_on_the_host() {
        let toml = "toml/redirects_network_path.toml";
        for (uri, expected) in [
            ("/go/post", "post"),
            ("/out/x", "/x"),
            ("/out//evil.example", "/evil.example"),
        ] {
            assert_eq!(
                location(toml, uri).await,
                (301, expected.to_owned()),
                "{uri}"
            );
        }
        assert_location_or_on_host(toml, "/go/a/b:c", (301, "a/b:c"), "").await;

        let (status, loc) = location(toml, "/out/\\evil.example").await;
        assert!(stays_on_host(status, &loc, ""), "{status} {loc}");
        if cfg!(not(windows)) {
            assert_eq!(status, 301);
            assert!(is_same_host_path(&loc), "{loc}");
        }
        for uri in [
            "/go/https://evil.example",
            "/go/javascript:alert(1)",
            "/go/x:y",
        ] {
            assert_location_or_on_host(toml, uri, (400, ""), "").await;
        }
    }

    #[tokio::test]
    async fn redirects_capture_inside_the_host_must_be_host_safe() {
        let toml = "toml/redirects_network_path.toml";
        assert_eq!(
            location(toml, "/t/eu-1.a").await,
            (301, "https://eu-1.a.example.com/".to_owned())
        );
        for uri in ["/t/a@b", "/t/a%40b"] {
            assert_eq!(location(toml, uri).await, (400, String::new()), "{uri}");
        }
        // On Windows such a path matches no rule and names no file: `404`
        for uri in ["/t/evil.example\\", "/t/a:1"] {
            let (status, loc) = location(toml, uri).await;
            let rejected: &[u16] = if cfg!(windows) { &[400, 404] } else { &[400] };
            assert!(rejected.contains(&status), "{uri} -> {status}");
            assert_eq!(loc, "", "{uri}");
        }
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

    async fn redirect_of(fixture: &str, uri: &str) -> (u16, String) {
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
    async fn redirects_match_every_spelling_of_a_path() {
        for uri in MAIN_JS_SPELLINGS {
            assert_eq!(
                redirect_of("toml/redirects_path_equivalence.toml", uri).await,
                (302, "/login".to_owned()),
                "{uri} is the same file as /assets/main.js"
            );
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[tokio::test]
    async fn redirects_match_any_case_on_case_insensitive_platforms() {
        for uri in ["/ASSETS/main.js", "/Assets/Main.JS"] {
            assert_eq!(
                redirect_of("toml/redirects_path_equivalence.toml", uri).await,
                (302, "/login".to_owned()),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn redirects_capture_the_canonical_path() {
        let toml = "toml/redirects_path_equivalence.toml";
        for (uri, expected) in [
            ("/old/a/b", "/new/a/b"),
            ("/old/a/./b//c", "/new/a/b/c"),
            ("/old/a%2Fb", "/new/a/b"),
            ("/old/%61%20b", "/new/a%20b"),
            ("/old/caf%c3%a9", "/new/caf%C3%A9"),
            ("/old/a/", "/new/a/"),
            ("/old/a/.", "/new/a/"),
            ("/old/a?q=1", "/new/a?q=1"),
        ] {
            assert_eq!(
                redirect_of(toml, uri).await,
                (301, expected.to_owned()),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn redirects_encoded_source_matches_any_hex_case() {
        let toml = "toml/redirects_path_equivalence.toml";
        for uri in ["/caf%C3%A9", "/caf%c3%a9"] {
            assert_eq!(
                redirect_of(toml, uri).await,
                (301, "/cafe".to_owned()),
                "{uri}"
            );
        }
    }

    /// Ways to ask for a file as if it were a directory.
    const DIRECTORY_SPELLINGS: [&str; 8] = ["/", "//", "/.", "/..", "%2F", "%2f", "/%2e", "%2F."];

    #[tokio::test]
    async fn redirects_on_a_file_are_not_skipped_by_a_directory_spelling() {
        // Rules tell `/file` and `/file/` apart, and the file layer serves no file for a
        // path that names a directory. `main.js` has a rule, `tiny.js` has none
        for redirect_trailing_slash in [true, false] {
            let opts = fixture_settings("toml/redirects_path_equivalence.toml");
            let general = static_web_server::settings::cli::General {
                redirect_trailing_slash,
                ..opts.general
            };
            let req_handler = fixture_req_handler(fixture_req_handler_opts(general, opts.advanced));
            let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
            for method in [hyper::Method::GET, hyper::Method::HEAD] {
                for file in ["/assets/main.js", "/assets/tiny.js"] {
                    for spelling in DIRECTORY_SPELLINGS {
                        let uri = [file, spelling].concat();
                        let mut req = Request::default();
                        *req.method_mut() = method.clone();
                        *req.uri_mut() = uri.parse().unwrap();
                        let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
                        assert_eq!(
                            res.status(),
                            404,
                            "{method} {uri} with redirect-trailing-slash {redirect_trailing_slash}"
                        );
                        assert!(res.headers().get("location").is_none(), "{uri}");
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn redirects_directories_are_served_in_any_spelling() {
        let opts = fixture_settings("toml/redirects_path_equivalence.toml");
        let req_handler =
            fixture_req_handler(fixture_req_handler_opts(opts.general, opts.advanced));
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        // A directory spelling without a final `/` gets the trailing slash redirect
        for (uri, status) in [
            ("/assets/", 200),
            ("/./assets//", 200),
            ("/assets/.", 308),
            ("/assets%2F", 308),
        ] {
            let mut req = Request::default();
            *req.uri_mut() = uri.parse().unwrap();
            let res = req_handler.handle(&mut req, remote_addr).await.unwrap();
            assert_eq!(res.status(), status, "{uri} is a directory");
        }
    }

    #[tokio::test]
    async fn redirects_source_matches_in_any_spelling() {
        let toml = "toml/redirects_path_equivalence.toml";
        for (uri, expected) in [
            ("/alias", "/alias-hit"),
            ("/%61lias", "/alias-hit"),
            ("/my%20file+", "/space-hit"),
            ("/my%20file%2B", "/space-hit"),
            ("/caf%C3%A9/x", "/lower-hit"),
            ("/caf%c3%a9/%78", "/lower-hit"),
        ] {
            assert_eq!(
                redirect_of(toml, uri).await,
                (301, expected.to_owned()),
                "{uri}"
            );
        }
    }
}
