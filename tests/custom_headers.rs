#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(rust_2018_idioms)]
#![deny(dead_code)]

//! Integration tests for the custom HTTP headers (`[[advanced.headers]]`): a source
//! reaches every request that is answered with the file it names.

#[cfg(test)]
pub mod tests {
    use hyper::{Body, Method, Request, Response};
    use std::net::SocketAddr;

    use static_web_server::settings::cli::General;
    use static_web_server::testing::fixtures::{
        REMOTE_ADDR, fixture_req_handler, fixture_req_handler_opts, fixture_settings,
    };

    const TOML: &str = "toml/custom_headers_path_equivalence.toml";
    const NAMES: [&str; 6] = [
        "x-assets", "x-main", "x-index", "x-page", "x-sent", "x-tiny",
    ];

    async fn request(method: Method, uri: &str, redirect_trailing_slash: bool) -> Response<Body> {
        let opts = fixture_settings(TOML);
        let general = General {
            redirect_trailing_slash,
            ..opts.general
        };
        let req_handler = fixture_req_handler(fixture_req_handler_opts(general, opts.advanced));
        let remote_addr = Some(REMOTE_ADDR.parse::<SocketAddr>().unwrap());
        let mut req = Request::default();
        *req.method_mut() = method;
        *req.uri_mut() = uri.parse().unwrap();
        req_handler.handle(&mut req, remote_addr).await.unwrap()
    }

    /// The status of the response to a `GET` for `uri` and the custom headers it got.
    async fn headers_of(uri: &str) -> (u16, Vec<&'static str>) {
        let res = request(Method::GET, uri, true).await;
        let names = NAMES
            .into_iter()
            .filter(|name| res.headers().contains_key(*name));
        (res.status().as_u16(), names.collect())
    }

    #[tokio::test]
    async fn custom_headers_reach_every_spelling_of_a_path() {
        for uri in [
            "/assets/main.js",
            "/assets/./main.js",
            "//assets/main.js",
            "/assets//main.js",
            "/assets/%6Dain.js",
            "/%61ssets/main.js",
            "/assets%2Fmain.js",
            "/assets/%2e/main.js",
        ] {
            assert_eq!(
                headers_of(uri).await,
                (200, vec!["x-assets", "x-main"]),
                "{uri}"
            );
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[tokio::test]
    async fn custom_headers_reach_any_letter_case_where_files_do() {
        for uri in ["/ASSETS/main.js", "/Assets/Main.JS"] {
            assert_eq!(
                headers_of(uri).await,
                (200, vec!["x-assets", "x-main"]),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn custom_headers_of_a_file_reach_the_other_urls_that_serve_it() {
        // The index file of a directory, and the `.html` suffix fallback
        assert_eq!(
            headers_of("/assets/index.html").await,
            (200, vec!["x-assets", "x-index"])
        );
        assert_eq!(
            headers_of("/assets/").await,
            (200, vec!["x-assets", "x-index", "x-sent"])
        );
        assert_eq!(headers_of("/404.html").await, (200, vec!["x-page"]));
        assert_eq!(headers_of("/404").await, (200, vec!["x-page"]));
    }

    #[tokio::test]
    async fn custom_headers_source_matches_in_any_spelling() {
        for uri in ["/assets/tiny.js", "/%61ssets/tiny.js", "/assets/%74iny.js"] {
            assert_eq!(
                headers_of(uri).await,
                (200, vec!["x-assets", "x-tiny"]),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn custom_headers_of_a_file_skip_responses_that_do_not_serve_it() {
        // The redirect that adds the trailing slash serves no file
        let (status, names) = headers_of("/assets").await;
        assert_eq!(status, 308);
        assert!(!names.contains(&"x-index"), "{names:?}");

        // A file requested as a directory is not served
        let (status, names) = headers_of("/assets/main.js/").await;
        assert_eq!(status, 404);
        assert!(!names.contains(&"x-main"), "{names:?}");

        assert_eq!(headers_of("/index.htm").await, (200, vec![]));
        assert_eq!(
            headers_of("/assets/main.css").await,
            (200, vec!["x-assets"])
        );
    }

    #[tokio::test]
    async fn custom_headers_apply_to_head_and_without_trailing_slash_redirect() {
        let res = request(Method::HEAD, "//assets/main.js", true).await;
        assert!(res.headers().contains_key("x-main"));

        // Without the redirect, `/assets` serves its index file
        let res = request(Method::GET, "/assets", false).await;
        assert_eq!(res.status(), 200);
        assert!(res.headers().contains_key("x-index"));
    }
}
