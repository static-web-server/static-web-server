#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(rust_2018_idioms)]
#![deny(dead_code)]

#[cfg(feature = "directory-listing")]
#[cfg(test)]
mod tests {
    use headers::HeaderMap;
    use http::{Method, StatusCode};
    use http_body_util::BodyExt;
    use serde::{Deserialize, Serialize};
    use std::path::{Path, PathBuf};

    use static_web_server::{
        directory_listing::DirListFmt,
        static_files::{self, HandleOpts},
    };

    #[cfg(feature = "directory-listing-download")]
    use static_web_server::directory_listing::download::DirDownloadFmt;

    const METHODS: [Method; 8] = [
        Method::CONNECT,
        Method::DELETE,
        Method::GET,
        Method::HEAD,
        Method::PATCH,
        Method::POST,
        Method::PUT,
        Method::TRACE,
    ];

    fn root_dir<P: AsRef<Path>>(dir: P) -> PathBuf
    where
        PathBuf: From<P>,
    {
        PathBuf::from(dir)
    }

    #[tokio::test]
    async fn dir_listing_redirect_trailing_slash_dir() {
        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures/public"),
                uri_path: "/symlink",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 6,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: true,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 308);
                    assert_eq!(res.headers()["location"], "/symlink/");
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    async fn dir_listing_redirect_trailing_slash_relative_dir_path() {
        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures"),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 6,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: true,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();
                    let body_str = std::str::from_utf8(&body).unwrap();
                    // directory link should only contain "dir-name/" in a relative way
                    assert_eq!(
                        body_str.contains(r#"href="markdown/""#),
                        method == Method::GET
                    );
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    async fn dir_listing_no_redirect_trailing_slash_relative_dir_path() {
        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures"),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 6,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash: false,
                compression_static: false,
                etag: true,
                include_hidden: true,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();
                    let body_str = std::str::from_utf8(&body).unwrap();
                    // directory link should contain "parent/dir-name/" in a relative way
                    assert_eq!(
                        body_str.contains(r#"href="markdown/""#),
                        method == Method::GET
                    );
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    async fn dir_listing_no_redirect_trailing_slash_relative_file_path() {
        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures/markdown/"),
                uri_path: "/article.html.md",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 6,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash: false,
                compression_static: false,
                etag: true,
                include_hidden: true,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "text/markdown");
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    async fn dir_listing_links_properly_encoded() {
        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures/public/"),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 6,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: true,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();
                    let body_str = std::str::from_utf8(&body).unwrap();

                    assert_eq!(
                        body_str.contains(
                            r#"<a href="sp%C3%A9cial-direct%C3%B6ry.net/">spécial-directöry.net/</a>"#
                        ),
                        method == Method::GET
                    );
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    async fn dir_listing_json_format() {
        #[derive(Serialize, Deserialize)]
        struct FileEntry {
            name: String,
            #[serde(rename = "type")]
            typed: String,
            mtime: String,
            size: Option<usize>,
        }

        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures/public/"),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 1,
                dir_listing_format: &DirListFmt::Json,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: false,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "application/json");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();
                    let body_str = std::str::from_utf8(&body).unwrap();

                    if method == Method::GET {
                        let entries: Vec<FileEntry> = serde_json::from_str(body_str).unwrap();
                        assert_eq!(entries.len(), 9);

                        let first_entry = entries.first().unwrap();
                        assert_eq!(first_entry.name, "symlink");
                        assert_eq!(first_entry.typed, "directory");
                        assert!(!first_entry.mtime.is_empty());
                        assert!(first_entry.size.is_none());

                        let last_entry = entries.last().unwrap();
                        assert_eq!(last_entry.name, "404.html");
                        assert_eq!(last_entry.typed, "file");
                        assert!(!last_entry.mtime.is_empty());
                        assert!(last_entry.size.unwrap() > 60);
                    } else {
                        assert!(body_str.is_empty());
                    }
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    async fn dir_listing_json_format_empty() {
        #[derive(Serialize, Deserialize)]
        struct FileEntry {
            name: String,
            #[serde(rename = "type")]
            typed: String,
            mtime: String,
            size: Option<usize>,
        }

        let empty_dir = PathBuf::from("tests/fixtures/empty");
        if empty_dir.exists() {
            std::fs::remove_dir(&empty_dir).unwrap();
        }
        std::fs::create_dir(&empty_dir).unwrap();

        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir(&empty_dir),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 1,
                dir_listing_format: &DirListFmt::Json,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: true,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "application/json");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();
                    let body_str = std::str::from_utf8(&body).unwrap();

                    if method == Method::GET {
                        let entries: Vec<FileEntry> = serde_json::from_str(body_str).unwrap();
                        assert!(entries.is_empty())
                    } else {
                        assert!(body_str.is_empty());
                    }
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    async fn dir_listing_include_hidden() {
        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures/public"),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 1,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: false,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();
                    let body_str = std::str::from_utf8(&body).unwrap();

                    if method == Method::GET {
                        assert!(!body_str.contains(".dotfile"))
                    } else {
                        assert!(body_str.is_empty());
                    }
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    #[cfg(feature = "directory-listing-download")]
    async fn dir_listing_has_download_link_when_enabled() {
        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures/public"),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 1,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: false,
                follow_symlinks: true,
                index_files: &[],
                dir_listing_download: &[DirDownloadFmt::Targz],
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();
                    let body_str = std::str::from_utf8(&body).unwrap();

                    if method == Method::GET {
                        assert!(body_str.contains("download tar.gz"))
                    } else {
                        assert!(body_str.is_empty());
                    }
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    #[tokio::test]
    #[cfg(feature = "directory-listing-download")]
    async fn dir_listing_has_no_download_link_when_disabled() {
        for method in METHODS {
            match static_files::handle(&HandleOpts {
                method: &method,
                headers: &HeaderMap::new(),
                base_path: &root_dir("tests/fixtures/public"),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 1,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: false,
                follow_symlinks: true,
                index_files: &[],
                dir_listing_download: &[],
                dir_listing_download_rules: None,
            })
            .await
            {
                Ok(result) => {
                    let res = result.resp;
                    assert_eq!(res.status(), 200);
                    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");

                    let body = res
                        .into_body()
                        .collect()
                        .await
                        .expect("unexpected bytes error during `body` conversion")
                        .to_bytes();
                    let body_str = std::str::from_utf8(&body).unwrap();

                    if method == Method::GET {
                        assert!(!body_str.contains("download tar.gz"))
                    } else {
                        assert!(body_str.is_empty());
                    }
                }
                Err(status) => {
                    assert!(method != Method::GET && method != Method::HEAD);
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
                }
            }
        }
    }

    /// SECURITY (XSS): regression test ensuring that filenames containing
    /// HTML metacharacters are escaped, not reflected, in the autoindex
    /// HTML output.
    ///
    /// We materialise a temp directory with a file whose name embeds a
    /// `<script>` payload, render the listing, and assert that the
    /// payload appears only in its escaped form. Disabled on Windows
    /// because NTFS forbids `<` and `>` in filenames.
    #[cfg(unix)]
    #[tokio::test]
    async fn dir_listing_escapes_html_in_filenames() {
        use std::fs;

        let tmp = std::env::temp_dir().join(format!(
            "sws-xss-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        // NOTE: filename intentionally avoids `/` (path separator) but
        // contains other HTML metacharacters that must be escaped.
        let evil_name = "<script>alert(1)<_script>.txt";
        let evil = tmp.join(evil_name);
        fs::write(&evil, b"x").unwrap();

        let result = static_files::handle(&HandleOpts {
            method: &Method::GET,
            headers: &HeaderMap::new(),
            base_path: &tmp,
            uri_path: "/",
            uri_query: None,
            rewritten_from: None,
            #[cfg(feature = "mem-cache")]
            memory_cache: None,
            dir_listing: true,
            dir_listing_order: 6,
            dir_listing_format: &DirListFmt::Html,
            redirect_trailing_slash: true,
            compression_static: false,
            etag: true,
            include_hidden: true,
            follow_symlinks: true,
            index_files: &[],
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download: &[],
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download_rules: None,
        })
        .await
        .expect("handle should succeed for GET on a readable directory");

        let body = result
            .resp
            .into_body()
            .collect()
            .await
            .expect("body collect")
            .to_bytes();
        let body_str = std::str::from_utf8(&body).unwrap();

        assert!(
            !body_str.contains("<script>alert(1)<_script>"),
            "raw <script> payload leaked into directory listing"
        );
        assert!(
            body_str.contains("&lt;script&gt;alert(1)&lt;_script&gt;"),
            "expected HTML-escaped filename in listing; body was: {body_str}"
        );

        // Cleanup
        let _ = fs::remove_file(&evil);
        let _ = fs::remove_dir(&tmp);
    }

    #[tokio::test]
    async fn dir_listing_auto_format_via_accept_json() {
        let mut headers = HeaderMap::new();
        headers.insert("accept", "application/json".parse().unwrap());

        let result = static_files::handle(&HandleOpts {
            method: &Method::GET,
            headers: &headers,
            base_path: &root_dir("tests/fixtures/public"),
            uri_path: "/",
            uri_query: None,
            rewritten_from: None,
            #[cfg(feature = "mem-cache")]
            memory_cache: None,
            dir_listing: true,
            dir_listing_order: 6,
            dir_listing_format: &DirListFmt::Auto,
            redirect_trailing_slash: true,
            compression_static: false,
            etag: true,
            include_hidden: true,
            follow_symlinks: true,
            index_files: &[],
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download: &[],
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download_rules: None,
        })
        .await
        .expect("handle should succeed for GET on a readable directory");

        let res = result.resp;
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["content-type"], "application/json");
    }

    #[tokio::test]
    async fn dir_listing_auto_format_via_accept_html() {
        let mut headers = HeaderMap::new();
        headers.insert("accept", "text/html".parse().unwrap());

        let result = static_files::handle(&HandleOpts {
            method: &Method::GET,
            headers: &headers,
            base_path: &root_dir("tests/fixtures/public"),
            uri_path: "/",
            uri_query: None,
            rewritten_from: None,
            #[cfg(feature = "mem-cache")]
            memory_cache: None,
            dir_listing: true,
            dir_listing_order: 6,
            dir_listing_format: &DirListFmt::Auto,
            redirect_trailing_slash: true,
            compression_static: false,
            etag: true,
            include_hidden: true,
            follow_symlinks: true,
            index_files: &[],
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download: &[],
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download_rules: None,
        })
        .await
        .expect("handle should succeed for GET on a readable directory");

        let res = result.resp;
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
    }

    #[tokio::test]
    async fn dir_listing_auto_format_defaults_to_html() {
        // No `Accept` header and an unrelated media type must both fall back
        // to the HTML listing.
        for accept in [None, Some("text/plain")] {
            let mut headers = HeaderMap::new();
            if let Some(value) = accept {
                headers.insert("accept", value.parse().unwrap());
            }

            let result = static_files::handle(&HandleOpts {
                method: &Method::GET,
                headers: &headers,
                base_path: &root_dir("tests/fixtures/public"),
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 6,
                dir_listing_format: &DirListFmt::Auto,
                redirect_trailing_slash: true,
                compression_static: false,
                etag: true,
                include_hidden: true,
                follow_symlinks: true,
                index_files: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            .expect("handle should succeed for GET on a readable directory");

            let res = result.resp;
            assert_eq!(res.status(), 200);
            assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
        }
    }

    #[tokio::test]
    async fn dir_listing_root_ignores_a_html_file_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("site");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        std::fs::write(root.with_file_name("site.html"), "beside the root").unwrap();

        for redirect_trailing_slash in [true, false] {
            let result = static_files::handle(&HandleOpts {
                method: &Method::GET,
                headers: &HeaderMap::new(),
                base_path: &root,
                uri_path: "/",
                uri_query: None,
                rewritten_from: None,
                #[cfg(feature = "mem-cache")]
                memory_cache: None,
                dir_listing: true,
                dir_listing_order: 6,
                dir_listing_format: &DirListFmt::Html,
                redirect_trailing_slash,
                compression_static: false,
                etag: true,
                include_hidden: false,
                follow_symlinks: false,
                index_files: &["index.html", "index.htm"],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download: &[],
                #[cfg(feature = "directory-listing-download")]
                dir_listing_download_rules: None,
            })
            .await
            .expect("a root without an index file must be listed");

            assert!(result.is_dir_listing);
            let res = result.resp;
            assert_eq!(res.status(), 200);
            let body = res.into_body().collect().await.unwrap().to_bytes();
            let body = String::from_utf8_lossy(&body);
            assert!(body.contains("a.txt"), "{body}");
            assert!(!body.contains("beside the root"), "{body}");
        }
    }

    /// Lists a directory that holds one file with the given modification time (Unix seconds).
    async fn list_with_mtime(format: &DirListFmt, mtime_secs: u64) -> String {
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(dir.path().join("dated.txt")).unwrap();
        let mtime = std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime_secs);
        file.set_modified(mtime).unwrap();
        drop(file);

        let result = static_files::handle(&HandleOpts {
            method: &Method::GET,
            headers: &HeaderMap::new(),
            base_path: &dir.path().to_path_buf(),
            uri_path: "/",
            uri_query: None,
            rewritten_from: None,
            #[cfg(feature = "mem-cache")]
            memory_cache: None,
            dir_listing: true,
            dir_listing_order: 6,
            dir_listing_format: format,
            redirect_trailing_slash: true,
            compression_static: false,
            etag: true,
            include_hidden: false,
            follow_symlinks: false,
            index_files: &[],
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download: &[],
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download_rules: None,
        })
        .await
        .expect("a directory without an index file must be listed");

        let body = result.resp.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(body.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn dir_listing_json_mtime_is_utc() {
        let body = list_with_mtime(&DirListFmt::Json, 1_767_323_045).await;
        let entries: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(entries[0]["name"], "dated.txt");
        assert_eq!(entries[0]["mtime"], "2026-01-02T03:04:05Z");
    }

    // `time` ignores `TZ` on Windows.
    #[cfg(unix)]
    #[tokio::test]
    #[cfg_attr(
        not(any(target_arch = "x86", target_arch = "x86_64", target_vendor = "apple")),
        ignore = "`cross` runs these targets in QEMU, where the test can't start itself again"
    )]
    async fn dir_listing_html_mtime_is_local_date_time() {
        const NAME: &str = "tests::dir_listing_html_mtime_is_local_date_time";
        const ZONE: &str = "EST5EDT,M3.2.0,M11.1.0";
        // Re-run in a child process: setting `TZ` in this one would be unsafe.
        if std::env::var("TZ").as_deref() != Ok(ZONE) {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME])
                .env("TZ", ZONE)
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        // One winter and one summer date, so a fixed offset can't pass.
        for (mtime_secs, local) in [
            (1_767_323_045, "2026-01-01 22:04:05"),
            (1_782_961_445, "2026-07-01 23:04:05"),
        ] {
            let body = list_with_mtime(&DirListFmt::Html, mtime_secs).await;
            assert!(body.contains(&format!("<td>{local}</td>")), "{body}");
        }
    }
}
