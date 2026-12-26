//! A scripted phone for exercising the real daemon over TLS.

mod state;
mod tls;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use lk_proto::frame::aio;
pub use lk_proto::msg::Role;
use lk_proto::msg::{ErrorCode, Hello, PairMsg, Welcome};
use lk_proto::{APP_VERSION, Frame, PROTOCOL_VERSION, pair};
use ring::rand::{SecureRandom, SystemRandom};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ServerConfig, SupportedProtocolVersion};
use serde::{Serialize, de::DeserializeOwned};
use std::fmt;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_rustls::{TlsConnector, client::TlsStream};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const FIRST_PAIR_MESSAGES_TIMEOUT: Duration = Duration::from_secs(10);
const COMPARE_TIMEOUT: Duration = Duration::from_secs(60);

pub struct Phone {
    name: String,
    key: tls::KeyMaterial,
    pin: Option<[u8; 32]>,
    store: Option<PathBuf>,
}

impl Phone {
    /// Create an in-memory phone, including a new certificate.
    pub fn new(name: impl Into<String>) -> Result<Self> {
        Ok(Self { name: name.into(), key: tls::KeyMaterial::generate()?, pin: None, store: None })
    }

    /// Keep the same phone identity and paired PC across invocations using an explicit directory.
    pub fn load(dir: &Path, name: impl Into<String>) -> Result<Self> {
        let (key, pin) = state::load(dir)?;
        Ok(Self { name: name.into(), key, pin, store: Some(dir.to_path_buf()) })
    }

    pub fn spki(&self) -> [u8; 32] {
        self.key.spki
    }

    pub fn device_id(&self) -> String {
        pair::hex(&self.spki())
    }

    pub fn pin(&self) -> Option<[u8; 32]> {
        self.pin
    }

    pub fn tls_config(&self, pin: Option<[u8; 32]>) -> Result<Arc<ClientConfig>> {
        self.tls_config_for_test(pin, &[&rustls::version::TLS13], true)
    }

    /// Build a configuration for a protocol test that changes the offered versions or certificate.
    pub fn tls_config_for_test(
        &self,
        pin: Option<[u8; 32]>,
        versions: &[&'static SupportedProtocolVersion],
        send_certificate: bool,
    ) -> Result<Arc<ClientConfig>> {
        self.key.client_config(pin, versions, send_certificate)
    }

    /// For attacks: this phone's key with the certificate of another one, which is no secret.
    pub fn forged_config(&self, victim: &Phone) -> Result<Arc<ClientConfig>> {
        self.key.forged_config(&victim.key)
    }

    /// For attacks: pretend to be a PC, with this phone's certificate.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>> {
        self.key.server_config()
    }

    /// Pairing is the only normal role that can open a session before storing a PC pin.
    pub async fn connect(&self, address: SocketAddr, role: Role) -> Result<Session> {
        ensure!(allowed_address(address.ip())?, "PC address is outside the LAN");
        let pin = match role {
            Role::Pair => None,
            _ => Some(self.pin.context("pair this phone with the PC first")?),
        };
        let mut session = connect_tls(address, self.tls_config(pin)?).await?;
        timeout(HANDSHAKE_TIMEOUT, session.hello(role, &self.name)).await??;
        Ok(session)
    }

    pub async fn begin_pair(&self, address: SocketAddr) -> Result<PendingPair> {
        let mut nonce = [0; pair::NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(|_| anyhow::anyhow!("cannot generate phone nonce"))?;
        self.begin_pair_with_nonce(address, nonce).await
    }

    /// A fixed nonce lets a test check the pairing transcript independently.
    pub async fn begin_pair_with_nonce(
        &self,
        address: SocketAddr,
        nonce: [u8; pair::NONCE_LEN],
    ) -> Result<PendingPair> {
        let mut session = self.connect(address, Role::Pair).await?;
        let pc_spki = session.peer_spki()?;
        let phone_spki = self.spki();
        let pc_nonce = timeout(FIRST_PAIR_MESSAGES_TIMEOUT, async {
            session.send_json(&PairMsg::PairCommit { commit: STANDARD.encode(pair::commit(&nonce)) }).await?;
            let pc_nonce = loop {
                match session.recv_json::<PairMsg>().await? {
                    PairMsg::PairNonce { nonce } => break decode_nonce(&nonce)?,
                    PairMsg::Unknown => continue,
                    message => return Err(pair_error(message)),
                }
            };
            session.send_json(&PairMsg::PairReveal { nonce: STANDARD.encode(nonce) }).await?;
            Ok::<_, anyhow::Error>(pc_nonce)
        })
        .await??;
        Ok(PendingPair {
            code: pair::code(&phone_spki, &pc_spki, &nonce, &pc_nonce),
            deadline: Instant::now() + COMPARE_TIMEOUT,
            phone_spki,
            pc_spki,
            session,
        })
    }
}

pub struct PendingPair {
    code: String,
    deadline: Instant,
    phone_spki: [u8; 32],
    pc_spki: [u8; 32],
    session: Session,
}

impl PendingPair {
    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn peer_spki(&self) -> [u8; 32] {
        self.pc_spki
    }

