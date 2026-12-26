//! The LK2 contract in code. See `docs/PROTOCOL.md`; the two must always agree.

pub mod frame;
pub mod ipc;
pub mod msg;
pub mod pair;
pub mod paths;
pub mod text;

pub use frame::{Frame, FrameError, MAX_PAYLOAD, kind};

pub const PROTOCOL_VERSION: u32 = 2;
pub const DEFAULT_PORT: u16 = 47820;
pub const ALPN: &[u8] = b"linkable/2";
pub const SERVICE_TYPE: &str = "_linkable2._tcp.local.";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Desktop application id: the `.desktop` file, icon and D-Bus names all use it.
pub const APP_ID: &str = "dev.linkable.Linkable";
/// Set inside every shared terminal, so `linkable` can tell it is already shared.
pub const TERM_ID_ENV: &str = "LINKABLE_TERM_ID";
