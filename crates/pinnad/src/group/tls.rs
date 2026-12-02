//! The TLS identity of a satellite in a group (ADR 0041): its own key, the
//! certificate made from it at each start, and the verifiers that let two
//! members know each other by the hash of their keys. No certificate
//! authority and no name is checked: a member's key hash, from the member
//! list, is all that identifies it.
//!
//! Every configuration names the `ring` provider, so `aws-lc-rs` never
//! reaches the build, and TLS 1.3 is the only version offered. The listener
//! and the calls are in `serve` and `client`; this module is the key, the
//! certificate and the verifiers they use.

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rcgen::{CertificateParams, KeyPair, PublicKeyData};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{CertificateError, DigitallySignedStruct, DistinguishedName, Error, SignatureScheme};
use sha2::{Digest, Sha256};

/// A satellite's identity in a group: SHA-256 of its public key's
/// SubjectPublicKeyInfo.
pub type KeyHash = [u8; 32];

/// What a server offers, and a client offers. Pinna's own client speaks
/// HTTP/1.1 only, so it offers that alone.
const SERVER_ALPN: [&[u8]; 2] = [b"h2", b"http/1.1"];
const CLIENT_ALPN: [&[u8]; 1] = [b"http/1.1"];

/// The `ring` provider, the only one pinnad builds with.
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A satellite's own TLS key, as PKCS#8. Its Debug output names no key
/// material.
#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    pkcs8: Vec<u8>,
    key_hash: KeyHash,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("key_hash", &self.key_hash)
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// A new ECDSA P-256 key from the secure random generator.
    pub fn generate() -> Result<Self> {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new())
                .map_err(|_| anyhow::anyhow!("the random generator didn't draw a TLS key"))?;
        Self::from_pkcs8(pkcs8.as_ref())
    }

    /// The identity of a key stored as PKCS#8.
    pub fn from_pkcs8(pkcs8: &[u8]) -> Result<Self> {
        let pair = key_pair(pkcs8)?;
        Ok(Self {
            pkcs8: pkcs8.to_vec(),
            key_hash: hash(&pair.subject_public_key_info()),
        })
    }

    /// The key as PKCS#8, to store in `secrets.toml`.
    pub fn pkcs8(&self) -> &[u8] {
        &self.pkcs8
    }

    /// This satellite's identity in a group.
    pub fn key_hash(&self) -> KeyHash {
        self.key_hash
    }

    /// The certificate made from the key, self-signed. Its names and dates
    /// mean nothing: no verifier here reads them.
    pub fn certificate(&self) -> Result<CertificateDer<'static>> {
        let pair = key_pair(&self.pkcs8)?;
        let certificate = CertificateParams::new(vec!["pinna".to_owned()])
            .and_then(|params| params.self_signed(&pair))
            .context("making the satellite's TLS certificate")?;
        Ok(certificate.der().clone())
    }

    fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.pkcs8.clone()).into()
    }

    /// The listener's configuration: TLS 1.3, and a key from every caller
    /// that proves it holds one. The handlers decide by the key hash.
    pub fn server_config(&self) -> Result<Arc<rustls::ServerConfig>> {
        let mut config = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(Arc::new(AnyClient(provider())))
            .with_single_cert(vec![self.certificate()?], self.private_key())?;
        config.alpn_protocols = SERVER_ALPN.iter().map(|p| p.to_vec()).collect();
        Ok(Arc::new(config))
    }

    /// A caller's configuration, presenting this key. With `expect`, the
    /// handshake fails unless the member's key hash is that one; without,
    /// any key is accepted and [`Seen`] records the hash it showed.
    pub fn client_config(
        &self,
        expect: Option<KeyHash>,
    ) -> Result<(Arc<rustls::ClientConfig>, Seen)> {
        let seen = Seen::default();
        let verifier = PinnedServer {
            expect,
            seen: seen.clone(),
            provider: provider(),
        };
        let mut config = rustls::ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_client_auth_cert(vec![self.certificate()?], self.private_key())?;
        config.alpn_protocols = CLIENT_ALPN.iter().map(|p| p.to_vec()).collect();
        Ok((Arc::new(config), seen))
    }
}

