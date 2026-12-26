//! Opening a shared terminal in the user's terminal app.
//! The command is always a list of arguments; no shell ever sees it.

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Terminal apps in order of preference, and what stands between their name and the command.
const TERMINALS: [(&str, &[&str]); 7] = [
    ("xdg-terminal-exec", &[]),
    ("ptyxis", &["--new-window", "--"]),
    ("gnome-terminal", &["--"]),
    ("kgx", &["--"]),
    ("gnome-console", &["--"]),
    ("konsole", &["-e"]),
    ("xterm", &["-e"]),
];

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    NoTerminal,
    Failed,
}

fn command_line(find: impl Fn(&str) -> Option<PathBuf>, linkable: &OsStr, id: &str) -> Option<Vec<OsString>> {
    if !lk_proto::paths::is_term_id(id) {
        return None;
    }
    let (program, between) = TERMINALS.iter().find_map(|(name, between)| Some((find(name)?, between)))?;
    let mut argv = vec![program.into_os_string()];
    argv.extend(between.iter().map(OsString::from));
    argv.extend([linkable.to_owned(), "attach".into(), id.into()]);
    Some(argv)
}

/// The `linkable` next to this program, so both always have the same version.
fn linkable() -> OsString {
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("linkable")));
    beside
        .filter(|path| path.is_file())
        .or_else(|| glib::find_program_in_path("linkable"))
        .map_or_else(|| "linkable".into(), PathBuf::into_os_string)
}

pub async fn attach(id: &str, display: &gdk::Display) -> Result<(), Failure> {
    let find = |name: &str| glib::find_program_in_path(Path::new(name));
    let argv = command_line(find, &linkable(), id).ok_or(Failure::NoTerminal)?;
    let launcher =
        gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE);
    // The token lets the new window come to the front instead of only asking for attention.
    if let Some(token) = display.app_launch_context().startup_notify_id(gio::AppInfo::NONE, &[]) {
        launcher.setenv("XDG_ACTIVATION_TOKEN", &token, true);
        launcher.setenv("DESKTOP_STARTUP_ID", &token, true);
    }
    // Set by the terminal this app was started from; the new window must not think it is inside that one.
    launcher.unsetenv(lk_proto::TERM_ID_ENV);
    let argv: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
    let process = launcher.spawn(&argv).map_err(|_| Failure::Failed)?;
    // Most terminal apps hand the window to a running instance and return at once. One that stays is fine too.
    let quick_exit = glib::future_with_timeout(std::time::Duration::from_secs(3), process.wait_future()).await;
    match quick_exit {
        Ok(Ok(())) if !process.is_successful() => Err(Failure::Failed),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(installed: &[&str], id: &str) -> Option<Vec<String>> {
        let find = |name: &str| installed.contains(&name).then(|| PathBuf::from("/usr/bin").join(name));
        let argv = command_line(find, OsStr::new("/opt/my apps/linkable"), id)?;
        Some(argv.into_iter().map(|arg| arg.to_string_lossy().into_owned()).collect())
    }

    #[test]
    fn uses_the_preferred_terminal() {
        let expected = ["/usr/bin/ptyxis", "--new-window", "--", "/opt/my apps/linkable", "attach", "k3f9x2"];
        assert_eq!(argv(&["xterm", "ptyxis", "gnome-terminal"], "k3f9x2"), Some(expected.map(Into::into).into()));
        let expected = ["/usr/bin/xdg-terminal-exec", "/opt/my apps/linkable", "attach", "k3f9x2"];
        assert_eq!(argv(&["ptyxis", "xdg-terminal-exec"], "k3f9x2"), Some(expected.map(Into::into).into()));
        let expected = ["/usr/bin/xterm", "-e", "/opt/my apps/linkable", "attach", "k3f9x2"];
        assert_eq!(argv(&["xterm"], "k3f9x2"), Some(expected.map(Into::into).into()));
    }

    #[test]
    fn no_terminal_or_a_bad_id() {
        assert_eq!(argv(&[], "k3f9x2"), None);
        assert_eq!(argv(&["xterm"], "--help; rm"), None);
    }
}
