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
