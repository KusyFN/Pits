//! The bridge address the owner enters, and where an unencrypted connection may go
//! (ADR 0050).
//!
//! dotdot's bridge speaks plain `ws://`. The bearer token and the microphone audio cross the
//! network in the clear on such a connection, so Pinna opens `ws://` only to an address on a
//! private network: loopback, the RFC 1918 ranges, link-local, IPv6 unique local, and the
//! ranges Tailscale assigns (100.64.0.0/10 and fd7a:115c:a1e0::/48), where WireGuard encrypts
//! the traffic. Anything else needs `wss://`, whose certificate is always verified. The check
//! runs on the resolved address, not the name, so a public DNS answer for a `.local` name
//! cannot pass it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use thiserror::Error;
use url::Url;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EndpointError {
    #[error("Bridge URL is not a valid URL: {0}")]
    Invalid(String),
    #[error("Bridge URL must start with ws:// or wss://")]
    Scheme,
    #[error("Bridge URL needs a host name or address")]
    NoHost,
    #[error(
        "Bridge URL must not contain a user name or password; enter the token in its own field"
    )]
    Credentials,
    #[error("Bridge URL must not contain a fragment")]
    Fragment,
    #[error(
        "{0} is not on a private network. Use wss:// for a bridge outside your LAN or Tailscale network"
    )]
    PlainTextToPublic(IpAddr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    url: Url,
}

impl Endpoint {
    /// Parses and checks the owner's bridge URL. An empty path becomes dotdot's `/ws`.
    pub fn parse(raw: &str) -> Result<Self, EndpointError> {
        let mut url = Url::parse(raw.trim()).map_err(|e| EndpointError::Invalid(e.to_string()))?;
        if !matches!(url.scheme(), "ws" | "wss") {
            return Err(EndpointError::Scheme);
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err(EndpointError::NoHost);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(EndpointError::Credentials);
        }
        if url.fragment().is_some() {
            return Err(EndpointError::Fragment);
        }
        if url.path().is_empty() || url.path() == "/" {
            url.set_path("/ws");
        }
        Ok(Self { url })
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    pub fn is_tls(&self) -> bool {
        self.url.scheme() == "wss"
    }

    /// The host as TLS and the `Host` header need it: a name, or an address without brackets.
    pub fn host(&self) -> String {
        match self.url.host() {
            Some(url::Host::Ipv6(a)) => a.to_string(),
            Some(h) => h.to_string(),
            None => String::new(),
        }
    }

    pub fn port(&self) -> u16 {
        self.url
            .port_or_known_default()
            .unwrap_or(if self.is_tls() { 443 } else { 80 })
    }

    /// Whether a connection to `addr` may go ahead. Always true for `wss://`.
    pub fn check_resolved(&self, addr: IpAddr) -> Result<(), EndpointError> {
        if self.is_tls() || is_private(addr) {
            Ok(())
        } else {
            Err(EndpointError::PlainTextToPublic(addr))
        }
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.url.as_str())
    }
}

/// Whether `addr` belongs to a network that stays inside the home or the tailnet.
pub fn is_private(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(a) => is_private_v4(a),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => is_private_v4(v4),
            None => is_private_v6(a),
        },
    }
}

fn is_private_v4(a: Ipv4Addr) -> bool {
    let [first, second, ..] = a.octets();
    // 100.64.0.0/10: carrier-grade NAT space, which Tailscale uses for its addresses.
    let tailscale = first == 100 && (64..128).contains(&second);
    a.is_loopback() || a.is_private() || a.is_link_local() || tailscale
}

fn is_private_v6(a: Ipv6Addr) -> bool {
    let seg = a.segments();
    let unique_local = seg[0] & 0xfe00 == 0xfc00;
    let link_local = seg[0] & 0xffc0 == 0xfe80;
    // fd7a:115c:a1e0::/48 is inside fc00::/7 already; named for the reader.
    let tailscale = seg[0] == 0xfd7a && seg[1] == 0x115c && seg[2] == 0xa1e0;
    a.is_loopback() || unique_local || link_local || tailscale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_dotdots_path_and_keeps_an_explicit_one() {
        let e = Endpoint::parse("ws://192.168.1.10:8765").unwrap();
        assert_eq!(e.url().as_str(), "ws://192.168.1.10:8765/ws");
        let e = Endpoint::parse("wss://bridge.example.ts.net/dots").unwrap();
        assert_eq!(e.url().path(), "/dots");
        assert_eq!(e.port(), 443);
        assert_eq!(e.host(), "bridge.example.ts.net");
    }

    #[test]
    fn refuses_other_schemes_credentials_and_fragments() {
        assert_eq!(
            Endpoint::parse("http://10.0.0.2:8765/ws"),
            Err(EndpointError::Scheme)
        );
        assert_eq!(
            Endpoint::parse("ws://user:pw@10.0.0.2/ws"),
            Err(EndpointError::Credentials)
        );
        assert_eq!(
            Endpoint::parse("ws://10.0.0.2/ws#x"),
            Err(EndpointError::Fragment)
        );
        assert!(matches!(
            Endpoint::parse("not a url"),
            Err(EndpointError::Invalid(_))
        ));
    }

    #[test]
    fn plain_websocket_goes_only_to_private_addresses() {
        let e = Endpoint::parse("ws://bridge.local:8765").unwrap();
        for ok in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.0.5",
            "169.254.1.1",
            "100.101.102.103",
            "::1",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "::ffff:192.168.1.2",
        ] {
            assert!(e.check_resolved(ok.parse().unwrap()).is_ok(), "{ok}");
        }
        for public in ["8.8.8.8", "100.128.0.1", "2001:db8::1", "::ffff:1.1.1.1"] {
            assert!(
                matches!(
                    e.check_resolved(public.parse().unwrap()),
                    Err(EndpointError::PlainTextToPublic(_))
                ),
                "{public}"
            );
        }
    }

    #[test]
    fn tls_may_go_anywhere() {
        let e = Endpoint::parse("wss://bridge.example.com").unwrap();
        assert!(e.check_resolved("8.8.8.8".parse().unwrap()).is_ok());
    }

    #[test]
    fn ipv6_host_has_no_brackets() {
        let e = Endpoint::parse("ws://[fd7a:115c:a1e0::5]:8765/ws").unwrap();
        assert_eq!(e.host(), "fd7a:115c:a1e0::5");
        assert_eq!(e.port(), 8765);
    }
}
