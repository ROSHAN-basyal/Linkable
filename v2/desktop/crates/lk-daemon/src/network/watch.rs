//! Tells when the addresses of this PC change, straight from the kernel, so nothing has to poll.

use nix::sys::socket::{AddressFamily, MsgFlags, NetlinkAddr, SockFlag, SockProtocol, SockType, bind, recv, socket};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use tokio::io::unix::AsyncFd;

// From linux/rtnetlink.h.
const LINK: u32 = 0x1;
const IPV4_ADDRESS: u32 = 0x10;
const IPV6_ADDRESS: u32 = 0x100;

pub(crate) struct AddressWatch(AsyncFd<OwnedFd>);

impl AddressWatch {
    pub(crate) fn new() -> io::Result<Self> {
        let flags = SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK;
        let fd = socket(AddressFamily::Netlink, SockType::Raw, flags, SockProtocol::NetlinkRoute)?;
        bind(fd.as_raw_fd(), &NetlinkAddr::new(0, LINK | IPV4_ADDRESS | IPV6_ADDRESS))?;
        // SAFETY: an `OwnedFd` keeps naming the same open socket for as long as it lives.
        Ok(Self(unsafe { AsyncFd::register(fd) }?))
    }

    /// Waits for the next change. What changed is read elsewhere; this only empties the socket.
    pub(crate) async fn changed(&self) -> io::Result<()> {
        let mut buffer = [0; 8192];
        let mut any = false;
        loop {
            let mut ready = self.0.readable().await?;
            loop {
                match ready.try_io(|fd| Ok(recv(fd.as_raw_fd(), &mut buffer, MsgFlags::empty())?)) {
                    // Too many changes at once for the socket's buffer still means "something changed".
                    Ok(Ok(_)) => any = true,
                    Ok(Err(error)) if error.raw_os_error() == Some(nix::libc::ENOBUFS) => any = true,
                    Ok(Err(error)) if error.kind() == io::ErrorKind::Interrupted => {}
                    Ok(Err(error)) => return Err(error),
                    Err(_) => break,
                }
            }
            if any {
                return Ok(());
            }
        }
    }
}
