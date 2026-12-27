// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Redirection module to handle config redirect URLs with pattern matching support.
//!
//! # Security: ReDoS / pattern complexity
//!
//! Redirect/rewrite source patterns are admin-supplied at startup. SWS
//! uses [`regex_lite`], which has **no backtracking** (linear-time NFA
//! engine), so the classic catastrophic-backtracking ReDoS class does
//! not apply. However:
//!
//! - Per-request work is still proportional to `pattern_size * uri_len`.
//!   To bound it, requests with URI paths longer than the internal matching cap
//!   are rejected with `414 URI Too Long` when rules are configured.
//!   Skipping them instead would serve the request without its rules.
//! - Operators should treat redirect patterns as trusted configuration
//!   and avoid loading them from untrusted sources.

use headers::HeaderValue;
use hyper::{Body, Request, Response, StatusCode};
use regex_lite::Regex;

use crate::fs::path::rule_path;
use crate::{Error, error_page, handler::RequestHandlerOpts, settings::Redirects};

#[cfg(feature = "directory-listing-download")]
use crate::settings::Rewrites;

/// Maximum URI length (bytes) that will be fed to the redirect regex
/// engine. Requests above this size are rejected with `414 URI Too Long`.
///
/// 8 KiB matches the common HTTP-server URI cap and is more than the
/// largest realistic redirect source while still bounding per-request
/// regex work to a small constant.
pub(crate) const MAX_URI_LEN_FOR_REGEX: usize = 8 * 1024;

/// Applies redirect rules to a request if necessary.
pub(crate) fn pre_process<T>(
    opts: &RequestHandlerOpts,
    req: &Request<T>,
) -> Option<Result<Response<Body>, Error>> {
    let redirects = opts.advanced_opts.as_ref()?.redirects.as_deref()?;

    let uri = req.uri();
    let uri_path = uri.path();
    // Refuse to run any regex against unreasonably long URIs.
    // See module-level docs.
    if uri_path.len() > MAX_URI_LEN_FOR_REGEX {
        return Some(uri_too_long(opts, req));
    }
    let uri_host = request_host(uri, req.headers().get(http::header::HOST));
    let uri_path = rule_path(uri_path);
    let matched = get_redirection(&uri_host, &uri_path, Some(redirects))?;
    let mut dest = match replace_placeholders(
        &uri_path,
        &matched.source,
        &matched.destination,
        &matched.replacer,
    ) {
        Ok(dest) => dest,
        Err(err) => return handle_destination_error(err, opts, req),
    };
    if let Some(query) = uri.query() {
        if !dest.ends_with('?') && !dest.ends_with('&') {
            dest.push(if dest.contains('?') { '&' } else { '?' });
        }
        dest.push_str(query);
    }

    match HeaderValue::from_str(&dest) {
        Ok(loc) => {
            let mut resp = Response::new(Body::empty());
            resp.headers_mut().insert(hyper::header::LOCATION, loc);
            *resp.status_mut() = matched.kind;
            tracing::trace!(
                "uri matches redirects glob pattern, redirecting with status '{}'",
                matched.kind
            );
            Some(Ok(resp))
        }
        Err(err) => handle_error(
            Error::new(err).context("invalid header value from current uri"),
            opts,
            req,
        ),
    }
}

/// Returns the host of a request as the `host` of a redirect rule is compared to it: the
/// host of `uri`, or else the `Host` header, followed by the port of `uri` if it has one.
fn request_host(uri: &hyper::Uri, host: Option<&HeaderValue>) -> String {
    let host = host.and_then(|v| v.to_str().ok()).unwrap_or("");
    let mut uri_host = uri.host().unwrap_or(host).to_owned();
    if let Some(uri_port) = uri.port_u16() {
        uri_host.push_str(&format!(":{uri_port}"));
    }
    uri_host
}

