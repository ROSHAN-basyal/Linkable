//! What strangers on the network, and paired phones that misbehave, can and cannot do.

mod common;

use std::{
    fs,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use common::{Daemon, control, initial, next_control, rejected};
use lk_proto::{
    Frame, MAX_PAYLOAD,
    frame::aio,
    ipc::{Command, PairStage, Perm, TransferState},
    kind,
    msg::{Control, ErrorCode, FileMsg, PairMsg, Role, Welcome},
};
use lk_testphone::{Phone, Session, connect_tls};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Instant, sleep, timeout},
};
use tokio_rustls::TlsAcceptor;

async fn within<T>(seconds: u64, test: impl Future<Output = Result<T>>) -> Result<T> {
    timeout(Duration::from_secs(seconds), test).await?
}

#[tokio::test]
async fn a_stolen_certificate_is_worthless_without_its_key() -> Result<()> {
    within(10, async {
        let mut daemon = Daemon::start(true).await?;
        let mut victim = Phone::new("Phone")?;
        daemon.pair(&mut victim).await?;
        let attacker = Phone::new("Attacker")?;
        // The client side of TLS 1.3 is done before the server has checked it, so the refusal shows on the first read.
        if let Ok(mut session) = connect_tls(daemon.addr, attacker.forged_config(&victim)?).await {
            ensure!(session.hello(Role::Control, "Phone").await.is_err());
        }
        ensure!(!daemon.ipc.state().await?.phones[0].online);
        // The same handshake with the right key works, so it was the signature that failed.
        control(&daemon, &victim).await?;
        daemon.stop().await
    })
    .await
}

/// A relay with its own certificates on both sides. It passes on every message unchanged, which is the best it can do.
async fn relay(pc: std::net::SocketAddr) -> Result<(std::net::SocketAddr, tokio::task::JoinHandle<Result<()>>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    let attacker = Phone::new("Relay")?;
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await?;
        let mut phone = TlsAcceptor::from(attacker.server_config()?).accept(socket).await?;
        let mut pc = connect_tls(pc, attacker.tls_config(None)?).await?.into_stream();
        tokio::io::copy_bidirectional(&mut phone, &mut pc).await?;
        Ok(())
    });
    Ok((address, task))
}

#[tokio::test]
async fn a_man_in_the_middle_makes_the_codes_differ() -> Result<()> {
    within(10, async {
        let mut daemon = Daemon::start(true).await?;
        daemon.ipc.request(Command::PairOpen {}).await?;
        let (address, relay) = relay(daemon.addr).await?;
        let phone = Phone::new("Phone")?;
        let pending = phone.begin_pair(address).await?;
        let shown = daemon.stage(PairStage::Compare).await?;
        ensure!(shown.phone_name.as_deref() == Some("Phone"), "the relay is invisible apart from the code");
        let code = shown.code.context("no code")?;
        // One chance in a million that they agree anyway.
        ensure!(code != pending.code());
        // The user sees that and says no.
        let attempt = shown.attempt.context("no attempt")?;
        daemon.ipc.request(Command::PairCancel { attempt }).await?;
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        drop(pending);
        relay.abort();
        daemon.stop().await
    })
    .await
}

