//! Shows the wanted popups through the desktop's notification service.
//!
//! One bus connection stays open for as long as it works: some desktops remove an application's popups when its
//! connection goes away. Whatever goes wrong here only delays popups; the phones never wait for this.
//!
//! The desktop is asked one thing at a time, and its answer is awaited for as long as it takes. Giving up on a call
//! would lose track of a popup that appears after all, and then nobody could close it when it is not wanted any more.

use super::{
    Notifications, POPUP_TTL, Popup, PopupAction, PopupKey,
    launch::{Launch, launch},
};
use crate::read_clock;
use anyhow::{Context, Result};
use futures_util::{FutureExt, StreamExt, future::BoxFuture};
use lk_proto::APP_ID;
use std::{
    collections::{BTreeMap, HashMap},
    future::pending,
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::time::{self, sleep, timeout};
use zbus::{
    Connection, Message, Proxy,
    fdo::{self, DBusProxy, NameOwnerChangedStream},
    names::{BusName, OwnedUniqueName, WellKnownName},
    zvariant::Value,
};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// For the bus itself. The desktop's own answers may take longer.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const ACTIVATE_AGAIN: Duration = Duration::from_secs(30);
const MAX_EARLY: usize = 32;
const MAX_RETRY: Duration = Duration::from_secs(30);

pub(super) struct Shown {
    server_id: u32,
    popup_id: u64,
    token: Option<String>,
}

/// The running notification service and what it shows for us.
struct Desktop<'a> {
    proxy: Proxy<'a>,
    inline_reply: bool,
    markup: bool,
    shown: BTreeMap<PopupKey, Shown>,
    /// What the desktop has been asked and has not answered yet.
    asked: Option<BoxFuture<'a, Answer>>,
    /// Signals about a popup whose number is not known yet. Answers and signals arrive on two ways, so a quick click
    /// can overtake the answer.
    early: Vec<Message>,
}

enum Answer {
    Capabilities(zbus::Result<Vec<String>>),
    Shown(PopupKey, Box<Popup>, zbus::Result<u32>),
}

impl Notifications {
    pub(super) async fn desktop_worker(&self, on_reply: impl Fn(String, String) + Send + Sync) {
        let mut retry = Duration::from_secs(1);
        let mut reported = false;
        loop {
            let started = Instant::now();
            if let Ok(Ok(connection)) = timeout(CALL_TIMEOUT, Connection::session()).await {
                let _ = self.desktop_session(&connection, &on_reply, launch).await;
            }
            self.expire(&BTreeMap::new());
            if started.elapsed() > MAX_RETRY {
                (retry, reported) = (Duration::from_secs(1), false);
            } else {
                retry = (retry * 2).min(MAX_RETRY);
            }
            if !std::mem::replace(&mut reported, true) {
                tracing::warn!("No connection to the desktop session. Notifications stay in the recent list.");
            }
            sleep(retry).await;
        }
    }

    /// Show popups for as long as the bus connection lives. The notification service may come and go.
    pub(super) async fn desktop_session(
        &self,
        connection: &Connection,
        on_reply: impl Fn(String, String) + Send + Sync,
        launch: impl Fn(Launch, Option<String>) + Send + Sync,
    ) -> Result<()> {
        let bus = DBusProxy::new(connection).await?;
        let mut owners = bus.receive_name_owner_changed_with_args(&[(0, NAME)]).await?;
        let mut activated: Option<Instant> = None;
        loop {
            match bus.get_name_owner(BusName::try_from(NAME)?).await {
                Ok(owner) => {
                    activated = None;
                    self.serve_desktop(connection, owner, &mut owners, &on_reply, &launch).await?;
                    continue;
                }
                Err(fdo::Error::NameHasNoOwner(_)) => {}
                Err(error) => return Err(error.into()),
            }
            let wanted = self.expire(&BTreeMap::new()).is_some();
            if wanted && activated.is_none_or(|at| at.elapsed() > ACTIVATE_AGAIN) {
                // Many desktops start the service only when somebody asks for it.
                activated = Some(Instant::now());
                let started = bus.start_service_by_name(WellKnownName::try_from(NAME)?, 0);
                if matches!(timeout(CALL_TIMEOUT, started).await, Ok(Ok(_))) {
                    continue;
                }
                tracing::warn!("This desktop has no notification service. Notifications stay in the recent list.");
            }
            tokio::select! {
                change = owners.next() => drop(change.context("The session bus is gone")?),
                _ = self.inner.wake.notified() => {}
                _ = sleep(Duration::from_secs(5)), if wanted => {}
            }
        }
    }

