//! How fast files move between a phone and this daemon, over the real protocol with TLS on loopback.
//!
//!     cargo run --release -p lk-daemon --example speed -- FOLDER [MIB]
//!
//! FOLDER decides which disk is measured; everything happens in a temporary folder inside it. The phone's hash is
//! computed beforehand, because a real phone has a processor of its own.

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use lk_daemon::{Options, Paths, SystemClock, client::Client, run_until};
use lk_proto::{
    Frame, MAX_PAYLOAD,
    frame::aio,
    ipc::{Command, PairStage},
    kind,
    msg::{Control, FileMsg},
};
use lk_testphone::{Phone, Role};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    sync::oneshot,
    time::{Instant, sleep},
};

#[tokio::main]
async fn main() -> Result<()> {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().context("Usage: speed FOLDER [MIB]")?;
    let blocks: usize = arguments.next().map_or(Ok(2048), |size| size.parse())?;
    let home = tempfile::Builder::new().prefix("linkable-speed-").tempdir_in(folder)?;
    // Not in FOLDER: the path of a socket may have only about 100 characters.
    let runtime = tempfile::Builder::new().prefix("linkable-speed-").tempdir()?;
    let path = |name: &str| home.path().join(name);
    let options = Options {
        paths: Paths {
            config: path("config"),
            cache: path("cache"),
            runtime: runtime.path().join("run"),
            downloads: path("in/Linkable"),
        },
        name: "Speed test".into(),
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
    let address = ([127, 0, 0, 1], pc.state().await?.port).into();
    let mut phone = Phone::new("Speed phone")?;
    pc.request(Command::PairOpen {}).await?;
    let pending = phone.begin_pair(address).await?;
    let attempt = loop {
        let pairing = pc.state().await?.pairing;
        if pairing.stage == PairStage::Compare {
            break pairing.attempt.context("no attempt")?;
        }
    };
    pc.request(Command::PairConfirm { attempt }).await?;
    pending.confirm(&mut phone).await?;

    let block: Vec<u8> = (0..MAX_PAYLOAD as u32).map(|index| (index.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let packet = Frame::new(kind::DATA, block.clone()).encode()?;
    let mut hash = Sha256::new();
    (0..blocks).for_each(|_| hash.update(&block));
    let sha256 = format!("{:x}", hash.finalize());
    let bytes = (blocks * MAX_PAYLOAD) as u64;
    let speed = |started: Instant| bytes as f64 / started.elapsed().as_secs_f64() / 1e6;
    println!("{blocks} MiB in {}", home.path().display());

    let mut stream = phone.connect(address, Role::File).await?.into_stream();
    for round in 0..3 {
        let push = FileMsg::FilePush {
            id: format!("round-{round}"),
            name: format!("{round}.bin"),
            size: Some(bytes),
            mime: "application/octet-stream".into(),
            mtime: 0,
        };
        let started = Instant::now();
        aio::write(&mut stream, &Frame::json(&push)?).await?;
        ensure!(matches!(aio::read(&mut stream).await?.parse()?, FileMsg::FileGo { offset: 0 }));
        for _ in 0..blocks {
            stream.write_all(&packet).await?;
        }
        let sent = speed(started);
        aio::write(&mut stream, &Frame::json(&FileMsg::FileEnd { sha256: sha256.clone() })?).await?;
        let FileMsg::FileDone { name: Some(name) } = aio::read(&mut stream).await?.parse()? else { bail!("not saved") };
        println!(
            "phone -> PC  {:6.0} MB/s until it is safely on the disk ({sent:.0} MB/s on the wire)",
            speed(started)
        );

        let file: PathBuf = path("in/Linkable").join(name);
        pc.request(Command::SendFiles { phone: None, paths: vec![file.to_string_lossy().into_owned()] }).await?;
        let mut control = phone.connect(address, Role::Control).await?;
        let id = loop {
            if let Control::FileOffer { id, .. } = control.recv_json().await? {
                break id;
            }
        };
        let mut reader = BufReader::with_capacity(256 * 1024, &mut stream);
        let started = Instant::now();
        aio::write(&mut reader, &Frame::json(&FileMsg::FilePull { id, offset: 0 })?).await?;
        ensure!(matches!(aio::read(&mut reader).await?.parse()?, FileMsg::FileInfo { offset: 0, .. }));
        let mut incoming = vec![0; packet.len()];
        for _ in 0..blocks {
            reader.read_exact(&mut incoming).await?;
        }
        ensure!(aio::read(&mut reader).await?.parse::<FileMsg>()? == FileMsg::FileEnd { sha256: sha256.clone() });
        println!("PC -> phone  {:6.0} MB/s", speed(started));
        aio::write(&mut reader, &Frame::json(&FileMsg::FileDone { name: None })?).await?;
        std::fs::remove_file(file)?;
    }
    let _ = stop.send(());
    daemon.await?
}
