//! Opens what the user clicked on in a popup.

use anyhow::{Context, Result, ensure};
use std::{
    env,
    ffi::{OsStr, OsString},
    fmt::Write,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, time};
use zbus::Connection;

use crate::opens_safely;

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Launch {
    Reply(String),
    Recent,
    Open(PathBuf),
    ShowInFolder(Vec<PathBuf>),
}

/// `token` proves to the desktop that the user asked for the window, so that it may come to the front.
pub(super) fn launch(action: Launch, token: Option<String>) {
    tokio::spawn(async move {
        let token = token.unwrap_or_default();
        // A popup can stay for hours. By now something else may be in that place.
        let action = match action {
            Launch::Open(path) if !still_opens(&path).await => Launch::ShowInFolder(vec![path]),
            action => action,
        };
        let (program, arguments): (OsString, Vec<OsString>) = match action {
            Launch::Recent => (app(), vec!["--recent".into()]),
            Launch::Reply(key) => (app(), vec!["--reply".into(), key.into()]),
            Launch::Open(path) => ("xdg-open".into(), vec![path.into()]),
            Launch::ShowInFolder(paths) => {
                if matches!(time::timeout(TIMEOUT, show_in_folder(&paths, &token)).await, Ok(Ok(()))) {
                    return;
                }
                let Some(folder) = paths.first().and_then(|path| path.parent()) else { return };
                ("xdg-open".into(), vec![folder.into()])
            }
        };
        if start(&program, &arguments, &token).await.is_err() {
            tracing::warn!("Could not open what was clicked in a popup");
        }
    });
}

async fn still_opens(path: &Path) -> bool {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || opens_safely(&path)).await.unwrap_or_default()
}

/// Both programs are installed side by side, in a folder that is not always in the PATH of a service.
fn app() -> OsString {
    let beside = env::current_exe().ok().map(|path| path.with_file_name("linkable-app"));
    beside.filter(|path| path.is_file()).map_or_else(|| "linkable-app".into(), Into::into)
}

/// Start a program as a unit of its own. As a child of this service, it would share its restrictions and be killed with it.
async fn start(program: &OsStr, arguments: &[OsString], token: &str) -> Result<()> {
    let mut unit = Command::new("systemd-run");
    unit.args(["--user", "--collect", "--quiet", "--property=ExitType=cgroup"]);
    if !token.is_empty() {
        unit.arg(format!("--setenv=XDG_ACTIVATION_TOKEN={token}"));
    }
    unit.arg("--").arg(program).args(arguments.iter().map(|argument| literal(argument)));
    unit.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if unit.status().await.is_ok_and(|status| status.success()) {
        return Ok(());
    }
    let mut child = Command::new(program);
    child.args(arguments).env_remove("XDG_ACTIVATION_TOKEN").stdin(Stdio::null());
    if !token.is_empty() {
        child.env("XDG_ACTIVATION_TOKEN", token);
    }
    ensure!(child.status().await?.success(), "The program failed");
    Ok(())
}

/// `systemd-run` replaces `$HOME` and the like in arguments, and a file may be called that.
fn literal(argument: &OsStr) -> OsString {
    let doubled =
        argument.as_bytes().iter().flat_map(|byte| std::iter::repeat_n(*byte, 1 + usize::from(*byte == b'$')));
    OsString::from_vec(doubled.collect())
}

async fn show_in_folder(paths: &[PathBuf], token: &str) -> Result<()> {
    let name = "org.freedesktop.FileManager1";
    let uris = paths.iter().map(|path| file_uri(path)).collect::<Result<Vec<_>, _>>().context("Build the addresses")?;
    let connection = Connection::session().await?;
    connection
        .call_method(Some(name), "/org/freedesktop/FileManager1", Some(name), "ShowItems", &(uris, token))
        .await?;
    Ok(())
}

fn file_uri(path: &Path) -> Result<String, std::fmt::Error> {
    let mut uri = String::from("file://");
    for byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'/' | b'-' | b'.' | b'_' | b'~' => uri.push(*byte as char),
            _ => write!(uri, "%{byte:02X}")?,
        }
    }
    Ok(uri)
}

#[cfg(test)]
#[test]
fn file_names_reach_other_programs_unchanged() {
    assert_eq!(file_uri(Path::new("/a b/ü#1.jpg")).as_deref(), Ok("file:///a%20b/%C3%BC%231.jpg"));
    assert_eq!(literal(OsStr::new("/a/${HOME} $x ü.jpg")), "/a/$${HOME} $$x ü.jpg");
}
