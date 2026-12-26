//! TCP setup, the LAN source-address check, and the interfaces used for discovery.

mod discovery;
mod watch;
pub(crate) use discovery::Discovery;
pub(crate) use watch::AddressWatch;

use nix::ifaddrs::getifaddrs;
use nix::libc;
use nix::net::if_::InterfaceFlags as Flags;
use nix::sys::socket::SockaddrStorage;
use socket2::{Domain, Protocol, Socket, TcpKeepalive, Type};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener as StdListener};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

pub(crate) async fn bind(port: u16) -> io::Result<TcpListener> {
    let listener = match bind_port(port) {
        Err(e) if port == lk_proto::DEFAULT_PORT && e.kind() == io::ErrorKind::AddrInUse => bind_port(0)?,
        result => result?,
    };
    TcpListener::from_std(listener)
}

fn bind_port(port: u16) -> io::Result<StdListener> {
    match wildcard(SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), port)) {
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EAFNOSUPPORT | libc::EPROTONOSUPPORT | libc::ENOPROTOOPT | libc::EADDRNOTAVAIL)
            ) =>
        {
            wildcard(SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port))
        }
        result => result,
    }
}

fn wildcard(addr: SocketAddr) -> io::Result<StdListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        socket.set_only_v6(false)?;
    }
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    Ok(socket.into())
}

pub(crate) fn configure(stream: &TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    socket2::SockRef::from(stream).set_tcp_user_timeout(Some(Duration::from_secs(20)))
}

/// Notice within about 40 seconds when a phone has silently gone. Not for control connections: they are open all
/// day, have their own ping, and must not wake a sleeping phone for this.
pub(crate) fn watch_peer(stream: &TcpStream) -> io::Result<()> {
    let probes =
        TcpKeepalive::new().with_time(Duration::from_secs(20)).with_interval(Duration::from_secs(5)).with_retries(4);
    socket2::SockRef::from(stream).set_tcp_keepalive(&probes)
}

/// Keep little unsent terminal output in the kernel. A slow phone should skip to the present screen instead of
/// working through megabytes of old output first.
pub(crate) fn low_latency(stream: &TcpStream) -> io::Result<()> {
    let unsent: libc::c_int = 64 * 1024;
    // SAFETY: the option takes one int, which lives through the call.
    let result = unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_NOTSENT_LOWAT,
            (&raw const unsent).cast(),
            size_of_val(&unsent) as libc::socklen_t,
        )
    };
    if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Whether a peer is on a network this PC is directly connected to. Read anew each time, so that it is right in the
/// second after a change of network too. If the addresses cannot be read, nobody is.
pub(crate) fn is_on_link(peer: IpAddr) -> bool {
    Interfaces::networks().is_ok_and(|networks| allows(&networks, peer))
}

fn allows(networks: &[Network], peer: IpAddr) -> bool {
    let peer = peer.to_canonical();
    usable(peer) && networks.iter().any(|network| network.contains(peer))
}

/// The real LAN interfaces and their addresses: where this PC announces itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Interfaces {
    advertised: BTreeMap<String, BTreeSet<IpAddr>>,
}

impl Interfaces {
    fn networks() -> io::Result<Vec<Network>> {
        Ok(getifaddrs()?
            .filter(|item| item.flags.contains(Flags::IFF_UP) && !item.flags.contains(Flags::IFF_LOOPBACK))
            .filter_map(|item| Network::new(address(item.address.as_ref()?)?, address(item.netmask.as_ref()?)?))
            .collect())
    }

    pub(crate) fn read() -> io::Result<Self> {
        let mut interfaces = Self::default();
        let mut real_lan = BTreeMap::new();
        for item in getifaddrs()? {
            if !item.flags.contains(Flags::IFF_UP) || item.flags.contains(Flags::IFF_LOOPBACK) {
                continue;
            }
            let Some(ip) = item.address.as_ref().and_then(address) else { continue };
            if !usable(ip) {
                continue;
            }
            if item.flags.contains(Flags::IFF_MULTICAST)
                && !item.flags.contains(Flags::IFF_POINTOPOINT)
                && *real_lan
                    .entry(item.interface_name.clone())
                    .or_insert_with(|| has_lan_device(Path::new("/sys/class/net"), &item.interface_name, 0))
            {
                interfaces.advertised.entry(item.interface_name).or_default().insert(ip);
            }
        }
        Ok(interfaces)
    }

