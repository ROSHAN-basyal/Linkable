//! The daemon's durable identity and the TLS proof of possession.

use anyhow::{Context, Result, ensure};
use nix::{libc, unistd::geteuid};
use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256, PublicKeyData};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::{WebPkiSupportedAlgorithms, ring, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, UnixTime};
use rustls::server::{NoServerSessionStorage, ParsedCertificate, danger::*};
use rustls::{DigitallySignedStruct, DistinguishedName, Error, ServerConfig, SignatureScheme};
use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use tempfile::NamedTempFile;

const MAX_IDENTITY_SIZE: usize = 16 * 1024;
const KEY_NAME: &str = "identity.key";

pub(crate) struct Identity {
    pub spki: [u8; 32],
    pub server: Arc<ServerConfig>,
}

impl Identity {
    pub(crate) fn load(dir: &Path) -> Result<Self> {
        private_dir(dir).context("open private identity directory")?;
        let path = dir.join(KEY_NAME);
        let bytes = match read_identity(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => create_identity(&path)?,
            Err(e) => return Err(e).with_context(|| unusable(&path)),
        };
        Self::decode(&bytes).with_context(|| unusable(&path))
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let (len, material) = bytes.split_first_chunk::<4>().context("invalid identity header")?;
        let (key, cert) =
            material.split_at_checked(u32::from_be_bytes(*len) as usize).context("invalid identity length")?;
        let key = PrivatePkcs8KeyDer::from(key);
        let p256 = KeyPair::from_pkcs8_der_and_sign_algo(&key, &PKCS_ECDSA_P256_SHA256)?;
        let cert = CertificateDer::from(cert.to_vec());
        let spki = certificate_spki(&cert)?;
        ensure!(
            spki == lk_proto::pair::spki_hash(&p256.subject_public_key_info()),
            "identity key and certificate differ"
        );

        // Deprecated in favour of aws-lc-rs, which adds post-quantum key exchange but needs a C toolchain to build.
        #[allow(deprecated)]
        let provider = Arc::new(ring::default_provider());
        let verifier = Arc::new(DeviceCertificate(provider.signature_verification_algorithms));
        let mut server = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![cert], key.clone_key().into())?;
        server.alpn_protocols = vec![lk_proto::ALPN.to_vec()];
        server.send_tls13_tickets = 0;
        server.session_storage = Arc::new(NoServerSessionStorage {});
        Ok(Self { spki, server: Arc::new(server) })
    }
}

/// A new key would silently break every pairing, so that is for the user to decide.
fn unusable(path: &Path) -> String {
    let path = path.display();
    format!("The key of this PC cannot be used: {path}. Delete it to start over; all phones must then be paired again")
}

pub(crate) fn certificate_spki(cert: &CertificateDer<'_>) -> Result<[u8; 32]> {
    let spki = ParsedCertificate::try_from(cert)?.subject_public_key_info();
    Ok(lk_proto::pair::spki_hash(spki.as_ref()))
}

#[derive(Debug)]
struct DeviceCertificate(WebPkiSupportedAlgorithms);

impl ClientCertVerifier for DeviceCertificate {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        ParsedCertificate::try_from(cert)?;
        Ok(ClientCertVerified::assertion())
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
        verify_tls13_signature(message, cert, signature, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

fn create_identity(path: &Path) -> Result<Vec<u8>> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let cert = CertificateParams::new(vec!["linkable.local".to_owned()])?.self_signed(&key)?;
    let pkcs8 = key.serialized_der();
    // Keep the certificate and its key in one atomic update.
    let mut bytes = Vec::with_capacity(4 + pkcs8.len() + cert.der().len());
    bytes.extend_from_slice(&u32::try_from(pkcs8.len())?.to_be_bytes());
    bytes.extend_from_slice(pkcs8);
    bytes.extend_from_slice(cert.der());
    let (file, parent) = stage_write(path, &bytes)?;
    match file.persist_noclobber(path) {
        Ok(_) => parent.sync_all()?,
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            return read_identity(path).context("read concurrent identity");
        }
        Err(e) => return Err(e.error).context("persist identity"),
    }
    Ok(bytes)
}

