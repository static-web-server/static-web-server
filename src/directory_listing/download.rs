// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Compress content of a directory into a tarball
//!

use async_compression::tokio::write::GzipEncoder;
use async_tar::Builder;
use headers::{ContentType, HeaderMapExt};
use http::{HeaderValue, Method, Response};
use mime_guess::Mime;
use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::path::PathBuf;
use std::pin::pin;
use std::str::FromStr;
use std::task::{Context, Waker};
use tokio::fs;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use tracing::Instrument;

use crate::Result;
use crate::body::Body;
use crate::exts::http::MethodExt;
use crate::fs::path::entry_rule_path;
use crate::handler_opts::RequestHandlerOpts;
use crate::static_files::RequestRules;
use crate::url_rules::RuleSources;

/// query parameter key to download directory as tar.gz
pub const DOWNLOAD_PARAM_KEY: &str = "download";

pub use crate::settings::file::DirDownloadFmt;

/// Directory download options.
pub struct DirDownloadOpts<'a> {
    /// Request method.
    pub method: &'a Method,
    /// Root directory that archive entries must remain within.
    pub base_path: &'a Path,
    /// Prevent following symlinks for files and directories.
    pub follow_symlinks: bool,
    /// Ignore hidden files (dotfiles).
    pub include_hidden: bool,
    /// Redirect and rewrite rules with the request they are matched for. Entries whose
    /// own URL matches one are left out.
    pub rules: Option<&'a RequestRules<'a>>,
}

/// The redirect and rewrite rules an archive entry is checked against.
struct EntryRules {
    /// Sources of the rules that apply to the request host.
    sources: RuleSources,
    /// Root directory, as the paths of the entries start with it.
    root: PathBuf,
}

impl EntryRules {
    /// Returns whether a request for the URL of the entry at `src` would meet a rule
    /// instead of being served the entry. So does an entry that is not below the root.
    fn is_match(&self, src: &Path, is_dir: bool) -> bool {
        let Ok(path) = src.strip_prefix(&self.root) else {
            return true;
        };
        self.sources.is_match(&entry_rule_path(path, is_dir))
    }
}

/// Initializes directory listing download
pub fn init(formats: &Vec<DirDownloadFmt>, handler_opts: &mut RequestHandlerOpts) {
    for fmt in formats {
        // Use naive implementation since the list is not expected to be long
        if !handler_opts.dir_listing_download.contains(fmt) {
            tracing::info!(format = %fmt, "directory listing download format");
            handler_opts.dir_listing_download.push(fmt.to_owned());
        }
    }
    tracing::info!(
        enabled = !handler_opts.dir_listing_download.is_empty(),
        "directory listing download"
    );
}

/// It implements `AsyncWrite` backed by a Tokio duplex writer used as the `GzipEncoder` write target.
pub struct ChannelBuffer {
    writer: tokio::io::DuplexStream,
}

impl tokio::io::AsyncWrite for ChannelBuffer {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<Result<usize, std::io::Error>> {
        std::pin::Pin::new(&mut self.get_mut().writer).poll_write(cx, buf)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), std::io::Error>> {
        std::pin::Pin::new(&mut self.get_mut().writer).poll_flush(cx)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), std::io::Error>> {
        std::pin::Pin::new(&mut self.get_mut().writer).poll_shutdown(cx)
    }
}

/// A tar builder that can be dropped before its archive is complete.
///
/// `async_tar` panics when a builder is dropped before `finish` was called. The archive task
/// drops its builder early when an entry fails, when the client disconnects and when the
/// task is cancelled at shutdown.
struct TarBuilder<W: AsyncWrite + Unpin + Send + Sync>(Builder<W>);