/// Redirect and rewrite rules, with the URI and `Host` of the request they are matched
/// for.
#[cfg(feature = "directory-listing-download")]
pub(crate) struct RequestRules<'a> {
    /// Request URI. Its host, if any, is the request host.
    pub(crate) uri: &'a hyper::Uri,
    /// `Host` header of the request.
    pub(crate) host: Option<&'a HeaderValue>,
    /// Redirect rules from the config file.
    pub(crate) redirects: &'a [Redirects],
    /// Rewrite rules from the config file.
    pub(crate) rewrites: &'a [Rewrites],
}

/// Returns the redirect and rewrite rules with the URI and `Host` of `req`, `None` when
/// no rule is configured.
#[cfg(feature = "directory-listing-download")]
pub(crate) fn request_rules<'a, T>(
    opts: &'a RequestHandlerOpts,
    req: &'a Request<T>,
) -> Option<RequestRules<'a>> {
    let advanced = opts.advanced_opts.as_ref()?;
    let redirects = advanced.redirects.as_deref().unwrap_or_default();
    let rewrites = advanced.rewrites.as_deref().unwrap_or_default();
    if redirects.is_empty() && rewrites.is_empty() {
        return None;
    }
    Some(RequestRules {
        uri: req.uri(),
        host: req.headers().get(http::header::HOST),
        redirects,
        rewrites,
    })
}

/// Sources of the redirect and rewrite rules that apply to requests addressed to one
/// host. Owned, so a task can match paths against them after the request is gone.
#[cfg(feature = "directory-listing-download")]
pub(crate) struct RuleSources(Vec<Regex>);

#[cfg(feature = "directory-listing-download")]
impl RuleSources {
    /// Collects the sources of the rules that apply to the host of the request of
    /// `rules`.
    pub(crate) fn new(rules: &RequestRules<'_>) -> Self {
        let uri_host = request_host(rules.uri, rules.host);
        let redirects = rules
            .redirects
            .iter()
            .filter(|redirect| redirect.host.as_ref().is_none_or(|host| *host == uri_host))
            .map(|redirect| redirect.source.clone());
        let rewrites = rules.rewrites.iter().map(|rewrite| rewrite.source.clone());
        Self(redirects.chain(rewrites).collect())
    }

    /// Returns whether a request for the rule path `uri_path` meets a rule: a source
    /// matches it, or it is longer than [`MAX_URI_LEN_FOR_REGEX`] and answered `414`.
    #[must_use]
    pub(crate) fn is_match(&self, uri_path: &str) -> bool {
        uri_path.len() > MAX_URI_LEN_FOR_REGEX
            || self.0.iter().any(|source| source.is_match(uri_path))
    }
}

/// A capture that would change the scheme or the host of a destination.
#[derive(Debug)]
pub(crate) struct UnsafeCapture;

impl std::fmt::Display for UnsafeCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a capture would change the scheme or host of the destination")
    }
}

impl std::error::Error for UnsafeCapture {}

