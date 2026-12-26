//! The conversation behind a reply window: what it shows and which notification is answered.

use crate::strings;
use crate::text;
use lk_proto::ipc::{AppState, Recent};
use std::collections::HashSet;

pub struct Thread {
    /// The notification that is answered.
    answered: Identity,
    /// The conversation it belongs to, as the daemon names it. Only this decides who gets a reply: two chats can have
    /// the same title.
    chat: String,
    phone: String,
    app: String,
    title: String,
    phone_name: String,
    lines: Vec<String>,
    seen: HashSet<Identity>,
    can_reply: bool,
}

/// Keys are never used twice. The time is compared too, so that a mistake there cannot send a reply to someone else.
type Identity = (u64, String);

fn identity(item: &Recent) -> Identity {
    (item.time, item.key.clone())
}

impl Thread {
    /// The newest notification with this key.
    pub fn open(state: &AppState, key: &str) -> Option<Self> {
        let item = state.recent.iter().filter(|item| item.key == key).max_by_key(|item| item.time)?;
        Some(Self {
            answered: identity(item),
            chat: item.chat.clone(),
            phone: item.phone.clone(),
            app: item.app.clone(),
            title: item.title.clone(),
            phone_name: phone_name(state, &item.phone),
            lines: vec![item.text.clone()],
            seen: state.recent.iter().map(identity).collect(),
            can_reply: item.can_reply,
        })
    }

    /// Takes in a new state.
    ///
    /// The daemon withdraws the reply of a notification when a newer one of the same chat replaces it. The user is
    /// still typing then, so the new message is shown and gets the answer. It must have appeared together with the
    /// withdrawal. Once a reply is no longer possible it stays so, whatever arrives later.
    pub fn update(&mut self, state: &AppState) {
        let arrived: Vec<&Recent> = state.recent.iter().filter(|item| !self.seen.contains(&identity(item))).collect();
        let still = state.recent.iter().any(|item| {
            item.can_reply && item.key == self.answered.1 && item.time == self.answered.0 && item.chat == self.chat
        });
        if self.can_reply && !still {
            let mut same_chat: Vec<&Recent> = arrived.iter().copied().filter(|item| item.chat == self.chat).collect();
            same_chat.sort_by_key(|item| item.time);
            match same_chat.iter().rfind(|item| item.can_reply) {
                Some(newest) => {
                    self.answered = identity(newest);
                    self.lines.extend(same_chat.iter().map(|item| item.text.clone()));
                }
                None => self.can_reply = false,
            }
        }
        self.seen.extend(arrived.into_iter().map(identity));
        if state.phones.iter().any(|phone| phone.id == self.phone) {
            self.phone_name = phone_name(state, &self.phone);
        }
    }

    pub fn key(&self) -> &str {
        &self.answered.1
    }

    pub fn can_reply(&self) -> bool {
        self.can_reply
    }

    pub fn heading(&self) -> String {
        text::heading(&self.app, &self.title)
    }

    pub fn message(&self) -> String {
        let lines: Vec<String> = self.lines.iter().map(|line| text::block(line, text::MESSAGE)).collect();
        lines.join("\n")
    }

    /// Why sending failed. `told` is what the daemon said about it.
    pub fn failure(&self, state: Option<&AppState>, told: &str) -> String {
        let phone = state.and_then(|state| state.phones.iter().find(|phone| phone.id == self.phone));
        match phone {
            Some(phone) if !phone.online => strings::phone_offline(&self.phone_name),
            _ => format!("{} {}", strings::COULD_NOT_SEND, text::sentence(told)).trim_end().to_owned(),
        }
    }
}

