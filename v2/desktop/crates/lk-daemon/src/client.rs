//! Async client for the local daemon socket. A client serializes requests on its connection.

use std::path::Path;

use anyhow::{Context, bail};
use lk_proto::{
    frame::aio,
    ipc::{AppState, Command, FromDaemon, ToDaemon},
    paths,
};
use serde_json::Value;
use tokio::net::UnixStream;

use crate::wire;

pub struct Client {
    socket: UnixStream,
    next_id: u64,
    pending_state: Option<AppState>,
}

impl Client {
    pub async fn connect(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let socket = UnixStream::connect(path).await.context("Connect to the Linkable daemon")?;
        anyhow::ensure!(socket.peer_cred()?.uid() == nix::unistd::geteuid().as_raw(), "Unexpected daemon owner");
        Ok(Self { socket, next_id: 0, pending_state: None })
    }

    pub async fn connect_default() -> anyhow::Result<Self> {
        Self::connect(paths::daemon_socket()?).await
    }

    pub async fn request(&mut self, command: Command) -> anyhow::Result<Option<Value>> {
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        wire::json(&mut self.socket, &ToDaemon::Req { id, command }).await?;
        loop {
            let result = aio::read(&mut self.socket).await?.parse::<FromDaemon>()?;
            match result {
                FromDaemon::Res { id: matched, ok: true, data, .. } if matched == id => return Ok(data),
                FromDaemon::Res { id: matched, ok: false, error, .. } if matched == id => {
                    bail!("{}", error.unwrap_or_else(|| "The daemon rejected the request".into()));
                }
                FromDaemon::Res { .. } => bail!("Unexpected daemon response"),
                FromDaemon::Event { name, data } if name == "state" => self.pending_state = Some(state(data)?),
                FromDaemon::Event { .. } => {}
            }
        }
    }

    pub async fn state(&mut self) -> anyhow::Result<AppState> {
        state(self.request(Command::State {}).await?.context("Missing daemon state")?)
    }

    pub async fn subscribe(&mut self) -> anyhow::Result<AppState> {
        let data = self.request(Command::Subscribe {}).await?.context("Missing daemon state")?;
        self.pending_state = None;
        state(data)
    }

    pub async fn next_state(&mut self) -> anyhow::Result<AppState> {
        if let Some(state) = self.pending_state.take() {
            return Ok(state);
        }
        loop {
            match aio::read(&mut self.socket).await?.parse::<FromDaemon>()? {
                FromDaemon::Event { name, data } if name == "state" => return state(data),
                FromDaemon::Event { .. } => {}
                FromDaemon::Res { .. } => bail!("Unexpected daemon response"),
            }
        }
    }
}

fn state(data: Value) -> anyhow::Result<AppState> {
    serde_json::from_value(data).map_err(|_| anyhow::anyhow!("Invalid daemon state"))
}
