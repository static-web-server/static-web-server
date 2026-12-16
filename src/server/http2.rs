// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! HTTP/2 and HTTP/1.1 over TLS server accept-loop with optional HTTP to HTTPS redirect.

use hyper::server::conn::http1::Builder as Http1Builder;
use hyper::server::conn::http2::Builder as Http2Builder;
use hyper_util::rt::TokioExecutor;
use hyper_util::server::graceful::{GracefulShutdown, Watcher};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Mutex, watch};

use crate::service::RouterService;
use crate::tls::TlsConfigBuilder;
use crate::{Context, Result};

#[cfg(any(unix, windows))]
use crate::signals;

use super::{
    ConnConfig, ServerRunConfig, ShutdownCtx, TlsConfig, browser, log_header_timeout, redirect,
};

/// Time HTTP/2 connections get to finish once shutdown starts.
const HTTP2_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Graceful shutdown of the connections of an `--http2` listener.
///
/// HTTP/1 and HTTP/2 connections are tracked apart, because only HTTP/2 ones need a drain timeout.
struct Drain {
    /// Cancels the TLS handshakes still in progress.
    handshakes: watch::Sender<()>,
    http1: GracefulShutdown,
    http2: GracefulShutdown,
}

/// A connection's share of a [`Drain`]. [`Drain::shutdown`] waits until it's dropped.
struct DrainWatcher {
    handshake: watch::Receiver<()>,
    http1: Watcher,
    http2: Watcher,
}

impl Drain {
    fn new() -> Self {
        Self {
            handshakes: watch::channel(()).0,
            http1: GracefulShutdown::new(),
            http2: GracefulShutdown::new(),
        }
    }

    /// Create the watcher of a new connection.
    ///
    /// Call it from the task that calls [`Drain::shutdown`], before spawning the connection task,
    /// so that a watcher is never created while shutdown starts.
    fn watcher(&self) -> DrainWatcher {
        DrainWatcher {
            handshake: self.handshakes.subscribe(),
            http1: self.http1.watcher(),
            http2: self.http2.watcher(),
        }
    }

    /// Shut down all connections and wait for them to finish.
    ///
    /// TLS handshakes are cancelled. HTTP/1 connections close once idle or after
    /// the response in progress, as on the HTTP/1 listeners.
    ///
    /// HTTP/2 connections get [`HTTP2_DRAIN_TIMEOUT`]: Hyper keeps one open until the client
    /// sends its preface or finishes its streams, which a client may never do.
    async fn shutdown(self) {
        let _ = self.handshakes.send(());

        let http2 = async {
            if tokio::time::timeout(HTTP2_DRAIN_TIMEOUT, self.http2.shutdown())
                .await
                .is_err()
            {
                tracing::warn!(
                    "http2 graceful shutdown drain timed out after {:?}, forcing connection close",
                    HTTP2_DRAIN_TIMEOUT
                );
            }
        };
        tokio::join!(self.http1.shutdown(), http2);
    }
}

/// Application protocol selected by TLS ALPN (RFC 7301 §3.2 / RFC 9113 §3.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NegotiatedProtocol {
    Http1,
    Http2,
}

/// Select the HTTP version from the negotiated TLS ALPN protocol.
///
/// Only an explicit `"h2"` negotiation selects HTTP/2; `"http/1.1"` and
/// connections without ALPN fall back to HTTP/1.1.
fn negotiated_protocol(alpn: Option<&[u8]>) -> NegotiatedProtocol {
    match alpn {
        Some(b"h2") => NegotiatedProtocol::Http2,
        _ => NegotiatedProtocol::Http1,
    }
}

/// Shared TLS acceptor and protocol builders for an `--http2` listener.
struct AlpnBuilders {
    tls_acceptor: tokio_rustls::TlsAcceptor,
    http1: Http1Builder,
    http2: Http2Builder<TokioExecutor>,
    conn_cfg: ConnConfig,
}

