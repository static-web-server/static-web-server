// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! HTTP forward authentication for requests before static file serving.
//!

use bytes::Bytes;
use futures_util::Stream;
use http_body::Body as HttpBody;
use http_body_util::Empty;
use hyper::{
    Request, Response, StatusCode, Uri,
    body::Incoming,
    header::{
        CONNECTION, CONTENT_LENGTH, HOST, HeaderMap, HeaderName, HeaderValue, PROXY_AUTHENTICATE,
        PROXY_AUTHORIZATION, TE, TRAILER, TRANSFER_ENCODING, UPGRADE,
    },
};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use std::{
    collections::HashSet,
    io,
    pin::Pin,
    sync::Mutex,
    task::{Context as TaskContext, Poll},
    time::Duration,
};
use tokio::time::{Instant, Sleep, sleep_until, timeout_at};

use crate::{
    Context, Result, body, error_page, exts::http::MethodExt, handler_opts::RequestHandlerOpts,
};

const X_FORWARDED_METHOD: HeaderName = HeaderName::from_static("x-forwarded-method");
const X_FORWARDED_URI: HeaderName = HeaderName::from_static("x-forwarded-uri");

/// Runtime client and validated options for the forward-authentication service.
pub struct ForwardAuth {
    client: Client<HttpConnector, Empty<Bytes>>,
    uri: Uri,
    request_headers: Vec<HeaderName>,
    response_headers: Vec<HeaderName>,
    timeout: Duration,
}

/// Headers returned by a successful auth check and copied to the file response.
#[derive(Clone)]
struct ForwardAuthResponseHeaders(HeaderMap);

struct ForwardAuthBody {
    body: Mutex<Pin<Box<Incoming>>>,
    timeout: Mutex<Pin<Box<Sleep>>>,
    terminated: bool,
}

/// Initializes the forward-authentication client.
pub(crate) fn init(
    url: Option<&str>,
    request_headers: &str,
    response_headers: &str,
    timeout_value: &str,
    handler_opts: &mut RequestHandlerOpts,
) -> Result<()> {
    let Some(url) = url else {
        tracing::info!(enabled = false, "forward authentication");
        return Ok(());
    };

    let uri = url
        .parse::<Uri>()
        .with_context(|| "invalid forward-auth URL")?;
    let authority = uri.authority();
    if uri.scheme_str() != Some("http")
        || authority
            .is_none_or(|authority| authority.host().is_empty() || authority.as_str().contains('@'))
        || url.contains('#')
    {
        bail!(
            "forward-auth URL must be an absolute HTTP URL without user information or a fragment"
        );
    }
    let timeout = parse_timeout(timeout_value)?;

    let request_headers = parse_header_names(request_headers)?;
    let response_headers = parse_header_names(response_headers)?;
    if request_headers.iter().any(is_forbidden_header) {
        bail!("forward-auth-request-headers must not contain hop-by-hop or framing headers");
    }
    if response_headers.iter().any(is_forbidden_header) {
        bail!("forward-auth-response-headers must not contain hop-by-hop or framing headers");
    }

    handler_opts.forward_auth = Some(ForwardAuth {
        client: Client::builder(TokioExecutor::new()).build_http(),
        uri,
        request_headers,
        response_headers,
        timeout,
    });
    tracing::info!(enabled = true, "forward authentication");
    Ok(())
}