    pub async fn confirm(mut self, phone: &mut Phone) -> Result<()> {
        ensure!(self.phone_spki == phone.spki(), "pairing belongs to a different phone");
        match timeout_at(self.deadline, self.confirm_and_wait()).await {
            Ok(result) => result?,
            Err(_) => {
                let _ = timeout(HANDSHAKE_TIMEOUT, self.session.send_json(&PairMsg::PairCancel)).await;
                bail!("pairing confirmation timed out");
            }
        }
        if let Some(dir) = &phone.store {
            state::save_pin(dir, &self.pc_spki)?;
        }
        phone.pin = Some(self.pc_spki);
        Ok(())
    }

    async fn confirm_and_wait(&mut self) -> Result<()> {
        self.session.send_json(&PairMsg::PairConfirm).await?;
        let mut pc_confirmed = false;
        loop {
            match self.session.recv_json::<PairMsg>().await? {
                PairMsg::PairConfirm => pc_confirmed = true,
                PairMsg::PairDone if pc_confirmed => return Ok(()),
                PairMsg::Unknown => continue,
                message => return Err(pair_error(message)),
            }
        }
    }

    pub async fn cancel(mut self) -> Result<()> {
        timeout(HANDSHAKE_TIMEOUT, self.session.send_json(&PairMsg::PairCancel)).await?
    }
}

fn pair_error(message: PairMsg) -> anyhow::Error {
    match message {
        PairMsg::PairCancel => anyhow::anyhow!("PC cancelled pairing"),
        PairMsg::Error { code, .. } => PeerError(code).into(),
        _ => anyhow::anyhow!("unexpected pairing message"),
    }
}

fn decode_nonce(encoded: &str) -> Result<[u8; pair::NONCE_LEN]> {
    ensure!(encoded.len() == 44, "invalid PC nonce length");
    STANDARD.decode(encoded)?.try_into().map_err(|_| anyhow::anyhow!("invalid PC nonce length"))
}

#[derive(Debug)]
pub struct PeerError(pub ErrorCode);

impl fmt::Display for PeerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PC refused the request ({:?})", self.0)
    }
}

impl std::error::Error for PeerError {}

pub struct Session(TlsStream<TcpStream>);

/// Open a raw LK2 transport. Tests can supply unusual TLS settings and send manual hello frames.
pub async fn connect_tls(address: SocketAddr, config: Arc<ClientConfig>) -> Result<Session> {
    let transport = timeout(HANDSHAKE_TIMEOUT, async {
        let tcp = TcpStream::connect(address).await?;
        tcp.set_nodelay(true)?;
        TlsConnector::from(config).connect(ServerName::from(address.ip()), tcp).await
    })
    .await??;
    ensure!(transport.get_ref().1.alpn_protocol() == Some(lk_proto::ALPN), "PC did not negotiate LK2");
    Ok(Session(transport))
}