    async fn serve_desktop(
        &self,
        connection: &Connection,
        owner: OwnedUniqueName,
        owners: &mut NameOwnerChangedStream,
        on_reply: &(impl Fn(String, String) + Send + Sync),
        launch: &(impl Fn(Launch, Option<String>) + Send + Sync),
    ) -> Result<()> {
        // Addressed by its unique name, so nobody else can answer or send signals in its place.
        let proxy = Proxy::new(connection, owner.clone(), PATH, NAME).await?;
        let mut signals = proxy.receive_all_signals().await?;
        let question = proxy.clone();
        let mut desktop = Desktop {
            proxy,
            inline_reply: false,
            markup: true,
            shown: BTreeMap::new(),
            early: Vec::new(),
            asked: Some(async move { Answer::Capabilities(question.call("GetCapabilities", &()).await) }.boxed()),
        };
        loop {
            let next = self.reconcile(&mut desktop).await;
            tokio::select! {
                change = owners.next() => {
                    let change = change.context("The session bus is gone")?;
                    let current = change.args().ok().and_then(|args| args.new_owner().as_ref().map(|new| *new == owner));
                    if current != Some(true) {
                        return Ok(());
                    }
                }
                signal = signals.next() => {
                    self.on_signal(&signal.context("The session bus is gone")?, &mut desktop, on_reply, launch);
                }
                answer = desktop.answer() => {
                    self.answered(&mut desktop, answer).await;
                    for signal in std::mem::take(&mut desktop.early) {
                        self.on_signal(&signal, &mut desktop, on_reply, launch);
                    }
                }
                _ = self.inner.wake.notified() => {}
                _ = time::sleep_until(next.unwrap_or_else(Instant::now).into()), if next.is_some() => {}
            }
        }
    }

    fn on_signal(
        &self,
        signal: &Message,
        desktop: &mut Desktop<'_>,
        on_reply: impl Fn(String, String),
        launch: impl Fn(Launch, Option<String>),
    ) {
        let (header, body) = (signal.header(), signal.body());
        let member = header.member().map(|member| member.as_str()).unwrap_or_default();
        // Every signal of this interface starts with the number of the popup.
        let known = |id| desktop.shown.values().any(|item| item.server_id == id);
        let number = body.deserialize::<(u32, String)>().map(|(id, _)| id);
        if !number.or_else(|_| body.deserialize::<(u32, u32)>().map(|(id, _)| id)).is_ok_and(known) {
            // Other programs' popups are in these signals too.
            if desktop.asked.is_some() && desktop.early.len() < MAX_EARLY {
                desktop.early.push(signal.clone());
            }
            return;
        }
        if member == "NotificationClosed" {
            if let Ok((server_id, _reason)) = body.deserialize::<(u32, u32)>() {
                self.closed(server_id, &mut desktop.shown);
            }
            return;
        }
        let Ok((server_id, text)) = body.deserialize::<(u32, String)>() else { return };
        match member {
            // It lets the window that opens next come to the front. It arrives just before the action.
            "ActivationToken" if text.len() <= 4096 => {
                if let Some(item) = desktop.shown.values_mut().find(|item| item.server_id == server_id) {
                    item.token = Some(text);
                }
            }
            "ActionInvoked" => {
                if let Some((action, token)) = self.action(server_id, &text, &mut desktop.shown) {
                    launch(action, token);
                }
            }
            "NotificationReplied" => {
                if let Some((_, PopupAction::Notification { local_key, can_reply: true })) =
                    self.shown_action(server_id, &desktop.shown)
                {
                    on_reply(local_key, text);
                }
            }
            _ => {}
        }
    }