/// Replaces placeholders in the destination URI by matching capture groups from the original URI.
///
/// A capture can't change where a destination points to:
///
/// - Unless `dest_uri` itself starts with `//`, the `/` and `\` that captures put at its
///   start are collapsed into one `/`.
/// - A capture ahead of the path of `dest_uri` (see [`path_start`]) is path when it comes
///   right after the authority, as in `https://example.com$1`: a `/` is added in front of
///   it unless it starts with one. Anywhere else ahead of the path it may only hold
///   letters, digits, `-`, `.`, `_` and `~`, and one that would start a relative
///   reference may not hold a `:` in its first segment, which would read as a scheme.
///
/// Fails with [`UnsafeCapture`] for a capture that breaks the last rule, and when `regex`
/// does not match `orig_uri`.
pub(crate) fn replace_placeholders(
    orig_uri: &str,
    regex: &Regex,
    dest_uri: &str,
    ac: &aho_corasick::AhoCorasick,
) -> Result<String, Error> {
    let regex_caps = if let Some(regex_caps) = regex.captures(orig_uri) {
        regex_caps
    } else {
        return Err(Error::msg("regex didn't match, extracting captures failed"));
    };

    let caps: Vec<&str> = (0..regex_caps.len())
        .map(|i| regex_caps.get(i).map(|s| s.as_str()).unwrap_or(""))
        .collect();

    tracing::debug!("url redirects/rewrites regex equivalent: {regex}");
    tracing::debug!("url redirects/rewrites glob pattern captures: {caps:?}");
    tracing::debug!("url redirects/rewrites glob pattern destination: {dest_uri:?}");

    let path_start = path_start(dest_uri);
    let has_authority = has_authority(dest_uri);
    let mut dest = String::with_capacity(dest_uri.len() + orig_uri.len());
    let mut last = 0;
    let placeholders = ac
        .try_find_iter(dest_uri)
        .map_err(|err| Error::new(err).context("failed finding placeholders"))?;
    for placeholder in placeholders {
        let cap = caps
            .get(placeholder.pattern().as_usize())
            .copied()
            .unwrap_or("");
        dest.push_str(&dest_uri[last..placeholder.start()]);
        if is_before_path(&placeholder, path_start) {
            let ends_at_path = placeholder.end() == path_start;
            push_capture_before_path(&mut dest, cap, ends_at_path, has_authority)?;
        } else {
            dest.push_str(cap);
        }
        last = placeholder.end();
    }
    dest.push_str(&dest_uri[last..]);
    let dest = keep_on_host(dest_uri, dest);
    tracing::debug!("url redirects/rewrites glob pattern destination replaced: {dest:?}");
    Ok(dest)
}

/// Returns whether `placeholder` sits ahead of the path of its destination, which starts
/// at `path_start`. A destination that starts with `$0` is fine: the whole matched path
/// starts with `/`.
fn is_before_path(placeholder: &aho_corasick::Match, path_start: usize) -> bool {
    let is_whole_match_first = placeholder.start() == 0 && placeholder.pattern().as_usize() == 0;
    placeholder.start() < path_start && !is_whole_match_first
}

/// Appends the capture `cap` of a placeholder that sits ahead of the path of a
/// destination, so that it can't choose its scheme or host.
///
/// `ends_at_path` tells that the path starts right after the placeholder, and
/// `has_authority` that the destination has a host of its own.
fn push_capture_before_path(
    dest: &mut String,
    cap: &str,
    ends_at_path: bool,
    has_authority: bool,
) -> Result<(), Error> {
    let is_host_safe = |cap: &str| {
        cap.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
    };
    let starts_path = cap.is_empty() || cap.starts_with('/');
    let names_scheme = || cap.split('/').next().is_some_and(|s| s.contains(':'));
    match (ends_at_path, has_authority) {
        (true, _) if starts_path => {}
        // `https://example.com$1`: whatever follows the host is path, not more host
        (true, true) => dest.push('/'),
        // `$1`: a relative reference, unless its first segment reads as a scheme
        (true, false) if !names_scheme() => {}
        (false, _) if is_host_safe(cap) => {}
        _ => return Err(Error::new(UnsafeCapture)),
    }
    dest.push_str(cap);
    Ok(())
}

/// Returns the first `$N` placeholder that `replacer` finds in `dest` ahead of its path,
/// `None` if all of them are in its path, query or fragment, or `dest` starts with `$0`.
///
/// Such a placeholder lets a request try to choose the scheme or host of the destination,
/// which [`replace_placeholders`] prevents on every request.
pub(crate) fn placeholder_before_path<'a>(
    dest: &'a str,
    replacer: &aho_corasick::AhoCorasick,
) -> Option<&'a str> {
    let path_start = path_start(dest);
    replacer
        .try_find_iter(dest)
        .ok()?
        .find(|m| is_before_path(m, path_start))
        .map(|m| &dest[m.range()])
}

