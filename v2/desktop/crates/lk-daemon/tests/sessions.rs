mod common;

use std::{os::unix::fs::PermissionsExt, sync::atomic::Ordering, time::Duration};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use common::{Daemon, control, initial, next_control, rejected};
use lk_daemon::client::Client;
use lk_proto::{
    APP_VERSION, Frame, MAX_PAYLOAD, PROTOCOL_VERSION,
    ipc::{Command, PairStage, Perm},
    msg::{Control, ErrorCode, FileMsg, Hello, NotifPost, PairMsg, Role, Secret, Welcome},
    pair,
};
use lk_testphone::{Phone, Session, connect_tls};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

#[tokio::test]
async fn persistence_subscription_replacement_and_unpair() -> Result<()> {
    timeout(Duration::from_secs(15), async {
        let mut daemon = Daemon::start(true).await?;
        let mut listener = Client::connect(daemon.options.paths.runtime.join("daemon.sock")).await?;
        ensure!(listener.subscribe().await?.phones.is_empty());
        let mut phone = Phone::new("Pixel\n 8")?;
        daemon.pair(&mut phone).await?;
        let mut old = phone.connect(daemon.addr, Role::Control).await?;
        initial(&mut old).await?;
        let mut control = phone.connect(daemon.addr, Role::Control).await?;
        initial(&mut control).await?;
        ensure!(timeout(Duration::from_secs(2), old.recv()).await?.is_err());
        control.send_json(&Control::Ping { n: 42 }).await?;
        ensure!(next_control(&mut control).await? == Control::Pong { n: 42 });

        let online = loop {
            let state = listener.next_state().await?;
            if state.phones.first().is_some_and(|p| p.online) {
                break state;
            }
        };
        ensure!(online.phones[0].name == "Pixel 8");
        let mode = std::fs::metadata(daemon.options.paths.runtime.join("daemon.sock"))?.permissions().mode();
        ensure!(mode & 0o777 == 0o600);

        daemon.restart().await?;
        ensure!(!daemon.ipc.state().await?.phones[0].online);
        let mut control = phone.connect(daemon.addr, Role::Control).await?;
        initial(&mut control).await?;
        let mut file = phone.connect(daemon.addr, Role::File).await?;
        daemon.ipc.request(Command::Unpair { phone: phone.device_id() }).await?;
        ensure!(next_control(&mut control).await? == Control::Unpair);
        ensure!(timeout(Duration::from_secs(2), file.recv()).await?.is_err());
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        daemon.stop().await?;
        ensure!(!daemon.options.paths.runtime.join("daemon.sock").exists());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn rejects_unpaired_roles_and_malformed_frames() -> Result<()> {
    timeout(Duration::from_secs(10), async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Unknown")?;
        let conf = phone.tls_config(None)?;
        for role in [Role::Control, Role::Term, Role::File] {
            rejected(connect_tls(daemon.addr, conf.clone()).await?, role, ErrorCode::NotPaired).await?;
        }
        rejected(connect_tls(daemon.addr, conf.clone()).await?, Role::Pair, ErrorCode::PairingClosed).await?;
        for raw in [
            (MAX_PAYLOAD as u32 + 2).to_be_bytes().to_vec(),
            vec![0, 0, 0, 0],
            vec![0, 0, 0, 1, 0xFF],
            vec![0, 0, 0, 2, 1, b'['],
        ] {
            let mut peer = connect_tls(daemon.addr, conf.clone()).await?;
            peer.send_raw(&raw).await?;
            ensure!(matches!(peer.recv_json::<Welcome>().await?, Welcome::Error { code: ErrorCode::BadRequest, .. }));
            ensure!(peer.recv().await.is_err());
        }
        let mut garbage = TcpStream::connect(daemon.addr).await?;
        garbage.write_all(b"this is no TLS handshake").await?;
        let mut bytes = [0; 32];
        let n = garbage.read(&mut bytes).await.unwrap_or_default();
        ensure!(n == 0 || bytes[0] == 21, "Expected closure or a TLS alert");
        daemon.pair(&mut phone).await?;
        let mut control = phone.connect(daemon.addr, Role::Control).await?;
        initial(&mut control).await?;
        control.send_json(&serde_json::json!({"t":"future_message","extra":true})).await?;
        control.send_json(&serde_json::json!({"t":"ping"})).await?;
        ensure!(matches!(next_control(&mut control).await?, Control::Error { code: ErrorCode::BadRequest, .. }));
        daemon.stop().await
    })
    .await?
}

#[tokio::test]
async fn loopback_is_opt_in_and_pending_sockets_time_out() -> Result<()> {
    timeout(Duration::from_secs(14), async {
        let mut denied = Daemon::start(false).await?;
        let phone = Phone::new("Phone")?;
        ensure!(connect_tls(denied.addr, phone.tls_config(None)?).await.is_err());
        denied.stop().await?;
        let mut daemon = Daemon::start(true).await?;
        let mut silent = connect_tls(daemon.addr, phone.tls_config(None)?).await?;
        silent.send_raw(&[0, 0]).await?;
        let mut sockets = [
            TcpStream::connect(daemon.addr).await?,
            TcpStream::connect(daemon.addr).await?,
            TcpStream::connect(daemon.addr).await?,
        ];
        sleep(Duration::from_millis(100)).await;
        let mut fifth = TcpStream::connect(daemon.addr).await?;
        let mut byte = [0];
        ensure!(timeout(Duration::from_secs(2), fifth.read(&mut byte)).await?? == 0);
        let (hello, tls) = tokio::join!(silent.recv(), sockets[0].read(&mut byte));
        ensure!(hello.is_err());
        ensure!(tls? == 0);
        daemon.ipc.request(Command::PairOpen {}).await?;
        let mut phone = phone;
        daemon.pair(&mut phone).await?;
        daemon.stop().await
    })
    .await?
}

#[tokio::test]
async fn wrong_commit_fails_and_window_closes_after_five_attempts() -> Result<()> {
    timeout(Duration::from_secs(10), async {
        let mut daemon = Daemon::start(true).await?;
        let phone = Phone::new("Phone")?;
        daemon.ipc.request(Command::PairOpen {}).await?;
        for index in 0..5 {
            let mut attempt = phone.connect(daemon.addr, Role::Pair).await?;
            if index == 0 {
                rejected(connect_tls(daemon.addr, phone.tls_config(None)?).await?, Role::Pair, ErrorCode::Busy).await?;
            }
            attempt.send_json(&PairMsg::PairCommit { commit: STANDARD.encode(pair::commit(&[1; 32])) }).await?;
            ensure!(matches!(attempt.recv_json::<PairMsg>().await?, PairMsg::PairNonce { .. }));
            attempt.send_json(&PairMsg::PairReveal { nonce: STANDARD.encode([2; 32]) }).await?;
            ensure!(attempt.recv_json::<PairMsg>().await? == PairMsg::PairCancel);
            ensure!(daemon.stage(PairStage::Failed).await?.open == (index < 4));
        }
        rejected(connect_tls(daemon.addr, phone.tls_config(None)?).await?, Role::Pair, ErrorCode::PairingClosed)
            .await?;
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        daemon.stop().await
    })
    .await?
}

#[tokio::test]
async fn local_confirmation_is_required_and_certificate_binding_is_checked() -> Result<()> {
    timeout(Duration::from_secs(10), async {
        let mut daemon = Daemon::start(true).await?;
        let phone = Phone::new("Phone")?;
        let substitute = Phone::new("Different certificate")?;
        daemon.ipc.request(Command::PairOpen {}).await?;
        let np = [7; 32];
        let mut attempt = phone.connect(daemon.addr, Role::Pair).await?;
        let pc = attempt.peer_spki()?;
        attempt.send_json(&PairMsg::PairCommit { commit: STANDARD.encode(pair::commit(&np)) }).await?;
        let PairMsg::PairNonce { nonce } = attempt.recv_json().await? else { anyhow::bail!("Expected PC nonce") };
        let nc: [u8; 32] = STANDARD.decode(nonce)?.try_into().ok().context("Invalid nonce length")?;
        attempt.send_json(&PairMsg::PairReveal { nonce: STANDARD.encode(np) }).await?;
        let actual = pair::code(&phone.spki(), &pc, &np, &nc);
        let different = pair::code(&substitute.spki(), &pc, &np, &nc);
        ensure!(daemon.stage(PairStage::Compare).await?.code.as_deref() == Some(actual.as_str()));
        // Use a second independent local certificate if these two six-digit values coincide.
        let different = if different == actual {
            pair::code(&Phone::new("Another certificate")?.spki(), &pc, &np, &nc)
        } else {
            different
        };
        ensure!(different != actual, "Substitution unexpectedly produced the same displayed value");
        attempt.send_json(&PairMsg::PairConfirm).await?;
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        let attempt_id = daemon.attempt().await?;
        daemon.ipc.request(Command::PairCancel { attempt: attempt_id }).await?;
        ensure!(attempt.recv_json::<PairMsg>().await? == PairMsg::PairCancel);
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        let pending = phone.begin_pair(daemon.addr).await?;
        daemon.stage(PairStage::Compare).await?;
        daemon.clock.0.fetch_add(61_000, Ordering::Relaxed);
        ensure!(daemon.stage(PairStage::Failed).await?.open);
        drop(pending);
        daemon.clock.0.fetch_add(120_000, Ordering::Relaxed);
        ensure!(!daemon.ipc.state().await?.pairing.open);
        daemon.stop().await
    })
    .await?
}

#[tokio::test]
async fn permissions_apply_to_open_file_term_and_control_sessions() -> Result<()> {
    timeout(Duration::from_secs(15), async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Phone")?;
        daemon.pair(&mut phone).await?;
        let mut control = phone.connect(daemon.addr, Role::Control).await?;
        initial(&mut control).await?;
        let mut term = phone.connect(daemon.addr, Role::Term).await?;
        let mut file = phone.connect(daemon.addr, Role::File).await?;
        file.send_json(&FileMsg::FilePush {
            id: "example".into(),
            name: "file.txt".into(),
            size: Some(3),
            mime: "text/plain".into(),
            mtime: 0,
        })
        .await?;
        ensure!(matches!(file.recv_json::<FileMsg>().await?, FileMsg::FileGo { offset: 0 }));
        for perm in [Perm::Files, Perm::Terminals, Perm::Notifications] {
            daemon.ipc.request(Command::SetPerm { phone: phone.device_id(), perm, on: false }).await?;
        }
        ensure!(timeout(Duration::from_secs(2), file.recv()).await?.is_err());
        ensure!(timeout(Duration::from_secs(2), term.recv()).await?.is_err());
        loop {
            if let Control::Perms(perms) = next_control(&mut control).await?
                && !perms.files
                && !perms.terminals
                && !perms.notifications
            {
                break;
            }
        }
        control
            .send_json(&Control::NotifPost(NotifPost {
                seq: 1,
                key: "private-key".into(),
                app: "Chat".into(),
                package: "chat".into(),
                title: "Sender".into(),
                conversation: None,
                text: "Private message".into(),
                time: 0,
                popup: false,
                reply: None,
                icon: None,
                icon_png: None,
            }))
            .await?;
        // It is dropped without an answer, because it may have crossed with the switch. The connection stays.
        control.send_json(&Control::Ping { n: 1 }).await?;
        ensure!(next_control(&mut control).await? == Control::Pong { n: 1 });
        ensure!(daemon.ipc.state().await?.recent.is_empty());
        rejected(connect_tls(daemon.addr, phone.tls_config(phone.pin())?).await?, Role::File, ErrorCode::NotAllowed)
            .await?;
        daemon.stop().await
    })
    .await?
}

fn post(seq: u64, key: &str, text: &str) -> Control {
    Control::NotifPost(NotifPost {
        seq,
        key: key.into(),
        app: "Chat".into(),
        package: "chat".into(),
        title: "Mom".into(),
        conversation: None,
        text: text.into(),
        time: 0,
        popup: false,
        reply: Some("action".into()),
        icon: None,
        icon_png: None,
    })
}

#[tokio::test]
async fn notifications_are_acknowledged_listed_and_answered() -> Result<()> {
    timeout(Duration::from_secs(10), async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Phone")?;
        daemon.pair(&mut phone).await?;
        let mut session = control(&daemon, &phone).await?;
        // A burst, and then the same again after a lost acknowledgement.
        for _ in 0..2 {
            for seq in 0..150 {
                session.send_json(&post(seq, &format!("chat-{seq}"), "Are you home?")).await?;
            }
            for seq in 0..150 {
                ensure!(next_control(&mut session).await? == Control::NotifAck { seq });
            }
        }
        let recent = daemon.ipc.state().await?.recent;
        ensure!(recent.len() == 100 && recent[0].title == "Mom" && recent[0].text == "Are you home?");

        for ok in [true, false] {
            let key = recent[0].key.clone();
            let mut app = Client::connect(daemon.options.paths.runtime.join("daemon.sock")).await?;
            let command = app.request(Command::NotifReply { key, text: "Yes".into() });
            let phone_side = async {
                let Control::NotifReply { req, key, action, text: Secret(text) } = next_control(&mut session).await?
                else {
                    anyhow::bail!("Expected the reply");
                };
                ensure!((key.as_str(), action.as_str(), text.as_str()) == ("chat-149", "action", "Yes"));
                session.send_json(&Control::NotifReplyResult { req, ok, error: None }).await
            };
            let (answer, sent) = tokio::join!(command, phone_side);
            sent?;
            ensure!(answer.is_ok() == ok);
        }
        // Without a connection, the app hears about it at once.
        session.close().await?;
        while daemon.ipc.state().await?.phones[0].online {
            sleep(Duration::from_millis(5)).await;
        }
        let reply = Command::NotifReply { key: recent[0].key.clone(), text: "Yes".into() };
        ensure!(daemon.ipc.request(reply).await.is_err());
        daemon.stop().await
    })
    .await?
}

