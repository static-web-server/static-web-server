#![forbid(unsafe_code)]
#![deny(warnings)]
#![cfg(feature = "basic-auth")]

use std::path::PathBuf;

use static_web_server::settings::Settings;

const FIXTURE: &str = "tests/fixtures/htpasswd";

#[test]
fn cli_basic_auth_file_is_reflected_in_settings() {
    let settings = Settings::get_unparsed(
        false,
        &[
            "static-web-server",
            "--root",
            "tests/fixtures/public",
            "--basic-auth-file",
            FIXTURE,
        ],
    )
    .unwrap();

    assert_eq!(
        settings.general.basic_auth_file,
        Some(PathBuf::from(FIXTURE))
    );
}

#[test]
fn basic_auth_file_defaults_to_none() {
    let settings = Settings::get_unparsed(
        false,
        &["static-web-server", "--root", "tests/fixtures/public"],
    )
    .unwrap();

    assert!(settings.general.basic_auth_file.is_none());
}

#[test]
fn fixture_file_has_a_user_entry() {
    let content = std::fs::read_to_string(FIXTURE).unwrap();
    assert!(content.lines().any(|l| l.starts_with("jq:$2y$")));
}

mod handler {
    use std::net::SocketAddr;

    use headers::{Authorization, HeaderMapExt};
    use hyper::{Method, Request};
    use static_web_server::settings::cli::General;
    use static_web_server::testing::fixtures::*;

    use super::FIXTURE;

    async fn status(general: General, auth: Option<(&str, &str)>) -> u16 {
        let opts = fixture_settings("toml/handler.toml");
        let req_handler = fixture_req_handler(fixture_req_handler_opts(general, opts.advanced));
        let mut req = Request::new(());
        *req.method_mut() = Method::GET;
        *req.uri_mut() = "http://localhost/".parse().unwrap();
        if let Some((user, pass)) = auth {
            req.headers_mut()
                .typed_insert(Authorization::basic(user, pass));
        }
        let remote_addr = Some("127.0.0.1:1234".parse::<SocketAddr>().unwrap());
        req_handler
            .handle(&mut req, remote_addr)
            .await
            .unwrap()
            .status()
            .as_u16()
    }

    fn general(credentials: &str) -> General {
        let opts = fixture_settings("toml/handler.toml");
        General {
            basic_auth: credentials.to_owned(),
            basic_auth_file: Some(FIXTURE.into()),
            ..opts.general
        }
    }

    // The fixture file holds `jq` with the bcrypt hash of `jq`.
    #[tokio::test]
    async fn file_user_is_authenticated() {
        assert_eq!(status(general(""), None).await, 401);
        assert_eq!(status(general(""), Some(("jq", "jq"))).await, 200);
        assert_eq!(status(general(""), Some(("jq", "nope"))).await, 401);
        assert_eq!(status(general(""), Some(("eve", "jq"))).await, 401);
    }

    #[tokio::test]
    async fn command_line_user_is_added_to_file_users() {
        // bcrypt hash of `pw` at cost 4
        let hash = bcrypt::hash("pw", 4).unwrap();
        let cli = format!("other:{hash}");
        assert_eq!(status(general(&cli), Some(("other", "pw"))).await, 200);
        assert_eq!(status(general(&cli), Some(("jq", "jq"))).await, 200);
    }

    #[tokio::test]
    async fn command_line_user_overrides_file_user() {
        let hash = bcrypt::hash("pw", 4).unwrap();
        let cli = format!("jq:{hash}");
        assert_eq!(status(general(&cli), Some(("jq", "pw"))).await, 200);
        assert_eq!(status(general(&cli), Some(("jq", "jq"))).await, 401);
    }
}
