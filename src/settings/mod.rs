// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Module that provides all settings of SWS.
//!

use clap::Parser;
use globset::GlobMatcher;
use headers::HeaderMap;
use hyper::StatusCode;
use std::path::{Path, PathBuf};

use crate::url_rules::{self, RuleHost, UrlRule};
use crate::{Context, Result, helpers, logger};

pub mod cli;
#[doc(hidden)]
pub mod cli_output;
pub mod file;
pub mod trusted_proxy;

pub use cli::Commands;

use cli::General;

use self::file::MemoryCache;

pub(crate) use self::file::HeadersScope;
use self::file::Settings as FileSettings;

#[cfg(any(
    feature = "compression",
    feature = "compression-gzip",
    feature = "compression-brotli",
    feature = "compression-zstd",
    feature = "compression-deflate"
))]
pub use file::CompressionLevel;

/// The `headers` file options.
pub struct Headers {
    /// Matcher of the source glob, which takes the path spelling of URL rule sources.
    pub source: GlobMatcher,
    /// Optional list of response status codes the headers apply to.
    /// If `None`, the headers apply to any response status.
    pub status: Option<Vec<StatusCode>>,
    /// Which responses the headers apply to.
    pub scope: HeadersScope,
    /// Map of custom HTTP headers
    pub headers: HeaderMap,
}

/// A compiled `[[advanced.rewrites]]` rule.
pub struct Rewrites {
    /// Host, source, and destination of the rewrite.
    pub rule: UrlRule,
}

impl AsRef<UrlRule> for Rewrites {
    fn as_ref(&self) -> &UrlRule {
        &self.rule
    }
}

/// A compiled `[[advanced.redirects]]` rule.
pub struct Redirects {
    /// Host, source, and destination of the redirect.
    pub rule: UrlRule,
    /// Redirection type either 301 (Moved Permanently) or 302 (Found)
    pub kind: StatusCode,
}

impl AsRef<UrlRule> for Redirects {
    fn as_ref(&self) -> &UrlRule {
        &self.rule
    }
}

/// A compiled `[[advanced.virtual-hosts]]` entry.
pub struct VirtualHosts {
    /// Host the request must be addressed to, matched as the `host` of URL rules is.
    pub host: RuleHost,
    /// The `host` value as configured, which names the virtual host in logs and metrics.
    pub name: String,
    /// The root directory for this virtual host
    pub root: PathBuf,
}

/// The `advanced` file options.
#[derive(Default)]
pub struct Advanced {
    /// Headers list.
    pub headers: Option<Vec<Headers>>,
    /// Rewrites list.
    pub rewrites: Option<Vec<Rewrites>>,
    /// Redirects list.
    pub redirects: Option<Vec<Redirects>>,
    /// Name-based virtual hosting
    pub virtual_hosts: Option<Vec<VirtualHosts>>,
    /// In-memory cache configuration.
    pub memory_cache: Option<MemoryCache>,
}

/// The full server CLI and File options.
pub struct Settings {
    /// General server options
    pub general: General,
    /// Advanced server options
    pub advanced: Option<Advanced>,
}

impl Settings {
    /// Reads CLI/Env and config file options returning the server settings.
    /// It also takes care to initialize the logging system with its level
    /// once the `general` settings are determined.
    pub fn get(log_init: bool) -> Result<Settings> {
        Self::parse_from(log_init, None)
    }

    /// Reads CLI/Env and config file options returning the server settings
    /// without parsing arguments useful for testing.
    pub fn get_unparsed(log_init: bool, args: &[&str]) -> Result<Settings> {
        Self::parse_from(log_init, Some(args))
    }

