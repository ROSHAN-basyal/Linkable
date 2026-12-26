//! A prepared shell and the real CLI against a paired, scripted phone on loopback.
#![allow(clippy::unwrap_used)]

mod support;

use std::{io::Write, process::Stdio, sync::Arc, time::Duration};

use lk_daemon::{Options, Paths, SystemClock, client::Client, run_until};
use lk_proto::{
    ipc::{Command, PairStage, Perm},
    kind,
    msg::{Control, PhoneAttach, Role, Secret},
};
use lk_testphone::{Phone, Session};
use serde_json::{Value, json};
use support::{Env, PROMPT, Window};
use tokio::{
    io::AsyncWriteExt,
    sync::oneshot,
    time::{sleep, timeout},
};

async fn next(phone: &mut Session, matches: impl Fn(&Control) -> bool) -> Control {
    loop {
        let message = timeout(Duration::from_secs(3), phone.recv_json()).await.unwrap().unwrap();
        if matches(&message) {
            return message;
        }
    }
}

fn tell_shell(window: &mut Window, command: &str) {
    window.run(&format!("'{}' {command}", env!("CARGO_BIN_EXE_linkable")));
}

async fn start_question(env: &Env, id: &str, input: &Value) -> tokio::process::Child {
    let mut ask = env.command(&["agent", "ask"]);
    ask.env("LINKABLE_TERM_ID", id).stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut ask = tokio::process::Command::from(ask).kill_on_drop(true).spawn().unwrap();
    ask.stdin.take().unwrap().write_all(input.to_string().as_bytes()).await.unwrap();
    ask
}