fn read_identity(path: &Path) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o777 != 0o600 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "identity must be a private regular file"));
    }
    let mut bytes = Vec::new();
    file.take((MAX_IDENTITY_SIZE + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_IDENTITY_SIZE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "identity is too large"));
    }
    Ok(bytes)
}

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    let dir = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)?;
    let metadata = dir.metadata()?;
    if metadata.uid() != geteuid().as_raw() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the folder belongs to another user"));
    }
    if metadata.mode() & 0o777 != 0o700 {
        dir.set_permissions(Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// What became of a file that was replaced. An error instead means that the old one is still there.
#[must_use]
pub(crate) enum Replaced {
    Durable,
    /// The new contents are in place and will be read from now on, but a power cut could bring back the old ones.
    Uncertain(io::Error),
}

pub(crate) fn atomic_write(path: &Path, contents: &[u8]) -> io::Result<Replaced> {
    let (file, parent) = stage_write(path, contents)?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(match sync_dir(&parent) {
        Ok(()) => Replaced::Durable,
        Err(error) => Replaced::Uncertain(error),
    })
}

fn sync_dir(dir: &File) -> io::Result<()> {
    #[cfg(test)]
    if tests::FAIL_DIR_SYNC.get() {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    dir.sync_all()
}

fn stage_write(path: &Path, contents: &[u8]) -> io::Result<(NamedTempFile, File)> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let directory = File::open(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.as_file().set_permissions(Permissions::from_mode(0o600))?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    Ok((file, directory))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use lk_testphone::{Phone, connect_tls};
    use std::fs;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::os::unix::fs::symlink;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    thread_local! {
        /// Lets a test see what happens when the disk fails right after a rename.
        pub(crate) static FAIL_DIR_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[test]
    fn reload_preserves_key_and_certificate_and_rejects_damage() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("config");
        let first = Identity::load(&dir)?;
        let path = dir.join(KEY_NAME);
        let bytes = fs::read(&path)?;
        assert_eq!(fs::metadata(&dir)?.mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
        let second = Identity::load(&dir)?;
        assert_eq!(first.spki, second.spki);
        assert_eq!(fs::read(&path)?, bytes);
        fs::write(&path, b"damaged")?;
        assert!(Identity::load(&dir).is_err());
        assert_eq!(fs::read(&path)?, b"damaged");
        Ok(())
    }

    #[test]
    fn identity_does_not_follow_symlinks() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let outside = temp.path().join("outside");
        fs::write(&outside, b"outside")?;
        symlink(&outside, temp.path().join(KEY_NAME))?;
        assert!(Identity::load(temp.path()).is_err());
        assert_eq!(fs::read(outside)?, b"outside");
        Ok(())
    }

    #[tokio::test]
    async fn tls_uses_the_pinned_server_and_verifies_the_client_certificate() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pc = Identity::load(&temp.path().join("pc"))?;
        let phone = Phone::new("test phone")?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let client = phone.tls_config(Some(pc.spki))?;
        let (client, server) = tokio::join!(connect_tls(address, client), accepted(&listener, &pc));
        assert_eq!(client?.peer_spki()?, pc.spki);
        assert_eq!(server?, phone.spki());

        let replacement = Identity::load(&temp.path().join("replacement"))?;
        let client = phone.tls_config(Some(pc.spki))?;
        let (client, server) = tokio::join!(connect_tls(address, client), accepted(&listener, &replacement));
        assert!(client.is_err());
        assert!(server.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn tls_rejects_wrong_alpn_old_tls_and_missing_client_certificate() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pc = Identity::load(temp.path())?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let phone = Phone::new("test phone")?;

        let mut wrong_alpn = phone.tls_config(None)?.as_ref().clone();
        wrong_alpn.alpn_protocols = vec![b"linkable/1".to_vec()];
        assert_rejected(&listener, address, &pc, Arc::new(wrong_alpn)).await;

        let old = phone.tls_config_for_test(None, &[&rustls::version::TLS12], true)?;
        assert_rejected(&listener, address, &pc, old).await;

        let anonymous = phone.tls_config_for_test(None, &[&rustls::version::TLS13], false)?;
        assert_rejected(&listener, address, &pc, anonymous).await;
        Ok(())
    }

    async fn assert_rejected(
        listener: &TcpListener,
        address: SocketAddr,
        pc: &Identity,
        client: Arc<rustls::ClientConfig>,
    ) {
        // A client may finish its side before receiving the server's TLS alert.
        let (_, server) = tokio::join!(connect_tls(address, client), accepted(listener, pc));
        assert!(server.is_err());
    }

    async fn accepted(listener: &TcpListener, pc: &Identity) -> Result<[u8; 32]> {
        let (socket, _) = listener.accept().await?;
        let tls = TlsAcceptor::from(Arc::clone(&pc.server)).accept(socket).await?;
        let peer = tls.get_ref().1;
        ensure!(peer.alpn_protocol() == Some(lk_proto::ALPN));
        certificate_spki(peer.peer_certificates().and_then(|certs| certs.first()).context("missing client cert")?)
    }
}