    fn parse_from(log_init: bool, args: Option<&[&str]>) -> Result<Settings> {
        let opts = match args {
            Some(v) => General::parse_from(v),
            None => General::parse(),
        };

        // Define the general CLI/file options
        let version = opts.version;
        let mut host = opts.host;
        let mut ipv6_only = opts.ipv6_only;
        let mut port = opts.port;
        let mut root = opts.root;
        let mut open = opts.open;
        let mut open_path = opts.open_path;
        let mut log_level = opts.log_level;
        let mut log_with_ansi = opts.log_with_ansi;
        let mut log_format = opts.log_format;
        let mut log_file = opts.log_file.clone();
        let mut config_file = opts.config_file.clone();
        let mut cache_control_headers = opts.cache_control_headers;
        let mut etag = opts.etag;

        #[cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        ))]
        let mut compression = opts.compression;
        #[cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        ))]
        let mut compression_level = opts.compression_level;
        #[cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        ))]
        let mut compression_max_size = opts.compression_max_size;
        #[cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        ))]
        let mut compression_max_concurrent = opts.compression_max_concurrent;

        let mut compression_static = opts.compression_static;

        let mut page404 = opts.page404;
        let mut page50x = opts.page50x;

        #[cfg(feature = "tls")]
        let mut tls = opts.tls;
        #[cfg(feature = "tls")]
        let mut tls_cert = opts.tls_cert;
        #[cfg(feature = "tls")]
        let mut tls_key = opts.tls_key;
        #[cfg(feature = "tls")]
        let mut https_redirect = opts.https_redirect;
        #[cfg(feature = "tls")]
        let mut https_redirect_host = opts.https_redirect_host;
        #[cfg(feature = "tls")]
        let mut https_redirect_from_port = opts.https_redirect_from_port;
        #[cfg(feature = "tls")]
        let mut https_redirect_from_hosts = opts.https_redirect_from_hosts;
        #[cfg(feature = "http2")]
        let mut http2 = opts.http2;

        let mut security_headers = opts.security_headers;
        let mut cors_allow_origins = opts.cors_allow_origins;
        let mut cors_allow_headers = opts.cors_allow_headers;
        let mut cors_expose_headers = opts.cors_expose_headers;

        #[cfg(feature = "directory-listing")]
        let mut directory_listing = opts.directory_listing;
        #[cfg(feature = "directory-listing")]
        let mut directory_listing_order = opts.directory_listing_order;
        #[cfg(feature = "directory-listing")]
        let mut directory_listing_format = opts.directory_listing_format;

        #[cfg(feature = "directory-listing-download")]
        let mut directory_listing_download = opts.directory_listing_download;

        #[cfg(feature = "basic-auth")]
        let mut basic_auth = opts.basic_auth;

        let mut fd = opts.fd;
        #[cfg(unix)]
        let mut unix_socket = opts.unix_socket.clone();
        #[cfg(unix)]
        let mut unix_socket_mode = opts.unix_socket_mode;
        #[cfg(unix)]
        let mut unix_socket_force = opts.unix_socket_force;
        let mut threads_multiplier = opts.threads_multiplier;
        let mut max_blocking_threads = opts.max_blocking_threads;
        let mut grace_period = opts.grace_period;
        let mut idle_timeout = opts.idle_timeout;
        let mut max_header_size = opts.max_header_size;
        let mut max_connections = opts.max_connections;

        #[cfg(feature = "fallback-page")]
        let mut page_fallback = opts.page_fallback;

        let mut access_log_format = opts.access_log_format;
        let mut log_remote_address = opts.log_remote_address;
        let mut log_x_real_ip = opts.log_x_real_ip;
        let mut log_forwarded_for = opts.log_forwarded_for;
        let mut trusted_proxies = opts.trusted_proxies;
        let mut log_trace_context = opts.log_trace_context;
        let mut redirect_trailing_slash = opts.redirect_trailing_slash;
        let mut include_hidden = opts.include_hidden;
        let mut follow_symlinks = opts.follow_symlinks;
        let mut use_relative_root = opts.use_relative_root;
        let mut accept_markdown = opts.accept_markdown;
        let mut image_negotiation = opts.image_negotiation;
        let mut text_charset = opts.text_charset;
        let mut index_files = opts.index_files;
        let mut health = opts.health;

        #[cfg(feature = "metrics")]
        let mut metrics = opts.metrics;

        let mut maintenance_mode = opts.maintenance_mode;
        let mut maintenance_mode_status = opts.maintenance_mode_status;
        let mut maintenance_mode_file = opts.maintenance_mode_file;

        // Windows-only options
        #[cfg(windows)]
        let mut windows_service = opts.windows_service;

        // Define the advanced file options
        let mut settings_advanced: Option<Advanced> = None;

        let to_use_config_file = match Path::new("./config.toml").is_file() {
            true => {
                eprintln!(
                    "Deprecated: 'config.toml' found, rename it to 'sws.toml' to prepare for future releases"
                );
                PathBuf::from("./config.toml")
            }
            false => opts.config_file.clone(),
        };

        if let Some((settings, config_file_resolved)) = read_file_settings(&to_use_config_file)? {
            config_file = config_file_resolved;

            // File-based "general" options
            let has_general_settings = settings.general.is_some();
            if let Some(general) = settings.general {
                if let Some(v) = general.host {
                    host = v
                }
                if let Some(v) = general.ipv6_only {
                    ipv6_only = v
                }
                if let Some(v) = general.port {
                    port = v
                }
                if let Some(v) = general.root {
                    root = v
                }
                if let Some(value) = general.open {
                    open = value;
                }
                if let Some(value) = general.open_path {
                    open_path = Some(value);
                }
                if let Some(ref v) = general.log_level {
                    log_level = v.name().to_lowercase();
                }
                if let Some(v) = general.log_with_ansi {
                    log_with_ansi = v;
                }
                if let Some(v) = general.log_format {
                    log_format = v;
                }
                if let Some(v) = general.log_file {
                    log_file = Some(v);
                }
                if let Some(v) = general.cache_control_headers {
                    cache_control_headers = v
                }
                if let Some(v) = general.etag {
                    etag = v
                }
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd",
                    feature = "compression-deflate"
                ))]
                if let Some(v) = general.compression {
                    compression = v
                }
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd",
                    feature = "compression-deflate"
                ))]
                if let Some(v) = general.compression_level {
                    compression_level = v
                }
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd",
                    feature = "compression-deflate"
                ))]
                if let Some(v) = general.compression_max_size {
                    compression_max_size = v
                }
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd",
                    feature = "compression-deflate"
                ))]
                if let Some(v) = general.compression_max_concurrent {
                    compression_max_concurrent = v
                }
                if let Some(v) = general.compression_static {
                    compression_static = v
                }
                if let Some(v) = general.page404 {
                    page404 = v
                }
                if let Some(v) = general.page50x {
                    page50x = v
                }
                #[cfg(feature = "tls")]
                if let Some(v) = general.tls {
                    tls = v
                }
                #[cfg(feature = "tls")]
                if let Some(v) = general.tls_cert {
                    tls_cert = Some(v)
                }
                #[cfg(feature = "tls")]
                if let Some(v) = general.tls_key {
                    tls_key = Some(v)
                }
                #[cfg(feature = "http2")]
                if let Some(v) = general.http2 {
                    http2 = v
                }
                #[cfg(feature = "tls")]
                if let Some(v) = general.https_redirect {
                    https_redirect = v
                }
                #[cfg(feature = "tls")]
                if let Some(v) = general.https_redirect_host {
                    https_redirect_host = v
                }
                #[cfg(feature = "tls")]
                if let Some(v) = general.https_redirect_from_port {
                    https_redirect_from_port = v
                }
                #[cfg(feature = "tls")]
                if let Some(v) = general.https_redirect_from_hosts {
                    https_redirect_from_hosts = v
                }
                if let Some(v) = general.security_headers {
                    security_headers = v
                }
                if let Some(ref v) = general.cors_allow_origins {
                    v.clone_into(&mut cors_allow_origins)
                }
                if let Some(ref v) = general.cors_allow_headers {
                    v.clone_into(&mut cors_allow_headers)
                }
                if let Some(ref v) = general.cors_expose_headers {
                    v.clone_into(&mut cors_expose_headers)
                }
                #[cfg(feature = "directory-listing")]
                if let Some(v) = general.directory_listing {
                    directory_listing = v
                }
                #[cfg(feature = "directory-listing")]
                if let Some(v) = general.directory_listing_order {
                    directory_listing_order = v
                }
                #[cfg(feature = "directory-listing")]
                if let Some(v) = general.directory_listing_format {
                    directory_listing_format = v
                }
                #[cfg(feature = "directory-listing-download")]
                if let Some(v) = general.directory_listing_download {
                    directory_listing_download = v
                }
                #[cfg(feature = "basic-auth")]
                if let Some(ref v) = general.basic_auth {
                    v.clone_into(&mut basic_auth)
                }
                if let Some(v) = general.fd {
                    fd = Some(v)
                }
                #[cfg(unix)]
                if let Some(v) = general.unix_socket {
                    unix_socket = Some(v)
                }
                #[cfg(unix)]
                if let Some(v) = general.unix_socket_mode {
                    unix_socket_mode = Some(v)
                }
                #[cfg(unix)]
                if let Some(v) = general.unix_socket_force {
                    unix_socket_force = v
                }
                if let Some(v) = general.threads_multiplier {
                    threads_multiplier = v
                }
                if let Some(v) = general.max_blocking_threads {
                    max_blocking_threads = v
                }
                if let Some(v) = general.grace_period {
                    grace_period = v
                }
                if let Some(v) = general.idle_timeout {
                    idle_timeout = v
                }
                if let Some(v) = general.max_header_size {
                    max_header_size = v
                }
                if let Some(v) = general.max_connections {
                    max_connections = v
                }
                #[cfg(feature = "fallback-page")]
                if let Some(v) = general.page_fallback {
                    page_fallback = v
                }
                if let Some(ref v) = general.access_log_format {
                    v.clone_into(&mut access_log_format)
                }
                if let Some(v) = general.log_remote_address {
                    log_remote_address = v
                }
                if let Some(v) = general.log_x_real_ip {
                    log_x_real_ip = v
                }
                if let Some(v) = general.log_forwarded_for {
                    log_forwarded_for = v
                }
                if let Some(v) = general.trusted_proxies {
                    trusted_proxies = v
                }
                if let Some(v) = general.log_trace_context {
                    log_trace_context = v
                }
                if let Some(v) = general.redirect_trailing_slash {
                    redirect_trailing_slash = v
                }
                if let Some(v) = general.include_hidden {
                    include_hidden = v
                }
                if let Some(v) = general.follow_symlinks {
                    follow_symlinks = v
                }
                if let Some(v) = general.use_relative_root {
                    use_relative_root = v
                }
                if let Some(v) = general.health {
                    health = v
                }
                if let Some(v) = general.accept_markdown {
                    accept_markdown = v
                }
                if let Some(v) = general.image_negotiation {
                    image_negotiation = v
                }
                if let Some(v) = general.text_charset {
                    text_charset = v
                }
                #[cfg(feature = "metrics")]
                if let Some(v) = general.metrics {
                    metrics = v
                }
                if let Some(v) = general.index_files {
                    index_files = v
                }
                if let Some(v) = general.maintenance_mode {
                    maintenance_mode = v
                }
                if let Some(v) = general.maintenance_mode_status {
                    maintenance_mode_status =
                        StatusCode::from_u16(v).with_context(|| "invalid HTTP status code")?
                }
                if let Some(v) = general.maintenance_mode_file {
                    maintenance_mode_file = v
                }

                // Windows-only options
                #[cfg(windows)]
                if let Some(v) = general.windows_service {
                    windows_service = v
                }
            }

            // Logging system initialization in config file context
            if log_init {
                logger::init(
                    log_level.as_str(),
                    &log_format,
                    log_with_ansi,
                    log_file.as_deref(),
                )?;
            }

            tracing::debug!("config file read successfully");
            tracing::debug!("config file path provided: {}", opts.config_file.display());
            tracing::debug!("config file path resolved: {}", config_file.display());

            if !has_general_settings {
                tracing::warn!(
                    "config file empty or no `general` settings found, using default values"
                );
            }

            // File-based "advanced" options
            if let Some(advanced) = settings.advanced {
                // 1. Custom HTTP headers assignment
                let headers_entries = match advanced.headers {
                    Some(headers_entries) => {
                        let mut headers_vec: Vec<Headers> = Vec::new();

                        // Compile a glob pattern for each header sources entry
                        for headers_entry in headers_entries.iter() {
                            let source = url_rules::to_matcher(&headers_entry.source)?;

                            let status = headers_entry
                                .status
                                .as_deref()
                                .map(|codes| parse_header_status(codes, &headers_entry.source))
                                .transpose()?;

                            headers_vec.push(Headers {
                                source,
                                status,
                                scope: headers_entry.scope,
                                headers: headers_entry.headers.to_owned(),
                            });
                        }
                        Some(headers_vec)
                    }
                    _ => None,
                };

                // 2. Rewrites assignment
                let rewrites_entries = advanced
                    .rewrites
                    .map(|entries| entries.iter().map(compile_rewrite).collect())
                    .transpose()?;

                // 3. Redirects assignment
                let redirects_entries = advanced
                    .redirects
                    .map(|entries| entries.iter().map(compile_redirect).collect())
                    .transpose()?;

                // 4. Virtual hosts assignment
                let vhosts_entries = advanced
                    .virtual_hosts
                    .map(|entries| {
                        entries
                            .iter()
                            .filter_map(|entry| {
                                compile_virtual_host(entry, use_relative_root).transpose()
                            })
                            .collect()
                    })
                    .transpose()?;

                settings_advanced = Some(Advanced {
                    headers: headers_entries,
                    rewrites: rewrites_entries,
                    redirects: redirects_entries,
                    virtual_hosts: vhosts_entries,
                    memory_cache: advanced.memory_cache,
                });
            }
        } else if log_init {
            // Logging system initialization on demand
            logger::init(
                log_level.as_str(),
                &log_format,
                log_with_ansi,
                log_file.as_deref(),
            )?;
        }

        // Runtime validation: --open cannot be used with --unix-socket
        #[cfg(unix)]
        if open && unix_socket.is_some() {
            bail!("--open cannot be used with --unix-socket");
        }

        // Runtime validation: --ipv6-only needs a host bound by SWS that can be ipv6
        if ipv6_only {
            if fd.is_some() {
                bail!("--ipv6-only cannot be used with --fd");
            }
            #[cfg(unix)]
            if unix_socket.is_some() {
                bail!("--ipv6-only cannot be used with --unix-socket");
            }
            if let Ok(ip) = host.parse::<std::net::IpAddr>()
                && ip.to_canonical().is_ipv4()
            {
                bail!("--ipv6-only cannot be used with the ipv4 host {host}");
            }
        }

        // Runtime validation: --open-path only applies when --open is enabled
        if open_path.is_some() && !open {
            bail!("--open-path requires --open");
        }

        // Runtime validation: --open cannot be used with --windows-service
        #[cfg(windows)]
        if open && windows_service {
            bail!("--open cannot be used with --windows-service");
        }

        // Runtime validation: HTTP/2 requires TLS
        #[cfg(all(feature = "http2", feature = "tls"))]
        if http2 && !tls {
            bail!("HTTP/2 requires TLS; enable --tls along with --tls-cert and --tls-key");
        }

        // Runtime validation: a zero limit would reject every request
        if max_header_size == 0 {
            bail!("--max-header-size must be greater than 0");
        }

        // Runtime validation: a zero limit would leave no thread for blocking tasks
        if max_blocking_threads == 0 {
            bail!("--max-blocking-threads must be greater than 0");
        }

        // Runtime validation: the connection limit is a Tokio semaphore, which has a maximum
        if max_connections > tokio::sync::Semaphore::MAX_PERMITS {
            bail!(
                "--max-connections must be at most {}",
                tokio::sync::Semaphore::MAX_PERMITS
            );
        }

        // Runtime validation: the compression concurrency limit is a Tokio semaphore
        #[cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        ))]
        if compression_max_concurrent > tokio::sync::Semaphore::MAX_PERMITS {
            bail!(
                "--compression-max-concurrent must be at most {}",
                tokio::sync::Semaphore::MAX_PERMITS
            );
        }

        // Runtime validation: ANSI log output requires pretty format
        if log_with_ansi && log_format != logger::LogFormat::Pretty {
            bail!("--log-with-ansi requires --log-format=pretty");
        }

        // Runtime validation: trace context fields are only added to JSON log lines
        if log_trace_context && log_format != logger::LogFormat::Json {
            bail!("--log-trace-context requires --log-format=json");
        }

        // Runtime validation: HTTPS redirect requires TLS
        #[cfg(feature = "tls")]
        if https_redirect && !tls {
            bail!("--https-redirect requires TLS to be enabled (--tls)");
        }

        Ok(Settings {
            general: General {
                version,
                host,
                ipv6_only,
                port,
                root,
                open,
                open_path,
                log_level,
                log_with_ansi,
                log_format,
                log_file,
                config_file,
                cache_control_headers,
                etag,
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd",
                    feature = "compression-deflate"
                ))]
                compression,
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd",
                    feature = "compression-deflate"
                ))]
                compression_level,
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd",
                    feature = "compression-deflate"
                ))]
                compression_max_size,
                #[cfg(any(
                    feature = "compression",
                    feature = "compression-gzip",
                    feature = "compression-brotli",
                    feature = "compression-zstd",
                    feature = "compression-deflate"
                ))]
                compression_max_concurrent,
                compression_static,
                page404,
                page50x,
                #[cfg(feature = "http2")]
                http2,
                #[cfg(feature = "tls")]
                tls,
                #[cfg(feature = "tls")]
                tls_cert,
                #[cfg(feature = "tls")]
                tls_key,
                #[cfg(feature = "tls")]
                https_redirect,
                #[cfg(feature = "tls")]
                https_redirect_host,
                #[cfg(feature = "tls")]
                https_redirect_from_port,
                #[cfg(feature = "tls")]
                https_redirect_from_hosts,
                security_headers,
                cors_allow_origins,
                cors_allow_headers,
                cors_expose_headers,
                #[cfg(feature = "directory-listing")]
                directory_listing,
                #[cfg(feature = "directory-listing")]
                directory_listing_order,
                #[cfg(feature = "directory-listing")]
                directory_listing_format,
                #[cfg(feature = "directory-listing-download")]
                directory_listing_download,
                #[cfg(feature = "basic-auth")]
                basic_auth,
                fd,
                #[cfg(unix)]
                unix_socket,
                #[cfg(unix)]
                unix_socket_mode,
                #[cfg(unix)]
                unix_socket_force,
                threads_multiplier,
                max_blocking_threads,
                grace_period,
                idle_timeout,
                max_header_size,
                max_connections,
                #[cfg(feature = "fallback-page")]
                page_fallback,
                access_log_format,
                log_remote_address,
                log_x_real_ip,
                log_forwarded_for,
                trusted_proxies,
                log_trace_context,
                redirect_trailing_slash,
                include_hidden,
                follow_symlinks,
                use_relative_root,
                accept_markdown,
                image_negotiation,
                text_charset,
                index_files,
                health,
                #[cfg(feature = "metrics")]
                metrics,
                maintenance_mode,
                maintenance_mode_status,
                maintenance_mode_file,

                // Windows-only options and commands
                #[cfg(windows)]
                windows_service,
                commands: opts.commands,
            },
            advanced: settings_advanced,
        })
    }
}

