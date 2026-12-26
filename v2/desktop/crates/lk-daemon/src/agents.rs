//! Short-lived requests sent to one paired phone over its LAN control connection.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::{Result, anyhow, bail, ensure};
use lk_proto::msg::{AgentChoice, Control, Secret};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;
use tokio::time::Instant;

use crate::registry::{Registry, Token};

const ANSWER_LIMIT: usize = 2_000;
const MAX_QUESTIONS: usize = 32;
const RETAIN_RESULT: Duration = Duration::from_secs(30);

pub(crate) struct Agents {
    registry: Arc<Registry>,
    pending: Mutex<HashMap<String, Question>>,
}

struct Question {
    phone: Token,
    choices: Vec<AgentChoice>,
    allow_text: bool,
    deadline: Instant,
    result: Option<(Instant, Reply)>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum Reply {
    Waiting,
    Answered {
        #[serde(skip_serializing_if = "Option::is_none")]
        choice: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<Secret>,
    },
    Cancelled,
    TimedOut,
    Unavailable,
}

impl Agents {
    pub(crate) fn new(registry: Arc<Registry>) -> Self {
        Self { registry, pending: Mutex::default() }
    }

    fn pending(&self) -> MutexGuard<'_, HashMap<String, Question>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn target(&self) -> Result<Token> {
        match self.registry.agent_targets().as_slice() {
            [] => bail!("No connected phone supports Linkable agent messages."),
            [only] => Ok(*only),
            _ => bail!("More than one phone can receive agent messages. Connect only the intended phone."),
        }
    }

    pub(crate) fn notify(&self, term: Option<String>, title: Secret, body: Secret) -> Result<()> {
        ensure!(valid_text(&title.0, 160) && valid_text(&body.0, 512), "Invalid notification title or body.");
        let message = Control::AgentNotice { id: request_id()?, term, title, body };
        self.registry.deliver_agent(self.target()?, message)
    }

    pub(crate) fn ask(
        self: &Arc<Self>,
        term: Option<String>,
        prompt: Secret,
        choices: Vec<AgentChoice>,
        allow_text: bool,
        timeout_seconds: u32,
    ) -> Result<Option<String>> {
        ensure!(valid_text(&prompt.0, ANSWER_LIMIT), "Invalid question.");
        ensure!(valid_choices(&choices, allow_text), "Provide two to eight choices, or allow a written answer.");
        ensure!((5..=900).contains(&timeout_seconds), "Use a timeout from 5 to 900 seconds.");
        let Ok(phone) = self.target() else { return Ok(None) };
        let id = request_id()?;
        let deadline = Instant::now() + Duration::from_secs(timeout_seconds.into());
        {
            let mut pending = self.pending();
            pending.retain(|_, q| q.result.as_ref().is_none_or(|(finished, _)| finished.elapsed() < RETAIN_RESULT));
            ensure!(pending.len() < MAX_QUESTIONS, "Too many recent questions. Try again shortly.");
            ensure!(
                !pending.values().any(|question| question.phone == phone && question.result.is_none()),
                "This phone already has a question waiting for an answer."
            );
            pending
                .insert(id.clone(), Question { phone, choices: choices.clone(), allow_text, deadline, result: None });
        }
        let message = Control::AgentQuestion { id: id.clone(), term, prompt, choices, allow_text };
        if self.registry.deliver_agent(phone, message).is_err() {
            self.pending().remove(&id);
            return Ok(None);
        }
        let agents = self.clone();
        let expires = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            agents.finish(&expires, Reply::TimedOut);
            tokio::time::sleep(RETAIN_RESULT).await;
            agents.pending().remove(&expires);
        });
        Ok(Some(id))
    }

    pub(crate) fn answer(&self, phone: Token, id: &str, choice: Option<String>, text: Option<Secret>) -> bool {
        let mut pending = self.pending();
        let now = Instant::now();
        let Some(question) = pending.get_mut(id).filter(|q| q.phone == phone && q.result.is_none() && now < q.deadline)
        else {
            return false;
        };
        let reply = match (&choice, &text) {
            (None, None) => Reply::Cancelled,
            (Some(choice_id), None) if question.choices.iter().any(|option| option.id == *choice_id) => {
                Reply::Answered { choice, text }
            }
            (None, Some(answer)) if question.allow_text && valid_text(&answer.0, ANSWER_LIMIT) => {
                Reply::Answered { choice, text }
            }
            _ => return false,
        };
        question.result = Some((now, reply));
        true
    }

    pub(crate) fn poll(&self, id: &str) -> Reply {
        let (phone, deadline) = match self.pending().get(id) {
            Some(question) => (question.phone, question.deadline),
            None => return Reply::Unavailable,
        };
        if Instant::now() >= deadline {
            self.finish(id, Reply::TimedOut);
        } else if !self.registry.agent_available(phone) {
            self.finish(id, Reply::Unavailable);
        }
        self.pending()
            .get(id)
            .map_or(Reply::Unavailable, |q| q.result.as_ref().map_or(Reply::Waiting, |(_, reply)| reply.clone()))
    }

    pub(crate) fn cancel(&self, id: &str) {
        self.finish(id, Reply::Cancelled);
    }

    pub(crate) fn disconnected(&self, phone: Token) {
        let id = self.pending().iter().find(|(_, q)| q.phone == phone && q.result.is_none()).map(|(id, _)| id.clone());
        if let Some(id) = id {
            self.finish(&id, Reply::Unavailable);
        }
    }

    fn finish(&self, id: &str, result: Reply) {
        let phone = {
            let mut pending = self.pending();
            let Some(question) = pending.get_mut(id).filter(|q| q.result.is_none()) else { return };
            question.result = Some((Instant::now(), result));
            question.phone
        };
        let _ = self.registry.deliver_agent(phone, Control::AgentQuestionClear { id: id.into() });
    }
}

fn valid_text(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit
}

fn valid_choices(choices: &[AgentChoice], allow_text: bool) -> bool {
    if choices.is_empty() {
        return allow_text;
    }
    let mut ids = HashSet::new();
    (2..=8).contains(&choices.len())
        && choices.iter().all(|choice| {
            !choice.id.is_empty()
                && choice.id.len() <= 32
                && choice.id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                && ids.insert(&choice.id)
                && valid_text(&choice.label.0, 120)
        })
}

fn request_id() -> Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new().fill(&mut bytes).map_err(|_| anyhow!("Could not create an agent request ID."))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}
