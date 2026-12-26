//! Everything the connections share, and the commands of the local socket.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::bail;
use lk_proto::{
    APP_VERSION, MAX_PAYLOAD,
    ipc::{AppState, Command, Perm},
    msg::{Control, ErrorCode},
    text::device_name,
};
use serde_json::{Value, json};
use tokio::{sync::oneshot, time::timeout};

use crate::{
    Change, Options,
    files::Files,
    notifications::Notifications,
    pairing::Gate,
    registry::{Outgoing, Registry, Token},
    terms::Terms,
    wire,
};

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Shared {
    pub(crate) name: String,
    pub(crate) changed: Change,
    pub(crate) registry: Arc<Registry>,
    pub(crate) pairing: Arc<Gate>,
    pub(crate) terms: Arc<Terms>,
    pub(crate) agents: Arc<crate::agents::Agents>,
    pub(crate) files: Files,
    pub(crate) notifications: Arc<Notifications>,
    addr: Mutex<(u16, Vec<String>)>,
}

impl Shared {
    pub(crate) fn new(options: &Options, port: u16, addresses: Vec<String>) -> anyhow::Result<Self> {
        let changed = Change::new();
        let registry = Arc::new(Registry::load(
            options.paths.config.join("paired-phones.json"),
            changed.clone(),
            options.clock.clone(),
        )?);
        let pairing = Arc::new(Gate::new(options.clock.clone(), changed.clone()));
        let terms = Arc::new(Terms::new(options.paths.runtime.join("terms"), changed.clone(), options.clock.clone()));
        let notifications = Arc::new(Notifications::new(options.paths.cache.clone(), changed.clone())?);
        let received = Arc::downgrade(&notifications);
        let phones = registry.clone();
        let files = Files::new(
            options.paths.downloads.clone(),
            changed.clone(),
            options.clock.clone(),
            Arc::new(move |phone, path| {
                if let Some(notifications) = received.upgrade() {
                    let name = phones.name(phone).unwrap_or_else(|| "your phone".into());
                    notifications.file(phone, &name, path);
                }
            }),
        );
        Ok(Self {
            name: device_name(&options.name),
            changed,
            agents: Arc::new(crate::agents::Agents::new(registry.clone())),
            registry,
            pairing,
            terms,
            files,
            notifications,
            addr: Mutex::new((port, addresses)),
        })
    }

    pub(crate) fn address_change(&self, port: u16, addresses: Vec<String>) {
        let mut current = self.addr.lock().unwrap_or_else(PoisonError::into_inner);
        if current.0 != port || current.1 != addresses {
            *current = (port, addresses);
            self.changed.notify();
        }
    }

    fn app_state(&self) -> AppState {
        let (port, addresses) = self.addr.lock().unwrap_or_else(PoisonError::into_inner).clone();
        AppState {
            name: self.name.clone(),
            version: APP_VERSION.into(),
            port,
            addresses,
            pairing: self.pairing.snapshot(),
            phones: self.registry.snapshot(),
            terms: self.terms.snapshot(),
            transfers: self.files.snapshot(),
            recent: self.notifications.snapshot(),
        }
    }

    pub(crate) fn snapshot(&self) -> anyhow::Result<Value> {
        let mut state = self.app_state();
        // Everything has to fit into one frame, with room for the envelope around it. The oldest go first.
        while serde_json::to_vec(&state)?.len() > MAX_PAYLOAD - 512 {
            let recent = state.recent.len() / 2;
            let transfers = state.transfers.len() / 2;
            if state.recent.is_empty() && state.transfers.is_empty() {
                return Err(wire::error(ErrorCode::Internal));
            }
            state.recent.truncate(recent);
            state.transfers.truncate(transfers);
        }
        Ok(serde_json::to_value(state)?)
    }

    /// Trust a phone after both users have confirmed. Blocking.
    pub(crate) fn pair(&self, phone: String, name: String) -> anyhow::Result<()> {
        let id = phone.clone();
        self.registry.pair(phone, name, || self.notifications.revoke(&id))
    }

    /// `by` is the phone's connection when the phone asked for it, and `None` when the user did it here.
    pub(crate) async fn unpair(self: &Arc<Self>, phone: String, by: Option<Token>) -> anyhow::Result<()> {
        let shared = self.clone();
        tokio::task::spawn_blocking(move || {
            shared.registry.unpair(&phone, by, || {
                shared.files.forget_phone(&phone);
                shared.notifications.forget_phone(&phone);
                shared.terms.forget_phone(&phone);
            })
        })
        .await?
    }

