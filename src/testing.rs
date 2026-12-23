// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Development utilities for testing of SWS.
//!

/// SWS fixtures module.
#[doc(hidden)]
#[expect(clippy::unwrap_used, reason = "helpers for tests and benches")]
pub mod fixtures {
    use std::{path::PathBuf, sync::Arc};

    use crate::{
        Settings,
        handler::{RequestHandler, RequestHandlerOpts},
        settings::Advanced,
        settings::cli::General,
    };

    /// Testing Remote address
    pub const REMOTE_ADDR: &str = "127.0.0.1:1234";

    /// Load the fixture TOML settings and return it.
    pub fn fixture_settings(fixture_toml: &str) -> Settings {
        // Replace default config file and load the fixture TOML settings
        let f = PathBuf::from("tests/fixtures").join(fixture_toml);
        Settings::get_unparsed(
            false,
            &["static-web-server", "--config-file", f.to_str().unwrap()],
        )
        .unwrap()
    }

    /// Create a `RequestHandlerOpts` from the given options (fixture).
    pub fn fixture_req_handler_opts(
        general: General,
        advanced: Option<Advanced>,
    ) -> RequestHandlerOpts {
        #[cfg(not(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        )))]
        let compression = false;
        #[cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        ))]
        let compression = general.compression;
        let compression_static = general.compression_static;

        // Mirror the production startup logic (see `server::opts::init`): when
        // `use_relative_root` is enabled, keep the root as-is so the
        // OS resolves it at request time; otherwise canonicalize once
        // so the containment check can rely on a canonical base.
        let root_dir = if general.use_relative_root {
            general.root.clone()
        } else {
            general.root.canonicalize().unwrap_or(general.root)
        };

        let opts = RequestHandlerOpts {
            root_dir,
            compression,
            compression_static,
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression_level: general.compression_level,
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression_max_size: general.compression_max_size,
            #[cfg(any(
                feature = "compression",
                feature = "compression-gzip",
                feature = "compression-brotli",
                feature = "compression-zstd",
                feature = "compression-deflate"
            ))]
            compression_limiter: crate::compression::CompressionLimiter::new(
                general.compression_max_concurrent,
            ),
            #[cfg(feature = "directory-listing")]
            dir_listing: general.directory_listing,
            #[cfg(feature = "directory-listing")]
            dir_listing_order: general.directory_listing_order,
            #[cfg(feature = "directory-listing")]
            dir_listing_format: general.directory_listing_format,
            #[cfg(feature = "directory-listing-download")]
            dir_listing_download: general.directory_listing_download,
            // TODO: add support or `cors` when required
            cors: None,
            security_headers: general.security_headers,
            #[cfg(feature = "tls")]
            hsts: general.security_headers && general.tls,
            #[cfg(not(feature = "tls"))]
            hsts: false,
            cache_control_headers: general.cache_control_headers,
            etag: general.etag,
            page404: general.page404,
            page50x: general.page50x,
            // Filled in by `fallback_page::init` below, as at startup
            #[cfg(feature = "fallback-page")]
            page_fallback: vec![],
            #[cfg(feature = "fallback-page")]
            page_fallback_uri_path: None,
            #[cfg(feature = "basic-auth")]
            basic_auth: general.basic_auth,
            access_log_format: (!general.access_log_format.is_empty()).then(|| {
                crate::logger::AccessLogFormat::parse(&general.access_log_format).unwrap()
            }),
            log_remote_address: general.log_remote_address,
            log_x_real_ip: general.log_x_real_ip,
            log_forwarded_for: general.log_forwarded_for,
            trusted_proxies: general.trusted_proxies,
            log_trace_context: general.log_trace_context,
            redirect_trailing_slash: general.redirect_trailing_slash,
            include_hidden: general.include_hidden,
            follow_symlinks: general.follow_symlinks,
            use_relative_root: general.use_relative_root,
            accept_markdown: general.accept_markdown,
            image_negotiation: general.image_negotiation,
            text_charset: general.text_charset,
            index_files: general
                .index_files
                .split(',')
                .map(|s| s.trim().to_owned())
                .collect(),
            health: general.health,
            shutting_down: Default::default(),
            #[cfg(feature = "metrics")]
            metrics_enabled: general.metrics,
            maintenance_mode: general.maintenance_mode,
            maintenance_mode_status: general.maintenance_mode_status,
            maintenance_mode_file: general.maintenance_mode_file,
            #[cfg(feature = "mem-cache")]
            memory_cache: None,
            advanced_opts: advanced,
        };

        #[cfg(feature = "fallback-page")]
        let opts = {
            let mut opts = opts;
            #[expect(clippy::expect_used, reason = "helper for tests and benches")]
            crate::fallback_page::init(&general.page_fallback, &mut opts)
                .expect("fallback page of the fixture must be inside its root");
            opts
        };

        opts
    }

    /// Create a `RequestHandler` from a custom TOML config file (fixture).
    pub fn fixture_req_handler(req_handler_opts: RequestHandlerOpts) -> RequestHandler {
        RequestHandler {
            opts: Arc::from(req_handler_opts),
        }
    }
}