#[tokio::test]
async fn a_decision_counts_only_for_the_attempt_it_names() -> Result<()> {
    within(15, async {
        let mut daemon = Daemon::start(true).await?;
        let mut user = Phone::new("Phone")?;
        daemon.ipc.request(Command::PairOpen {}).await?;
        let first = user.begin_pair(daemon.addr).await?;
        let first_id = daemon.attempt().await?;
        // While one attempt runs, nobody else gets a code onto the screen, and nobody gets in by another door.
        let stranger = Phone::new("Stranger")?;
        let conf = stranger.tls_config(None)?;
        rejected(connect_tls(daemon.addr, conf.clone()).await?, Role::Pair, ErrorCode::Busy).await?;
        for role in [Role::Control, Role::Term, Role::File] {
            rejected(connect_tls(daemon.addr, conf.clone()).await?, role, ErrorCode::NotPaired).await?;
        }
        // The first attempt breaks off just as the user clicks, and a stranger's code takes its place.
        drop(first);
        daemon.stage(PairStage::Failed).await?;
        ensure!(daemon.ipc.state().await?.pairing.attempt.is_none());
        let mut second = stranger.connect(daemon.addr, Role::Pair).await?;
        let nonce = [5; 32];
        let encode = |bytes: &[u8]| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
        second.send_json(&PairMsg::PairCommit { commit: encode(&lk_proto::pair::commit(&nonce)) }).await?;
        ensure!(matches!(second.recv_json().await?, PairMsg::PairNonce { .. }));
        second.send_json(&PairMsg::PairReveal { nonce: encode(&nonce) }).await?;
        second.send_json(&PairMsg::PairConfirm).await?;
        let second_id = daemon.attempt().await?;
        ensure!(first_id != second_id);
        for command in [
            Command::PairConfirm { attempt: first_id.clone() },
            Command::PairCancel { attempt: first_id.clone() },
            Command::PairConfirm { attempt: String::new() },
            // The right one, but faster than anybody can compare a code that has just changed.
            Command::PairConfirm { attempt: second_id.clone() },
        ] {
            ensure!(daemon.ipc.request(command).await.is_err());
        }
        // Later, only the name of the attempt still protects the user.
        sleep(Duration::from_millis(1600)).await;
        ensure!(daemon.ipc.request(Command::PairConfirm { attempt: first_id }).await.is_err());
        ensure!(daemon.stage(PairStage::Compare).await?.attempt.as_deref() == Some(second_id.as_str()));
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        daemon.ipc.request(Command::PairCancel { attempt: second_id }).await?;
        ensure!(second.recv_json::<PairMsg>().await? == PairMsg::PairCancel);

        // Opening the window again starts afresh.
        daemon.pair(&mut user).await?;
        ensure!(daemon.ipc.state().await?.phones.len() == 1);
        daemon.stop().await
    })
    .await
}

#[tokio::test]
async fn pairing_again_does_not_bring_back_terminal_access() -> Result<()> {
    within(10, async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Phone")?;
        daemon.pair(&mut phone).await?;
        let mut old = control(&daemon, &phone).await?;
        let off = Command::SetPerm { phone: phone.device_id(), perm: Perm::Terminals, on: false };
        daemon.ipc.request(off).await?;
        daemon.pair(&mut phone).await?;
        while old.recv().await.is_ok() {}
        let session = phone.connect(daemon.addr, Role::Term).await;
        ensure!(session.err().context("terminal access came back")?.to_string().contains("NotAllowed"));
        ensure!(!daemon.ipc.state().await?.phones[0].perms.terminals);
        daemon.stop().await
    })
    .await
}

#[tokio::test]
async fn a_newer_phone_hears_which_version_it_needs() -> Result<()> {
    within(10, async {
        let mut daemon = Daemon::start(true).await?;
        let config = Phone::new("Phone")?.tls_config(None)?;
        for hello in [
            serde_json::json!({"t":"hello","v":3,"role":"hologram","name":7}),
            serde_json::json!({"t":"hello","v":1,"role":"pair","name":"Phone","app":"1"}),
        ] {
            let mut session = connect_tls(daemon.addr, config.clone()).await?;
            session.send_json(&hello).await?;
            ensure!(matches!(session.recv_json().await?, Welcome::Error { code: ErrorCode::Version, .. }));
        }
        daemon.stop().await
    })
    .await
}