/// The key hash a handshake showed, as its verifier recorded it. Empty
/// until a handshake got as far as the certificate.
#[derive(Clone, Debug, Default)]
pub struct Seen(Arc<Mutex<Option<KeyHash>>>);

impl Seen {
    pub fn get(&self) -> Option<KeyHash> {
        *self.0.lock().unwrap()
    }
}

fn key_pair(pkcs8: &[u8]) -> Result<KeyPair> {
    KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(pkcs8.to_vec()),
        &rcgen::PKCS_ECDSA_P256_SHA256,
    )
    .context("reading the satellite's TLS key")
}

fn hash(spki: &[u8]) -> KeyHash {
    Sha256::digest(spki).into()
}

/// The key hash of the certificate `cert`: SHA-256 of the SubjectPublicKeyInfo
/// it carries. `None` when the certificate doesn't parse.
pub fn key_hash(cert: &[u8]) -> Option<KeyHash> {
    spki(cert).map(hash)
}

/// The SubjectPublicKeyInfo DER in an X.509 certificate, read from its
/// structure alone: the certificate, its to-be-signed part, an optional
/// version, then the serial number, signature, issuer, validity and subject.
/// Anything else, trailing bytes included, is `None`.
fn spki(cert: &[u8]) -> Option<&[u8]> {
    let (certificate, rest) = tlv(cert)?;
    if certificate.tag != 0x30 || !rest.is_empty() {
        return None;
    }
    let (tbs, _) = tlv(certificate.body)?;
    if tbs.tag != 0x30 {
        return None;
    }
    let mut fields = tbs.body;
    let (first, after) = tlv(fields)?;
    if first.tag == 0xa0 {
        fields = after;
    }
    for _ in 0..5 {
        fields = tlv(fields)?.1;
    }
    let (spki, _) = tlv(fields)?;
    (spki.tag == 0x30).then_some(spki.whole)
}

/// One DER element: its tag, its whole encoding and its contents.
struct Tlv<'a> {
    tag: u8,
    whole: &'a [u8],
    body: &'a [u8],
}

/// The element at the start of `input`, and the bytes after it. Only
/// definite lengths, in their shortest form, as DER requires.
fn tlv(input: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    let tag = *input.first()?;
    let first = *input.get(1)?;
    let (header, len) = match first {
        0..=0x7f => (2, usize::from(first)),
        0x81..=0x84 => {
            let count = usize::from(first & 0x7f);
            let bytes = input.get(2..2 + count)?;
            if bytes[0] == 0 {
                return None;
            }
            let len = bytes
                .iter()
                .fold(0usize, |len, b| (len << 8) | usize::from(*b));
            if len < 0x80 {
                return None;
            }
            (2 + count, len)
        }
        _ => return None,
    };
    let end = header.checked_add(len)?;
    let whole = input.get(..end)?;
    Some((
        Tlv {
            tag,
            whole,
            body: &whole[header..],
        },
        &input[end..],
    ))
}

