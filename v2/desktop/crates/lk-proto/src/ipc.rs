//! The daemon's local socket (PROTOCOL.md 7).

use crate::msg::{Perms, TermInfo};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToDaemon {
    Req {
        id: u64,
        #[serde(flatten)]
        command: Command,
    },
}

/// `{"cmd":"unpair","args":{"phone":"…"}}`
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum Command {
    State {},
    Subscribe {},
    PairOpen {},
    PairClose {},
    PairConfirm {
        attempt: String,
    },
    PairCancel {
        attempt: String,
    },
    Unpair {
        phone: String,
    },
    SetPerm {
        phone: String,
        perm: Perm,
        on: bool,
    },
    SendFiles {
        #[serde(default)]
        phone: Option<String>,
        paths: Vec<String>,
    },
    CancelTransfer {
        id: String,
    },
    ClearTransfers {},
    TermAdded {
        id: String,
    },
    TermEnd {
        id: String,
    },
    NotifReply {
        key: String,
        text: String,
    },
    ClearRecent {},
    AgentStatus {},
    AgentNotify {
        term: Option<String>,
        title: crate::msg::Secret,
        body: crate::msg::Secret,
    },
    AgentAsk {
        term: Option<String>,
        prompt: crate::msg::Secret,
        choices: Vec<crate::msg::AgentChoice>,
        allow_text: bool,
        timeout_seconds: u32,
    },
    AgentPoll {
        id: String,
    },
    AgentCancel {
        id: String,
    },
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = serde_json::to_value(self).ok().and_then(|v| v["cmd"].as_str().map(str::to_owned));
        write!(f, "Command({})", name.unwrap_or_default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Perm {
    Notifications,
    Files,
    Terminals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromDaemon {
    Res {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Event {
        name: String,
        data: serde_json::Value,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppState {
    pub name: String,
    pub version: String,
    pub port: u16,
    pub addresses: Vec<String>,
    pub phones: Vec<Phone>,
    pub pairing: Pairing,
    pub terms: Vec<TermInfo>,
    pub transfers: Vec<Transfer>,
    pub recent: Vec<Recent>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Phone {
    pub id: String,
    pub name: String,
    pub online: bool,
    #[serde(default)]
    pub unsaved: bool,
    pub last_seen: Option<u64>,
    pub address: Option<String>,
    pub perms: Perms,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairStage {
    #[default]
    Waiting,
    Compare,
    Confirmed,
    Done,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pairing {
    pub open: bool,
    pub until: Option<u64>,
    pub stage: PairStage,
    /// Names the attempt on the screen; a decision must quote it.
    #[serde(default)]
    pub attempt: Option<String>,
    pub code: Option<String>,
    pub phone_name: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    ToPhone,
    ToPc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    Waiting,
    Active,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transfer {
    pub id: String,
    pub phone: String,
    pub dir: Direction,
    pub name: String,
    pub size: Option<u64>,
    pub done: u64,
    pub state: TransferState,
    pub error: Option<String>,
    pub path: Option<String>,
    #[serde(default)]
    pub opens: bool,
    pub time: u64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    /// Names this item. Never used again, not even after a restart of the daemon.
    pub key: String,
    /// The same for all items of one conversation on one phone, otherwise opaque.
    pub chat: String,
    pub app: String,
    pub title: String,
    pub text: String,
    pub time: u64,
    pub missed: bool,
    pub can_reply: bool,
    pub icon_path: Option<String>,
    pub phone: String,
}

impl std::fmt::Debug for Recent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Recent(app={}, missed={})", self.app, self.missed)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn request_shape() {
        let raw = r#"{"t":"req","id":4,"cmd":"set_perm","args":{"phone":"ab","perm":"files","on":false}}"#;
        let parsed: ToDaemon = serde_json::from_str(raw).unwrap();
        let ToDaemon::Req { id, command } = &parsed;
        assert_eq!((*id, command), (4, &Command::SetPerm { phone: "ab".into(), perm: Perm::Files, on: false }));
        assert_eq!(serde_json::to_string(&parsed).unwrap(), raw);
        let state: ToDaemon = serde_json::from_str(r#"{"t":"req","id":1,"cmd":"state","args":{}}"#).unwrap();
        assert_eq!(state, ToDaemon::Req { id: 1, command: Command::State {} });
    }

    #[test]
    fn reply_text_is_not_in_debug_output() {
        let command = Command::NotifReply { key: "k".into(), text: "hidden words".into() };
        assert_eq!(format!("{command:?}"), "Command(notif_reply)");
    }
}
