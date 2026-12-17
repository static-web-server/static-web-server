#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(rust_2018_idioms)]
#![deny(dead_code)]

#[cfg(feature = "forward-auth")]
mod tests {
    use bytes::Bytes;
    use http_body_util::BodyExt;
    use hyper::Request;
    use static_web_server::{
        Settings,
        testing::fixtures::{fixture_req_handler, fixture_req_handler_opts},
    };
    use std::net::SocketAddr;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::oneshot,
    };

    async fn auth_service(
        status: &str,
        headers: &str,
        body: &str,
    ) -> (String, oneshot::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (request_tx, request_rx) = oneshot::channel();
        let status = status.to_owned();
        let headers = headers.to_owned();
        let body = body.to_owned();

        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 8192];
            let read = stream.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            let response = format!(
                "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            let _ = request_tx.send(request);
        });

        (format!("http://{addr}/verify"), request_rx)
    }

    fn handler(
        auth_url: String,
        request_headers: &str,
        response_headers: &str,
    ) -> static_web_server::handler::RequestHandler {
        let settings = Settings::get_unparsed(
            false,
            &["static-web-server", "--root", "tests/fixtures/public"],
        )
        .unwrap();
        let general = static_web_server::settings::cli::General {
            forward_auth_url: Some(auth_url),
            forward_auth_request_headers: request_headers.to_owned(),
            forward_auth_response_headers: response_headers.to_owned(),
            ..settings.general
        };
        fixture_req_handler(fixture_req_handler_opts(general, settings.advanced))
    }

    #[tokio::test]
    async fn forward_auth_success_serves_file_and_copies_configured_headers() {
        let (url, request_rx) = auth_service("204 No Content", "Remote-User: alice\r\n", "").await;
        let handler = handler(
            url,
            "Cookie,Authorization,X-Forwarded-Uri,X-Forwarded-Method",
            "Remote-User",
        );
        let mut req = Request::get("/index.htm?foo=bar")
            .header("Cookie", "session=abc")
            .header("Authorization", "Bearer token")
            .body(())
            .unwrap();

        let response = handler
            .handle(
                &mut req,
                Some("127.0.0.1:1234".parse::<SocketAddr>().unwrap()),
            )
            .await
            .unwrap();
        let auth_request = request_rx.await.unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["remote-user"], "alice");
        assert!(auth_request.starts_with("GET /verify HTTP/1.1\r\n"));
        assert!(
            auth_request
                .to_ascii_lowercase()
                .contains("cookie: session=abc")
        );
        assert!(
            auth_request
                .to_ascii_lowercase()
                .contains("authorization: bearer token")
        );
        assert!(
            auth_request
                .to_ascii_lowercase()
                .contains("x-forwarded-uri: /index.htm?foo=bar")
        );
        assert!(
            auth_request
                .to_ascii_lowercase()
                .contains("x-forwarded-method: get")
        );
    }

    #[tokio::test]
    async fn forward_auth_denial_relays_status_headers_and_body() {
        let (url, _) = auth_service(
            "302 Found",
            "Location: /login\r\nSet-Cookie: auth=required; Path=/\r\n",
            "login required",
        )
        .await;
        let handler = handler(url, "Cookie", "");
        let mut req = Request::get("/index.htm").body(()).unwrap();

        let response = handler.handle(&mut req, None).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes();

        assert_eq!(parts.status, 302);
        assert_eq!(parts.headers["location"], "/login");
        assert_eq!(parts.headers["set-cookie"], "auth=required; Path=/");
        assert_eq!(body, Bytes::from_static(b"login required"));
    }

    #[tokio::test]
    async fn forward_auth_head_denial_does_not_send_a_body() {
        let (url, _) =
            auth_service("401 Unauthorized", "WWW-Authenticate: Basic\r\n", "denied").await;
        let handler = handler(url, "Cookie", "");
        let mut req = Request::head("/index.htm").body(()).unwrap();

        let response = handler.handle(&mut req, None).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes();

        assert_eq!(parts.status, 401);
        assert_eq!(parts.headers["www-authenticate"], "Basic");
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn forward_auth_unavailable_service_returns_bad_gateway() {
        let handler = handler("http://127.0.0.1:0/verify".into(), "Cookie", "");
        let mut req = Request::get("/index.htm").body(()).unwrap();

        let response = handler.handle(&mut req, None).await.unwrap();

        assert_eq!(response.status(), 502);
    }
}
