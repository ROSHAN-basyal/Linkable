use std::env;
use std::ffi::OsString;
use std::io::{self, Read};
use std::time::Duration;

use lk_proto::{
    ipc::Command,
    msg::{AgentChoice, Secret},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{local, print_line};

pub(crate) fn run(args: &[OsString]) -> io::Result<i32> {
    match args {
        [command] if command == "status" => status(),
        [command] if command == "broadcast" => set_sharing(true),
        [command] if command == "stop" => set_sharing(false),
        [command] if command == "notify" => notify(),
        [command] if command == "ask" => ask(),
        [command] if command == "skill" => {
            print_line(include_str!("../../../../skills/linkable-agent/SKILL.md").trim_end())
        }
        [command] if command == "--help" => print_line(
            "Usage: linkable agent status|broadcast|stop|notify|ask|skill\n\n\
             Start the terminal with linkable ready before launching the agent.\n\
             Notify reads JSON with title and body from stdin.\n\
             Ask reads JSON with prompt, choices (id and label), allow_text, and optional timeout_seconds.\n\
             Status, broadcast, stop, notify and ask print JSON. Skill prints the portable SKILL.md.",
        ),
        _ => Err(io::Error::other("Run linkable agent --help for usage.")),
    }
}

/// Agent shell runners may start subprocesses in a separate process session. They still inherit the host ID.
fn terminal() -> Option<(String, bool)> {
    let id = env::var(lk_proto::TERM_ID_ENV).ok()?;
    lk_term::is_shared(&id).ok().map(|shared| (id, shared))
}

fn set_sharing(enabled: bool) -> io::Result<i32> {
    let (id, _) = terminal().ok_or_else(|| io::Error::other("This terminal was not started with Linkable."))?;
    if enabled {
        local::runtime()?.block_on(local::state())?;
    }
    lk_term::set_shared(&id, enabled)?;
    print_line(&json!({ "terminal": id, "shared": enabled }).to_string())
}

fn status() -> io::Result<i32> {
    let (id, shared) = terminal().map_or((None, false), |(id, shared)| (Some(id), shared));
    let phones = local::runtime()?
        .block_on(local::call(Command::AgentStatus {}))
        .ok()
        .flatten()
        .and_then(|state| state.get("phones")?.as_u64())
        .unwrap_or(0);
    print_line(&json!({ "terminal": id, "shared": shared, "phones": phones }).to_string())
}

fn shared_terminal() -> Option<String> {
    terminal().and_then(|(id, shared)| shared.then_some(id))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Notice {
    title: Secret,
    body: Secret,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Question {
    prompt: Secret,
    #[serde(default)]
    choices: Vec<AgentChoice>,
    #[serde(default)]
    allow_text: bool,
    #[serde(default = "default_timeout")]
    timeout_seconds: u32,
}

fn default_timeout() -> u32 {
    180
}

fn read_json<T: serde::de::DeserializeOwned>() -> io::Result<T> {
    const MAX_JSON: u64 = 24 * 1024;
    let mut bytes = Vec::new();
    io::stdin().take(MAX_JSON + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_JSON {
        return Err(io::Error::other("The agent message is too large."));
    }
    serde_json::from_slice(&bytes).map_err(|_| io::Error::other("Invalid agent JSON."))
}

fn notify() -> io::Result<i32> {
    let Notice { title, body } = read_json()?;
    let term = shared_terminal();
    local::runtime()?.block_on(local::command(Command::AgentNotify { term, title, body }))?;
    print_line(&json!({ "status": "sent" }).to_string())
}

fn ask() -> io::Result<i32> {
    let Question { prompt, choices, allow_text, timeout_seconds } = read_json()?;
    let term = shared_terminal();
    let answer = local::runtime()?.block_on(async move {
        let request = Command::AgentAsk { term, prompt, choices, allow_text, timeout_seconds };
        let reply = match local::call(request).await {
            Ok(reply) => reply.unwrap_or_default(),
            Err(err) if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
                return Ok(json!({ "status": "unavailable" }));
            }
            Err(err) => return Err(err),
        };
        if reply["status"] == "unavailable" {
            return Ok(reply);
        }
        let id = reply["id"].as_str().ok_or_else(|| io::Error::other("Missing agent question ID."))?;
        let answer = tokio::select! {
            result = wait_for_answer(id) => result,
            interrupted = tokio::signal::ctrl_c() => interrupted.map(|()| json!({ "status": "cancelled" })),
        };
        if !matches!(
            answer.as_ref().ok().and_then(|reply| reply["status"].as_str()),
            Some("answered" | "timed_out" | "unavailable")
        ) {
            let _ = local::command(Command::AgentCancel { id: id.into() }).await;
        }
        answer
    })?;
    print_line(&answer.to_string())
}

async fn wait_for_answer(id: &str) -> io::Result<Value> {
    loop {
        let reply = local::call(Command::AgentPoll { id: id.into() })
            .await?
            .ok_or_else(|| io::Error::other("Missing agent question status."))?;
        if reply["status"] != "waiting" {
            return Ok(reply);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