impl AlpnBuilders {
    fn new(tls_acceptor: tokio_rustls::TlsAcceptor, conn_cfg: &ConnConfig) -> Self {
        Self {
            tls_acceptor,
            http1: conn_cfg.http1_builder(),
            http2: conn_cfg.http2_builder(),
            conn_cfg: conn_cfg.clone(),
        }
    }

    /// Handshake TLS on `stream`, dispatch on the negotiated ALPN protocol,
    /// and drive the resulting HTTP/1.1 or HTTP/2 connection until completion or shutdown.
    async fn serve_stream<I, S, B>(
        &self,
        stream: I,
        svc: S,
        peer: Option<SocketAddr>,
        watcher: DrainWatcher,
    ) where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        S: hyper::service::Service<
                hyper::Request<hyper::body::Incoming>,
                Response = hyper::Response<B>,
            >,
        S::Future: Send + 'static,
        S::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
        B: hyper::body::Body + Send + 'static,
        B::Data: Send,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let DrainWatcher {
            handshake,
            http1,
            http2,
        } = watcher;
        let idle_timeout = self.conn_cfg.idle_timeout;
        let Some(tls_stream) =
            handshake_tls(&self.tls_acceptor, stream, peer, idle_timeout, handshake).await
        else {
            return;
        };

        let proto = negotiated_protocol(tls_stream.get_ref().1.alpn_protocol());
        let io = self.conn_cfg.io(tls_stream, peer);
        // The watcher of the other protocol is dropped first, or this connection would hold its drain.
        let res = match proto {
            NegotiatedProtocol::Http2 => {
                drop(http1);
                http2.watch(self.http2.serve_connection(io, svc)).await
            }
            NegotiatedProtocol::Http1 => {
                drop(http2);
                http1.watch(self.http1.serve_connection(io, svc)).await
            }
        };
        log_header_timeout(res, idle_timeout, peer);
    }
}

/// Complete the TLS handshake on `stream`, bounded by `idle_timeout` and
/// cancelled when `shutdown_rx` fires.
async fn handshake_tls<I>(
    tls_acceptor: &tokio_rustls::TlsAcceptor,
    stream: I,
    peer: Option<SocketAddr>,
    idle_timeout: Option<Duration>,
    mut shutdown_rx: watch::Receiver<()>,
) -> Option<tokio_rustls::server::TlsStream<I>>
where
    I: AsyncRead + AsyncWrite + Unpin,
{
    let accept = tls_acceptor.accept(stream);
    // An elapsed handshake carries the timeout it ran out of.
    let handshake = async {
        match idle_timeout {
            Some(timeout) => tokio::time::timeout(timeout, accept)
                .await
                .map_err(|_| timeout),
            None => Ok(accept.await),
        }
    };
    let res = tokio::select! {
        biased;
        _ = shutdown_rx.changed() => return None,
        res = handshake => res,
    };

    match res {
        Ok(Ok(tls_stream)) => Some(tls_stream),
        Ok(Err(err)) => {
            tracing::debug!(
                peer = peer.map(tracing::field::display),
                "tls handshake error: {:?}",
                err
            );
            None
        }
        Err(timeout) => {
            tracing::debug!(
                peer = peer.map(tracing::field::display),
                "closing connection: tls handshake not completed within {:?}",
                timeout
            );
            None
        }
    }
}