    pub(crate) fn addresses(&self) -> Vec<String> {
        self.advertised
            .iter()
            .flat_map(|(name, addresses)| {
                addresses.iter().map(move |ip| match ip {
                    IpAddr::V6(ip) if ip.is_unicast_link_local() => format!("{ip}%{name}"),
                    ip => ip.to_string(),
                })
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

fn address(addr: &SockaddrStorage) -> Option<IpAddr> {
    addr.as_sockaddr_in()
        .map(|addr| IpAddr::V4(addr.ip()))
        .or_else(|| addr.as_sockaddr_in6().map(|addr| IpAddr::V6(addr.ip())))
}

fn usable(ip: IpAddr) -> bool {
    !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() && ip != IpAddr::V4(Ipv4Addr::BROADCAST)
}

#[derive(Clone, Debug)]
enum Network {
    V4 { prefix: u32, mask: u32 },
    V6 { prefix: u128, mask: u128, link_local: bool },
}

impl Network {
    fn new(ip: IpAddr, mask: IpAddr) -> Option<Self> {
        if !usable(ip) {
            return None;
        }
        match (ip, mask) {
            (IpAddr::V4(ip), IpAddr::V4(mask)) => {
                let mask = u32::from(mask);
                if mask == 0 || mask.leading_ones() != mask.count_ones() {
                    return None;
                }
                Some(Self::V4 { prefix: u32::from(ip) & mask, mask })
            }
            (IpAddr::V6(ip), IpAddr::V6(mask)) => {
                let mask = u128::from(mask);
                if mask == 0 || mask.leading_ones() != mask.count_ones() {
                    return None;
                }
                Some(Self::V6 { prefix: u128::from(ip) & mask, mask, link_local: ip.is_unicast_link_local() })
            }
            _ => None,
        }
    }

    fn contains(&self, peer: IpAddr) -> bool {
        match (self, peer) {
            (Self::V4 { prefix, mask }, IpAddr::V4(peer)) => u32::from(peer) & mask == *prefix,
            (Self::V6 { prefix, mask, link_local }, IpAddr::V6(peer)) => {
                (*link_local && peer.is_unicast_link_local()) || u128::from(peer) & mask == *prefix
            }
            _ => false,
        }
    }
}

fn has_lan_device(sysfs: &Path, name: &str, depth: u8) -> bool {
    if depth >= 8
        || ["docker", "virbr", "veth", "br-", "podman", "cni", "tailscale"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
    {
        return false;
    }
    let device = sysfs.join(name);
    // VLAN, bond and bridge interfaces can be the LAN when backed by real Ethernet or Wi-Fi.
    device.join("device").exists()
        || fs::read_dir(device).is_ok_and(|entries| {
            entries.filter_map(Result::ok).any(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_prefix("lower_"))
                    .is_some_and(|lower| has_lan_device(sysfs, lower, depth + 1))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_sources_by_subnet_and_family() -> anyhow::Result<()> {
        let networks: Vec<_> = [
            ("192.168.40.123", "255.255.255.192"),
            ("2001:db8:10:8::1", "ffff:ffff:ffff:ffff::"),
            ("fe80::1234", "ffff:ffff:ffff:ffff::"),
        ]
        .into_iter()
        .filter_map(|(ip, mask)| Network::new(ip.parse().ok()?, mask.parse().ok()?))
        .collect();
        for peer in ["192.168.40.65", "::ffff:192.168.40.65", "2001:db8:10:8::4", "fe80::4321"] {
            assert!(allows(&networks, peer.parse()?), "{peer}");
        }
        for peer in
            ["192.168.40.128", "10.0.0.2", "::ffff:127.0.0.1", "127.0.0.1", "::1", "2001:db8:10:7::4", "ff02::1"]
        {
            assert!(!allows(&networks, peer.parse()?), "{peer}");
        }
        assert!(!allows(&[], "fe80::2".parse()?));
        assert!(!is_on_link("127.0.0.1".parse()?) && !is_on_link("8.8.8.8".parse()?));
        assert!(Network::new("192.168.40.123".parse()?, "255.0.255.0".parse()?).is_none());
        assert!(Network::new("192.168.40.123".parse()?, "0.0.0.0".parse()?).is_none());
        Ok(())
    }

    #[tokio::test]
    async fn ephemeral_listener_and_socket_options() -> anyhow::Result<()> {
        let listener = bind(0).await?;
        let outgoing = TcpStream::connect((Ipv4Addr::LOCALHOST, listener.local_addr()?.port())).await?;
        let (incoming, address) = listener.accept().await?;
        assert!(address.ip().to_canonical().is_loopback());
        configure(&incoming)?;
        watch_peer(&incoming)?;
        low_latency(&incoming)?;
        assert!(incoming.nodelay()?);
        assert_eq!(socket2::SockRef::from(&incoming).tcp_user_timeout()?, Some(Duration::from_secs(20)));
        drop(outgoing);
        Ok(())
    }
}
