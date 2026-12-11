//! Opens the WebSocket to the dotdot bridge (ADR 0050).
//!
//! The name is resolved here and every address is checked against the endpoint's rule
//! before a byte is sent: plain `ws://` goes only to a private address. `wss://` uses the
//! same TLS setup as every other client of Pinna (`pinna_http::tls`: the image's CA
//! certificates, always verified). The token goes in the `Authorization` header, marked
//! sensitive, and never in the URL or a log line.

use std::sync::Arc;
use std::time::Duration;

use pinna_dots::{Endpoint, EndpointError};
use pinna_http::Secret;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode, header};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

/// The whole connection: name lookup, TCP, TLS and the WebSocket handshake.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The largest message accepted. dotdot sends 645-byte audio frames and short JSON.
const MAX_MESSAGE: usize = 64 * 1024;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub type Socket = WebSocketStream<Box<dyn Io>>;

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("{0}.")]
    Settings(#[from] EndpointError),
    #[error("The bridge's name didn't resolve: {0}.")]
    Resolve(std::io::Error),
    #[error("The bridge didn't accept a connection: {0}.")]
    Unreachable(std::io::Error),
    #[error("The bridge didn't answer within {} seconds.", CONNECT_TIMEOUT.as_secs())]
    Timeout,
    #[error("The bridge's certificate wasn't accepted: {0}.")]
    Tls(std::io::Error),
    #[error("The bridge refused the token. Enter the token from the bridge's .env file.")]
    TokenRejected,
    #[error("The WebSocket handshake failed: {0}.")]
    Handshake(String),
}

pub async fn connect(endpoint: &Endpoint, token: &Secret) -> Result<Socket, ConnectError> {
    tokio::time::timeout(CONNECT_TIMEOUT, connect_inner(endpoint, token))
        .await
        .map_err(|_| ConnectError::Timeout)?
}

async fn connect_inner(endpoint: &Endpoint, token: &Secret) -> Result<Socket, ConnectError> {
    let host = endpoint.host();
    let addrs: Vec<_> = tokio::net::lookup_host((host.as_str(), endpoint.port()))
        .await
        .map_err(ConnectError::Resolve)?
        .collect();
    let mut last_policy = None;
    let mut last_io = None;
    let mut tcp = None;
    for addr in addrs {
        if let Err(e) = endpoint.check_resolved(addr.ip()) {
            last_policy = Some(e);
            continue;
        }
        match TcpStream::connect(addr).await {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last_io = Some(e),
        }
    }
    let tcp = match (tcp, last_io, last_policy) {
        (Some(s), _, _) => s,
        (None, Some(e), _) => return Err(ConnectError::Unreachable(e)),
        (None, None, Some(policy)) => return Err(ConnectError::Settings(policy)),
        (None, None, None) => {
            return Err(ConnectError::Resolve(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no addresses",
            )));
        }
    };
    // 20 ms frames each way: don't let Nagle hold them back.
    let _ = tcp.set_nodelay(true);

    let io: Box<dyn Io> = if endpoint.is_tls() {
        let name = ServerName::try_from(host.clone())
            .map_err(|e| ConnectError::Tls(std::io::Error::other(e)))?;
        let tls = TlsConnector::from(Arc::new(pinna_http::tls()));
        Box::new(tls.connect(name, tcp).await.map_err(ConnectError::Tls)?)
    } else {
        Box::new(tcp)
    };

    let mut request = endpoint
        .url()
        .as_str()
        .into_client_request()
        .map_err(|e| ConnectError::Handshake(e.to_string()))?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", token.expose())).map_err(|_| {
        ConnectError::Handshake("the token has characters a header can't carry".into())
    })?;
    auth.set_sensitive(true);
    request.headers_mut().insert(header::AUTHORIZATION, auth);

    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    match client_async_with_config(request, io, Some(config)).await {
        Ok((socket, _)) => Ok(socket),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp))
            if resp.status() == StatusCode::UNAUTHORIZED =>
        {
            Err(ConnectError::TokenRejected)
        }
        Err(e) => Err(ConnectError::Handshake(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plain_websocket_to_a_public_address_is_refused_before_connecting() {
        let e = Endpoint::parse("ws://8.8.8.8:9/ws").unwrap();
        match connect(&e, &Secret::new("t")).await {
            Err(ConnectError::Settings(_)) => {}
            Err(other) => panic!("expected a settings error, got {other:?}"),
            Ok(_) => panic!("connected to a public address over plain WebSocket"),
        }
    }
}
