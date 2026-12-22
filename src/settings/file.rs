// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! The server configuration file options (manifest)

use crate::settings::trusted_proxy::TrustedProxy;
use headers::HeaderMap;
use serde::Deserialize;
use serde_repr::{Deserialize_repr, Serialize_repr};
use std::path::Path;
use std::{collections::BTreeSet, path::PathBuf};

use crate::logger::LogFormat;
use crate::{Context, Result, helpers};

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
/// Log level variants.
pub enum LogLevel {
    /// Error log level.
    Error,
    /// Warn log level.
    Warn,
    /// Info log level.
    Info,
    /// Debug log level.
    Debug,
    /// Trace log level.
    Trace,
}

impl LogLevel {
    /// Get log level name.
    pub fn name(&self) -> &'static str {
        match self {
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
            LogLevel::Trace => "trace",
        }
    }
}

/// Directory listing output format for file entries.
#[cfg(feature = "directory-listing")]
#[cfg_attr(docsrs, doc(cfg(feature = "directory-listing")))]
#[derive(Debug, PartialEq, Serialize, Deserialize, Clone, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum DirListFmt {
    /// HTML format to display (default).
    Html,
    /// JSON format to display.
    Json,
    /// Automatically choose the format via the request `Accept` header.
    /// HTML is used by default when no supported media type is present.
    Auto,
}

/// Download format for directory
#[cfg(feature = "directory-listing-download")]
#[cfg_attr(docsrs, doc(cfg(feature = "directory-listing-download")))]
#[derive(Debug, Serialize, Deserialize, Clone, clap::ValueEnum, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum DirDownloadFmt {
    /// Gunzip-compressed tarball (.tar.gz)
    Targz,
}

#[cfg(feature = "directory-listing-download")]
impl std::fmt::Display for DirDownloadFmt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

#[cfg(any(
    feature = "compression",
    feature = "compression-gzip",
    feature = "compression-brotli",
    feature = "compression-zstd",
    feature = "compression-deflate"
))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(
        feature = "compression",
        feature = "compression-gzip",
        feature = "compression-brotli",
        feature = "compression-zstd",
        feature = "compression-deflate"
    )))
)]
#[derive(clap::ValueEnum, Debug, Serialize, Deserialize, Copy, Clone)]
#[serde(rename_all = "kebab-case")]
/// Compression level settings.
pub enum CompressionLevel {
    /// Fastest execution at the expense of larger file sizes.
    Fastest,
    /// Smallest file size but potentially slow.
    Best,
    /// Algorithm-specific default compression level setting.
    Default,
}

