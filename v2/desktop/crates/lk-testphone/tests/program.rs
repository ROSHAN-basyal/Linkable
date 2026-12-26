//! Every command of the `lk-testphone` program against a real daemon in temporary folders.

use std::{path::Path, process::Stdio, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use lk_daemon::{Options, Paths, SystemClock, client::Client, run_until};
use lk_proto::ipc::{Command, PairStage};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process,
    sync::oneshot,
    time::{sleep, timeout},
};

struct Program<'a> {
    state: &'a Path,
    address: String,
}

impl Program<'_> {
    fn command(&self, arguments: &[&str]) -> process::Command {
        let mut command = process::Command::new(env!("CARGO_BIN_EXE_lk-testphone"));
        command.arg(self.state).arg(&self.address).args(arguments).kill_on_drop(true);
        command
    }

    /// Whether it succeeded, and everything it said.
    async fn run(&self, arguments: &[&str]) -> Result<(bool, String)> {
        let output = self.command(arguments).stdin(Stdio::null()).output().await?;
        let said = [output.stdout, output.stderr].concat();
        Ok((output.status.success(), String::from_utf8(said)?))
    }
}

#[tokio::test]
async fn every_command_works_against_a_real_daemon() -> Result<()> {
    timeout(Duration::from_secs(20), async {
        let home = tempfile::tempdir()?;
        let path = |name: &str| home.path().join(name);
        let options = Options {
            paths: Paths {
                config: path("config"),
                cache: path("cache"),
                runtime: path("run"),
                downloads: path("in/Linkable"),
            },
            name: "Test PC".into(),
            port: 0,
            allow_loopback: true,
            discovery: false,
            clock: Arc::new(SystemClock),
        };
        let socket = options.paths.runtime.join("daemon.sock");
        let (stop, stopped) = oneshot::channel::<()>();
        let daemon = tokio::spawn(run_until(options, async {
            let _ = stopped.await;
        }));
        let mut pc = loop {
            match Client::connect(&socket).await {
                Ok(client) => break client,
                Err(_) if !daemon.is_finished() => sleep(Duration::from_millis(5)).await,
                Err(error) => return Err(error),
            }
        };
        let state = path("phone");
        let program = Program { state: &state, address: format!("127.0.0.1:{}", pc.state().await?.port) };

        ensure!(!program.run(&["control"]).await?.0, "an unpaired phone got in");
        pc.request(Command::PairOpen {}).await?;
        let mut pairing = program.command(&["pair"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let mut shown = String::new();
        let mut screen = BufReader::new(pairing.stdout.take().context("no output")?);
        screen.read_line(&mut shown).await?;
        let attempt = loop {
            let pairing = pc.state().await?.pairing;
            if pairing.stage == PairStage::Compare {
                let code = pairing.code.context("no code")?;
                let digits: String = shown.chars().filter(char::is_ascii_digit).collect();
                ensure!(digits == code, "the codes differ");
                break pairing.attempt.context("no attempt")?;
            }
            sleep(Duration::from_millis(5)).await;
        };
        pc.request(Command::PairConfirm { attempt }).await?;
        pairing.stdin.take().context("no input")?.write_all(b"y\n").await?;
        ensure!(pairing.wait().await?.success(), "pairing failed");

        for arguments in [&["control"][..], &["notify"], &["misbehave", "unknown-kind"], &["misbehave", "oversized"]] {
            let (ok, said) = program.run(arguments).await?;
            ensure!(ok, "{arguments:?}: {said}");
        }
        ensure!(pc.state().await?.recent.len() == 1);
        ensure!(!program.run(&["term", "nothing"]).await?.0, "there is no such terminal");

        let sent = path("holiday.jpg");
        let content: Vec<u8> = (0..3_000_000_u32).map(|index| (index % 251) as u8).collect();
        std::fs::write(&sent, &content)?;
        let (ok, said) = program.run(&["push", sent.to_str().context("path")?]).await?;
        ensure!(ok, "{said}");
        ensure!(std::fs::read(path("in/Linkable/holiday.jpg"))? == content);

        pc.request(Command::SendFiles { phone: None, paths: vec![sent.to_string_lossy().into_owned()] }).await?;
        let state = pc.state().await?;
        let offer = state.transfers.first().context("no transfer")?.id.clone();
        let received = path("received.jpg");
        let (ok, said) = program.run(&["pull", &offer, received.to_str().context("path")?]).await?;
        ensure!(ok, "{said}");
        ensure!(std::fs::read(received)? == content);

        let _ = stop.send(());
        daemon.await?
    })
    .await?
}