impl<W: AsyncWrite + Unpin + Send + Sync> Deref for TarBuilder<W> {
    type Target = Builder<W>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<W: AsyncWrite + Unpin + Send + Sync> DerefMut for TarBuilder<W> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<W: AsyncWrite + Unpin + Send + Sync> Drop for TarBuilder<W> {
    fn drop(&mut self) {
        // `finish` marks the builder as finished before its first write, so one poll is enough
        let finish = pin!(self.0.finish());
        let _ = finish.poll(&mut Context::from_waker(Waker::noop()));
    }
}

async fn archive(
    path: PathBuf,
    src_path: PathBuf,
    base_path: PathBuf,
    cb: ChannelBuffer,
    follow_symlinks: bool,
    ignore_hidden: bool,
    rules: Option<EntryRules>,
) -> Result {
    let gz = GzipEncoder::with_quality(cb, async_compression::Level::Default);
    let mut a = TarBuilder(Builder::new(gz));
    a.follow_symlinks(follow_symlinks);

    // NOTE: Since it is not possible to handle error gracefully, we will
    // just stop writing when error occurs. It is also not possible to call
    // sender.abort() as it is protected behind the Builder to ensure
    // finish() is successfully called.

    // Resolve the base once so the per-entry containment check takes the
    // fast path instead of re-canonicalizing the base for every entry.
    let base_path = base_path.canonicalize().unwrap_or(base_path);

    // adapted from async_tar::Builder::append_dir_all
    let mut stack = vec![(src_path.clone(), true, false)];
    while let Some((src, is_dir, is_symlink)) = stack.pop() {
        if !crate::fs::path::is_path_within_base(&src, &base_path) {
            tracing::warn!(
                path = %src.display(),
                "skipping archive entry outside base path"
            );
            continue;
        }

        let dest = path.join(src.strip_prefix(&src_path)?);

        // In case of a symlink pointing to a directory, is_dir is false, but src.is_dir() will return true
        let is_dir = is_dir || (is_symlink && follow_symlinks && src.is_dir());
        // A rule for a directory may not cover what is below it, so the walk goes on
        let is_left_out = rules.as_ref().is_some_and(|r| r.is_match(&src, is_dir));
        if is_dir {
            let mut entries = fs::read_dir(&src).await?;
            while let Some(entry) = entries.next_entry().await? {
                // Check and ignore the current hidden file/directory (dotfile) if feature enabled
                let name = entry.file_name();
                if ignore_hidden && name.as_encoded_bytes().first().is_some_and(|c| *c == b'.') {
                    continue;
                }

                let file_type = entry.file_type().await?;
                stack.push((entry.path(), file_type.is_dir(), file_type.is_symlink()));
            }
            if dest != Path::new("") && !is_left_out {
                a.append_dir(&dest, &src).await?;
            }
        } else if !is_left_out {
            // use append_path_with_name to handle symlink
            a.append_path_with_name(src, &dest).await?;
        }
    }

    a.finish().await?;
    // this is required to emit gzip CRC trailer
    a.get_mut().shutdown().await?;

    Ok(())
}

/// Reply with archived directory content in compressed tarball format.
/// The content from `src_path` on server filesystem will be stored to `path`
/// within the tarball.
/// An async task will be spawned to asynchronously write compressed data to the
/// response body.
pub fn archive_reply<P, Q>(path: P, src_path: Q, opts: DirDownloadOpts<'_>) -> Response<Body>
where
    P: AsRef<Path>,
    Q: AsRef<Path>,
{
    let archive_name = path.as_ref().with_extension("tar.gz");
    let mut resp = Response::new(crate::body::empty());

    resp.headers_mut().typed_insert(ContentType::from(
        Mime::from_str("application/gzip").unwrap_or(mime_guess::mime::APPLICATION_OCTET_STREAM),
    ));
    // SECURITY: Build a safe `Content-Disposition` value that combines an
    // ASCII-safe quoted-string `filename=...` (for legacy user agents) and
    // an RFC 5987 `filename*=UTF-8''<percent-encoded>` (for modern UAs).
    //
    // The previous implementation interpolated the directory name into the
    // quoted-string without escaping `"` or `\`, producing a malformed
    // header for any directory name containing those characters. While
    // `HeaderValue::from_str` blocks CRLF, malformed Content-Disposition
    // can still confuse downstream proxies and browsers.
    let archive_name_str = archive_name.to_string_lossy();
    let ascii_safe = sanitize_filename_for_quoted_string(&archive_name_str);
    let percent_encoded = rfc5987_encode_filename(&archive_name_str);
    let hvals =
        format!("attachment; filename=\"{ascii_safe}\"; filename*=UTF-8''{percent_encoded}");
    match HeaderValue::from_str(hvals.as_str()) {
        Ok(hval) => {
            resp.headers_mut()
                .insert(hyper::header::CONTENT_DISPOSITION, hval);
        }
        Err(err) => {
            // not fatal, most browser is able to handle the download since
            // content-type is set
            tracing::error!("can't make content disposition from {}: {:?}", hvals, err);
        }
    }

    // We skip the body for HEAD requests
    if opts.method.is_head() {
        return resp;
    }

    let (read_half, write_half) = tokio::io::duplex(64 * 1024);
    let body = crate::body::stream(ReaderStream::new(read_half));
    // The task outlives the request handler, so it keeps the span of its log lines
    let task = archive(
        path.as_ref().into(),
        src_path.as_ref().into(),
        opts.base_path.to_path_buf(),
        ChannelBuffer { writer: write_half },
        opts.follow_symlinks,
        !opts.include_hidden,
        opts.rules.map(|rules| EntryRules {
            sources: RuleSources::new(rules),
            root: opts.base_path.to_path_buf(),
        }),
    );
    tokio::task::spawn(task.in_current_span());
    *resp.body_mut() = body;

    resp
}

/// Sanitize a filename for use inside an HTTP `Content-Disposition`
/// `filename="..."` quoted-string. Strips characters that would break the
/// quoted-string framing (`"`, `\`) or HTTP header parsing (`\r`, `\n`, NUL,
/// and other ASCII control bytes), and replaces any non-ASCII byte with
/// `_`. The lossy ASCII filename is paired with an RFC 5987 `filename*=`
/// variant carrying the full UTF-8 name (see `rfc5987_encode_filename`).
#[doc(hidden)]
pub fn sanitize_filename_for_quoted_string(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        match ch {
            '"' | '\\' => out.push('_'),
            c if (c as u32) < 0x20 || c == '\x7f' => out.push('_'),
            c if c.is_ascii() => out.push(c),
            _ => out.push('_'),
        }
    }
    if out.is_empty() {
        out.push_str("download");
    }
    out
}

/// Percent-encode a filename per RFC 5987 (the `attr-char` production
/// from RFC 8187). Used as the `filename*=UTF-8''<value>` parameter so
/// non-ASCII filenames survive transit to modern user agents.
#[doc(hidden)]
pub fn rfc5987_encode_filename(name: &str) -> String {
    // RFC 8187 `attr-char` allows: ALPHA / DIGIT and `! # $ & + - . ^ _ ` | ~`
    // Everything else (including `"`, `\`, space, control bytes, and any
    // non-ASCII byte) is percent-encoded as `%HH`.
    fn is_attr_char(b: u8) -> bool {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            )
    }
    let mut out = String::with_capacity(name.len());
    for &b in name.as_bytes() {
        if is_attr_char(b) {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{rfc5987_encode_filename, sanitize_filename_for_quoted_string};

    /// SECURITY: A directory name containing `"` or `\` must NOT break out
    /// of the `Content-Disposition` quoted-string framing.
    #[test]
    fn sanitize_strips_quote_and_backslash() {
        let out = sanitize_filename_for_quoted_string("evil\".tar.gz");
        assert!(!out.contains('"'));
        let out2 = sanitize_filename_for_quoted_string("a\\b.tar.gz");
        assert!(!out2.contains('\\'));
    }

    /// SECURITY: Control bytes (CR/LF/NUL) must not survive into a header
    /// value \u2014 they could be reflected if a downstream proxy mishandles
    /// `Content-Disposition`.
    #[test]
    fn sanitize_strips_control_bytes() {
        let out = sanitize_filename_for_quoted_string("a\r\nb\tc\x00d");
        for ch in out.chars() {
            assert!(
                ch as u32 >= 0x20 && ch != '\x7f',
                "control byte leaked: {:?}",
                ch
            );
        }
    }

    /// Non-ASCII characters are dropped from the quoted-string variant
    /// (browsers fall back to the `filename*=UTF-8''...` parameter for
    /// these).
    #[test]
    fn sanitize_replaces_non_ascii() {
        let out = sanitize_filename_for_quoted_string("rep\u{00f6}rt.tar.gz");
        assert!(out.is_ascii());
        assert!(out.starts_with("rep_rt") || out.starts_with("rep__rt"));
    }

    #[test]
    fn sanitize_never_empty() {
        assert_eq!(sanitize_filename_for_quoted_string(""), "download");
    }

    /// RFC 5987 / RFC 8187 attr-char alphabet must round-trip unchanged.
    #[test]
    fn rfc5987_preserves_attr_char_alphabet() {
        let input = "abcXYZ0189!#$&+-.^_`|~";
        assert_eq!(rfc5987_encode_filename(input), input);
    }

    /// Everything outside attr-char must be percent-encoded \u2014 in
    /// particular, `"`, `\`, space, CR, LF, and any non-ASCII byte.
    #[test]
    fn rfc5987_encodes_unsafe_bytes() {
        assert_eq!(rfc5987_encode_filename("a b"), "a%20b");
        assert_eq!(rfc5987_encode_filename("a\"b"), "a%22b");
        assert_eq!(rfc5987_encode_filename("a\\b"), "a%5Cb");
        assert_eq!(rfc5987_encode_filename("a\r\nb"), "a%0D%0Ab");
        // UTF-8 `\u{00f6}` = 0xC3 0xB6
        assert_eq!(rfc5987_encode_filename("\u{00f6}"), "%C3%B6");
    }

    // Property-based regression tests for Content-Disposition helpers.
    //
    // These encode the security invariants that protect the
    // `Content-Disposition` header against quoted-string framing breaks,
    // header smuggling via control bytes, and ambiguous user-agent
    // parsing of non-ASCII filenames.
    use proptest::prelude::*;

    fn is_attr_char(b: u8) -> bool {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            )
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 256, ..ProptestConfig::default()
        })]

        /// `sanitize_filename_for_quoted_string` MUST always yield a
        /// non-empty ASCII string with no quoted-string-breaking or
        /// control bytes, for any UTF-8 input.
        #[test]
        fn prop_sanitize_filename_invariants(name in "\\PC{0,256}") {
            let out = sanitize_filename_for_quoted_string(&name);
            prop_assert!(!out.is_empty(), "output must never be empty");
            prop_assert!(out.is_ascii(), "output must be pure ASCII");
            for ch in out.chars() {
                prop_assert!(
                    ch != '"' && ch != '\\',
                    "quoted-string break byte leaked: {:?}",
                    ch
                );
                let code = ch as u32;
                prop_assert!(
                    code >= 0x20 && code != 0x7f,
                    "control byte leaked: {:?}",
                    ch
                );
            }
        }

        /// Sanitization is idempotent: a single pass already produces a
        /// fixed point of the transform.
        #[test]
        fn prop_sanitize_filename_is_idempotent(name in "\\PC{0,256}") {
            let once = sanitize_filename_for_quoted_string(&name);
            let twice = sanitize_filename_for_quoted_string(&once);
            prop_assert_eq!(once, twice);
        }

        /// `rfc5987_encode_filename` MUST emit only attr-char bytes or
        /// well-formed `%HH` percent-escapes, for any UTF-8 input.
        #[test]
        fn prop_rfc5987_encode_only_safe_alphabet(name in "\\PC{0,256}") {
            let out = rfc5987_encode_filename(&name);
            let bytes = out.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                let b = bytes[i];
                if b == b'%' {
                    // Must be followed by exactly two uppercase hex digits.
                    prop_assert!(i + 2 < bytes.len(), "truncated percent-escape at {i}");
                    let h1 = bytes[i + 1];
                    let h2 = bytes[i + 2];
                    let is_hex_upper = |c: u8| c.is_ascii_digit() || (b'A'..=b'F').contains(&c);
                    prop_assert!(
                        is_hex_upper(h1) && is_hex_upper(h2),
                        "non-uppercase-hex percent-escape: %{}{}",
                        h1 as char,
                        h2 as char
                    );
                    i += 3;
                } else {
                    prop_assert!(
                        is_attr_char(b),
                        "non-attr-char byte leaked: 0x{:02X}",
                        b
                    );
                    i += 1;
                }
            }
        }

        /// Inputs already drawn from the attr-char alphabet must
        /// round-trip unchanged.
        #[test]
        fn prop_rfc5987_attr_char_inputs_roundtrip(s in "[A-Za-z0-9!#\\$&+\\-\\.\\^_`|~]{0,128}") {
            prop_assert_eq!(rfc5987_encode_filename(&s).clone(), s);
        }
    }

    /// Starts the archive task of a directory that is larger than the pipe it writes to.
    fn spawn_large_archive() -> (
        tempfile::TempDir,
        tokio::task::JoinHandle<crate::Result>,
        tokio::io::DuplexStream,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let incompressible: Vec<u8> = (0u32..1 << 18)
            .flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes())
            .collect();
        std::fs::write(base.join("file.bin"), incompressible).unwrap();

        let (reader, writer) = tokio::io::duplex(1024);
        let cb = super::ChannelBuffer { writer };
        let task = super::archive("dir".into(), base.clone(), base, cb, false, false, None);
        (dir, tokio::spawn(task), reader)
    }

    #[tokio::test]
    async fn archive_returns_an_error_when_the_client_disconnects() {
        use tokio::io::AsyncReadExt;

        let (_dir, task, mut reader) = spawn_large_archive();
        reader.read_exact(&mut [0; 16]).await.unwrap();

        drop(reader);

        let res = task.await.expect("archive task must not panic");
        assert!(res.is_err());
    }

    #[tokio::test]
    async fn archive_task_is_cancelled_without_a_panic() {
        use tokio::io::AsyncReadExt;

        let (_dir, task, mut reader) = spawn_large_archive();
        reader.read_exact(&mut [0; 16]).await.unwrap();

        task.abort();

        let err = task.await.unwrap_err();
        assert!(err.is_cancelled(), "archive task must not panic: {err}");
    }

    #[tokio::test]
    async fn archive_returns_an_error_when_an_entry_cannot_be_listed() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        // The source is listed as a directory, which fails for a file
        let file = base.join("file.txt");
        std::fs::write(&file, "content").unwrap();

        let (_reader, writer) = tokio::io::duplex(1024);
        let cb = super::ChannelBuffer { writer };
        let task = tokio::spawn(super::archive(
            "dir".into(),
            file,
            base,
            cb,
            false,
            false,
            None,
        ));

        let res = task.await.expect("archive task must not panic");
        assert!(res.is_err());
    }

    /// The archive task logs the entries it skips, so it must keep the span of the request.
    #[tokio::test]
    async fn archive_task_keeps_the_current_span() {
        use http_body_util::BodyExt;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

        struct WarnInSpan(Arc<AtomicBool>);

        impl<S> Layer<S> for WarnInSpan
        where
            S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
        {
            fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
                let in_span = ctx.event_span(event).is_some_and(|s| s.name() == "request");
                if *event.metadata().level() == tracing::Level::WARN && in_span {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
        }

        crate::logger::register_test_subscribers();
        let warned_in_span = Arc::new(AtomicBool::new(false));
        let subscriber =
            tracing_subscriber::registry().with(WarnInSpan(Arc::clone(&warned_in_span)));
        let _guard = tracing::subscriber::set_default(subscriber);

        // A source directory outside the base path is skipped with a warning
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let opts = super::DirDownloadOpts {
            method: &http::Method::GET,
            base_path: base.path(),
            follow_symlinks: false,
            include_hidden: true,
            rules: None,
        };
        let resp = tracing::error_span!("request")
            .in_scope(|| super::archive_reply("dir", outside.path(), opts));
        resp.into_body().collect().await.unwrap();

        assert!(warned_in_span.load(Ordering::Relaxed));
    }
}
