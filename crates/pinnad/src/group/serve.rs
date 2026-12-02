//! The satellite's TLS listener for `PeerService` (ADR 0041): port 6054 by
//! default, IPv6 with the IPv4 addresses the system accepts beside it (or
//! IPv4 alone where IPv6 is off), while Satellite group is on and the
//! satellite has its TLS key.
//!
//! pinnad terminates TLS itself, with `ring` (ADR 0041): each connection is
//! accepted, shaken with a time limit, and served by hyper over the
//! `PeerService` router. The caller's key hash and address are set on each
//! request as extensions, which the handlers read.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::Extension;
use connectrpc::PeerAddr;
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

use super::peer::{self, PeerApi};
use super::runtime::Group;
use super::tls::{Identity, KeyHash, key_hash};

/// The port `PeerService` listens on unless `pinnad.toml` says otherwise.
pub const PORT: u16 = 6054;

/// How long a caller has to finish its TLS handshake.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// The key a call's TLS handshake showed, set on each request the listener
/// serves: the handlers compare it with the sender's entry (ADR 0041).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerKey(pub KeyHash);

/// Binds `port` for calls: on IPv6, which accepts the IPv4 addresses too
/// where the system does that by default, and on IPv4 alone where IPv6 is
/// off.
pub async fn bind(port: u16) -> io::Result<TcpListener> {
    match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).await {
        Ok(listener) => Ok(listener),
        Err(_) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await,
    }
}

/// The router the listener serves: `PeerService` and nothing else.
pub fn app(api: Arc<PeerApi>) -> axum::Router {
    axum::Router::new().fallback_service(
        peer::router(api)
            .into_axum_service()
            .with_limits(peer::limits()),
    )
}

/// Serve `app` on `listener` over TLS, for as long as the task runs. A
/// connection whose handshake fails, or which shows no key, is dropped.
pub async fn serve(listener: TcpListener, app: axum::Router, tls: Arc<rustls::ServerConfig>) {
    let acceptor = TlsAcceptor::from(tls);
    loop {
        let (tcp, address) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                tracing::warn!("satellite group: accepting a call: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        tokio::spawn(connection(acceptor.clone(), app.clone(), tcp, address));
    }
}

async fn connection(acceptor: TlsAcceptor, app: axum::Router, tcp: TcpStream, address: SocketAddr) {
    let tls = match timeout(HANDSHAKE, acceptor.accept(tcp)).await {
        Ok(Ok(tls)) => tls,
        Ok(Err(e)) => {
            tracing::debug!("satellite group: a call from {address} failed its TLS handshake: {e}");
            return;
        }
        Err(_) => {
            tracing::debug!(
                "satellite group: a call from {address} didn't finish its TLS handshake"
            );
            return;
        }
    };
    // The verifier takes any key that proves itself, so a certificate is
    // always there; the handlers decide by the key it carries.
    let key = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certs| certs.first())
        .and_then(|cert| key_hash(cert.as_ref()));
    let Some(key) = key else {
        return;
    };
    let service = app
        .layer(Extension(PeerKey(key)))
        .layer(Extension(PeerAddr(address)));
    let service = TowerToHyperService::new(service.into_service::<Incoming>());
    if let Err(e) = Builder::new(TokioExecutor::new())
        .serve_connection(TokioIo::new(tls), service)
        .await
    {
        tracing::debug!("satellite group: the call from {address} ended: {e}");
    }
}

/// Listen for calls while Satellite group is on, and stop when it is off:
/// the standalone service publishes the switch after every change, and the
/// listener follows each one. A port that can't be bound is logged, and tried
/// again at the next change.
pub fn follow(group: Arc<Group>, api: Arc<PeerApi>, port: u16) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut live = group.service().live();
        let mut listening: Option<JoinHandle<()>> = None;
        loop {
            let (on, identity) = {
                let snapshot = live.borrow_and_update();
                (snapshot.group.on, snapshot.group.tls.clone())
            };
            match (on, identity, listening.is_some()) {
                (true, Some(identity), false) => match start(&identity, api.clone(), port).await {
                    Ok(task) => {
                        tracing::info!("satellite group: listening for calls on port {port}");
                        listening = Some(task);
                    }
                    Err(e) => tracing::warn!("satellite group: {e:#}"),
                },
                (false, _, true) => {
                    if let Some(task) = listening.take() {
                        task.abort();
                        tracing::info!("satellite group: no longer listening for calls");
                    }
                }
                _ => {}
            }
            if live.changed().await.is_err() {
                break;
            }
        }
        if let Some(task) = listening {
            task.abort();
        }
    })
}

async fn start(
    identity: &Identity,
    api: Arc<PeerApi>,
    port: u16,
) -> anyhow::Result<JoinHandle<()>> {
    let tls = identity.server_config()?;
    let listener = bind(port)
        .await
        .with_context(|| format!("binding the group's calls on port {port}"))?;
    Ok(tokio::spawn(serve(listener, app(api), tls)))
}