/// Returns the byte offset where the path of the URI reference `dest` starts, past its
/// scheme and authority (RFC 3986 §3, §4.2). Without an authority, a relative reference
/// or a `scheme:` reference starts its path at its first `/`, `?` or `#`, so that no
/// placeholder can complete a scheme.
fn path_start(dest: &str) -> usize {
    let authority_end = |start: usize| {
        start
            + dest[start..]
                .find(['/', '?', '#'])
                .unwrap_or(dest.len() - start)
    };
    if dest.starts_with("//") {
        return authority_end(2);
    }
    if dest.starts_with('/') {
        return 0;
    }
    match scheme_len(dest) {
        Some(len) if dest[len..].starts_with("://") => authority_end(len + 3),
        _ => dest.find(['/', '?', '#']).unwrap_or(dest.len()),
    }
}

/// Returns whether the URI reference `dest` has an authority: it starts with `//` or
/// with `scheme://`.
fn has_authority(dest: &str) -> bool {
    dest.starts_with("//") || scheme_len(dest).is_some_and(|len| dest[len..].starts_with("://"))
}

/// Returns the length of the scheme `dest` starts with, if any (RFC 3986 §3.1).
fn scheme_len(dest: &str) -> Option<usize> {
    let len = dest.find(':')?;
    let mut scheme = dest[..len].bytes();
    let is_scheme = scheme.next().is_some_and(|b| b.is_ascii_alphabetic())
        && scheme.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    is_scheme.then_some(len)
}

/// Collapses the `/` and `\` that `dest` starts with into one `/`, unless the `template`
/// it was built from starts with `//` itself.
///
/// RFC 3986 §4.2: `//host` is a network-path reference, and browsers read `\` as `/` in
/// http(s) URLs (WHATWG URL Standard), so a capture that adds a second one would make a
/// `Location` name another host.
fn keep_on_host(template: &str, dest: String) -> String {
    if template.starts_with("//") {
        return dest;
    }
    let path = dest.trim_start_matches(['/', '\\']);
    if dest.len() - path.len() < 2 {
        return dest;
    }
    ["/", path].concat()
}

/// Answers a request whose path would change the scheme or host of a destination with
/// `400 Bad Request`, otherwise logs the error and answers `500`.
pub(crate) fn handle_destination_error<T>(
    err: Error,
    opts: &RequestHandlerOpts,
    req: &Request<T>,
) -> Option<Result<Response<Body>, Error>> {
    if !err.is::<UnsafeCapture>() {
        return handle_error(err, opts, req);
    }
    tracing::debug!("url redirects/rewrites: {err}, rejecting the request");
    Some(error_page::error_response(
        req.uri(),
        req.method(),
        &StatusCode::BAD_REQUEST,
        &opts.page404,
        &opts.page50x,
    ))
}

/// Rejects a request whose path is too long to match against the rules with
/// `414 URI Too Long`. Letting it through would serve it without its rules.
#[cold]
pub(crate) fn uri_too_long<T>(
    opts: &RequestHandlerOpts,
    req: &Request<T>,
) -> Result<Response<Body>, Error> {
    tracing::debug!(
        "url rules: uri path length {} exceeds cap {}, rejecting",
        req.uri().path().len(),
        MAX_URI_LEN_FOR_REGEX
    );
    error_page::error_response(
        req.uri(),
        req.method(),
        &StatusCode::URI_TOO_LONG,
        &opts.page404,
        &opts.page50x,
    )
}

/// Logs error and produces an Internal Server Error response.
pub(crate) fn handle_error<T>(
    err: Error,
    opts: &RequestHandlerOpts,
    req: &Request<T>,
) -> Option<Result<Response<Body>, Error>> {
    tracing::error!("{err:?}");
    Some(error_page::error_response(
        req.uri(),
        req.method(),
        &StatusCode::INTERNAL_SERVER_ERROR,
        &opts.page404,
        &opts.page50x,
    ))
}