/// Somebody who is turned away and then does not hang up must not get a second place while the first is still taken.
#[tokio::test]
async fn a_rejected_connection_keeps_its_place_until_it_is_closed() -> Result<()> {
    within(15, async {
        let mut daemon = Daemon::start(true).await?;
        let config = Phone::new("Stranger")?.tls_config(None)?;
        let mut lingering = Vec::new();
        for _ in 0..4 {
            let mut session = connect_tls(daemon.addr, config.clone()).await?;
            session.send_json(&serde_json::json!({"t":"hello","v":2,"role":"control","name":"x","app":"x"})).await?;
            lingering.push(session);
        }
        // Give the daemon time to answer all four. It waits up to 300 ms for each of them to take its leave.
        for session in &mut lingering {
            ensure!(matches!(session.recv_json().await?, Welcome::Error { code: ErrorCode::NotPaired, .. }));
        }
        let mut fifth = TcpStream::connect(daemon.addr).await?;
        let refused = timeout(Duration::from_millis(100), fifth.read(&mut [0; 1])).await;
        // Either the places are still taken and the fifth is refused at once, or the four are closed for good.
        if refused.is_err() {
            for session in &mut lingering {
                ensure!(timeout(Duration::from_millis(100), session.recv()).await?.is_err());
            }
        }
        sleep(Duration::from_millis(500)).await;
        rejected(connect_tls(daemon.addr, config).await?, Role::Control, ErrorCode::NotPaired).await?;
        daemon.stop().await
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_of_strangers_does_not_disturb_a_paired_phone() -> Result<()> {
    within(20, async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Phone")?;
        daemon.pair(&mut phone).await?;
        let mut session = control(&daemon, &phone).await?;
        let address = daemon.addr;
        let garbage: Arc<Vec<u8>> = Arc::new((0..4096).map(|index: u32| (index * 31) as u8).collect());
        let flood: Vec<_> = (0..8)
            .map(|worker| {
                let garbage = garbage.clone();
                tokio::spawn(async move {
                    for round in 0..100 {
                        let Ok(mut socket) = TcpStream::connect(address).await else { continue };
                        // Some send nonsense, some the start of a real handshake, some nothing.
                        let _ = match (worker + round) % 3 {
                            0 => socket.write_all(&garbage).await,
                            1 => socket.write_all(&[22, 3, 1, 2, 0, 1, 0, 1, 252, 3, 3]).await,
                            _ => Ok(()),
                        };
                        if round % 10 == 0 {
                            sleep(Duration::from_millis(20)).await;
                        }
                    }
                })
            })
            .collect();
        let mut slowest = Duration::ZERO;
        for n in 0..50 {
            let started = Instant::now();
            session.send_json(&Control::Ping { n }).await?;
            ensure!(next_control(&mut session).await? == Control::Pong { n });
            slowest = slowest.max(started.elapsed());
            sleep(Duration::from_millis(5)).await;
        }
        ensure!(slowest < Duration::from_millis(500), "a ping took {slowest:?}");
        for task in flood {
            task.await?;
        }
        ensure!(daemon.ipc.state().await?.phones.len() == 1);
        // Once it is over, new connections work again.
        while phone.connect(daemon.addr, Role::File).await.is_err() {
            sleep(Duration::from_millis(100)).await;
        }
        daemon.stop().await
    })
    .await
}

/// A phone that sends requests and never reads the answers.
#[tokio::test]
async fn a_phone_that_does_not_read_holds_up_only_itself() -> Result<()> {
    within(20, async {
        let mut daemon = Daemon::start(true).await?;
        let (mut deaf, mut phone) = (Phone::new("Deaf")?, Phone::new("Phone")?);
        daemon.pair(&mut deaf).await?;
        daemon.pair(&mut phone).await?;
        let mut silent = control(&daemon, &deaf).await?;
        let mut session = control(&daemon, &phone).await?;
        let flood = async {
            let ping = Frame::json(&Control::Ping { n: 1 })?.encode()?;
            let pings: Vec<u8> = ping.iter().copied().cycle().take(ping.len() * 10_000).collect();
            // The daemon stops reading when its answers are not taken, so this blocks at some point.
            for _ in 0..100 {
                silent.send_raw(&pings).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        ensure!(timeout(Duration::from_secs(3), flood).await.is_err(), "the daemon kept reading");
        let started = Instant::now();
        session.send_json(&Control::Ping { n: 2 }).await?;
        ensure!(next_control(&mut session).await? == Control::Pong { n: 2 });
        ensure!(started.elapsed() < Duration::from_millis(500));
        // Unpairing the stuck phone does not get stuck either.
        daemon.ipc.request(Command::Unpair { phone: deaf.device_id() }).await?;
        ensure!(daemon.ipc.state().await?.phones.len() == 1);
        ensure!(started.elapsed() < Duration::from_secs(2));
        daemon.stop().await
    })
    .await
}

async fn start_upload(daemon: &Daemon, phone: &Phone) -> Result<Session> {
    let mut file = phone.connect(daemon.addr, Role::File).await?;
    let push = FileMsg::FilePush {
        id: "upload".into(),
        name: "video.mp4".into(),
        size: Some(64 * MAX_PAYLOAD as u64),
        mime: "video/mp4".into(),
        mtime: 0,
    };
    file.send_json(&push).await?;
    ensure!(matches!(file.recv_json().await?, FileMsg::FileGo { offset: 0 }));
    Ok(file)
}

#[tokio::test]
async fn switching_files_off_or_unpairing_stops_a_running_upload() -> Result<()> {
    within(20, async {
        for unpair in [false, true] {
            let mut daemon = Daemon::start(true).await?;
            let mut phone = Phone::new("Phone")?;
            daemon.pair(&mut phone).await?;
            let mut session = control(&daemon, &phone).await?;
            let mut file = start_upload(&daemon, &phone).await?;
            let chunk = Frame::new(kind::DATA, vec![7; MAX_PAYLOAD]);
            for _ in 0..4 {
                file.send(&chunk).await?;
            }
            let id = phone.device_id();
            daemon
                .ipc
                .request(if unpair {
                    Command::Unpair { phone: id }
                } else {
                    Command::SetPerm { phone: id, perm: Perm::Files, on: false }
                })
                .await?;
            // The daemon hangs up. Sending more fails sooner or later.
            let sending = async { while file.send(&chunk).await.is_ok() {} };
            timeout(Duration::from_secs(3), sending).await.context("the daemon still takes data")?;
            let expected = if unpair { TransferState::Cancelled } else { TransferState::Waiting };
            // The worker may still be writing its last block when the connection is gone.
            let settled = async {
                while !matches!(daemon.ipc.state().await?.transfers.as_slice(), [one] if one.state == expected) {
                    sleep(Duration::from_millis(5)).await;
                }
                Ok::<_, anyhow::Error>(())
            };
            timeout(Duration::from_secs(2), settled).await.context("the upload did not settle")??;
            let downloads = &daemon.options.paths.downloads;
            ensure!(!downloads.join("video.mp4").exists());
            let left = fs::read_dir(downloads.join(".linkable-partials"))?.count();
            ensure!(left == usize::from(!unpair), "{left} unfinished files");
            if unpair {
                while next_control(&mut session).await? != Control::Unpair {}
            } else {
                session.send_json(&Control::Ping { n: 1 }).await?;
                while next_control(&mut session).await? != (Control::Pong { n: 1 }) {}
            }
            daemon.stop().await?;
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn messages_only_the_pc_may_send_and_oversized_ones_end_the_connection() -> Result<()> {
    within(10, async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Phone")?;
        daemon.pair(&mut phone).await?;
        for bad in [
            Frame::json(&Control::NotifAck { seq: 1 })?,
            Frame::json(&serde_json::json!({"t":"notif_post","seq":-1}))?,
            Frame::new(kind::DATA, vec![0; 10]),
            Frame::new(kind::JSON, vec![b'['; 100_000]),
        ] {
            let mut session = control(&daemon, &phone).await?;
            session.send(&bad).await?;
            ensure!(matches!(next_control(&mut session).await?, Control::Error { code: ErrorCode::BadRequest, .. }));
            ensure!(session.recv().await.is_err());
        }
        for role in [Role::Term, Role::File] {
            let mut session = phone.connect(daemon.addr, role).await?;
            session.send_raw(&[0xFF; 64]).await?;
            ensure!(matches!(session.recv_json().await?, Welcome::Error { code: ErrorCode::BadRequest, .. }));
        }
        daemon.stop().await
    })
    .await
}

/// The local socket is for this user, but a broken client must not take the daemon with it.
#[tokio::test]
async fn broken_local_clients_are_harmless() -> Result<()> {
    within(10, async {
        let mut daemon = Daemon::start(true).await?;
        let path = daemon.options.paths.runtime.join("daemon.sock");
        let mut idle = Vec::new();
        for index in 0..40 {
            let mut socket = tokio::net::UnixStream::connect(&path).await?;
            let _ = match index % 4 {
                0 => socket.write_all(&[0xFF; 100]).await,
                1 => socket.write_all(&[0, 0]).await,
                2 => aio::write(&mut socket, &Frame::json(&serde_json::json!({"t":"req","id":1,"cmd":"format_disk"}))?)
                    .await
                    .map_err(std::io::Error::other),
                _ => Ok(()),
            };
            idle.push(socket);
        }
        ensure!(daemon.ipc.state().await?.phones.is_empty());
        let unknown = Command::Unpair { phone: "nobody".into() };
        ensure!(daemon.ipc.request(unknown).await.is_err());
        let Err(error) =
            daemon.ipc.request(Command::SendFiles { phone: None, paths: vec!["/etc/hostname".into()] }).await
        else {
            bail!("there is no phone to send to");
        };
        ensure!(error.to_string() == "No phone is paired.", "{error}");
        daemon.stop().await
    })
    .await
}

#[tokio::test]
async fn a_second_control_connection_takes_all_authority_from_the_first() -> Result<()> {
    within(10, async {
        let mut daemon = Daemon::start(true).await?;
        let mut phone = Phone::new("Phone")?;
        daemon.pair(&mut phone).await?;
        for _ in 0..20 {
            let mut old = control(&daemon, &phone).await?;
            let config = phone.tls_config(phone.pin())?;
            let mut new = connect_tls(daemon.addr, config).await?;
            // Both at the same moment. Whatever comes first, the phone stays paired or is properly gone.
            let (sent, welcome) = tokio::join!(old.send_json(&Control::Unpair), new.hello(Role::Control, "Phone"));
            let _ = sent;
            let paired = !daemon.ipc.state().await?.phones.is_empty();
            match welcome {
                Ok(_) if paired => {
                    initial(&mut new).await?;
                    new.send_json(&Control::Ping { n: 1 }).await?;
                    ensure!(next_control(&mut new).await? == Control::Pong { n: 1 });
                    // The old one has been replaced, so its request is void, however late it is carried out.
                    sleep(Duration::from_millis(20)).await;
                    ensure!(daemon.ipc.state().await?.phones.len() == 1);
                }
                Ok(_) => {
                    ensure!(timeout(Duration::from_secs(1), async { while new.recv().await.is_ok() {} }).await.is_ok())
                }
                Err(_) => ensure!(!paired),
            }
            if !paired {
                daemon.pair(&mut phone).await?;
            }
        }
        daemon.stop().await
    })
    .await
}

#[tokio::test]
async fn thousands_of_connections_leave_nothing_behind() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let mut phone = Phone::new("Review phone")?;
    daemon.pair(&mut phone).await?;
    let mut session = control(&daemon, &phone).await?;
    let fd_count = || -> Result<usize> { Ok(fs::read_dir("/proc/self/fd")?.count()) };
    let initial_fds = fd_count()?;
    let start = Instant::now();
    for batch in 0..24 {
        for _ in 0..125 {
            drop(TcpStream::connect(daemon.addr).await?);
        }
        session.send_json(&Control::Ping { n: batch }).await?;
        ensure!(matches!(next_control(&mut session).await?, Control::Pong { n } if n == batch));
    }
    sleep(Duration::from_millis(300)).await;
    let final_fds = fd_count()?;
    println!("3000 loopback reconnects in {:?}, descriptor count {initial_fds} -> {final_fds}", start.elapsed());
    ensure!(final_fds <= initial_fds + 2);
    daemon.ipc.request(Command::PairOpen {}).await?;
    daemon.clock.0.fetch_add(181_000, Ordering::Relaxed);
    let newcomer = Phone::new("New phone")?;
    rejected(connect_tls(daemon.addr, newcomer.tls_config(None)?).await?, Role::Pair, ErrorCode::PairingClosed).await?;
    daemon.stop().await
}