impl Session {
    pub fn peer_spki(&self) -> Result<[u8; 32]> {
        let cert = self
            .0
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certs| certs.first())
            .context("PC did not present a certificate")?;
        Ok(tls::certificate_spki(cert)?)
    }

    pub async fn hello(&mut self, role: Role, name: &str) -> Result<Welcome> {
        self.send_json(&Hello::Hello { v: PROTOCOL_VERSION, role, name: name.into(), app: APP_VERSION.into() }).await?;
        let welcome = self.recv_json().await?;
        match welcome {
            Welcome::Welcome { v: PROTOCOL_VERSION, .. } => Ok(welcome),
            Welcome::Welcome { .. } => bail!("PC returned an unsupported protocol version"),
            Welcome::Error { code, .. } => Err(PeerError(code).into()),
        }
    }

    pub async fn send(&mut self, frame: &Frame) -> Result<()> {
        Ok(aio::write(&mut self.0, frame).await?)
    }

    pub async fn send_json(&mut self, value: &impl Serialize) -> Result<()> {
        self.send(&Frame::json(value)?).await
    }

    pub async fn send_raw(&mut self, bytes: &[u8]) -> Result<()> {
        self.0.write_all(bytes).await?;
        Ok(self.0.flush().await?)
    }

    /// Reading a frame is not cancel-safe. If a deadline expires, drop the session.
    pub async fn recv(&mut self) -> Result<Frame> {
        Ok(aio::read(&mut self.0).await?)
    }

    pub async fn recv_json<T: DeserializeOwned>(&mut self) -> Result<T> {
        Ok(self.recv().await?.parse()?)
    }

    pub async fn close(&mut self) -> Result<()> {
        match self.0.shutdown().await {
            Ok(()) => Ok(()),
            Err(e) if matches!(e.kind(), ErrorKind::BrokenPipe | ErrorKind::NotConnected) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn into_stream(self) -> TlsStream<TcpStream> {
        self.0
    }
}

fn allowed_address(ip: IpAddr) -> Result<bool> {
    let ip = ip.to_canonical();
    if ip.is_unspecified() || ip.is_multicast() || ip == IpAddr::V4(std::net::Ipv4Addr::BROADCAST) {
        return Ok(false);
    }
    let private = match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    };
    if ip.is_loopback() || private {
        return Ok(true);
    }
    use nix::net::if_::InterfaceFlags as Flags;
    Ok(nix::ifaddrs::getifaddrs()?.any(|entry| {
        if !entry.flags.contains(Flags::IFF_UP) || entry.flags.contains(Flags::IFF_LOOPBACK) {
            return false;
        }
        let (Some(addr), Some(mask)) = (entry.address, entry.netmask) else { return false };
        match ip {
            IpAddr::V4(ip) => addr.as_sockaddr_in().zip(mask.as_sockaddr_in()).is_some_and(|(addr, mask)| {
                let mask = u32::from(mask.ip());
                mask != 0 && (u32::from(ip) & mask) == (u32::from(addr.ip()) & mask)
            }),
            IpAddr::V6(ip) => addr.as_sockaddr_in6().zip(mask.as_sockaddr_in6()).is_some_and(|(addr, mask)| {
                let mask = u128::from(mask.ip());
                mask != 0 && (u128::from(ip) & mask) == (u128::from(addr.ip()) & mask)
            }),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    #[tokio::test]
    async fn stores_a_pin_only_after_both_confirmations() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut phone = Phone::load(dir.path(), "test phone")?;
        let phone_nonce = [0x31; 32];
        let pc_nonce = [0x92; 32];
        for pc_confirms in [false, true] {
            let pc = tls::KeyMaterial::generate()?;
            let (server, pc_spki) = (pc.server_config()?, pc.spki);
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            let address = listener.local_addr()?;
            let task = tokio::spawn(async move {
                let (socket, _) = listener.accept().await?;
                let mut stream = TlsAcceptor::from(server).accept(socket).await?;
                let hello = aio::read(&mut stream).await?.parse()?;
                assert!(matches!(hello, Hello::Hello { role: Role::Pair, .. }));
                let welcome = Welcome::Welcome { v: PROTOCOL_VERSION, name: "PC".into(), app: APP_VERSION.into() };
                aio::write(&mut stream, &Frame::json(&welcome)?).await?;
                let commit = aio::read(&mut stream).await?.parse::<PairMsg>()?;
                assert_eq!(commit, PairMsg::PairCommit { commit: STANDARD.encode(pair::commit(&phone_nonce)) });
                let nonce = PairMsg::PairNonce { nonce: STANDARD.encode(pc_nonce) };
                aio::write(&mut stream, &Frame::json(&nonce)?).await?;
                let reveal = aio::read(&mut stream).await?.parse::<PairMsg>()?;
                assert_eq!(reveal, PairMsg::PairReveal { nonce: STANDARD.encode(phone_nonce) });
                let confirmation = aio::read(&mut stream).await?.parse::<PairMsg>()?;
                assert_eq!(confirmation, PairMsg::PairConfirm);
                if pc_confirms {
                    aio::write(&mut stream, &Frame::json(&PairMsg::PairConfirm)?).await?;
                }
                // A completion without PC confirmation must not change the phone's trust.
                aio::write(&mut stream, &Frame::json(&PairMsg::PairDone)?).await?;
                Ok::<_, anyhow::Error>(())
            });
            let pending = phone.begin_pair_with_nonce(address, phone_nonce).await?;
            assert_eq!(pending.code(), pair::code(&phone.spki(), &pc_spki, &phone_nonce, &pc_nonce));
            assert_eq!(pending.confirm(&mut phone).await.is_ok(), pc_confirms);
            let expected = pc_confirms.then_some(pc_spki);
            assert_eq!(phone.pin(), expected);
            let reopened = Phone::load(dir.path(), "test phone")?;
            assert_eq!(reopened.spki(), phone.spki());
            assert_eq!(reopened.pin(), expected);
            task.await??;
        }
        Ok(())
    }
}