#[cfg(any(
    feature = "compression",
    feature = "compression-gzip",
    feature = "compression-brotli",
    feature = "compression-zstd",
    feature = "compression-deflate"
))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(
        feature = "compression",
        feature = "compression-gzip",
        feature = "compression-brotli",
        feature = "compression-zstd",
        feature = "compression-deflate"
    )))
)]
impl CompressionLevel {
    /// Converts to a library-specific compression level specification, using
    /// given numeric level as default.
    pub(crate) fn into_algorithm_level(self, default: i32) -> async_compression::Level {
        match self {
            Self::Fastest => async_compression::Level::Fastest,
            Self::Best => async_compression::Level::Best,
            Self::Default => async_compression::Level::Precise(default),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
/// Represents which responses a custom headers entry applies to.
pub enum HeadersScope {
    /// Responses of the static file handler only (default).
    #[default]
    Files,
    /// Every response, including redirects, `/livez` and `/readyz`, metrics,
    /// rejected CORS requests, Basic auth challenges, maintenance mode and the method check.
    All,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
/// Represents an HTTP headers map.
pub struct Headers {
    /// Source glob of the headers, matched against the request path as it is served
    /// (decoded, and without empty or `.` segments) and against the path of the file
    /// that answers the request, such as `/dir/index.html` for `/dir/`. `*` crosses `/`.
    pub source: String,
    /// Optional list of HTTP response status codes the headers apply to.
    /// If not specified, the headers apply to any response status.
    pub status: Option<Vec<u16>>,
    /// Which responses the headers apply to. Defaults to `files`.
    #[serde(default)]
    pub scope: HeadersScope,
    #[serde(rename(deserialize = "headers"), with = "http_serde::header_map")]
    /// headers list.
    pub headers: HeaderMap,
}

#[derive(Debug, Serialize_repr, Deserialize_repr, Clone)]
#[repr(u16)]
/// Represents redirects types.
pub enum RedirectsKind {
    /// Moved Permanently
    Permanent = 301,
    /// Found
    Temporary = 302,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
/// Represents redirects types.
pub struct Redirects {
    /// Host the request must be addressed to, in any case and on any port unless it
    /// names one. The client chooses the host it sends, so a rule bound to a host only
    /// applies to content that is served for that host alone.
    pub host: Option<String>,
    /// Source glob of the redirect, matched against every spelling of the same request
    /// path: `//`, `./`, `%2F` and needless percent-encoding change nothing. Other URLs
    /// that serve the same content, such as `/dir/index.html` for `/dir/`, need their own
    /// rule.
    pub source: String,
    /// Redirect destination.
    pub destination: String,
    /// Redirect type either 301 (Moved Permanently) or 302 (Found).
    pub kind: RedirectsKind,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
/// Represents rewrites types.
pub struct Rewrites {
    /// Host the request must be addressed to, in any case and on any port unless it
    /// names one. The client chooses the host it sends, so a rule bound to a host only
    /// applies to content that is served for that host alone.
    pub host: Option<String>,
    /// Source glob of the rewrite, matched against every spelling of the same request
    /// path: `//`, `./`, `%2F` and needless percent-encoding change nothing. Other URLs
    /// that serve the same content, such as `/dir/index.html` for `/dir/`, need their own
    /// rule.
    pub source: String,
    /// Rewrite destination.
    pub destination: String,
    /// Removed `redirect` option, kept only to reject configurations that still set it.
    #[serde(default, skip_serializing)]
    pub redirect: Option<toml::Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
/// Represents virtual hosts with different root directories
pub struct VirtualHosts {
    /// Host the request must be addressed to, in any case and on any port unless it
    /// names one, as for the `host` of redirects and rewrites
    pub host: String,
    /// The root directory for this virtual host
    pub root: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
/// Represents the in-memory file cache configuration.
pub struct MemoryCache {
    /// Maximum capacity entries of the memory cache store.
    pub capacity: Option<u64>,
    /// Time to live in seconds of a cached file entry.
    pub ttl: Option<u64>,
    /// Time to idle in seconds of a cached file entry.
    pub tti: Option<u64>,
    /// Maximum file size in KiB for a file entry to be cached.
    pub max_file_size: Option<u64>,
}

/// Advanced server options only available in configuration file mode.
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct Advanced {
    /// Headers
    pub headers: Option<Vec<Headers>>,
    /// Rewrites
    pub rewrites: Option<Vec<Rewrites>>,
    /// Redirects
    pub redirects: Option<Vec<Redirects>>,
    /// Name-based virtual hosting
    pub virtual_hosts: Option<Vec<VirtualHosts>>,
    /// In-memory cache feature.
    pub memory_cache: Option<MemoryCache>,
}

/// General server options available in configuration file mode.
/// Note that the `--config-file` option is excluded from itself.
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct General {
    /// Server address.
    pub host: Option<String>,
    /// Accept IPv6 connections only on the unspecified IPv6 host.
    pub ipv6_only: Option<bool>,
    /// Server port.
    pub port: Option<u16>,
    /// Root directory path.
    pub root: Option<PathBuf>,

    /// Open the server URL in the system default web browser after startup.
    pub open: Option<bool>,
    /// URL path opened in the browser.
    pub open_path: Option<String>,

    /// Logging level.
    pub log_level: Option<LogLevel>,
    /// Enable/disable ANSI escape codes for log output.
    pub log_with_ansi: Option<bool>,
    /// Logging output format.
    pub log_format: Option<LogFormat>,
    /// Optional filesystem path to stream log records to in addition to stderr.
    pub log_file: Option<PathBuf>,

    /// Cache Control headers.
    pub cache_control_headers: Option<bool>,

    /// Weak ETag headers.
    pub etag: Option<bool>,

    /// Compression.
    #[cfg(any(
        feature = "compression",
        feature = "compression-gzip",
        feature = "compression-brotli",
        feature = "compression-zstd",
        feature = "compression-deflate"
    ))]
    #[cfg_attr(
        docsrs,
        doc(cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        )))
    )]
    pub compression: Option<bool>,

    /// Compression level.
    #[cfg(any(
        feature = "compression",
        feature = "compression-gzip",
        feature = "compression-brotli",
        feature = "compression-zstd",
        feature = "compression-deflate"
    ))]
    #[cfg_attr(
        docsrs,
        doc(cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        )))
    )]
    pub compression_level: Option<CompressionLevel>,

    /// Maximum response size in bytes eligible for dynamic compression (`0` means no limit).
    #[cfg(any(
        feature = "compression",
        feature = "compression-gzip",
        feature = "compression-brotli",
        feature = "compression-zstd",
        feature = "compression-deflate"
    ))]
    #[cfg_attr(
        docsrs,
        doc(cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        )))
    )]
    pub compression_max_size: Option<u64>,

    /// Maximum number of concurrent dynamic compression encoders (`0` means no limit).
    #[cfg(any(
        feature = "compression",
        feature = "compression-gzip",
        feature = "compression-brotli",
        feature = "compression-zstd",
        feature = "compression-deflate"
    ))]
    #[cfg_attr(
        docsrs,
        doc(cfg(any(
            feature = "compression",
            feature = "compression-gzip",
            feature = "compression-brotli",
            feature = "compression-zstd",
            feature = "compression-deflate"
        )))
    )]
    pub compression_max_concurrent: Option<usize>,

    /// Check for a pre-compressed file on disk.
    pub compression_static: Option<bool>,

    /// Error 404 pages.
    pub page404: Option<PathBuf>,
    /// Error 50x pages.
    pub page50x: Option<PathBuf>,

    /// TLS support.
    #[cfg(feature = "tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "tls")))]
    pub tls: Option<bool>,
    /// TLS certificate file path.
    #[cfg(feature = "tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "tls")))]
    pub tls_cert: Option<PathBuf>,
    /// TLS private key file path.
    #[cfg(feature = "tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "tls")))]
    pub tls_key: Option<PathBuf>,

    /// HTTP/2 protocol support.
    #[cfg(feature = "http2")]
    #[cfg_attr(docsrs, doc(cfg(feature = "http2")))]
    pub http2: Option<bool>,

    /// Redirect all HTTP requests to HTTPS.
    #[cfg(feature = "tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "tls")))]
    pub https_redirect: Option<bool>,
    /// Hostname used in HTTPS redirect responses.
    #[cfg(feature = "tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "tls")))]
    pub https_redirect_host: Option<String>,
    /// Port the HTTP redirect listener binds to.
    #[cfg(feature = "tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "tls")))]
    pub https_redirect_from_port: Option<u16>,
    /// List of host names or IPs allowed to redirect from.
    #[cfg(feature = "tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "tls")))]
    pub https_redirect_from_hosts: Option<String>,

    /// Security headers.
    pub security_headers: Option<bool>,

    /// Cors allow origins feature.
    pub cors_allow_origins: Option<String>,
    /// Cors allow headers feature.
    pub cors_allow_headers: Option<String>,
    /// Cors expose headers feature.
    pub cors_expose_headers: Option<String>,

    /// List of files to be used as an index for requests ending with the slash character (‘/’).
    pub index_files: Option<String>,

    /// Directory listing feature.
    #[cfg(feature = "directory-listing")]
    #[cfg_attr(docsrs, doc(cfg(feature = "directory-listing")))]
    pub directory_listing: Option<bool>,
    /// Directory listing order feature.
    #[cfg(feature = "directory-listing")]
    #[cfg_attr(docsrs, doc(cfg(feature = "directory-listing")))]
    pub directory_listing_order: Option<u8>,
    /// Directory listing format feature.
    #[cfg(feature = "directory-listing")]
    #[cfg_attr(docsrs, doc(cfg(feature = "directory-listing")))]
    pub directory_listing_format: Option<DirListFmt>,

    /// Directory listing download feature.
    #[cfg(feature = "directory-listing-download")]
    #[cfg_attr(docsrs, doc(cfg(feature = "directory-listing-download")))]
    pub directory_listing_download: Option<Vec<DirDownloadFmt>>,

    /// Basic Authentication feature.
    #[cfg(feature = "basic-auth")]
    #[cfg_attr(docsrs, doc(cfg(feature = "basic-auth")))]
    pub basic_auth: Option<String>,

    /// File descriptor binding feature.
    pub fd: Option<usize>,

    /// Unix Domain Socket path to bind the server to (Unix only).
    #[cfg(unix)]
    pub unix_socket: Option<PathBuf>,

    /// Filesystem permission bits (octal) to apply to the Unix Domain Socket.
    #[cfg(unix)]
    pub unix_socket_mode: Option<u32>,

    /// Remove a pre-existing socket file before binding.
    #[cfg(unix)]
    pub unix_socket_force: Option<bool>,

    /// Worker threads.
    pub threads_multiplier: Option<usize>,

    /// Max blocking threads feature.
    pub max_blocking_threads: Option<usize>,

    /// Grace period feature.
    pub grace_period: Option<u8>,

    /// Connection idle timeout in seconds.
    pub idle_timeout: Option<u16>,

    /// Maximum request header size in bytes.
    pub max_header_size: Option<u32>,

    /// Maximum number of connections served at the same time.
    pub max_connections: Option<usize>,

    /// Page fallback feature.
    #[cfg(feature = "fallback-page")]
    #[cfg_attr(docsrs, doc(cfg(feature = "fallback-page")))]
    pub page_fallback: Option<PathBuf>,

    /// Custom access log format string.
    pub access_log_format: Option<String>,

    /// Log remote address feature.
    /// Without `access-log-format`, the `response` line logs it as `network.peer.address`, and as `client.address` unless a proxy header gives the client.
    pub log_remote_address: Option<bool>,

    /// Log the X-Real-IP header.
    /// The proxy must overwrite the header. If the request has more than one X-Real-IP line, nothing is logged.
    /// Without `access-log-format`, the `response` line logs it as `client.address`, unless `log-forwarded-for` gives one.
    pub log_x_real_ip: Option<bool>,

    /// Log the client address from the X-Forwarded-For header.
    /// It is the rightmost address not in `trusted_proxies`, so every proxy in the chain must be listed
    /// and must append to or overwrite the header itself.
    /// Entries must be bare IP addresses. If one that is reached is empty or can't be parsed (e.g. `ip:port`), nothing is logged.
    /// Without `access-log-format`, the `response` line logs it as `client.address`.
    pub log_forwarded_for: Option<bool>,

    /// Proxy IP addresses and CIDR networks to log the X-Real-IP and X-Forwarded-For headers from.
    /// CIDR networks must have zero host bits.
    /// The headers are not logged when unset.
    pub trusted_proxies: Option<Vec<TrustedProxy>>,

    /// Log the trace context of the `traceparent` header, taken from any client.
    pub log_trace_context: Option<bool>,

    /// Redirect trailing slash feature.
    pub redirect_trailing_slash: Option<bool>,

    /// Include hidden files (dotfiles) feature.
    pub include_hidden: Option<bool>,

    /// Follow symbolic links when serving files or directories.
    pub follow_symlinks: Option<bool>,

    /// Resolve the web root directory at request time rather than at startup.
    pub use_relative_root: Option<bool>,

    /// Health endpoints feature (`/livez` and `/readyz`).
    pub health: Option<bool>,

    /// Accept markdown content negotiation feature.
    pub accept_markdown: Option<bool>,

    /// Image format negotiation feature.
    pub image_negotiation: Option<bool>,

    /// Set a default `charset=utf-8` parameter for `text/*` responses.
    pub text_charset: Option<bool>,

    #[cfg(feature = "metrics")]
    /// Metrics endpoint feature.
    pub metrics: Option<bool>,

    /// Maintenance mode feature.
    pub maintenance_mode: Option<bool>,

    /// Custom HTTP status for when entering into maintenance mode.
    pub maintenance_mode_status: Option<u16>,

    /// Custom maintenance mode HTML file.
    pub maintenance_mode_file: Option<PathBuf>,

    #[cfg(windows)]
    /// windows service feature.
    pub windows_service: Option<bool>,
}