fn read_file_settings(config_file: &Path) -> Result<Option<(FileSettings, PathBuf)>> {
    if config_file.is_file() {
        let file_path_resolved = config_file
            .canonicalize()
            .with_context(|| "unable to resolve toml config file path")?;

        let settings = FileSettings::read(&file_path_resolved).with_context(
            || "unable to read toml config file because has invalid format or unsupported options",
        )?;

        return Ok(Some((settings, file_path_resolved)));
    }
    Ok(None)
}

/// Parses the optional `status` list of a custom headers entry.
fn parse_header_status(codes: &[u16], source: &str) -> Result<Vec<StatusCode>> {
    if codes.is_empty() {
        bail!("empty status list for header source: {source}");
    }
    codes
        .iter()
        .map(|code| {
            StatusCode::from_u16(*code)
                .with_context(|| format!("invalid status code {code} for header source: {source}"))
        })
        .collect()
}

/// Compiles a `[[advanced.rewrites]]` entry.
fn compile_rewrite(entry: &file::Rewrites) -> Result<Rewrites> {
    if entry.redirect.is_some() {
        bail!(
            "the `redirect` option of rewrite source {} was removed, move the rule to \
             `[[advanced.redirects]]` and set `kind` instead",
            entry.source
        );
    }
    // `Uri` parsing drops a fragment silently, and an internal rewrite has no use for one
    if entry.destination.contains('#') {
        bail!(
            "rewrite destination {} for source {} must not contain a fragment (`#`)",
            entry.destination,
            entry.source
        );
    }
    let rule = UrlRule::new(entry.host.as_deref(), &entry.source, &entry.destination)
        .with_context(|| format!("invalid rewrite for source: {}", entry.source))?;
    if !is_rewrite_target(&rule) {
        bail!(
            "rewrite destination {} for source {} must be a path starting with `/` or an \
             absolute URI",
            entry.destination,
            entry.source
        );
    }
    Ok(Rewrites { rule })
}