#[tokio::test]
async fn the_phone_can_end_the_pairing() -> Result<()> {
    timeout(Duration::from_secs(10), async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Phone")?;
        daemon.pair(&mut phone).await?;
        let file = daemon.options.paths.config.join("private.txt");
        std::fs::write(&file, "private")?;
        let send = Command::SendFiles { phone: None, paths: vec![file.to_string_lossy().into_owned()] };
        daemon.ipc.request(send).await?;
        let mut session = control(&daemon, &phone).await?;
        ensure!(matches!(next_control(&mut session).await?, Control::FileOffer { .. }));
        session.send_json(&Control::Unpair).await?;
        ensure!(session.recv().await.is_err());
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        rejected(connect_tls(daemon.addr, phone.tls_config(None)?).await?, Role::Control, ErrorCode::NotPaired).await?;
        // Pairing again starts from nothing: the file from before is not offered.
        daemon.pair(&mut phone).await?;
        let mut session = control(&daemon, &phone).await?;
        session.send_json(&Control::Ping { n: 7 }).await?;
        ensure!(next_control(&mut session).await? == Control::Pong { n: 7 });
        ensure!(timeout(Duration::from_millis(300), session.recv()).await.is_err());
        daemon.stop().await
    })
    .await?
}

#[tokio::test]
async fn nobody_gets_in_before_during_or_after_pairing() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let mut phone = Phone::new("Review phone")?;
    let config = phone.tls_config(None)?;
    let addr = daemon.addr;
    let check = |role, code| {
        let config = config.clone();
        async move { rejected(connect_tls(addr, config).await?, role, code).await }
    };
    check(Role::Pair, ErrorCode::PairingClosed).await?;
    for role in [Role::Control, Role::File, Role::Term] {
        check(role, ErrorCode::NotPaired).await?;
    }

    daemon.ipc.request(Command::PairOpen {}).await?;
    let pending = phone.begin_pair(daemon.addr).await?;
    let compare = daemon.stage(PairStage::Compare).await?;
    ensure!(compare.code.as_deref() == Some(pending.code()));
    check(Role::Pair, ErrorCode::Busy).await?;
    for role in [Role::Control, Role::File, Role::Term] {
        check(role, ErrorCode::NotPaired).await?;
    }
    daemon.ipc.request(Command::PairConfirm { attempt: compare.attempt.context("no attempt")? }).await?;
    pending.confirm(&mut phone).await?;

    let mut old = control(&daemon, &phone).await?;
    let mut live_file = phone.connect(daemon.addr, Role::File).await?;
    let mut live_term = phone.connect(daemon.addr, Role::Term).await?;
    daemon.ipc.request(Command::Unpair { phone: phone.device_id() }).await?;
    ensure!(matches!(receive::<Control>(&mut old).await?, Control::Unpair));
    for connection in [&mut live_file, &mut live_term] {
        ensure!(timeout(Duration::from_secs(4), connection.recv()).await?.is_err());
    }
    for role in [Role::Control, Role::File, Role::Term] {
        check(role, ErrorCode::NotPaired).await?;
    }
    check(Role::Pair, ErrorCode::PairingClosed).await?;
    daemon.stop().await
}

