use anyhow::{Context, Result, ensure};
use lk_proto::pair::spki_hash;
use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256, PublicKeyData};
use rustls::client::{ResolvesClientCert, Resumption, danger::*};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, ring, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::sign::CertifiedKey;
use rustls::{ClientConfig, DigitallySignedStruct, Error, ServerConfig, SignatureScheme, SupportedProtocolVersion};
use std::sync::Arc;

pub(super) struct KeyMaterial {
    key: PrivatePkcs8KeyDer<'static>,
    cert: CertificateDer<'static>,
    pub spki: [u8; 32],
}

impl KeyMaterial {
    pub fn generate() -> Result<Self> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let cert = CertificateParams::new(vec!["testphone.local".into()])?.self_signed(&key)?;
        let spki = certificate_spki(cert.der())?;
        Ok(Self { key: PrivatePkcs8KeyDer::from(key.serialize_der()), cert: cert.der().clone(), spki })
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let key = self.key.secret_pkcs8_der();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&u32::try_from(key.len())?.to_be_bytes());
        bytes.extend_from_slice(key);
        bytes.extend_from_slice(&self.cert);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let (len, material) = bytes.split_first_chunk::<4>().context("invalid phone identity header")?;
        let (key, cert) =
            material.split_at_checked(u32::from_be_bytes(*len) as usize).context("invalid phone identity length")?;
        let key = PrivatePkcs8KeyDer::from(key.to_vec());
        let p256 = KeyPair::from_pkcs8_der_and_sign_algo(&key, &PKCS_ECDSA_P256_SHA256)?;
        let cert = CertificateDer::from(cert.to_vec());
        let spki = certificate_spki(&cert)?;
        ensure!(spki == spki_hash(&p256.subject_public_key_info()), "phone identity key and certificate differ");
        Ok(Self { key, cert, spki })
    }

    /// Use the certificate of `victim` with our own key.
    pub fn forged_config(&self, victim: &Self) -> Result<Arc<ClientConfig>> {
        let mut config = Arc::unwrap_or_clone(self.client_config(None, &[&rustls::version::TLS13], false)?);
        let key = provider().key_provider.load_private_key(self.key.clone_key().into())?;
        config.client_auth_cert_resolver =
            Arc::new(Forged(Arc::new(CertifiedKey::new(vec![victim.cert.clone()], key))));
        Ok(Arc::new(config))
    }

    /// Pretend to be a PC.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>> {
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![self.cert.clone()], self.key.clone_key().into())?;
        config.alpn_protocols = vec![lk_proto::ALPN.to_vec()];
        Ok(Arc::new(config))
    }

    pub fn client_config(
        &self,
        pin: Option<[u8; 32]>,
        versions: &[&'static SupportedProtocolVersion],
        send_certificate: bool,
    ) -> Result<Arc<ClientConfig>> {
        let provider = provider();
        let verifier = Arc::new(ServerCertificate { pin, algorithms: provider.signature_verification_algorithms });
        let builder = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)?
            .dangerous()
            .with_custom_certificate_verifier(verifier);
        let mut client = if send_certificate {
            builder.with_client_auth_cert(vec![self.cert.clone()], self.key.clone_key().into())?
        } else {
            builder.with_no_client_auth()
        };
        client.alpn_protocols = vec![lk_proto::ALPN.to_vec()];
        client.resumption = Resumption::disabled();
        Ok(Arc::new(client))
    }
}

/// Presents a certificate whatever the key is, which a normal client configuration refuses to do.
#[derive(Debug)]
struct Forged(Arc<CertifiedKey>);

impl ResolvesClientCert for Forged {
    fn resolve(&self, _hints: &[&[u8]], _schemes: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }

    fn has_certs(&self) -> bool {
        true
    }
}

/// The same one as the daemon uses. Deprecated because it has no post-quantum key exchange.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

pub(super) fn certificate_spki(cert: &CertificateDer<'_>) -> Result<[u8; 32], Error> {
    let spki = ParsedCertificate::try_from(cert)?.subject_public_key_info();
    Ok(spki_hash(spki.as_ref()))
}

#[derive(Debug)]
struct ServerCertificate {
    pin: Option<[u8; 32]>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for ServerCertificate {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let spki = certificate_spki(cert)?;
        if self.pin.is_some_and(|pin| pin != spki) {
            return Err(Error::General("PC certificate pin mismatch".into()));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 required".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        if signature.scheme != SignatureScheme::ECDSA_NISTP256_SHA256 {
            return Err(Error::General("P-256 certificate required".into()));
        }
        verify_tls13_signature(message, cert, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}