/// Returns whether the destination of a rewrite rule, with every placeholder filled,
/// parses as an origin-form path or an absolute URI.
///
/// `$0` is filled with a path, as it is the request path the source matched, and any
/// other placeholder with a segment, as its capture may be empty.
fn is_rewrite_target(rule: &UrlRule) -> bool {
    let mut fill = vec!["a"; rule.replacer.patterns_len()];
    if let Some(whole_match) = fill.first_mut() {
        *whole_match = "/a";
    }
    let Ok(dest) = rule.replacer.try_replace_all(&rule.destination, &fill) else {
        return false;
    };
    match dest.parse::<hyper::Uri>() {
        Ok(uri) if uri.scheme().is_some() => uri.authority().is_some(),
        Ok(_) => dest.starts_with('/'),
        Err(_) => false,
    }
}

/// Compiles a `[[advanced.virtual-hosts]]` entry, `None` when it has no root.
fn compile_virtual_host(
    entry: &file::VirtualHosts,
    use_relative_root: bool,
) -> Result<Option<VirtualHosts>> {
    let host = RuleHost::parse(&entry.host)
        .with_context(|| format!("invalid virtual host {:?}", entry.host))?;
    let Some(root) = &entry.root else {
        return Ok(None);
    };
    let root_dir = helpers::get_valid_dirpath(root)
        .with_context(|| "root directory for virtual host was not found or inaccessible")?;
    // Canonicalize once so the per-request containment check can skip a
    // `canonicalize` syscall (see `static_files::security`), unless
    // `use_relative_root` is enabled.
    let root_dir = if use_relative_root {
        root_dir
    } else {
        root_dir.canonicalize().unwrap_or(root_dir)
    };
    tracing::debug!(
        "added virtual host: {} -> {}",
        entry.host,
        root_dir.display()
    );
    Ok(Some(VirtualHosts {
        host,
        name: entry.host.clone(),
        root: root_dir,
    }))
}