    async fn set_perm(self: &Arc<Self>, phone: String, perm: Perm, on: bool) -> anyhow::Result<()> {
        let shared = self.clone();
        tokio::task::spawn_blocking(move || {
            shared.registry.set_perm(&phone, perm, on, || match perm {
                Perm::Files => shared.files.revoke(&phone),
                Perm::Notifications => shared.notifications.revoke(&phone),
                Perm::Terminals => {
                    if let Some(token) = shared.registry.control_token(&phone) {
                        shared.agents.disconnected(token);
                    }
                }
            })
        })
        .await?
    }

    /// Without a choice by the user: the phone that is connected, or the only one there is.
    fn only_phone_for_files(&self) -> anyhow::Result<String> {
        let mut phones = self.registry.snapshot();
        if phones.is_empty() {
            bail!("No phone is paired.");
        }
        phones.retain(|phone| phone.perms.files);
        if phones.len() > 1 && phones.iter().any(|phone| phone.online) {
            phones.retain(|phone| phone.online);
        }
        match phones.as_slice() {
            [phone] => Ok(phone.id.clone()),
            [] => bail!("Files are switched off for this phone."),
            _ => bail!("More than one phone is paired. Choose one."),
        }
    }

    /// Send the user's reply to a phone notification and wait for the phone to say that it worked.
    pub(crate) async fn reply(&self, key: &str, text: String) -> anyhow::Result<()> {
        let (phone, message) = self.notifications.reply(key, text)?;
        let (tx, rx) = oneshot::channel();
        let (message, recall) = Outgoing::new(message, Some(tx));
        self.registry.deliver(&phone, Perm::Notifications, message)?;
        match timeout(REPLY_TIMEOUT, rx).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => bail!("The phone could not send the reply."),
            _ if recall.take_back() => bail!("The phone does not answer. The reply was not sent."),
            // It may have arrived, so sending it again could send it twice.
            _ => bail!("The phone did not confirm the reply. Look there before you send it again."),
        }
    }

    pub(crate) async fn command(self: &Arc<Self>, command: Command) -> anyhow::Result<Option<Value>> {
        match command {
            Command::State {} | Command::Subscribe {} => return self.snapshot().map(Some),
            Command::PairOpen {} => self.pairing.open(),
            Command::PairClose {} => self.pairing.close(),
            Command::PairConfirm { attempt } => self.pairing.confirm(&attempt)?,
            Command::PairCancel { attempt } => self.pairing.cancel(&attempt)?,
            Command::Unpair { phone } => self.unpair(phone, None).await?,
            Command::SetPerm { phone, perm, on } => self.set_perm(phone, perm, on).await?,
            Command::SendFiles { phone, paths } => {
                let phone = match phone {
                    Some(phone) => phone,
                    None => self.only_phone_for_files()?,
                };
                let grant = self.registry.grant(&phone, Perm::Files)?;
                self.files.send_files(&grant, paths).await?;
            }
            Command::CancelTransfer { id } => {
                if let Some((phone, wire_id)) = self.files.cancel(&id, None)? {
                    // An offline phone finds out when it asks for the file.
                    let message = Control::FileCancel { id: wire_id };
                    let _ = self.registry.deliver(&phone, Perm::Files, Outgoing::new(message, None).0);
                }
            }
            Command::ClearTransfers {} => self.files.clear(),
            Command::TermAdded { id } => self.terms.add(&id)?,
            Command::TermEnd { id } => self.terms.end(&id).await?,
            Command::NotifReply { key, text } => {
                self.reply(&key, text).await?;
            }
            Command::ClearRecent {} => self.notifications.clear(),
            Command::AgentStatus {} => return Ok(Some(json!({ "phones": self.registry.agent_targets().len() }))),
            Command::AgentNotify { term, title, body } => {
                self.agents.notify(self.agent_terminal(term).await?, title, body)?;
            }
            Command::AgentAsk { term, prompt, choices, allow_text, timeout_seconds } => {
                let id =
                    self.agents.ask(self.agent_terminal(term).await?, prompt, choices, allow_text, timeout_seconds)?;
                return Ok(Some(match id {
                    Some(id) => json!({ "id": id }),
                    None => serde_json::to_value(crate::agents::Reply::Unavailable)?,
                }));
            }
            Command::AgentPoll { id } => return Ok(Some(serde_json::to_value(self.agents.poll(&id))?)),
            Command::AgentCancel { id } => self.agents.cancel(&id),
        }
        Ok(Some(json!({})))
    }

    async fn agent_terminal(&self, term: Option<String>) -> anyhow::Result<Option<String>> {
        if let Some(id) = &term
            && !self.terms.is_shared(id).await?
        {
            bail!("That terminal is not shared.");
        }
        Ok(term)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Paths, SystemClock};
    use lk_proto::msg::{NotifPost, Role};

    fn shared(dir: &std::path::Path) -> anyhow::Result<Arc<Shared>> {
        let path = |name: &str| dir.join(name);
        crate::identity::private_dir(&path("config"))?;
        let options = Options {
            paths: Paths {
                config: path("config"),
                cache: path("cache"),
                runtime: path("run"),
                downloads: path("in/Linkable"),
            },
            name: "PC".into(),
            port: 0,
            allow_loopback: false,
            discovery: false,
            clock: Arc::new(SystemClock),
        };
        Ok(Arc::new(Shared::new(&options, 0, vec![])?))
    }

    fn post(key: &str) -> NotifPost {
        NotifPost {
            seq: 1,
            key: key.into(),
            app: "Chat".into(),
            package: "chat".into(),
            title: "Mom".into(),
            conversation: None,
            text: "Hi".into(),
            time: 0,
            popup: true,
            reply: Some("action".into()),
            icon: None,
            icon_png: None,
        }
    }

    /// The phone has been told that they arrived, so only a change of trust may drop popups that still wait.
    #[tokio::test]
    async fn waiting_popups_outlive_a_connection_but_not_the_right_to_them() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let shared = shared(dir.path())?;
        let (phone, other) = ("a".repeat(64), "b".repeat(64));
        for phone in [&phone, &other] {
            shared.pair(phone.clone(), "Phone".into())?;
        }
        shared.notifications.post(&other, post("other"))?;
        let connect = || shared.registry.register(phone.clone(), Role::Control, std::net::Ipv4Addr::LOCALHOST.into());
        for (round, change) in ["pair", "permission", "unpair"].into_iter().enumerate() {
            let old = connect()?;
            let key = format!("chat {round}");
            old.with_permission(Perm::Notifications, || shared.notifications.post(&phone, post(&key)))?.transpose()?;
            let new = connect()?;
            drop((old, new));
            assert_eq!(shared.notifications.waiting_popups(), 2, "a reconnect took it away");
            match change {
                "pair" => shared.pair(phone.clone(), "Phone".into())?,
                "permission" => {
                    shared.set_perm(phone.clone(), Perm::Notifications, false).await?;
                    shared.set_perm(phone.clone(), Perm::Notifications, true).await?;
                }
                _ => shared.unpair(phone.clone(), None).await?,
            }
            assert_eq!(shared.notifications.waiting_popups(), 1, "{change}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_reply_that_timed_out_is_never_sent_later() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let shared = shared(dir.path())?;
        let phone = "a".repeat(64);
        shared.pair(phone.clone(), "Phone".into())?;
        shared.notifications.post(&phone, post("chat"))?;
        let key = shared.notifications.snapshot()[0].key.clone();
        let mut session = shared.registry.register(phone, Role::Control, std::net::Ipv4Addr::LOCALHOST.into())?;
        let mut queue = session.outgoing.take().ok_or_else(|| anyhow::anyhow!("no queue"))?;

        // The connection is stuck in an earlier write, so the reply stays in the queue.
        let error = shared.reply(&key, "Yes".into()).await.err().map(|error| error.to_string());
        assert_eq!(error.as_deref(), Some("The phone does not answer. The reply was not sent."));
        assert!(queue.recv().await.is_some_and(|message| message.claim().is_none()));

        // This time it goes out, and the phone never says what became of it.
        let reply = shared.reply(&key, "Yes".into());
        let send = async {
            let message = queue.recv().await;
            assert!(message.as_ref().is_some_and(|message| message.claim().is_some()));
            message
        };
        let (error, _message) = tokio::join!(reply, send);
        let error = error.err().map(|error| error.to_string());
        assert_eq!(error.as_deref(), Some("The phone did not confirm the reply. Look there before you send it again."));
        Ok(())
    }
}