#[tokio::test]
async fn permissions_that_are_off_survive_a_new_pairing_and_a_restart() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let mut phone = Phone::new("Review phone")?;
    daemon.pair(&mut phone).await?;
    let phone_id = phone.device_id();
    for perm in [Perm::Terminals, Perm::Files, Perm::Notifications] {
        daemon.ipc.request(Command::SetPerm { phone: phone_id.clone(), perm, on: false }).await?;
    }
    daemon.pair(&mut phone).await?;
    daemon.restart().await?;
    let mut connection = phone.connect(daemon.addr, Role::Control).await?;
    ensure!(matches!(receive::<Control>(&mut connection).await?, Control::Perms(p)
        if !p.files && !p.notifications && !p.terminals));
    for role in [Role::Term, Role::File] {
        let config = phone.tls_config(phone.pin())?;
        rejected(connect_tls(daemon.addr, config).await?, role, ErrorCode::NotAllowed).await?;
    }
    daemon.stop().await
}

#[tokio::test]
async fn messages_may_arrive_in_any_pieces() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let mut phone = Phone::new("Review phone")?;
    daemon.pair(&mut phone).await?;
    let config = phone.tls_config(phone.pin())?;
    let hello = Frame::json(&Hello::Hello {
        v: PROTOCOL_VERSION,
        role: Role::Control,
        name: "Phone 🌱".into(),
        app: APP_VERSION.into(),
    })?
    .encode()?;
    for boundary in 1..hello.len() {
        let mut session = connect_tls(daemon.addr, config.clone()).await?;
        session.send_raw(&hello[..boundary]).await?;
        tokio::task::yield_now().await;
        session.send_raw(&hello[boundary..]).await?;
        ensure!(matches!(receive::<Welcome>(&mut session).await?, Welcome::Welcome { .. }));
        initial(&mut session).await?;
    }

    let mut session = control(&daemon, &phone).await?;
    let mut batch = Frame::json(&serde_json::json!({"t":"future_message","items":[1,2,3]}))?.encode()?;
    for n in [u64::MAX - 1, u64::MAX] {
        batch.extend(Frame::json(&Control::Ping { n })?.encode()?);
    }
    for boundary in 0..=batch.len() {
        session.send_raw(&batch[..boundary]).await?;
        session.send_raw(&batch[boundary..]).await?;
        for n in [u64::MAX - 1, u64::MAX] {
            ensure!(matches!(receive::<Control>(&mut session).await?, Control::Pong { n: got } if got == n));
        }
    }
    let big =
        Frame::json(&serde_json::json!({"t":"ping","n":9,"ignored": ["x".repeat(MAX_PAYLOAD - 128)]}))?.encode()?;
    for chunk in big.chunks(31_337) {
        session.send_raw(chunk).await?;
    }
    ensure!(matches!(receive::<Control>(&mut session).await?, Control::Pong { n: 9 }));
    // A disconnected mid-frame session leaves the next connection independent.
    session.send_raw(&batch[..3]).await?;
    drop(session);
    let mut fresh = control(&daemon, &phone).await?;
    fresh.send_json(&Control::Ping { n: 10 }).await?;
    ensure!(matches!(receive::<Control>(&mut fresh).await?, Control::Pong { n: 10 }));
    daemon.stop().await
}

