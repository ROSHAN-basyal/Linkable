//! The background service, through `systemctl --user`.

use gtk::{gio, glib};
use std::ffi::OsStr;

const UNIT: &str = "linkable.service";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Present,
    Missing,
}

fn read_load_state(output: &str) -> Unit {
    match output.trim() {
        "" | "not-found" | "error" | "bad-setting" => Unit::Missing,
        _ => Unit::Present,
    }
}

async fn systemctl(args: &[&str]) -> Result<Option<glib::GString>, glib::Error> {
    let mut argv = vec![OsStr::new("systemctl"), OsStr::new("--user")];
    argv.extend(args.iter().map(OsStr::new));
    let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE;
    let process = gio::Subprocess::newv(&argv, flags)?;
    let (output, _) = process.communicate_utf8_future(None).await?;
    Ok(output.filter(|_| process.is_successful()))
}

/// Without systemd there is no unit either.
pub async fn unit() -> Unit {
    let output = systemctl(&["show", "--property=LoadState", "--value", UNIT]).await.ok().flatten();
    read_load_state(output.as_deref().unwrap_or_default())
}

/// `restart` also starts a service that is not running.
pub async fn restart() -> bool {
    // A service that failed too often refuses to start until this is cleared.
    let _ = systemctl(&["reset-failed", UNIT]).await;
    matches!(systemctl(&["restart", UNIT]).await, Ok(Some(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_states() {
        assert_eq!(read_load_state("loaded\n"), Unit::Present);
        assert_eq!(read_load_state("masked\n"), Unit::Present);
        assert_eq!(read_load_state("not-found\n"), Unit::Missing);
        assert_eq!(read_load_state(""), Unit::Missing);
    }
}