/// It returns a redirect's destination path and status code if the current request uri
/// matches against the provided redirect's array.
pub fn get_redirection<'a>(
    uri_host: &'a str,
    uri_path: &'a str,
    redirects_opts: Option<&'a [Redirects]>,
) -> Option<&'a Redirects> {
    if let Some(redirects_vec) = redirects_opts {
        for redirect_entry in redirects_vec {
            // Match `host` redirect against `uri_host` if specified
            if let Some(host) = &redirect_entry.host {
                tracing::debug!(
                    "checking host '{host}' redirect entry against uri host '{uri_host}'"
                );
                if !host.eq(uri_host) {
                    continue;
                }
            }

            // Match source glob pattern against the request uri path
            if redirect_entry.source.is_match(uri_path) {
                return Some(redirect_entry);
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{UnsafeCapture, placeholder_before_path, pre_process, replace_placeholders};
    use crate::{
        Error,
        handler::RequestHandlerOpts,
        settings::{Advanced, Redirects, build_placeholder_replacer},
    };
    use hyper::{Body, Request, Response, StatusCode};
    use regex_lite::Regex;

    fn make_request(host: &str, uri: &str) -> Request<Body> {
        let mut builder = Request::builder();
        if !host.is_empty() {
            builder = builder.header("Host", host);
        }
        builder.method("GET").uri(uri).body(Body::empty()).unwrap()
    }

    fn get_redirects() -> Vec<Redirects> {
        let s1 = Regex::new(r"/source1$").unwrap();
        let r1 = build_placeholder_replacer(&s1);
        let s2 = Regex::new(r"/source2$").unwrap();
        let r2 = build_placeholder_replacer(&s2);
        let s3 = Regex::new(r"/(prefix/)?(source3)/(.*)").unwrap();
        let r3 = build_placeholder_replacer(&s3);
        let s4 = Regex::new(r"/source4/(.*)").unwrap();
        let r4 = build_placeholder_replacer(&s4);
        vec![
            Redirects {
                host: None,
                source: s1,
                destination: "/destination1".into(),
                kind: StatusCode::FOUND,
                replacer: r1,
            },
            Redirects {
                host: Some("example.com".into()),
                source: s2,
                destination: "/destination2".into(),
                kind: StatusCode::MOVED_PERMANENTLY,
                replacer: r2,
            },
            Redirects {
                host: Some("example.info".into()),
                source: s3,
                destination: "/destination3/$2/$3".into(),
                kind: StatusCode::MOVED_PERMANENTLY,
                replacer: r3,
            },
            Redirects {
                host: None,
                source: s4,
                destination: "/destination4?p=$1".into(),
                kind: StatusCode::FOUND,
                replacer: r4,
            },
        ]
    }

    #[cfg(feature = "directory-listing-download")]
    mod rule_sources {
        use super::super::{MAX_URI_LEN_FOR_REGEX, RequestRules, RuleSources};
        use super::get_redirects;
        use crate::settings::{Rewrites, build_placeholder_replacer};
        use hyper::Uri;
        use regex_lite::Regex;

        fn sources(uri: &str) -> RuleSources {
            let redirects = get_redirects();
            let source = Regex::new(r"/rewritten/(.*)").unwrap();
            let rewrites = [Rewrites {
                replacer: build_placeholder_replacer(&source),
                source,
                destination: "/destination".into(),
                redirect: None,
            }];
            let uri: Uri = uri.parse().unwrap();
            RuleSources::new(&RequestRules {
                uri: &uri,
                host: None,
                redirects: &redirects,
                rewrites: &rewrites,
            })
        }

        #[test]
        fn rule_sources_are_those_of_the_request_host() {
            let for_host = sources("http://example.com/");
            assert!(for_host.is_match("/source1"));
            assert!(for_host.is_match("/source2"));
            assert!(for_host.is_match("/rewritten/file"));
            assert!(!for_host.is_match("/source3/file"));
            assert!(!for_host.is_match("/file"));

            let for_no_host = sources("/");
            assert!(for_no_host.is_match("/source1"));
            assert!(!for_no_host.is_match("/source2"));
        }

        #[test]
        fn rule_sources_match_paths_longer_than_the_cap() {
            let sources = sources("/");
            let at_cap = ["/", &"x".repeat(MAX_URI_LEN_FOR_REGEX - 1)].concat();
            assert!(!sources.is_match(&at_cap));
            assert!(sources.is_match(&[&at_cap, "x"].concat()));
        }
    }

    fn is_redirect(result: Option<Result<Response<Body>, Error>>) -> Option<(StatusCode, String)> {
        if let Some(Ok(response)) = result {
            let location = response.headers().get("Location")?.to_str().unwrap().into();
            Some((response.status(), location))
        } else {
            None
        }
    }

    #[test]
    fn test_no_redirects() {
        assert!(
            pre_process(
                &RequestHandlerOpts {
                    advanced_opts: None,
                    ..Default::default()
                },
                &make_request("", "/")
            )
            .is_none()
        );

        assert!(
            pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: None,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("", "/")
            )
            .is_none()
        );
    }

    #[test]
    fn test_no_match() {
        assert!(
            pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("example.com", "/source2/whatever")
            )
            .is_none()
        );

        assert!(
            pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("", "/source2")
            )
            .is_none()
        );
    }

    #[test]
    fn test_match() {
        assert_eq!(
            is_redirect(pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("", "/source1")
            )),
            Some((StatusCode::FOUND, "/destination1".into()))
        );

        assert_eq!(
            is_redirect(pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("example.com", "/source2")
            )),
            Some((StatusCode::MOVED_PERMANENTLY, "/destination2".into()))
        );

        assert_eq!(
            is_redirect(pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("example.info", "/source3/whatever")
            )),
            Some((
                StatusCode::MOVED_PERMANENTLY,
                "/destination3/source3/whatever".into()
            ))
        );

        assert_eq!(
            is_redirect(pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("", "/source4/whatever")
            )),
            Some((StatusCode::FOUND, "/destination4?p=whatever".into()))
        );
    }

    #[test]
    fn test_query() {
        assert_eq!(
            is_redirect(pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("", "/source1?q=query-string")
            )),
            Some((StatusCode::FOUND, "/destination1?q=query-string".into()))
        );

        assert_eq!(
            is_redirect(pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("example.com", "/source2?q=query-string")
            )),
            Some((
                StatusCode::MOVED_PERMANENTLY,
                "/destination2?q=query-string".into()
            ))
        );

        assert_eq!(
            is_redirect(pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("example.info", "/source3/whatever?q=query-string")
            )),
            Some((
                StatusCode::MOVED_PERMANENTLY,
                "/destination3/source3/whatever?q=query-string".into()
            ))
        );

        assert_eq!(
            is_redirect(pre_process(
                &RequestHandlerOpts {
                    advanced_opts: Some(Advanced {
                        redirects: Some(get_redirects()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                &make_request("", "/source4/whatever?q=query-string")
            )),
            Some((
                StatusCode::FOUND,
                "/destination4?p=whatever&q=query-string".into()
            ))
        );
    }

    fn replaced(source: &str, orig: &str, dest: &str) -> Result<String, Error> {
        let re = Regex::new(source).unwrap();
        let ac = build_placeholder_replacer(&re);
        replace_placeholders(orig, &re, dest, &ac)
    }

    fn is_unsafe(result: Result<String, Error>) -> bool {
        result.is_err_and(|err| err.is::<UnsafeCapture>())
    }

    #[test]
    fn replace_placeholders_keeps_path_destination_on_host() {
        for (orig, dest, expected) in [
            ("/blog/post", "/$1", "/post"),
            ("/blog//evil.example/x", "/$1", "/evil.example/x"),
            ("/blog/\\evil.example", "/$1", "/evil.example"),
            ("/blog/\\/\\evil.example", "/$1", "/evil.example"),
            ("/blog/", "/$1", "/"),
            ("/blog//x", "/new/$1", "/new//x"),
            ("/blog//x", "//cdn.example/$1", "//cdn.example//x"),
            (
                "/blog//x",
                "https://example.org/$1",
                "https://example.org//x",
            ),
            ("/blog//evil.example", "$0", "/blog//evil.example"),
        ] {
            let out = replaced(r"^/blog/(.*)$", orig, dest).unwrap();
            assert_eq!(out, expected, "{orig} -> {dest}");
        }
        assert_eq!(
            replaced(r"^(.*)$", "//evil.example/x", "$0").unwrap(),
            "/evil.example/x"
        );
    }

    #[test]
    fn replace_placeholders_capture_after_host_is_path() {
        for (orig, dest, expected) in [
            (
                "/old/x",
                "https://new.example.com$1",
                "https://new.example.com/x",
            ),
            (
                "/old",
                "https://new.example.com$1",
                "https://new.example.com",
            ),
            (
                "/old@evil.example",
                "https://new.example.com$1",
                "https://new.example.com/@evil.example",
            ),
            (
                "/old.evil.example",
                "https://new.example.com$1",
                "https://new.example.com/.evil.example",
            ),
            (
                "/old:x@evil.example",
                "https://new.example.com$1",
                "https://new.example.com/:x@evil.example",
            ),
            (
                "/old@evil.example",
                "//cdn.example$1",
                "//cdn.example/@evil.example",
            ),
            (
                "/old.evil.example",
                "https://new.example.com$1/x?y#z",
                "https://new.example.com/.evil.example/x?y#z",
            ),
        ] {
            let out = replaced(r"^/old(.*)$", orig, dest).unwrap();
            assert_eq!(out, expected, "{orig} -> {dest}");
        }
    }

    #[test]
    fn replace_placeholders_capture_inside_host_must_be_host_safe() {
        let source = r"^/t/([^/]*)$";
        for (orig, expected) in [
            ("/t/eu", "https://eu.example.com/"),
            ("/t/a.b-c_d~1", "https://a.b-c_d~1.example.com/"),
            ("/t/", "https://.example.com/"),
        ] {
            let out = replaced(source, orig, "https://$1.example.com/").unwrap();
            assert_eq!(out, expected, "{orig}");
        }
        for orig in [
            "/t/evil.example\\",
            "/t/evil.example%2F",
            "/t/a@b",
            "/t/a:1",
            "/t/a?",
        ] {
            assert!(
                is_unsafe(replaced(source, orig, "https://$1.example.com/")),
                "{orig}"
            );
        }
        assert!(is_unsafe(replaced(source, "/t/x:", "$1//example.com/")));
    }

    #[test]
    fn replace_placeholders_leading_capture_cannot_name_a_scheme() {
        for (orig, expected) in [
            ("/go/post", "post"),
            ("/go/a/b:c", "a/b:c"),
            ("/go//evil.example", "/evil.example"),
            ("/go/\\\\evil.example", "/evil.example"),
            ("/go/", ""),
        ] {
            assert_eq!(
                replaced(r"^/go/(.*)$", orig, "$1").unwrap(),
                expected,
                "{orig}"
            );
        }
        for orig in [
            "/go/https://evil.example",
            "/go/javascript:alert(1)",
            "/go/x:y",
            "/go/:x",
        ] {
            assert!(is_unsafe(replaced(r"^/go/(.*)$", orig, "$1")), "{orig}");
        }
    }

    #[test]
    fn placeholder_before_path_is_found() {
        let re = Regex::new(r"^/(.*)/(.*)$").unwrap();
        let ac = build_placeholder_replacer(&re);
        for (dest, expected) in [
            ("/$1", None),
            ("/a/$1?q=$2#$1", None),
            ("https://example.com/$1?q=$2#$1", None),
            ("//example.com/$1", None),
            ("$0", None),
            ("$0/x/$1", None),
            ("$1", Some("$1")),
            ("x$2/y", Some("$2")),
            ("https://example.com$1", Some("$1")),
            ("https://$1.example.com/$2", Some("$1")),
            ("https://example.com:$2/", Some("$2")),
            ("//$1/x", Some("$1")),
            ("$1://example.com/", Some("$1")),
            ("mailto:$1", Some("$1")),
            ("$1$0", Some("$1")),
        ] {
            assert_eq!(placeholder_before_path(dest, &ac), expected, "{dest}");
        }
    }
}
