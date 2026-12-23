// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! The module handles requests over TLS via [Rustls](tokio_rustls::rustls).
//!

// Ensure exactly one TLS crypto provider is enabled.
#[cfg(all(feature = "tls-ring", feature = "tls-fips"))]
compile_error!("Only one TLS crypto provider may be enabled. Choose one of: tls-ring, tls-fips");

#[cfg(not(any(feature = "tls-ring", feature = "tls-fips")))]
compile_error!("tls requires a crypto provider: enable tls-ring or tls-fips");

// Most of the file is borrowed from https://github.com/seanmonstar/warp/blob/master/src/tls.rs

use futures_util::ready;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use std::fs::File;
use std::future::Future;
use std::io::{self, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::rustls::crypto::CryptoProvider;
use tokio_rustls::rustls::{Error as TlsError, ServerConfig};

/// The crypto provider of the enabled `tls-*` feature, passed explicitly to every rustls config
/// so that no process-wide default is installed.
#[cfg(feature = "tls-fips")]
pub(crate) fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(tokio_rustls::rustls::crypto::default_fips_provider())
}

/// The crypto provider of the enabled `tls-*` feature, passed explicitly to every rustls config
/// so that no process-wide default is installed.
#[cfg(all(feature = "tls-ring", not(feature = "tls-fips")))]
#[expect(
    clippy::allow_attributes,
    reason = "`expect(deprecated)` doesn't build with rustls older than 0.23.48"
)]
#[allow(deprecated, reason = "deprecated since rustls 0.23.48")]
pub(crate) fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(tokio_rustls::rustls::crypto::ring::default_provider())
}

/// Represents errors that can occur building the TlsConfig
#[derive(Debug)]
pub enum TlsConfigError {
    /// Error type for I/O operations
    Io(io::Error),
    /// An Error parsing the Certificate
    CertParseError,
    /// Identity PEM is invalid
    InvalidIdentityPem,
    /// An error from an empty key
    EmptyKey,
    /// Unknown private key format
    UnknownPrivateKeyFormat,
    /// An error from an invalid key
    InvalidKey(TlsError),
    /// Illegal section start in PEM
    IllegalSectionStart(Vec<u8>),
    /// Illegal section end in PEM
    IllegalSectionEnd(Vec<u8>),
}

impl std::fmt::Display for TlsConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TlsConfigError::Io(err) => err.fmt(f),
            TlsConfigError::CertParseError => write!(f, "failed to parse certificate"),
            TlsConfigError::InvalidIdentityPem => write!(f, "the identity PEM provided is invalid"),
            TlsConfigError::UnknownPrivateKeyFormat => {
                write!(f, "the private key format is unknown")
            }
            TlsConfigError::EmptyKey => write!(f, "the key provided is probably missing or empty"),
            TlsConfigError::InvalidKey(err) => write!(f, "the key provided is invalid, {err}"),
            TlsConfigError::IllegalSectionStart(line) => {
                let line = String::from_utf8(line.clone()).unwrap_or_default();
                write!(f, "illegal section start in PEM at '{line}'")
            }
            TlsConfigError::IllegalSectionEnd(end_marker) => {
                let end_marker = String::from_utf8(end_marker.clone()).unwrap_or_default();
                write!(f, "illegal section end in PEM at '{end_marker}'")
            }
        }
    }
}

impl std::error::Error for TlsConfigError {}

/// Builder to set the configuration for the Tls server.
pub struct TlsConfigBuilder {
    cert: Box<dyn Read + Send + Sync>,
    key: Box<dyn Read + Send + Sync>,
}

impl std::fmt::Debug for TlsConfigBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        f.debug_struct("TlsConfigBuilder").finish()
    }
}

impl TlsConfigBuilder {
    /// Create a new TlsConfigBuilder
    pub fn new() -> TlsConfigBuilder {
        TlsConfigBuilder {
            key: Box::new(io::empty()),
            cert: Box::new(io::empty()),
        }
    }

    /// sets the Tls key via File Path, returns `TlsConfigError::IoError` if the file cannot be open
    pub fn key_path(mut self, path: impl AsRef<Path>) -> Self {
        self.key = Box::new(LazyFile {
            path: path.as_ref().into(),
            file: None,
        });
        self
    }

    /// sets the Tls key via bytes slice
    pub fn key(mut self, key: &[u8]) -> Self {
        self.key = Box::new(Cursor::new(Vec::from(key)));
        self
    }

    /// Specify the file path for the TLS certificate to use.
    pub fn cert_path(mut self, path: impl AsRef<Path>) -> Self {
        self.cert = Box::new(LazyFile {
            path: path.as_ref().into(),
            file: None,
        });
        self
    }

    /// sets the Tls certificate via bytes slice
    pub fn cert(mut self, cert: &[u8]) -> Self {
        self.cert = Box::new(Cursor::new(Vec::from(cert)));
        self
    }

    /// Builds TLS configuration.
    pub fn build(mut self) -> Result<ServerConfig, TlsConfigError> {
        let mut cert_rdr = BufReader::new(self.cert);
        let cert = CertificateDer::pem_reader_iter(&mut cert_rdr)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_e| TlsConfigError::CertParseError)?;