/// Checks a request with the configured auth service before serving a file.
pub(crate) async fn pre_process<T>(
    opts: &RequestHandlerOpts,
    req: &mut Request<T>,
) -> Option<Result<Response<body::Body>>> {
    let auth = opts.forward_auth.as_ref()?;
    let mut auth_req = match Request::builder()
        .method(hyper::Method::GET)
        .uri(auth.uri.clone())
        .body(Empty::<Bytes>::new())
    {
        Ok(req) => req,
        Err(err) => {
            tracing::error!("failed to build forward-auth request: {:?}", err);
            return Some(error_page::error_response(
                req.uri(),
                req.method(),
                &StatusCode::BAD_GATEWAY,
                &opts.page404,
                &opts.page50x,
            ));
        }
    };

    if let Err(err) = copy_request_headers(req, auth_req.headers_mut(), &auth.request_headers) {
        tracing::error!("failed to prepare forward-auth request headers: {:?}", err);
        return Some(error_page::error_response(
            req.uri(),
            req.method(),
            &StatusCode::BAD_GATEWAY,
            &opts.page404,
            &opts.page50x,
        ));
    }

    let deadline = Instant::now() + auth.timeout;
    let response = match timeout_at(deadline, auth.client.request(auth_req)).await {
        Ok(Ok(response)) => response,
        Ok(Err(err)) => {
            tracing::warn!("forward-auth service request failed: {:?}", err);
            return Some(error_page::error_response(
                req.uri(),
                req.method(),
                &StatusCode::BAD_GATEWAY,
                &opts.page404,
                &opts.page50x,
            ));
        }
        Err(_) => {
            tracing::warn!("forward-auth service request timed out");
            return Some(error_page::error_response(
                req.uri(),
                req.method(),
                &StatusCode::GATEWAY_TIMEOUT,
                &opts.page404,
                &opts.page50x,
            ));
        }
    };

    let (parts, body) = response.into_parts();
    if parts.status.is_success() {
        let mut headers = HeaderMap::new();
        copy_selected_headers(&parts.headers, &mut headers, &auth.response_headers);
        req.extensions_mut()
            .insert(ForwardAuthResponseHeaders(headers));
        return None;
    }

    let response_body = if req.method().is_head() {
        body::empty()
    } else {
        body::stream(ForwardAuthBody {
            body: Mutex::new(Box::pin(body)),
            timeout: Mutex::new(Box::pin(sleep_until(deadline))),
            terminated: false,
        })
    };
    let mut response = Response::new(response_body);
    *response.status_mut() = parts.status;
    copy_response_headers(&parts.headers, response.headers_mut());
    Some(Ok(response))
}

/// Copies configured auth response headers onto a successful file response.
pub(crate) fn post_process<T>(
    req: &mut Request<T>,
    mut resp: Response<body::Body>,
) -> Response<body::Body> {
    if let Some(headers) = req.extensions_mut().remove::<ForwardAuthResponseHeaders>() {
        for (name, value) in &headers.0 {
            resp.headers_mut().append(name, value.clone());
        }
    }
    resp
}

fn parse_header_names(headers: &str) -> Result<Vec<HeaderName>> {
    headers
        .split(',')
        .map(str::trim)
        .filter(|header| !header.is_empty())
        .map(|header| {
            HeaderName::from_bytes(header.as_bytes())
                .with_context(|| format!("invalid forward-auth header name {header:?}"))
        })
        .collect()
}

fn parse_timeout(value: &str) -> Result<Duration> {
    let seconds = value
        .trim()
        .strip_suffix('s')
        .unwrap_or(value.trim())
        .parse::<u64>()
        .with_context(|| "forward-auth-timeout must be a positive number of seconds")?;
    if seconds == 0 {
        bail!("forward-auth-timeout must be greater than zero");
    }
    Ok(Duration::from_secs(seconds))
}

fn copy_request_headers<T>(
    req: &Request<T>,
    target: &mut HeaderMap,
    names: &[HeaderName],
) -> Result<()> {
    let connection_headers = connection_headers(req.headers());
    for name in names {
        if connection_headers.contains(name) {
            continue;
        }

        if name == X_FORWARDED_METHOD {
            let value = HeaderValue::from_str(req.method().as_str())
                .with_context(|| "invalid forward-auth method header")?;
            target.insert(name.clone(), value);
        } else if name == X_FORWARDED_URI {
            let path_and_query = req
                .uri()
                .path_and_query()
                .map_or(req.uri().path(), |value| value.as_str());
            let value = HeaderValue::from_str(path_and_query)
                .with_context(|| "invalid forward-auth URI header")?;
            target.insert(name.clone(), value);
        } else {
            for value in req.headers().get_all(name).iter() {
                target.append(name.clone(), value.clone());
            }
        }
    }
    Ok(())
}