/// Full server configuration
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct Settings {
    /// General settings.
    pub general: Option<General>,
    /// Advanced settings.
    pub advanced: Option<Advanced>,
}

impl Settings {
    /// Read and deserialize the server TOML configuration file by path.
    pub fn read(config_file: &Path) -> Result<Settings> {
        // Validate TOML file extension
        if !matches!(config_file.extension(), Some(ext) if !ext.is_empty() && ext == "toml") {
            bail!("configuration file should be in toml format. E.g `sws.toml`");
        }

        // TODO: validate minimal TOML file structure needed
        let toml =
            read_toml_file(config_file).with_context(|| "error reading toml configuration file")?;
        let mut unused = BTreeSet::new();
        let manifest: Settings = serde_ignored::deserialize(toml, |path| {
            let mut key = String::new();
            helpers::stringify(&mut key, &path);
            unused.insert(key);
        })
        .with_context(|| "error during toml configuration file deserialization")?;

        for key in unused {
            println!("Warning: unused configuration manifest key \"{key}\" or unsupported");
        }

        Ok(manifest)
    }
}

/// Read and parse a TOML file from an specific path.
fn read_toml_file(path: &Path) -> Result<toml::Value> {
    let toml_str = helpers::read_file(path).with_context(|| {
        format!(
            "error trying to deserialize toml configuration file at \"{}\"",
            path.display()
        )
    })?;

    toml::from_str(&toml_str)
        .map_err(|e| anyhow::Error::from(e).context("could not parse input as TOML"))
}