/// Compiles a `[[advanced.redirects]]` entry.
fn compile_redirect(entry: &file::Redirects) -> Result<Redirects> {
    let rule = UrlRule::new(entry.host.as_deref(), &entry.source, &entry.destination)
        .with_context(|| format!("invalid redirect for source: {}", entry.source))?;
    let code = entry.kind.to_owned() as u16;
    let kind = StatusCode::from_u16(code)
        .with_context(|| format!("invalid redirect status code: {code}"))?;
    Ok(Redirects { rule, kind })
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[cfg(unix)]
    #[test]
    fn open_rejects_unix_socket() {
        let error = Settings::get_unparsed(
            false,
            &[
                "static-web-server",
                "--open",
                "--unix-socket",
                "/tmp/sws-open-test.sock",
            ],
        )
        .err()
        .expect("open with a Unix socket should be rejected");

        assert_eq!(
            error.to_string(),
            "--open cannot be used with --unix-socket"
        );
    }

    /// The error of settings parsed from `args`, which must be rejected.
    fn settings_error(args: &[&str]) -> String {
        Settings::get_unparsed(false, args)
            .err()
            .expect("settings should be rejected")
            .to_string()
    }

    #[test]
    fn ipv6_only_rejects_fd() {
        let error = settings_error(&["static-web-server", "--ipv6-only", "--fd", "0"]);
        assert_eq!(error, "--ipv6-only cannot be used with --fd");
    }

    #[cfg(unix)]
    #[test]
    fn ipv6_only_rejects_unix_socket() {
        let error = settings_error(&[
            "static-web-server",
            "--ipv6-only",
            "--unix-socket",
            "/tmp/sws-ipv6-only-test.sock",
        ]);
        assert_eq!(error, "--ipv6-only cannot be used with --unix-socket");
    }

    #[test]
    fn ipv6_only_rejects_ipv4_host() {
        let error = settings_error(&["static-web-server", "--ipv6-only", "--host", "0.0.0.0"]);
        assert_eq!(
            error,
            "--ipv6-only cannot be used with the ipv4 host 0.0.0.0"
        );
    }

    #[test]
    fn ipv6_only_rejects_ipv4_mapped_host() {
        let error = settings_error(&[
            "static-web-server",
            "--ipv6-only",
            "--host",
            "::ffff:0.0.0.0",
        ]);
        assert_eq!(
            error,
            "--ipv6-only cannot be used with the ipv4 host ::ffff:0.0.0.0"
        );
    }

    #[test]
    fn ipv6_only_allows_specific_ipv6_host() {
        let settings = Settings::get_unparsed(
            false,
            &["static-web-server", "--ipv6-only", "--host", "::1"],
        )
        .unwrap();
        assert!(settings.general.ipv6_only);
    }

    #[test]
    fn open_path_requires_open() {
        let error = Settings::get_unparsed(false, &["static-web-server", "--open-path", "/docs"])
            .err()
            .expect("open path without open should be rejected");

        assert_eq!(error.to_string(), "--open-path requires --open");
    }

    #[test]
    fn max_header_size_rejects_zero() {
        let error = Settings::get_unparsed(false, &["static-web-server", "--max-header-size", "0"])
            .err()
            .expect("zero max header size should be rejected");

        assert_eq!(
            error.to_string(),
            "--max-header-size must be greater than 0"
        );
    }

    #[test]
    fn max_blocking_threads_rejects_zero() {
        let error = settings_error(&["static-web-server", "--max-blocking-threads", "0"]);

        assert_eq!(error, "--max-blocking-threads must be greater than 0");
    }

    #[test]
    fn max_connections_rejects_values_above_semaphore_max() {
        let max = tokio::sync::Semaphore::MAX_PERMITS;
        let above = (max + 1).to_string();
        let error =
            Settings::get_unparsed(false, &["static-web-server", "--max-connections", &above])
                .err()
                .expect("max connections above the semaphore maximum should be rejected");

        assert_eq!(
            error.to_string(),
            format!("--max-connections must be at most {max}")
        );

        let max = max.to_string();
        Settings::get_unparsed(false, &["static-web-server", "--max-connections", &max])
            .expect("max connections at the semaphore maximum should be accepted");
    }

    #[cfg(any(
        feature = "compression",
        feature = "compression-gzip",
        feature = "compression-brotli",
        feature = "compression-zstd",
        feature = "compression-deflate"
    ))]
    #[test]
    fn compression_max_concurrent_rejects_values_above_semaphore_max() {
        let max = tokio::sync::Semaphore::MAX_PERMITS;
        let above = (max + 1).to_string();
        let error = Settings::get_unparsed(
            false,
            &["static-web-server", "--compression-max-concurrent", &above],
        )
        .err()
        .expect("compression max concurrent above the semaphore maximum should be rejected");

        assert_eq!(
            error.to_string(),
            format!("--compression-max-concurrent must be at most {max}")
        );

        let max = max.to_string();
        Settings::get_unparsed(
            false,
            &["static-web-server", "--compression-max-concurrent", &max],
        )
        .expect("compression max concurrent at the semaphore maximum should be accepted");
    }

    #[cfg(windows)]
    #[test]
    fn open_rejects_windows_service() {
        let error =
            Settings::get_unparsed(false, &["static-web-server", "--open", "--windows-service"])
                .err()
                .expect("open in Windows Service mode should be rejected");

        assert_eq!(
            error.to_string(),
            "--open cannot be used with --windows-service"
        );
    }
}