fn copy_selected_headers(source: &HeaderMap, target: &mut HeaderMap, names: &[HeaderName]) {
    let connection_headers = connection_headers(source);
    for name in names {
        if is_forbidden_header(name) || connection_headers.contains(name) {
            continue;
        }
        for value in source.get_all(name).iter() {
            target.append(name.clone(), value.clone());
        }
    }
}

fn copy_response_headers(source: &HeaderMap, target: &mut HeaderMap) {
    let connection_headers = connection_headers(source);
    for (name, value) in source {
        if !is_hop_by_hop(name) && !connection_headers.contains(name) {
            target.append(name.clone(), value.clone());
        }
    }
}

fn connection_headers(headers: &HeaderMap) -> HashSet<HeaderName> {
    headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect()
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    name == CONNECTION
        || name.as_str() == "keep-alive"
        || name.as_str() == "proxy-connection"
        || name == PROXY_AUTHENTICATE
        || name == PROXY_AUTHORIZATION
        || name == TE
        || name == TRAILER
        || name == TRANSFER_ENCODING
        || name == UPGRADE
}

fn is_forbidden_header(name: &HeaderName) -> bool {
    is_hop_by_hop(name) || name == CONTENT_LENGTH || name == HOST
}

impl Stream for ForwardAuthBody {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.terminated {
            return Poll::Ready(None);
        }

        let mut timeout = match this.timeout.lock() {
            Ok(timeout) => timeout,
            Err(_) => {
                this.terminated = true;
                return Poll::Ready(Some(Err(io::Error::other(
                    "forward-auth timeout state was poisoned",
                ))));
            }
        };
        if timeout.as_mut().poll(cx).is_ready() {
            this.terminated = true;
            tracing::warn!("forward-auth service response timed out");
            return Poll::Ready(Some(Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "forward-auth service response timed out",
            ))));
        }
        drop(timeout);

        loop {
            let frame = {
                let mut body = match this.body.lock() {
                    Ok(body) => body,
                    Err(_) => {
                        this.terminated = true;
                        return Poll::Ready(Some(Err(io::Error::other(
                            "forward-auth response state was poisoned",
                        ))));
                    }
                };
                match body.as_mut().poll_frame(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(None) => {
                        this.terminated = true;
                        return Poll::Ready(None);
                    }
                    Poll::Ready(Some(Err(err))) => {
                        this.terminated = true;
                        tracing::warn!("forward-auth service response body failed: {:?}", err);
                        return Poll::Ready(Some(Err(io::Error::other(err))));
                    }
                    Poll::Ready(Some(Ok(frame))) => frame,
                }
            };
            if let Ok(data) = frame.into_data() {
                return Poll::Ready(Some(Ok(data)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{init, parse_timeout};
    use crate::handler_opts::RequestHandlerOpts;
    use std::time::Duration;

    #[test]
    fn forward_auth_rejects_non_http_urls() {
        for url in [
            "https://auth.example/verify",
            "/verify",
            "http://user:pass@auth.example/verify",
        ] {
            assert!(
                init(Some(url), "", "", "5s", &mut RequestHandlerOpts::default()).is_err(),
                "accepted invalid forward-auth URL: {url}"
            );
        }
    }

    #[test]
    fn forward_auth_rejects_invalid_header_names() {
        assert!(
            init(
                Some("http://auth.example/verify"),
                "Cookie,Connection",
                "",
                "5s",
                &mut RequestHandlerOpts::default(),
            )
            .is_err()
        );
        assert!(
            init(
                Some("http://auth.example/verify"),
                "",
                "Bad Header",
                "5s",
                &mut RequestHandlerOpts::default(),
            )
            .is_err()
        );
    }

    #[test]
    fn forward_auth_timeout_is_a_positive_seconds_duration() {
        assert_eq!(parse_timeout("5s").unwrap(), Duration::from_secs(5));
        assert_eq!(parse_timeout("5").unwrap(), Duration::from_secs(5));
        assert!(parse_timeout("0s").is_err());
        assert!(parse_timeout("invalid").is_err());
    }
}
