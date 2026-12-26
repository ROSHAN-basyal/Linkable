//! Messages between the phone, the PC and terminal hosts (PROTOCOL.md 1.2 to 5).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Pair,
    Control,
    Term,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NotPaired,
    PairingClosed,
    Busy,
    Version,
    BadRequest,
    NotFound,
    NotAllowed,
    Internal,
}

/// First frame of the phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Hello {
    Hello { v: u32, role: Role, name: String, app: String },
}

/// First answer of the PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Welcome {
    Welcome { v: u32, name: String, app: String },
    Error { code: ErrorCode, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum PairMsg {
    PairCommit {
        commit: String,
    },
    PairNonce {
        nonce: String,
    },
    PairReveal {
        nonce: String,
    },
    PairConfirm,
    PairCancel,
    PairDone,
    Error {
        code: ErrorCode,
        message: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermKind {
    Shell,
    Ai,
    Program,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermInfo {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub program: String,
    pub kind: TermKind,
    pub created: u64,
    pub cols: u16,
    pub rows: u16,
    pub pc_open: bool,
    pub busy: bool,
    pub attention: bool,
    /// Whether the PC terminal has a dark background, so the phone can match it.
    #[serde(default)]
    pub dark: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    NeedsInput,
    Finished,
    Bell,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Perms {
    pub notifications: bool,
    pub files: bool,
    pub terminals: bool,
}

impl Default for Perms {
    fn default() -> Self {
        Self { notifications: true, files: true, terminals: true }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifPost {
    pub seq: u64,
    pub key: String,
    pub app: String,
    pub package: String,
    pub title: String,
    #[serde(default)]
    pub conversation: Option<String>,
    pub text: String,
    pub time: u64,
    pub popup: bool,
    #[serde(default)]
    pub reply: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub icon_png: Option<String>,
}

/// Notification text must never reach a log.
impl std::fmt::Debug for NotifPost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NotifPost(seq={}, package={}, popup={})", self.seq, self.package, self.popup)
    }
}

/// Everything on a `control` connection, both directions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Control {
    Ping {
        n: u64,
    },
    Pong {
        n: u64,
    },
    Bye,
    Unpair,
    Error {
        code: ErrorCode,
        message: String,
    },

    // PC to phone
    Perms(Perms),
    IconsHave {
        hashes: Vec<String>,
    },
    Terms {
        list: Vec<TermInfo>,
    },
    NotifAck {
        seq: u64,
    },
    NotifReply {
        req: u64,
        key: String,
        action: String,
        text: Secret,
    },
    TermAlert {
        id: String,
        term: String,
        kind: AlertKind,
        title: String,
        body: String,
        time: u64,
    },
    TermAlertClear {
        term: String,
    },
    FileOffer {
        id: String,
        name: String,
        size: u64,
        mime: String,
        mtime: u64,
    },

    // Phone to PC
    NotifPost(NotifPost),
    NotifRemove {
        key: String,
    },
    NotifReplyResult {
        req: u64,
        ok: bool,
        #[serde(default)]
        error: Option<String>,
    },
    TermAlertAck {
        id: String,
    },
    TermEnd {
        term: String,
    },
    AgentReady,
    AgentAnswer {
        id: String,
        #[serde(default)]
        choice: Option<String>,
        #[serde(default)]
        text: Option<Secret>,
    },

    // Agent messages from the PC to a phone that advertised support.
    AgentNotice {
        id: String,
        term: Option<String>,
        title: Secret,
        body: Secret,
    },
    AgentQuestion {
        id: String,
        term: Option<String>,
        prompt: Secret,
        choices: Vec<AgentChoice>,
        allow_text: bool,
    },
    AgentQuestionClear {
        id: String,
    },

    // Either way
    FileCancel {
        id: String,
    },

    #[serde(other)]
    Unknown,
}

/// Text the user wrote. It serializes normally but never shows in `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentChoice {
    pub id: String,
    pub label: Secret,
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secret({} bytes)", self.0.len())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewerKind {
    Pc,
    Phone,
    Observer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    You,
    Pc,
    Phone,
    None,
}

/// First frame on a `term` connection after `welcome`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum PhoneAttach {
    Attach { term: String, cols: u16, rows: u16 },
}

/// JSON messages from a viewer to a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToHost {
    Attach {
        viewer: ViewerKind,
        cols: u16,
        rows: u16,
    },
    Resize {
        cols: u16,
        rows: u16,
    },
    Take,
    Release,
    Share {
        enabled: bool,
    },
    End {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        shared_only: bool,
    },
    #[serde(other)]
    Unknown,
}

/// JSON messages from a host to a viewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromHost {
    Size {
        cols: u16,
        rows: u16,
        owner: Owner,
    },
    Meta {
        #[serde(flatten)]
        info: TermInfo,
        /// How long ago someone typed on the PC; `None` if never.
        #[serde(default)]
        pc_typed_ago_ms: Option<u64>,
        /// Changes when the PC types, independently of the terminal dimensions.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pc_input: Option<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private: bool,
    },
    Sharing {
        enabled: bool,
    },
    Alert {
        kind: AlertKind,
        title: String,
        body: String,
        time: u64,
    },
    AlertClear,
    Exit {
        code: i32,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    #[serde(other)]
    Unknown,
}

/// Everything on a `file` connection, both directions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FileMsg {
    FilePush {
        id: String,
        name: String,
        #[serde(default)]
        size: Option<u64>,
        mime: String,
        mtime: u64,
    },
    FileGo {
        offset: u64,
    },
    FilePull {
        id: String,
        offset: u64,
    },
    FileInfo {
        id: String,
        name: String,
        size: u64,
        mime: String,
        mtime: u64,
        offset: u64,
    },
    FileEnd {
        sha256: String,
    },
    FileDone {
        #[serde(default)]
        name: Option<String>,
    },
    FileBad {
        reason: BadFile,
    },
    FileCancel {
        id: String,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BadFile {
    Hash,
    Size,
    Disk,
}

/// SNAPSHOT payload header (PROTOCOL.md 4.2).
pub const SNAPSHOT_MORE: u16 = 0x8000;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn unknown_types_and_fields_are_ignored() {
        assert_eq!(serde_json::from_str::<Control>(r#"{"t":"from_the_future","x":1}"#).unwrap(), Control::Unknown);
        assert_eq!(
            serde_json::from_str::<Control>(r#"{"t":"ping","n":3,"extra":true}"#).unwrap(),
            Control::Ping { n: 3 }
        );
    }

    #[test]
    fn missing_required_field_fails() {
        assert!(serde_json::from_str::<Control>(r#"{"t":"ping"}"#).is_err());
    }

    /// Every example in docs/vectors.json must parse to a known message and survive a round trip.
    #[test]
    fn shared_message_examples() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!("../../../../docs/vectors.json")).unwrap();
        fn check<T: Serialize + serde::de::DeserializeOwned>(list: &serde_json::Value) {
            let list = list.as_array().unwrap();
            assert!(!list.is_empty());
            for example in list {
                let parsed: T = serde_json::from_value(example.clone()).unwrap();
                assert_eq!(&serde_json::to_value(&parsed).unwrap(), example, "changed in a round trip");
            }
        }
        let messages = &vectors["messages"];
        check::<Hello>(&messages["hello"]);
        check::<Welcome>(&messages["welcome"]);
        check::<PairMsg>(&messages["pair"]);
        check::<Control>(&messages["control"]);
        check::<PhoneAttach>(&messages["attach"]);
        check::<ToHost>(&messages["to_host"]);
        check::<FromHost>(&messages["from_host"]);
        check::<FileMsg>(&messages["file"]);
    }

    #[test]
    fn private_text_is_not_in_debug_output() {
        let reply =
            Control::NotifReply { req: 1, key: "k".into(), action: "a".into(), text: Secret("my secret".into()) };
        assert!(!format!("{reply:?}").contains("secret text") && !format!("{reply:?}").contains("my secret"));
    }
}