async fn read_answer(ask: tokio::process::Child) -> Value {
    let out = ask.wait_with_output().await.unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

async fn question(env: &Env, id: &str, phone: &mut Session, input: Value, answer: Option<Value>) -> Value {
    let ask = start_question(env, id, &input).await;
    if let Some(answer) = answer {
        let Control::AgentQuestion { id: request, term, prompt, .. } =
            next(phone, |msg| matches!(msg, Control::AgentQuestion { .. })).await
        else {
            unreachable!()
        };
        assert_eq!(term.as_deref(), Some(id));
        assert_eq!(prompt.0, input["prompt"]);
        let mut message = json!({"t": "agent_answer", "id": request});
        message.as_object_mut().unwrap().extend(answer.as_object().unwrap().clone());
        phone.send_json(&message).await.unwrap();
        assert_eq!(
            next(phone, |msg| matches!(msg, Control::AgentQuestionClear { .. })).await,
            Control::AgentQuestionClear { id: request }
        );
    }
    read_answer(ask).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keeps_the_shell_and_exchanges_structured_phone_answers() {
    timeout(Duration::from_secs(15), async {
        let env = Env::new();
        let paths = Paths {
            config: env.path("config"), cache: env.path("cache"), runtime: env.path("run/linkable"),
            downloads: env.path("downloads"),
        };
        let socket = paths.runtime.join("daemon.sock");
        let (stop, stopped) = oneshot::channel::<()>();
        let daemon = tokio::spawn(run_until(Options {
            paths, name: "Test PC".into(), port: 0, allow_loopback: true, discovery: false,
            clock: Arc::new(SystemClock),
        }, async { let _ = stopped.await; }));
        let mut pc = loop {
            if let Ok(pc) = Client::connect(&socket).await { break pc }
            assert!(!daemon.is_finished());
            sleep(Duration::from_millis(5)).await;
        };
        let addr = ([127, 0, 0, 1], pc.state().await.unwrap().port).into();
        let mut phone = Phone::new("Test phone").unwrap();
        pc.request(Command::PairOpen {}).await.unwrap();
        let pending = phone.begin_pair(addr).await.unwrap();
        let pairing = loop {
            let pairing = pc.state().await.unwrap().pairing;
            if pairing.stage == PairStage::Compare { break pairing }
            sleep(Duration::from_millis(5)).await;
        };
        assert_eq!(pairing.code.as_deref(), Some(pending.code()));
        pc.request(Command::PairConfirm { attempt: pairing.attempt.unwrap() }).await.unwrap();
        pending.confirm(&mut phone).await.unwrap();

        let mut window = Window::open(env.command(&["ready"]), 100, 24);
        window.wait_for_line(PROMPT);
        window.run("continued=yes; echo \"$LINKABLE_TERM_ID\" > terminal-id; echo prepared");
        let id = std::fs::read_to_string(env.path("terminal-id")).unwrap();
        let id = id.trim();
        let mut control = phone.connect(addr, Role::Control).await.unwrap();
        let initial = next(&mut control, |msg| matches!(msg, Control::Terms { .. })).await;
        assert_eq!(initial, Control::Terms { list: vec![] });
        let text = json!({"prompt":"What next?","allow_text":true,"timeout_seconds":5});
        assert_eq!(question(&env, id, &mut control, text.clone(), None).await, json!({"status":"unavailable"}));
        control.send_json(&Control::AgentReady).await.unwrap();
        control.send_json(&Control::Ping { n: 42 }).await.unwrap();
        next(&mut control, |msg| matches!(msg, Control::Pong { n: 42 })).await;

        tell_shell(&mut window, "agent broadcast");
        window.wait_for_text("\"shared\":true");
        next(&mut control, |msg| matches!(msg, Control::Terms { list } if list.iter().any(|term| term.id == id))).await;
        let mut term = phone.connect(addr, Role::Term).await.unwrap();
        term.send_json(&PhoneAttach::Attach { term: id.into(), cols: 40, rows: 20 }).await.unwrap();
        while term.recv().await.unwrap().kind != kind::SNAPSHOT {}

        let mut notice = env.command(&["agent", "notify"]).env("LINKABLE_TERM_ID", id)
            .stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        notice.stdin.take().unwrap().write_all(br#"{"title":"Test notice","body":"All set"}"#).unwrap();
        assert!(notice.wait().unwrap().success());
        assert!(matches!(next(&mut control, |msg| matches!(msg, Control::AgentNotice { .. })).await,
            Control::AgentNotice { term: Some(term), title: Secret(title), .. } if term == id && title == "Test notice"));

        let binary = json!({"prompt":"Proceed?","choices":[{"id":"yes","label":"Yes"},{"id":"no","label":"No"}],"timeout_seconds":5});
        assert_eq!(question(&env, id, &mut control, binary, Some(json!({"choice":"no"}))).await,
                   json!({"status":"answered","choice":"no"}));
        assert_eq!(question(&env, id, &mut control, text.clone(), Some(json!({"text":"Tomorrow"}))).await,
                   json!({"status":"answered","text":"Tomorrow"}));
        assert_eq!(question(&env, id, &mut control, text.clone(), Some(json!({}))).await, json!({"status":"cancelled"}));

        let pending = start_question(&env, id, &text).await;
        let Control::AgentQuestion { id: request, .. } =
            next(&mut control, |msg| matches!(msg, Control::AgentQuestion { .. })).await else { unreachable!() };
        pc.request(Command::SetPerm { phone: phone.device_id(), perm: Perm::Terminals, on: false }).await.unwrap();
        assert_eq!(next(&mut control, |msg| matches!(msg, Control::AgentQuestionClear { .. })).await,
                   Control::AgentQuestionClear { id: request });
        assert_eq!(question(&env, id, &mut control, text, None).await, json!({"status":"unavailable"}));
        pc.request(Command::SetPerm { phone: phone.device_id(), perm: Perm::Terminals, on: true }).await.unwrap();
        assert_eq!(read_answer(pending).await, json!({"status":"unavailable"}));
        let mut term = phone.connect(addr, Role::Term).await.unwrap();
        term.send_json(&PhoneAttach::Attach { term: id.into(), cols: 40, rows: 20 }).await.unwrap();
        while term.recv().await.unwrap().kind != kind::SNAPSHOT {}

        tell_shell(&mut window, "agent stop");
        window.wait_for_text("\"shared\":false");
        next(&mut control, |msg| matches!(msg, Control::Terms { list } if list.is_empty())).await;
        timeout(Duration::from_secs(3), async {
            while term.recv().await.is_ok() {}
        }).await.unwrap();
        window.run("echo still $continued");
        window.wait_for_line("still yes");
        assert!(env.output(&["stop", id]).status.success());
        window.wait();
        stop.send(()).unwrap();
        daemon.await.unwrap().unwrap();
    }).await.unwrap();
}
