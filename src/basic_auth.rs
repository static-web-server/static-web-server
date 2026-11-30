// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Basic HTTP Authorization Schema module.
//!

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use bcrypt::verify as bcrypt_verify;
use headers::{Authorization, HeaderMap, HeaderMapExt, authorization::Basic};
use hyper::{
    Request, Response, StatusCode,
    header::{ACCESS_CONTROL_REQUEST_METHOD, ORIGIN, WWW_AUTHENTICATE},
};

use crate::error_page;
use crate::exts::http::MethodExt;
use crate::handler_opts::RequestHandlerOpts;
use crate::{Context, Error, Result, bail, helpers};

/// Cost factor of the dummy hash when `init` did not create one.
const FALLBACK_DUMMY_COST: u32 = 5;

/// Hash verified for an unknown username, so a miss costs one bcrypt
/// verify like a hit does.
static DUMMY_HASH: OnceLock<String> = OnceLock::new();

/// Initializes `Basic` HTTP Authorization handling
pub(crate) fn init(
    credentials: &str,
    file: Option<&Path>,
    handler_opts: &mut RequestHandlerOpts,
) -> Result<()> {
    let mut users = match file {
        Some(path) => {
            let content = helpers::read_file(path).with_context(|| {
                format!(
                    "failed to read basic authentication file `{}`",
                    path.display()
                )
            })?;
            parse_file(&content).with_context(|| {
                format!("invalid basic authentication file `{}`", path.display())
            })?
        }
        None => HashMap::new(),
    };
    for (user, hash) in parse_credentials(credentials)? {
        if users.insert(user.clone(), hash).is_some() {
            tracing::warn!(
                "basic authentication: user-id `{user}` from the command line overrides the file entry"
            );
        }
    }

    if let Some(cost) = users.values().filter_map(|hash| hash_cost(hash)).max() {
        let dummy = bcrypt::hash("dummy", cost).with_context(|| "failed to create dummy hash")?;
        let _ = DUMMY_HASH.set(dummy);
    }

    handler_opts.basic_auth = users;
    tracing::info!(
        "basic authentication: enabled={}",
        !handler_opts.basic_auth.is_empty()
    );
    Ok(())
}

/// Parses comma-separated `user-id:password` pairs. A malformed pair or a
/// repeated username is an error.
fn parse_credentials(credentials: &str) -> Result<HashMap<String, String>> {
    let mut users = HashMap::new();
    for entry in credentials.split(',').map(str::trim) {
        if entry.is_empty() {
            continue;
        }
        let Some((user, hash)) = entry.split_once(':') else {
            bail!("invalid basic authentication `user-id:password` pair");
        };
        if users.insert(user.to_owned(), hash.to_owned()).is_some() {
            bail!("duplicate basic authentication user-id `{user}`");
        }
    }
    Ok(users)
}

/// Parses `user-id:password` lines. Blank lines and `#` comments are skipped.
/// A malformed line or a repeated username is an error.
fn parse_file(content: &str) -> Result<HashMap<String, String>> {
    let mut users = HashMap::new();
    for (index, line) in content.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((user, hash)) = line.split_once(':') else {
            bail!("line {}: invalid `user-id:password` pair", index + 1);
        };
        if users.insert(user.to_owned(), hash.to_owned()).is_some() {
            bail!("line {}: duplicate user-id `{user}`", index + 1);
        }
    }
    Ok(users)
}

/// Cost factor of a bcrypt hash (`$2y$05$...`).
fn hash_cost(hash: &str) -> Option<u32> {
    hash.split('$').nth(2)?.parse().ok()
}

/// Handles `Basic` HTTP Authorization Schema
pub(crate) fn pre_process<T>(
    opts: &RequestHandlerOpts,
    req: &Request<T>,
) -> Option<Result<Response<crate::body::Body>, Error>> {
    if opts.basic_auth.is_empty() {
        return None;
    }

    if is_cors_preflight(opts, req) {
        return None;
    }

    let err = check_request(req.headers(), &opts.basic_auth).err()?;
    tracing::warn!("basic authentication failed {:?}", err);
    let mut result = error_page::error_response(
        req.uri(),
        req.method(),
        &StatusCode::UNAUTHORIZED,
        &opts.page404,
        &opts.page50x,
    );
    if let Ok(ref mut resp) = result {
        resp.headers_mut().insert(
            WWW_AUTHENTICATE,
            hyper::header::HeaderValue::from_static(
                "Basic realm=\"Static Web Server\", charset=\"UTF-8\"",
            ),
        );
    }
    Some(result)
}

/// Browsers send CORS preflight requests without credentials, so they can't
/// be authenticated. Any other `OPTIONS` request is.
fn is_cors_preflight<T>(opts: &RequestHandlerOpts, req: &Request<T>) -> bool {
    let headers = req.headers();
    opts.cors.is_some()
        && req.method().is_options()
        && headers.contains_key(ORIGIN)
        && headers.contains_key(ACCESS_CONTROL_REQUEST_METHOD)
}

