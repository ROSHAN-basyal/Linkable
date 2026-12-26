//! The daemon for tests of the phone's code: in one folder, on a free port, and not announced on the network.

use std::{path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use lk_daemon::{Options, Paths, SystemClock};

#[tokio::main]
async fn main() -> Result<()> {
    let home: PathBuf = std::env::args_os().nth(1).context("Usage: loopback FOLDER")?.into();
    lk_daemon::run(Options {
        paths: Paths {
            config: home.join("config/linkable2"),
            cache: home.join("cache/linkable2"),
            runtime: home.join("run/linkable"),
            downloads: home.join("downloads"),
        },
        name: "test-pc".into(),
        port: 0,
        allow_loopback: true,
        discovery: false,
        clock: Arc::new(SystemClock),
    })
    .await
}