    /// Drop popups that have waited too long to be shown. Returns when the next one is due for that.
    pub(super) fn expire(&self, shown: &BTreeMap<PopupKey, Shown>) -> Option<Instant> {
        let mut state = self.state();
        let waits = |key: &PopupKey, popup: &Popup| shown.get(key).is_none_or(|item| item.popup_id != popup.id);
        let now = read_clock(libc::CLOCK_BOOTTIME);
        let old = |popup: &Popup| now.saturating_sub(popup.received_at) >= POPUP_TTL;
        let expired: Vec<_> = state
            .popups
            .iter()
            .filter(|(key, popup)| waits(key, popup) && old(popup))
            .map(|(key, _)| key.clone())
            .collect();
        for key in &expired {
            if let Some(popup) = state.popups.remove(key) {
                state.mark_missed(&popup);
            }
        }
        let waiting = state.popups.iter().filter(|(key, popup)| waits(key, popup)).map(|(_, popup)| popup.received);
        let next = waiting.min().map(|received| received + POPUP_TTL);
        drop(state);
        if !expired.is_empty() {
            self.inner.changed.notify();
        }
        next
    }

    /// Bring the screen in line with the wanted popups. Returns when to look again without being asked.
    async fn reconcile(&self, desktop: &mut Desktop<'_>) -> Option<Instant> {
        let expiry = self.expire(&desktop.shown);
        let withdrawn: Vec<_> = {
            let state = self.state();
            desktop.shown.keys().filter(|key| !state.popups.contains_key(*key)).cloned().collect()
        };
        for key in withdrawn {
            if let Some(item) = desktop.shown.remove(&key) {
                desktop.close(item.server_id).await;
            }
        }
        // One at a time, because the next one may be withdrawn while the desktop thinks about this one.
        if desktop.asked.is_some() {
            return expiry;
        }
        let now = Instant::now();
        let state = self.state();
        let mut waiting: Vec<_> = state
            .popups
            .iter()
            .filter(|(key, popup)| desktop.shown.get(*key).is_none_or(|item| item.popup_id != popup.id))
            // The icon is on its way. The popup follows when it has been stored.
            .filter(|(_, popup)| popup.icon.as_ref().is_none_or(|hash| !state.pending_icons.contains(hash)))
            .collect();
        waiting.sort_unstable_by_key(|(_, popup)| popup.id);
        let Some((key, popup)) = waiting.iter().find(|(_, popup)| popup.due <= now) else {
            return waiting.iter().map(|(_, popup)| popup.due).chain(expiry).min();
        };
        let icon = popup.icon.as_ref().and_then(|hash| state.icons.path(hash)).cloned();
        desktop.show((*key).clone(), (*popup).clone(), icon);
        expiry
    }

    async fn answered(&self, desktop: &mut Desktop<'_>, answer: Answer) {
        let (key, popup, server_id) = match answer {
            Answer::Capabilities(capabilities) => {
                if let Ok(capabilities) = capabilities {
                    let can = |name: &str| capabilities.iter().any(|capability| capability == name);
                    (desktop.inline_reply, desktop.markup) = (can("inline-reply"), can("body-markup"));
                }
                return;
            }
            Answer::Shown(key, popup, server_id) => (key, popup, server_id),
        };
        let Ok(server_id) = server_id else {
            // A desktop that refuses it once will do so again. What it still shows for this key is out of date.
            if let Some(item) = desktop.shown.remove(&key) {
                desktop.close(item.server_id).await;
            }
            let mut state = self.state();
            if state.popups.get(&key).is_some_and(|current| current.id == popup.id) {
                state.popups.remove(&key);
                state.mark_missed(&popup);
            }
            drop(state);
            self.inner.changed.notify();
            tracing::warn!("The desktop did not accept a notification");
            return;
        };
        let wanted = self.state().popups.contains_key(&key);
        if wanted {
            desktop.shown.insert(key, Shown { server_id, popup_id: popup.id, token: None });
        } else {
            // Dealt with, too old, or not allowed any more, all while the desktop was thinking.
            desktop.shown.remove(&key);
            desktop.close(server_id).await;
        }
    }