/// Check for a `Basic` HTTP Authorization Schema of an incoming request
/// and uses `bcrypt` for password hashing verification.
pub fn check_request(
    headers: &HeaderMap,
    users: &HashMap<String, String>,
) -> Result<(), StatusCode> {
    let credentials = headers
        .typed_get::<Authorization<Basic>>()
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let stored = users.get(credentials.0.username());
    let hash = match stored {
        Some(hash) => hash.as_str(),
        None => DUMMY_HASH
            .get_or_init(|| bcrypt::hash("dummy", FALLBACK_DUMMY_COST).unwrap_or_default()),
    };
    let password_match = bcrypt_verify(credentials.0.password(), hash)
        .inspect_err(|err| tracing::error!("bcrypt password verification error: {:?}", err))
        .unwrap_or(false);
    (stored.is_some() && password_match)
        .then_some(())
        .ok_or(StatusCode::UNAUTHORIZED)
}

#[cfg(test)]
mod tests {
    use super::{check_request, init, pre_process};
    use crate::body;
    use crate::body::Body;
    use crate::{Error, handler_opts::RequestHandlerOpts};
    use headers::HeaderMap;
    use hyper::{Request, Response, StatusCode, header::WWW_AUTHENTICATE};
    use std::collections::HashMap;
    use std::path::Path;

    const HASH: &str = "$2y$05$32zazJ1yzhlDHnt26L3MFOgY0HVqPmDUvG0KUx6cjf9RDiUGp/M9q";

    fn users(user: &str, hash: &str) -> HashMap<String, String> {
        HashMap::from([(user.to_owned(), hash.to_owned())])
    }

    fn opts_with(user: &str, hash: &str) -> RequestHandlerOpts {
        RequestHandlerOpts {
            basic_auth: users(user, hash),
            ..Default::default()
        }
    }

    fn make_request(method: &str, auth_header: &str) -> Request<Body> {
        let mut builder = Request::builder();
        if !auth_header.is_empty() {
            builder = builder.header("Authorization", auth_header);
        }
        builder.method(method).uri("/").body(body::empty()).unwrap()
    }

    fn is_401(result: Option<Result<Response<Body>, Error>>) -> bool {
        if let Some(Ok(response)) = result {
            response.status() == StatusCode::UNAUTHORIZED
                && response.headers().get(WWW_AUTHENTICATE).is_some()
        } else {
            false
        }
    }

    fn auth_headers(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("Authorization", value.parse().unwrap());
        headers
    }

    #[test]
    fn test_auth_disabled() {
        assert!(
            pre_process(
                &RequestHandlerOpts::default(),
                &make_request("GET", "Basic anE6anE=")
            )
            .is_none()
        );
    }

    #[test]
    fn test_invalid_auth_configuration() {
        let mut opts = RequestHandlerOpts::default();
        assert!(init("xyz", None, &mut opts).is_err());
        assert!(opts.basic_auth.is_empty());
    }

    #[test]
    fn test_init_single_pair() {
        let mut opts = RequestHandlerOpts::default();
        init(&format!(" jq:{HASH} "), None, &mut opts).unwrap();
        assert_eq!(opts.basic_auth, users("jq", HASH));

        init("", None, &mut opts).unwrap();
        assert!(opts.basic_auth.is_empty());
    }

    #[test]
    fn test_init_multiple_pairs() {
        let mut opts = RequestHandlerOpts::default();
        init(&format!("jq:{HASH}, other:{HASH}"), None, &mut opts).unwrap();
        assert_eq!(opts.basic_auth.len(), 2);
        assert!(opts.basic_auth.contains_key("jq"));
        assert!(opts.basic_auth.contains_key("other"));

        assert!(pre_process(&opts, &make_request("GET", "Basic anE6anE=")).is_none());
        assert!(is_401(pre_process(
            &opts,
            &make_request("GET", "Basic anE6cGFzc3dvcmQ=")
        )));
        // `unknown:jq`
        assert!(is_401(pre_process(
            &opts,
            &make_request("GET", "Basic dW5rbm93bjpqcQ==")
        )));
    }

    #[test]
    fn test_init_duplicate_user_fails() {
        let mut opts = RequestHandlerOpts::default();
        let err = init(&format!("jq:{HASH},jq:{HASH}"), None, &mut opts).unwrap_err();
        assert!(err.to_string().contains("duplicate"));
    }

    #[test]
    fn test_init_malformed_entry_fails() {
        let mut opts = RequestHandlerOpts::default();
        assert!(init(&format!("jq:{HASH},xyz"), None, &mut opts).is_err());
    }