        // convert it to Vec<u8> to allow reading it again if key is RSA
        let mut key_buf = Vec::new();
        self.key
            .read_to_end(&mut key_buf)
            .map_err(TlsConfigError::Io)?;

        if key_buf.is_empty() {
            return Err(TlsConfigError::EmptyKey);
        }

        let reader = Cursor::new(key_buf);
        let key = PrivateKeyDer::from_pem_reader(reader).map_err(|err| match err {
            rustls_pki_types::pem::Error::Base64Decode(_) => TlsConfigError::InvalidIdentityPem,
            rustls_pki_types::pem::Error::NoItemsFound => TlsConfigError::EmptyKey,
            rustls_pki_types::pem::Error::IllegalSectionStart { line } => {
                TlsConfigError::IllegalSectionStart(line)
            }
            rustls_pki_types::pem::Error::MissingSectionEnd { end_marker } => {
                TlsConfigError::IllegalSectionEnd(end_marker)
            }
            rustls_pki_types::pem::Error::Io(err) => {
                TlsConfigError::Io(io::Error::new(io::ErrorKind::InvalidData, err))
            }
            _ => TlsConfigError::InvalidIdentityPem,
        })?;

        let mut config = ServerConfig::builder_with_provider(crypto_provider())
            .with_safe_default_protocol_versions()
            .map_err(|err| TlsConfigError::Io(io::Error::other(err)))?
            .with_no_client_auth()
            .with_single_cert(cert, key)
            .map_err(TlsConfigError::InvalidKey)?;
        config.alpn_protocols = vec!["h2".into(), "http/1.1".into()];
        Ok(config)
    }
}

impl Default for TlsConfigBuilder {
    fn default() -> Self {
        Self::new()
    }
}

struct LazyFile {
    path: PathBuf,
    file: Option<File>,
}

impl LazyFile {
    fn lazy_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.file.is_none() {
            self.file = Some(File::open(&self.path)?);
        }

        match self.file.as_mut() {
            Some(file) => file.read(buf),
            None => Err(io::Error::other("file handle unavailable after open")),
        }
    }
}

impl Read for LazyFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.lazy_read(buf).map_err(|err| {
            let kind = err.kind();
            io::Error::new(
                kind,
                format!("error reading file ({:?}): {}", self.path.display(), err),
            )
        })
    }
}

/// State of the TLS stream, either handshaking or streaming.
enum State {
    Handshaking(tokio_rustls::Accept<TcpStream>),
    Streaming(tokio_rustls::server::TlsStream<TcpStream>),
}

/// TlsStream implements AsyncRead/AsyncWrite handshaking tokio_rustls::Accept first.
///
/// tokio_rustls::server::TlsStream doesn't expose constructor methods,
/// so we have to TlsAcceptor::accept and handshake to have access to it.
pub struct TlsStream {
    state: State,
}

impl TlsStream {
    fn new(stream: TcpStream, config: Arc<ServerConfig>) -> TlsStream {
        let accept = tokio_rustls::TlsAcceptor::from(config).accept(stream);
        TlsStream {
            state: State::Handshaking(accept),
        }
    }
}