fn phone_name(state: &AppState, id: &str) -> String {
    state.phones.iter().find(|phone| phone.id == id).map_or_else(|| strings::A_PHONE.into(), crate::view::phone_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, NOW};

    fn state() -> AppState {
        let mut state = fixtures::state();
        state.recent = vec![fixtures::recent("k1", "WhatsApp", "Mom", "Are you home?")];
        state
    }

    fn open(state: &AppState) -> Thread {
        Thread::open(state, "k1").unwrap_or_else(|| panic!("the notification is there"))
    }

    /// Someone else with the same name.
    fn another(key: &str, text: &str) -> Recent {
        Recent { chat: "another mom".into(), ..fixtures::recent(key, "WhatsApp", "Mom", text) }
    }

    #[test]
    fn shows_the_message() {
        let thread = open(&state());
        assert_eq!((thread.heading().as_str(), thread.message().as_str()), ("WhatsApp · Mom", "Are you home?"));
        assert!(thread.can_reply());
        assert!(Thread::open(&state(), "other").is_none());
    }

    #[test]
    fn a_newer_message_in_the_chat_takes_over() {
        let mut now = state();
        let mut thread = open(&now);
        now.recent[0].can_reply = false;
        let base = fixtures::recent("k2", "WhatsApp", "Mom", "Hello?");
        now.recent.insert(0, Recent { time: NOW + 1, ..base });
        thread.update(&now);
        assert_eq!((thread.key(), thread.message().as_str()), ("k2", "Are you home?\nHello?"));
        thread.update(&now);
        assert_eq!(thread.message(), "Are you home?\nHello?");
    }

    #[test]
    fn an_old_chat_with_the_same_name_never_gets_the_answer() {
        let mut now = state();
        now.recent.push(Recent { time: NOW - 5, ..another("k0", "Another Mom") });
        let mut thread = open(&now);
        now.recent[0].can_reply = false;
        thread.update(&now);
        assert_eq!((thread.key(), thread.can_reply()), ("k1", false));
        // It stays that way: a later notification with this name may be the other chat.
        now.recent.push(Recent { time: NOW + 9, ..another("k3", "Another Mom again") });
        thread.update(&now);
        assert_eq!((thread.key(), thread.can_reply()), ("k1", false));
    }

    #[test]
    fn another_chat_with_the_same_name_while_the_first_can_be_answered() {
        let mut now = state();
        let mut thread = open(&now);
        now.recent.insert(0, Recent { time: NOW + 1, ..another("k2", "Another Mom") });
        thread.update(&now);
        assert_eq!((thread.key(), thread.can_reply(), thread.message().as_str()), ("k1", true, "Are you home?"));
    }

    #[test]
    fn another_chat_with_the_same_name_at_the_same_moment() {
        let mut now = state();
        let mut thread = open(&now);
        now.recent[0].can_reply = false;
        now.recent.insert(0, Recent { time: NOW + 1, ..fixtures::recent("k2", "WhatsApp", "Mom", "Hello?") });
        now.recent.insert(0, Recent { time: NOW + 2, ..another("k3", "Another Mom") });
        thread.update(&now);
        assert_eq!((thread.key(), thread.can_reply()), ("k2", true));
        assert_eq!(thread.message(), "Are you home?\nHello?");
        // Only the other one can still be answered: then nobody gets this reply.
        now.recent.retain(|item| item.key == "k3");
        thread.update(&now);
        assert_eq!((thread.key(), thread.can_reply()), ("k2", false));
    }

    #[test]
    fn several_messages_at_once() {
        let mut now = state();
        let mut thread = open(&now);
        now.recent[0].can_reply = false;
        let second = Recent { time: NOW + 1, ..fixtures::recent("k2", "WhatsApp", "Mom", "Hello?") };
        now.recent.insert(0, second);
        now.recent.insert(0, Recent { time: NOW + 2, ..fixtures::recent("k3", "WhatsApp", "Mom", "Mom here") });
        thread.update(&now);
        assert_eq!((thread.key(), thread.message().as_str()), ("k3", "Are you home?\nHello?\nMom here"));
    }

    #[test]
    fn a_key_that_is_used_again_after_a_restart() {
        for title in ["Boss", "Mom"] {
            let mut now = state();
            let mut thread = open(&now);
            now.recent.clear();
            thread.update(&now);
            assert!(!thread.can_reply());
            let chat = "after the restart".to_owned();
            now.recent = vec![Recent { time: NOW + 9, chat, ..fixtures::recent("k1", "WhatsApp", title, "Status?") }];
            thread.update(&now);
            assert_eq!((thread.can_reply(), thread.message().as_str()), (false, "Are you home?"));
        }
        // The same when the empty list in between was never seen.
        let mut now = state();
        let mut thread = open(&now);
        now.recent = vec![Recent { time: NOW + 9, ..fixtures::recent("k1", "Slack", "Boss", "Status?") }];
        thread.update(&now);
        assert_eq!((thread.can_reply(), thread.message().as_str()), (false, "Are you home?"));
    }

    #[test]
    fn the_same_key_with_new_text() {
        let mut now = state();
        let mut thread = open(&now);
        now.recent[0].can_reply = false;
        now.recent.insert(0, Recent { time: NOW + 1, ..fixtures::recent("k1", "WhatsApp", "Mom", "Hello?") });
        thread.update(&now);
        assert_eq!((thread.key(), thread.can_reply()), ("k1", true));
        assert_eq!(thread.message(), "Are you home?\nHello?");
    }

    #[test]
    fn a_restart_of_the_service_keeps_the_text() {
        let mut thread = open(&state());
        thread.update(&fixtures::state());
        assert_eq!(thread.message(), "Are you home?");
        assert!(!thread.can_reply());
    }

    #[test]
    fn failures() {
        let mut now = state();
        let thread = open(&now);
        assert_eq!(thread.failure(Some(&now), "No answer"), "Couldn't send. No answer.");
        assert_eq!(thread.failure(None, ""), "Couldn't send.");
        now.phones[0].online = false;
        assert_eq!(thread.failure(Some(&now), "x"), "Couldn't send. Pixel 8 isn't connected.");
    }
}