/// The verifier a caller's handshake runs against a member: the member's
/// certificate must carry the expected key hash, when one is given, and
/// the handshake's signature must verify under the key that certificate
/// carries.
#[derive(Debug)]
struct PinnedServer {
    expect: Option<KeyHash>,
    seen: Seen,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedServer {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let hash =
            key_hash(end_entity).ok_or(Error::InvalidCertificate(CertificateError::BadEncoding))?;
        if self.expect.is_some_and(|expect| expect != hash) {
            return Err(Error::General(
                "the member's key isn't the one pinned".into(),
            ));
        }
        *self.seen.0.lock().unwrap() = Some(hash);
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The verifier of the listener: a caller's certificate is accepted when
/// it carries a key and the handshake's signature verifies under it. Which
/// key that is, the handlers decide.
#[derive(Debug)]
struct AnyClient(Arc<CryptoProvider>);

impl ClientCertVerifier for AnyClient {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        key_hash(end_entity)
            .map(|_| ClientCertVerified::assertion())
            .ok_or(Error::InvalidCertificate(CertificateError::BadEncoding))
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> Identity {
        Identity::generate().unwrap()
    }

    #[test]
    fn the_key_hash_is_the_same_for_the_key_and_every_certificate_made_from_it() {
        let key = identity();
        let restarted = Identity::from_pkcs8(key.pkcs8()).unwrap();
        assert_eq!(restarted.key_hash(), key.key_hash());
        let first = key.certificate().unwrap();
        // A new certificate at each start, the same key inside.
        let second = restarted.certificate().unwrap();
        assert_eq!(key_hash(&first), Some(key.key_hash()));
        assert_eq!(key_hash(&second), Some(key.key_hash()));
        assert_ne!(identity().key_hash(), key.key_hash());
    }

    #[test]
    fn the_hash_is_the_sha256_of_the_spki_in_the_certificate() {
        let key = identity();
        let pair = key_pair(key.pkcs8()).unwrap();
        let expected = pair.subject_public_key_info();
        let cert = key.certificate().unwrap();
        assert_eq!(self::spki(&cert), Some(expected.as_slice()));
        assert_eq!(key.key_hash(), hash(&expected));
    }

    #[test]
    fn a_certificate_that_doesnt_parse_has_no_key_hash() {
        let cert = identity().certificate().unwrap();
        assert!(key_hash(&cert[..cert.len() - 1]).is_none());
        let mut trailing = cert.to_vec();
        trailing.push(0);
        assert!(key_hash(&trailing).is_none());
        assert!(key_hash(b"not a certificate").is_none());
        assert!(key_hash(&[]).is_none());
    }

    #[test]
    fn a_pinned_caller_accepts_its_member_and_rejects_another() {
        let member = identity();
        let other = identity();
        let cert = member.certificate().unwrap();
        let name = ServerName::try_from("pinna").unwrap();
        let verify = |expect| {
            let seen = Seen::default();
            let verifier = PinnedServer {
                expect,
                seen: seen.clone(),
                provider: provider(),
            };
            let result = verifier.verify_server_cert(&cert, &[], &name, &[], UnixTime::now());
            (result.is_ok(), seen.get())
        };
        assert_eq!(
            verify(Some(member.key_hash())),
            (true, Some(member.key_hash()))
        );
        // A key the member list doesn't pin is refused, and nothing is seen.
        let (ok, _) = verify(Some(other.key_hash()));
        assert!(!ok);
        // Trust on first use takes any key and records it.
        assert_eq!(verify(None), (true, Some(member.key_hash())));
    }

    #[test]
    fn the_listener_accepts_a_caller_that_proves_a_key_and_nothing_else() {
        let caller = identity();
        let cert = caller.certificate().unwrap();
        let verifier = AnyClient(provider());
        assert!(
            verifier
                .verify_client_cert(&cert, &[], UnixTime::now())
                .is_ok()
        );
        assert!(
            verifier
                .verify_client_cert(
                    &CertificateDer::from(cert[..10].to_vec()),
                    &[],
                    UnixTime::now()
                )
                .is_err()
        );
    }

    #[test]
    fn a_configuration_pins_tls_13_on_the_ring_provider() {
        let key = identity();
        let server = key.server_config().unwrap();
        assert_eq!(
            server.alpn_protocols,
            [b"h2".to_vec(), b"http/1.1".to_vec()]
        );
        let (client, seen) = key.client_config(Some(key.key_hash())).unwrap();
        assert_eq!(client.alpn_protocols, [b"http/1.1".to_vec()]);
        assert_eq!(seen.get(), None);
    }
}