async fn receive<T: serde::de::DeserializeOwned>(session: &mut Session) -> Result<T> {
    timeout(Duration::from_secs(4), session.recv_json()).await?
}

/// The disk is full while the user removes a phone. It must not be trusted again after a restart.
#[tokio::test]
async fn a_removed_phone_does_not_come_back_with_a_restart() -> Result<()> {
    // Nothing is read-only for root, as whom this may run in a sandbox.
    if nix::unistd::geteuid().is_root() {
        return Ok(());
    }
    timeout(Duration::from_secs(10), async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Phone")?;
        daemon.pair(&mut phone).await?;
        let config = daemon.options.paths.config.clone();
        let mode = |mode| std::fs::set_permissions(&config, std::fs::Permissions::from_mode(mode));
        let unpair = || Command::Unpair { phone: phone.device_id() };
        mode(0o500)?;
        for _ in 0..2 {
            let error = daemon.ipc.request(unpair()).await.err().context("it did not say that this is not saved")?;
            ensure!(error.to_string().contains("could not be saved"), "{error}");
            let phones = daemon.ipc.state().await?.phones;
            ensure!(phones.len() == 1 && !phones[0].online && !phones[0].perms.terminals);
            rejected(connect_tls(daemon.addr, phone.tls_config(None)?).await?, Role::Term, ErrorCode::NotPaired)
                .await?;
        }
        // The daemon saves it by itself when it can, at the latest when it stops.
        mode(0o700)?;
        daemon.restart().await?;
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        rejected(connect_tls(daemon.addr, phone.tls_config(None)?).await?, Role::Control, ErrorCode::NotPaired).await?;
        daemon.stop().await
    })
    .await?
}