/// Run the TLS accept loop serving HTTP/2 or HTTP/1.1 per ALPN, with an optional
/// HTTP to HTTPS redirect server.
pub(super) async fn run<F: FnOnce()>(
    tcp_listener: TcpListener,
    router: RouterService,
    run_cfg: ServerRunConfig<'_>,
    cfg: TlsConfig,
    ctx: ShutdownCtx,
    _cancel_fn: F,
) -> Result {
    let tls = TlsConfigBuilder::new()
        .cert_path(&cfg.tls_cert)
        .key_path(&cfg.tls_key)
        .build()
        .with_context(|| "failed to initialize TLS probably because invalid cert or key file")?;
    let tls_acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));

    tcp_listener
        .set_nonblocking(true)
        .with_context(|| "failed to set TCP non-blocking mode")?;
    let listener = tokio::net::TcpListener::from_std(tcp_listener)
        .with_context(|| "failed to create tokio::net::TcpListener")?;

    let grace_period = ctx.grace_period;
    let shutting_down = ctx.shutting_down.clone();

    #[cfg(unix)]
    let signals =
        signals::create_signals().with_context(|| "failed to register termination signals")?;
    #[cfg(unix)]
    let handle = signals.handle();

    #[cfg(unix)]
    let cancel_recv = Arc::new(Mutex::new(ctx.cancel_recv));
    #[cfg(unix)]
    let redirect_cancel_recv = cancel_recv.clone();

    #[cfg(windows)]
    let cancel_recv = Arc::new(Mutex::new(ctx.cancel_recv));
    #[cfg(windows)]
    let redirect_cancel_recv = cancel_recv.clone();
    #[cfg(windows)]
    let ctrl_c_recv = Arc::new(Mutex::new(if !ctx.windows_service {
        Some(ctx.ctrl_c_recv)
    } else {
        None
    }));
    #[cfg(windows)]
    let redirect_ctrl_c_recv = ctrl_c_recv.clone();

    // Optional HTTP to HTTPS redirect server
    let redirect_task = redirect::maybe_spawn(
        &cfg,
        redirect_cancel_recv,
        #[cfg(windows)]
        redirect_ctrl_c_recv,
        grace_period,
        run_cfg.conn.clone(),
    )?
    .unwrap_or_else(|| tokio::spawn(async { Ok::<_, crate::Error>(()) }));
    let browser_url = browser::listener_url("https", &listener, &run_cfg);
    let conn_cfg = run_cfg.conn.clone();
    // HTTP/2 + TLS accept-loop task
    let http2_task = tokio::spawn({
        let router = router.clone();
        async move {
            let drain = Drain::new();
            let builders = Arc::new(AlpnBuilders::new(tls_acceptor, &conn_cfg));

            #[cfg(unix)]
            let shutdown =
                signals::wait_for_signals(signals, grace_period, cancel_recv, shutting_down);
            #[cfg(unix)]
            tokio::pin!(shutdown);

            #[cfg(windows)]
            let shutdown = async move {
                signals::wait_for_ctrl_c_or_cancel(
                    ctrl_c_recv,
                    cancel_recv,
                    grace_period,
                    shutting_down,
                )
                .await;
            };
            #[cfg(windows)]
            tokio::pin!(shutdown);
            loop {
                tokio::select! {
                    (result, slot) = conn_cfg.accept(listener.accept()) => {
                        let (stream, addr) = match result {
                            Ok(v) => v,
                            Err(e) => {
                                tracing::error!("failed to accept TCP connection: {:?}", e);
                                super::accept_error_backoff(&e).await;
                                continue;
                            }
                        };
                        if let Err(e) = stream.set_nodelay(true) {
                            tracing::warn!("failed to enable TCP_NODELAY for {}: {:?}", addr, e);
                        }
                        let svc = router.build(Some(addr));
                        let builders = Arc::clone(&builders);
                        let watcher = drain.watcher();
                        tokio::spawn(async move {
                            let _slot = slot;
                            builders.serve_stream(stream, svc, Some(addr), watcher).await;
                        });
                    }
                    _ = &mut shutdown => { break; }
                }
            }

            drain.shutdown().await;
            Ok::<_, crate::Error>(())
        }
    });

    tracing::info!(
        parent: tracing::info_span!(
            "Server::start_server",
            addr_str = ?run_cfg.addr_str,
            threads = ?run_cfg.threads
        ),
        "http2 server is listening on https://{}",
        run_cfg.addr_str
    );
    tracing::info!("press ctrl+c to shut down the servers");
    if let Some(url) = browser_url {
        browser::open(url);
    }

    #[cfg(windows)]
    {
        let (r0, r1) = tokio::try_join!(http2_task, redirect_task)?;
        // NOTE: Abort the Ctrl+C listener task since
        // it could still be blocked on `ctrl_c().await` when
        // shutdown was triggered programmatically (e.g. via `cancel_recv`).
        // Aborting is a no-op if it already completed
        // due to a real Ctrl+C was received.
        ctx.ctrlc_task.abort();
        r0?;
        r1?;
    }
    #[cfg(unix)]
    {
        let (r0, r1) = tokio::try_join!(http2_task, redirect_task)?;
        r0?;
        r1?;
    }

    #[cfg(unix)]
    handle.close();

    #[cfg(windows)]
    _cancel_fn();

    tracing::warn!("termination signal caught, shutting down the server execution");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        AlpnBuilders, Drain, HTTP2_DRAIN_TIMEOUT, NegotiatedProtocol, negotiated_protocol,
    };
    use crate::server::ConnConfig;
    use crate::server::tests::capture_debug_logs;
    use crate::tls::{TlsConfigBuilder, crypto_provider};
    use http::{StatusCode, Version};
    use http_body_util::Empty;
    use hyper::Request;
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
    use std::convert::Infallible;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::sync::Notify;
    use tokio_rustls::rustls::{
        ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    };

    const CERT: &str = "tests/tls/local.dev_cert.pkcs8.pem";
    const KEY: &str = "tests/tls/local.dev_key.pkcs8.pem";

    fn tls_client_config(alpn: &[&str]) -> Arc<ClientConfig> {
        #[derive(Debug)]
        struct NoVerify;

        impl ServerCertVerifier for NoVerify {
            fn verify_server_cert(
                &self,
                _end_entity: &CertificateDer<'_>,
                _intermediates: &[CertificateDer<'_>],
                _server_name: &ServerName<'_>,
                _ocsp_response: &[u8],
                _now: UnixTime,
            ) -> Result<ServerCertVerified, TlsError> {
                Ok(ServerCertVerified::assertion())
            }

            fn verify_tls12_signature(
                &self,
                _message: &[u8],
                _cert: &CertificateDer<'_>,
                _dss: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, TlsError> {
                Ok(HandshakeSignatureValid::assertion())
            }

            fn verify_tls13_signature(
                &self,
                _message: &[u8],
                _cert: &CertificateDer<'_>,
                _dss: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, TlsError> {
                Ok(HandshakeSignatureValid::assertion())
            }

            fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                vec![
                    SignatureScheme::RSA_PKCS1_SHA256,
                    SignatureScheme::RSA_PKCS1_SHA384,
                    SignatureScheme::RSA_PKCS1_SHA512,
                    SignatureScheme::ECDSA_NISTP256_SHA256,
                    SignatureScheme::ECDSA_NISTP384_SHA384,
                    SignatureScheme::ECDSA_NISTP521_SHA512,
                    SignatureScheme::RSA_PSS_SHA256,
                    SignatureScheme::RSA_PSS_SHA384,
                    SignatureScheme::RSA_PSS_SHA512,
                    SignatureScheme::ED25519,
                ]
            }
        }

        // `ClientConfig::builder()` would install a process-wide default crypto provider.
        let mut cfg = ClientConfig::builder_with_provider(crypto_provider())
            .with_safe_default_protocol_versions()
            .expect("safe default TLS protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerify))
            .with_no_client_auth();
        cfg.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
        Arc::new(cfg)
    }

    fn alpn_builders(conn_cfg: &ConnConfig) -> AlpnBuilders {
        let tls = TlsConfigBuilder::new()
            .cert_path(CERT)
            .key_path(KEY)
            .build()
            .expect("TLS config build");
        AlpnBuilders::new(tokio_rustls::TlsAcceptor::from(Arc::new(tls)), conn_cfg)
    }

    /// Spawn a server-side `serve_stream` task wired to an in-memory duplex stream.
    fn spawn_duplex_server(
        conn_cfg: ConnConfig,
    ) -> (DuplexStream, Drain, tokio::task::JoinHandle<()>) {
        spawn_held_duplex_server(conn_cfg, None)
    }

    /// Like [`spawn_duplex_server`], but each response waits for a `release` notification.
    fn spawn_held_duplex_server(
        conn_cfg: ConnConfig,
        release: Option<Arc<Notify>>,
    ) -> (DuplexStream, Drain, tokio::task::JoinHandle<()>) {
        let builders = alpn_builders(&conn_cfg);
        let drain = Drain::new();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let peer = "192.0.2.1:4321".parse().ok();
        let svc = hyper::service::service_fn(move |_req| {
            let release = release.clone();
            async move {
                if let Some(release) = release {
                    release.notified().await;
                }
                Ok::<_, Infallible>(hyper::Response::new(crate::body::empty()))
            }
        });
        let watcher = drain.watcher();
        let task = tokio::spawn(async move {
            builders.serve_stream(server, svc, peer, watcher).await;
        });
        (client, drain, task)
    }

    async fn tls_handshake_duplex(
        stream: DuplexStream,
        alpn: &[&str],
    ) -> tokio_rustls::client::TlsStream<DuplexStream> {
        let connector = tokio_rustls::TlsConnector::from(tls_client_config(alpn));
        let domain = ServerName::try_from("localhost").unwrap().to_owned();
        connector
            .connect(domain, stream)
            .await
            .expect("TLS handshake")
    }

    #[test]
    fn negotiated_protocol_selects_http2_only_for_h2() {
        assert_eq!(negotiated_protocol(Some(b"h2")), NegotiatedProtocol::Http2);
        assert_eq!(
            negotiated_protocol(Some(b"http/1.1")),
            NegotiatedProtocol::Http1
        );
        assert_eq!(negotiated_protocol(None), NegotiatedProtocol::Http1);
        assert_eq!(
            negotiated_protocol(Some(b"http/1.0")),
            NegotiatedProtocol::Http1
        );
    }

    #[tokio::test]
    async fn alpn_http1_or_none_serves_http1_request() {
        for alpn in [&["http/1.1"][..], &[][..]] {
            let (client, drain, task) = spawn_duplex_server(ConnConfig::default());
            let tls_stream = tls_handshake_duplex(client, alpn).await;
            assert_eq!(
                tls_stream.get_ref().1.alpn_protocol(),
                alpn.first().map(|proto| proto.as_bytes()),
                "unexpected ALPN for client offer {alpn:?}"
            );

            let (mut sender, conn) =
                hyper::client::conn::http1::handshake(TokioIo::new(tls_stream))
                    .await
                    .expect("HTTP/1 handshake");
            let conn = tokio::spawn(conn);

            let req = Request::builder()
                .uri("/index.htm")
                .header("host", "localhost")
                .body(Empty::<bytes::Bytes>::new())
                .unwrap();
            let resp = sender.send_request(req).await.expect("send HTTP/1 request");
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(resp.version(), Version::HTTP_11);

            drop(sender);
            let _ = conn.await;
            drain.shutdown().await;
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn alpn_h2_serves_http2_request() {
        for alpn in [&["h2"][..], &["h2", "http/1.1"][..]] {
            let (client, drain, task) = spawn_duplex_server(ConnConfig::default());
            let tls_stream = tls_handshake_duplex(client, alpn).await;
            assert_eq!(
                tls_stream.get_ref().1.alpn_protocol(),
                Some(b"h2".as_slice()),
                "expected h2 ALPN for client offer {alpn:?}"
            );

            let (mut sender, conn) = hyper::client::conn::http2::handshake(
                TokioExecutor::new(),
                TokioIo::new(tls_stream),
            )
            .await
            .expect("HTTP/2 handshake");
            let conn = tokio::spawn(conn);

            let req = Request::builder()
                .uri("https://localhost/index.htm")
                .body(Empty::<bytes::Bytes>::new())
                .unwrap();
            let resp = sender.send_request(req).await.expect("send HTTP/2 request");
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(resp.version(), Version::HTTP_2);

            drop(sender);
            let _ = conn.await;
            drain.shutdown().await;
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn alpn_http1_enforces_max_header_size() {
        // Use a limit below Hyper's 8192-byte minimum `max_buf_size` to ensure
        // `http1::Builder::max_header_size` is wired directly rather than `max_buf_size`.
        let limit = 4096usize;
        let build_head = |len: usize, complete: bool| {
            let start = b"GET / HTTP/1.1\r\nHost: localhost\r\nX-Pad: ";
            let end: &[u8] = if complete {
                b"\r\nConnection: close\r\n\r\n"
            } else {
                b""
            };
            let mut head = start.to_vec();
            head.resize(len - end.len(), b'a');
            head.extend_from_slice(end);
            head
        };

        for (complete, expected) in [
            (true, "HTTP/1.1 200 OK"),
            (false, "HTTP/1.1 431 Request Header Fields Too Large"),
        ] {
            let conn_cfg = ConnConfig {
                max_header_size: limit as u32,
                ..ConnConfig::default()
            };
            let (client, drain, task) = spawn_duplex_server(conn_cfg);
            let mut tls_stream = tls_handshake_duplex(client, &["http/1.1"]).await;
            tls_stream
                .write_all(&build_head(limit, complete))
                .await
                .expect("write HTTP/1 head");
            tls_stream.flush().await.expect("flush HTTP/1 head");

            let mut received = Vec::new();
            let mut buf = [0u8; 4096];
            let _ = tokio::time::timeout(Duration::from_secs(3), async {
                while let Ok(n @ 1..) = tls_stream.read(&mut buf).await {
                    received.extend_from_slice(&buf[..n]);
                }
            })
            .await;

            let status = String::from_utf8_lossy(&received)
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned();
            assert_eq!(status, expected, "complete={complete}");

            drop(tls_stream);
            drain.shutdown().await;
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn alpn_http1_enforces_header_read_timeout() {
        let (logs, _guard) = capture_debug_logs();
        let timeout = Duration::from_millis(200);
        let conn_cfg = ConnConfig {
            idle_timeout: Some(timeout),
            ..ConnConfig::default()
        };
        let (client, drain, task) = spawn_duplex_server(conn_cfg);
        let mut tls_stream = tls_handshake_duplex(client, &["http/1.1"]).await;

        let mut buf = [0u8; 1024];
        for byte in b"GET / HTTP/1.1\r\nHost: localhost\r\n" {
            if tls_stream.write_all(&[*byte]).await.is_err() {
                break;
            }
            let _ = tls_stream.flush().await;
            tokio::time::sleep(timeout / 4).await;
        }
        while tls_stream.read(&mut buf).await.is_ok_and(|n| n > 0) {}

        task.await.unwrap();
        drain.shutdown().await;

        let lines = logs.lines("closing connection");
        assert_eq!(lines.len(), 1, "expected one log line, got: {lines:?}");
        assert!(
            lines[0].contains("request header not received within 200ms"),
            "{}",
            lines[0]
        );
    }

    #[tokio::test]
    async fn alpn_http1_rejects_http2_preface() {
        let (client, drain, task) = spawn_duplex_server(ConnConfig::default());
        let tls_stream = tls_handshake_duplex(client, &["http/1.1"]).await;
        assert_eq!(
            tls_stream.get_ref().1.alpn_protocol(),
            Some(b"http/1.1".as_slice())
        );

        let (mut sender, conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls_stream))
                .await
                .expect("client HTTP/2 handshake setup");
        tokio::spawn(conn);

        let req = Request::builder()
            .uri("https://localhost/index.htm")
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let res = tokio::time::timeout(Duration::from_secs(2), sender.send_request(req))
            .await
            .expect("HTTP/2 request over http/1.1 ALPN should fail promptly");
        assert!(
            res.is_err(),
            "HTTP/2 preface must not be served over an http/1.1 ALPN connection"
        );

        drop(sender);
        drain.shutdown().await;
        task.await.unwrap();
    }

    #[tokio::test]
    async fn handshake_timeout_closes_silent_client() {
        let (logs, _guard) = capture_debug_logs();
        let conn_cfg = ConnConfig {
            idle_timeout: Some(Duration::from_millis(150)),
            ..ConnConfig::default()
        };
        let (mut client, drain, task) = spawn_duplex_server(conn_cfg);

        // Client never starts the TLS handshake.
        let mut buf = [0u8; 16];
        let read = tokio::time::timeout(Duration::from_secs(2), client.read(&mut buf))
            .await
            .expect("silent client was not closed within handshake timeout");
        assert!(
            matches!(read, Ok(0) | Err(_)),
            "server sent data instead of closing silent connection"
        );

        task.await.unwrap();
        drain.shutdown().await;

        let lines = logs.lines("closing connection");
        assert_eq!(lines.len(), 1, "expected one log line, got: {lines:?}");
        assert!(
            lines[0].contains("tls handshake not completed within 150ms"),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("peer=192.0.2.1:4321"), "{}", lines[0]);
    }

    #[tokio::test]
    async fn shutdown_cancels_pending_tls_handshake() {
        let conn_cfg = ConnConfig {
            idle_timeout: Some(Duration::from_secs(30)),
            ..ConnConfig::default()
        };
        let (_client, drain, task) = spawn_duplex_server(conn_cfg);

        // Yield once so the spawned task enters `handshake_tls`.
        tokio::task::yield_now().await;

        tokio::time::timeout(Duration::from_secs(2), drain.shutdown())
            .await
            .expect("pending TLS handshake blocked graceful shutdown");
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("handshake task did not exit on shutdown")
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_waits_for_http1_response_in_progress() {
        let (logs, _guard) = capture_debug_logs();
        let release = Arc::new(Notify::new());
        let (client, drain, task) =
            spawn_held_duplex_server(ConnConfig::default(), Some(release.clone()));
        let tls_stream = tls_handshake_duplex(client, &["http/1.1"]).await;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls_stream))
            .await
            .expect("HTTP/1 handshake");
        tokio::spawn(conn);

        let req = Request::builder()
            .uri("/index.htm")
            .header("host", "localhost")
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let resp = tokio::spawn(sender.send_request(req));
        // The paused clock only advances once the request waits in the service.
        tokio::time::sleep(Duration::from_millis(1)).await;

        let shutdown = tokio::spawn(drain.shutdown());
        tokio::time::sleep(HTTP2_DRAIN_TIMEOUT * 2).await;
        assert!(
            !shutdown.is_finished(),
            "shutdown did not wait for the HTTP/1 response in progress"
        );

        release.notify_one();
        let resp = resp.await.unwrap().expect("HTTP/1 response");
        assert_eq!(resp.status(), StatusCode::OK);
        shutdown.await.unwrap();
        task.await.unwrap();

        // An HTTP/1 connection must not hold the HTTP/2 drain until its timeout.
        let lines = logs.lines("drain timed out");
        assert!(lines.is_empty(), "unexpected log lines: {lines:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_waits_for_http2_only_until_drain_timeout() {
        let release = Arc::new(Notify::new());
        let (client, drain, task) =
            spawn_held_duplex_server(ConnConfig::default(), Some(release.clone()));
        let tls_stream = tls_handshake_duplex(client, &["h2"]).await;
        let (mut sender, conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls_stream))
                .await
                .expect("HTTP/2 handshake");
        tokio::spawn(conn);

        let req = Request::builder()
            .uri("https://localhost/index.htm")
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let resp = tokio::spawn(sender.send_request(req));
        // The paused clock only advances once the request waits in the service.
        tokio::time::sleep(Duration::from_millis(1)).await;

        let started = tokio::time::Instant::now();
        drain.shutdown().await;
        let waited = started.elapsed();
        assert!(
            waited >= HTTP2_DRAIN_TIMEOUT && waited < HTTP2_DRAIN_TIMEOUT * 2,
            "shutdown waited {waited:?} for the HTTP/2 response in progress"
        );
        assert!(!task.is_finished());

        release.notify_one();
        let resp = resp.await.unwrap().expect("HTTP/2 response");
        assert_eq!(resp.status(), StatusCode::OK);
        drop(sender);
        task.await.unwrap();
    }
}