    fn closed(&self, server_id: u32, shown: &mut BTreeMap<PopupKey, Shown>) {
        let key = shown.iter().find(|(_, item)| item.server_id == server_id).map(|(key, _)| key.clone());
        if let Some(key) = key
            && let Some(item) = shown.remove(&key)
        {
            let mut state = self.state();
            if state.popups.get(&key).is_some_and(|popup| popup.id == item.popup_id) {
                state.popups.remove(&key);
            }
        }
    }

    fn action(
        &self,
        server_id: u32,
        action: &str,
        shown: &mut BTreeMap<PopupKey, Shown>,
    ) -> Option<(Launch, Option<String>)> {
        let (key, popup) = self.shown_action(server_id, shown)?;
        let launch = match (popup, action) {
            (PopupAction::Notification { .. } | PopupAction::Notice, "default") => Launch::Recent,
            (PopupAction::Notification { local_key, can_reply: true }, "reply") => Launch::Reply(local_key),
            (PopupAction::Files { mut paths, opens: true }, "default" | "open") => Launch::Open(paths.pop()?),
            (PopupAction::Files { paths, .. }, "default" | "folder") => Launch::ShowInFolder(paths),
            _ => return None,
        };
        let token = shown.get_mut(&key)?.token.take();
        Some((launch, token))
    }

    fn shown_action(&self, server_id: u32, shown: &BTreeMap<PopupKey, Shown>) -> Option<(PopupKey, PopupAction)> {
        let (key, item) = shown.iter().find(|(_, item)| item.server_id == server_id)?;
        let state = self.state();
        let popup = state.popups.get(key).filter(|popup| popup.id == item.popup_id)?;
        Some((key.clone(), popup.action.clone()))
    }
}

impl Desktop<'_> {
    /// The answer to what was asked last. Waits for ever when nothing was.
    async fn answer(&mut self) -> Answer {
        let Some(asked) = &mut self.asked else { return pending().await };
        let answer = asked.await;
        self.asked = None;
        answer
    }

    /// Nobody waits for an answer, so a desktop that hangs cannot hold this up.
    async fn close(&mut self, server_id: u32) {
        let _ = timeout(CALL_TIMEOUT, self.proxy.call_noreply("CloseNotification", &(server_id,))).await;
    }

    /// Ask the desktop to show a popup, in the place of an older one with the same key.
    fn show(&mut self, key: PopupKey, popup: Popup, icon: Option<PathBuf>) {
        let replaces = self.shown.get(&key).map(|item| item.server_id).unwrap_or_default();
        let (proxy, inline_reply) = (self.proxy.clone(), self.inline_reply);
        // Without markup support, the desktop would show the escapes.
        let body = if self.markup { escaped_markup(&popup.body) } else { popup.body.clone() };
        let ask = async move {
            let actions = actions(&popup.action, inline_reply);
            // The desktop file gives the popup Linkable's name and icon, wherever the text comes from.
            let mut hints = HashMap::from([("desktop-entry", Value::new(APP_ID))]);
            if let Some(icon) = icon.as_ref().and_then(|path| path.to_str()) {
                hints.insert("image-path", Value::new(icon));
            }
            let arguments = ("Linkable", replaces, APP_ID, &*popup.summary, &*body, actions, hints, -1i32);
            let server_id = proxy.call("Notify", &arguments).await;
            Answer::Shown(key, Box::new(popup), server_id)
        };
        self.asked = Some(ask.boxed());
    }
}

fn actions(action: &PopupAction, inline_reply: bool) -> &'static [&'static str] {
    match action {
        PopupAction::Notification { can_reply: true, .. } if inline_reply => &["default", "", "inline-reply", "Reply"],
        PopupAction::Notification { can_reply: true, .. } => &["default", "", "reply", "Reply"],
        PopupAction::Notification { .. } | PopupAction::Notice => &["default", ""],
        PopupAction::Files { opens: true, .. } => &["default", "", "open", "Open", "folder", "Show in folder"],
        PopupAction::Files { .. } => &["default", "", "folder", "Show in folder"],
    }
}

fn escaped_markup(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