    fn temp_file(name: &str, content: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("sws_basic_auth_{name}"));
        std::fs::write(&path, content).unwrap();
        path
    }

    fn init_file(
        name: &str,
        content: &str,
        credentials: &str,
    ) -> crate::Result<RequestHandlerOpts> {
        let path = temp_file(name, content);
        let mut opts = RequestHandlerOpts::default();
        let result = init(credentials, Some(&path), &mut opts);
        std::fs::remove_file(&path).ok();
        result.map(|()| opts)
    }

    #[test]
    fn test_file_only() {
        let opts = init_file("only", &format!("jq:{HASH}\nother:{HASH}\n"), "").unwrap();
        assert_eq!(opts.basic_auth.len(), 2);
        assert!(pre_process(&opts, &make_request("GET", "Basic anE6anE=")).is_none());
    }

    #[test]
    fn test_file_plus_command_line() {
        let opts = init_file("plus", &format!("jq:{HASH}"), &format!("other:{HASH}")).unwrap();
        assert_eq!(opts.basic_auth.len(), 2);
    }

    #[test]
    fn test_command_line_wins_over_file() {
        let opts = init_file("wins", &format!("jq:{HASH}"), "jq:cli").unwrap();
        assert_eq!(opts.basic_auth, users("jq", "cli"));
    }

    #[test]
    fn test_file_comments_blank_lines_and_crlf() {
        let content = format!("# users\r\n\r\njq:{HASH}\r\n  # indented\r\nother:{HASH}\r\n");
        let opts = init_file("crlf", &content, "").unwrap();
        assert_eq!(
            opts.basic_auth,
            HashMap::from([
                ("jq".to_owned(), HASH.to_owned()),
                ("other".to_owned(), HASH.to_owned()),
            ])
        );
    }

    #[test]
    fn test_file_missing_fails() {
        let mut opts = RequestHandlerOpts::default();
        let path = Path::new("/nonexistent/sws_basic_auth_missing");
        assert!(init("", Some(path), &mut opts).is_err());
    }

    #[test]
    fn test_file_malformed_line_fails() {
        assert!(init_file("malformed", &format!("jq:{HASH}\nxyz\n"), "").is_err());
    }

    #[test]
    fn test_file_duplicate_user_fails() {
        assert!(init_file("dup", &format!("jq:{HASH}\njq:{HASH}\n"), "").is_err());
    }

    #[test]
    fn test_options_request_requires_auth() {
        assert!(is_401(pre_process(
            &opts_with("jq", HASH),
            &make_request("OPTIONS", "")
        )));
    }

    #[test]
    fn test_cors_preflight_skips_auth_only_with_cors_enabled() {
        let mut req = make_request("OPTIONS", "");
        req.headers_mut()
            .insert("Origin", "https://example.com".parse().unwrap());
        req.headers_mut()
            .insert("Access-Control-Request-Method", "GET".parse().unwrap());

        let mut opts = opts_with("jq", HASH);
        assert!(is_401(pre_process(&opts, &req)));

        opts.cors = crate::cors::new("*", "", "");
        assert!(pre_process(&opts, &req).is_none());

        req.headers_mut().remove("Access-Control-Request-Method");
        assert!(is_401(pre_process(&opts, &req)));
    }

    #[test]
    fn test_valid_auth() {
        let headers = auth_headers("Basic anE6anE=");
        assert!(check_request(&headers, &users("jq", HASH)).is_ok());

        assert!(
            pre_process(
                &opts_with("jq", HASH),
                &make_request("GET", "Basic anE6anE=")
            )
            .is_none()
        );
    }

    #[test]
    fn test_invalid_auth_header() {
        assert!(check_request(&HeaderMap::new(), &users("jq", "")).is_err());

        assert!(is_401(pre_process(
            &opts_with("jq", ""),
            &make_request("GET", "")
        )));
    }

    #[test]
    fn test_unknown_user_is_rejected() {
        let headers = auth_headers("Basic anE6anE=");
        assert!(check_request(&headers, &users("xyz", HASH)).is_err());
        assert!(check_request(&headers, &users("", HASH)).is_err());
        assert!(check_request(&headers, &HashMap::new()).is_err());

        assert!(is_401(pre_process(
            &opts_with("abc", HASH),
            &make_request("GET", "Basic anE6anE=")
        )));
    }

    #[test]
    fn test_wrong_password_is_rejected() {
        let headers = auth_headers("Basic anE6cGFzc3dvcmQ=");
        assert!(check_request(&headers, &users("jq", HASH)).is_err());

        let headers = auth_headers("Basic anE6anE=");
        assert!(check_request(&headers, &users("jq", "password")).is_err());
        assert!(check_request(&headers, &users("jq", "")).is_err());
    }

    #[test]
    fn test_invalid_auth_encoding() {
        let headers = auth_headers("Basic xyz");
        assert!(check_request(&headers, &users("jq", HASH)).is_err());

        assert!(is_401(pre_process(
            &opts_with("jq", HASH),
            &make_request("GET", "Basic xyz")
        )));
    }

    #[test]
    fn test_invalid_auth_encoding2() {
        let headers = auth_headers("abcd");
        assert!(check_request(&headers, &users("jq", HASH)).is_err());

        assert!(is_401(pre_process(
            &opts_with("jq", HASH),
            &make_request("GET", "abcd")
        )));
    }
}