impl AsyncRead for TlsStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let pin = self.get_mut();
        match pin.state {
            State::Handshaking(ref mut accept) => match ready!(Pin::new(accept).poll(cx)) {
                Ok(mut stream) => {
                    let result = Pin::new(&mut stream).poll_read(cx, buf);
                    pin.state = State::Streaming(stream);
                    result
                }
                Err(err) => Poll::Ready(Err(err)),
            },
            State::Streaming(ref mut stream) => Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for TlsStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let pin = self.get_mut();
        match pin.state {
            State::Handshaking(ref mut accept) => match ready!(Pin::new(accept).poll(cx)) {
                Ok(mut stream) => {
                    let result = Pin::new(&mut stream).poll_write(cx, buf);
                    pin.state = State::Streaming(stream);
                    result
                }
                Err(err) => Poll::Ready(Err(err)),
            },
            State::Streaming(ref mut stream) => Pin::new(stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.state {
            State::Handshaking(_) => Poll::Ready(Ok(())),
            State::Streaming(ref mut stream) => Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.state {
            State::Handshaking(_) => Poll::Ready(Ok(())),
            State::Streaming(ref mut stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}

/// Type to intercept Tls incoming connections.
#[derive(Clone)]
pub struct TlsAcceptor {
    config: Arc<ServerConfig>,
}

impl TlsAcceptor {
    /// Creates a new Tls interceptor from a built [`ServerConfig`].
    pub fn new(config: ServerConfig) -> TlsAcceptor {
        TlsAcceptor {
            config: Arc::new(config),
        }
    }

    /// Wraps an accepted [`TcpStream`] in a [`TlsStream`].
    ///
    /// The TLS handshake is driven lazily inside the returned stream's
    /// [`AsyncRead`] / [`AsyncWrite`] implementations, so this method
    /// returns immediately.
    pub async fn accept(&self, stream: TcpStream) -> io::Result<TlsStream> {
        Ok(TlsStream::new(stream, self.config.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_cert_key_rsa_pkcs1() {
        TlsConfigBuilder::new()
            .cert_path("tests/tls/local.dev_cert.rsa_pkcs1.pem")
            .key_path("tests/tls/local.dev_key.rsa_pkcs1.pem")
            .build()
            .unwrap();
    }

    #[test]
    fn bytes_cert_key_rsa_pkcs1() {
        let cert = include_str!("../tests/tls/local.dev_cert.rsa_pkcs1.pem");
        let key = include_str!("../tests/tls/local.dev_key.rsa_pkcs1.pem");

        TlsConfigBuilder::new()
            .key(key.as_bytes())
            .cert(cert.as_bytes())
            .build()
            .unwrap();
    }

    #[test]
    fn file_cert_key_pkcs8() {
        TlsConfigBuilder::new()
            .cert_path("tests/tls/local.dev_cert.pkcs8.pem")
            .key_path("tests/tls/local.dev_key.pkcs8.pem")
            .build()
            .unwrap();
    }

    #[test]
    fn bytes_cert_key_pkcs8() {
        let cert = include_str!("../tests/tls/local.dev_cert.pkcs8.pem");
        let key = include_str!("../tests/tls/local.dev_key.pkcs8.pem");

        TlsConfigBuilder::new()
            .key(key.as_bytes())
            .cert(cert.as_bytes())
            .build()
            .unwrap();
    }

    #[test]
    fn file_cert_key_sec1_ec() {
        TlsConfigBuilder::new()
            .cert_path("tests/tls/local.dev_cert.sec1_ec.pem")
            .key_path("tests/tls/local.dev_key.sec1_ec.pem")
            .build()
            .unwrap();
    }

    #[test]
    fn bytes_cert_key_sec1_ec() {
        let cert = include_str!("../tests/tls/local.dev_cert.sec1_ec.pem");
        let key = include_str!("../tests/tls/local.dev_key.sec1_ec.pem");

        TlsConfigBuilder::new()
            .key(key.as_bytes())
            .cert(cert.as_bytes())
            .build()
            .unwrap();
    }

    #[test]
    fn missing_cert_path_returns_io_error() {
        let err = TlsConfigBuilder::new()
            .cert_path("tests/tls/nonexistent_cert.pem")
            .key_path("tests/tls/local.dev_key.pkcs8.pem")
            .build()
            .unwrap_err();
        assert!(
            matches!(err, TlsConfigError::CertParseError | TlsConfigError::Io(_)),
            "expected Io or CertParseError, got: {err}"
        );
    }

    #[test]
    fn missing_key_path_returns_io_error() {
        let err = TlsConfigBuilder::new()
            .cert_path("tests/tls/local.dev_cert.pkcs8.pem")
            .key_path("tests/tls/nonexistent_key.pem")
            .build()
            .unwrap_err();
        assert!(
            matches!(err, TlsConfigError::Io(_)),
            "expected Io error, got: {err}"
        );
    }

    #[test]
    fn empty_key_bytes_returns_empty_key_error() {
        let cert = include_str!("../tests/tls/local.dev_cert.pkcs8.pem");
        let err = TlsConfigBuilder::new()
            .cert(cert.as_bytes())
            .key(b"")
            .build()
            .unwrap_err();
        assert!(
            matches!(err, TlsConfigError::EmptyKey),
            "expected EmptyKey error, got: {err}"
        );
    }

    #[test]
    fn mismatched_cert_key_returns_invalid_key_error() {
        // Use rsa_pkcs1 cert with ec key — should fail at the ServerConfig builder stage
        let cert = include_str!("../tests/tls/local.dev_cert.rsa_pkcs1.pem");
        let key = include_str!("../tests/tls/local.dev_key.sec1_ec.pem");
        let err = TlsConfigBuilder::new()
            .cert(cert.as_bytes())
            .key(key.as_bytes())
            .build()
            .unwrap_err();
        assert!(
            matches!(err, TlsConfigError::InvalidKey(_)),
            "expected InvalidKey error for mismatched cert/key, got: {err}"
        );
    }

    #[test]
    fn build_uses_explicit_crypto_provider_without_installing_global_default() {
        let config = TlsConfigBuilder::new()
            .cert_path("tests/tls/local.dev_cert.pkcs8.pem")
            .key_path("tests/tls/local.dev_key.pkcs8.pem")
            .build()
            .unwrap();

        assert!(
            CryptoProvider::get_default().is_none(),
            "building ServerConfig must pass an explicit provider instead of installing a process default"
        );
        assert_eq!(config.fips(), cfg!(feature = "tls-fips"));
        assert!(!config.crypto_provider().cipher_suites.is_empty());
        assert_eq!(
            config.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }

    #[cfg(feature = "tls-fips")]
    #[test]
    fn fips_mode_is_active() {
        aws_lc_rs::try_fips_mode()
            .expect("FIPS mode should be active when tls-fips feature is enabled");
    }
}
