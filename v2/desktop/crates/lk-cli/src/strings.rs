use std::fmt::Display;
use std::io;
use std::path::Path;

use lk_proto::ipc::Phone;
use lk_proto::msg::TermInfo;
use lk_proto::text::device_name;

use crate::local::Probe;

pub(crate) const HELP: &str = "\
Usage: linkable [command]

With no command, share this terminal.

  ready            Start a private terminal that can be shared later
  agent            Control sharing and contact the phone (run linkable agent --help)
  list             List shared terminals
  attach [id]      Open a shared terminal in this window
  stop <id>        End a shared terminal
  status           Show daemon and phone status
  pair             Pair a phone
  send <files…>    Send files to a phone
  setup            Start Linkable with your session and add it to the app menu
  setup --remove   Undo setup
  daemon           Run the daemon
  --help           Show this help
  --version        Show the version";
pub(crate) const USAGE: &str = "Run `linkable --help` for usage.";
pub(crate) const SEND_USAGE: &str = "Usage: linkable send <files…>";
pub(crate) const EMPTY_FILE_NAME: &str = "Provide a file name to send.";
pub(crate) const INVALID_FILE_NAME: &str = "File names must be valid UTF-8.";
pub(crate) const NEED_TERMINAL: &str = "Run this command in a terminal.";
pub(crate) const ALREADY_SHARED: &str = "This terminal is already shared.";
pub(crate) const SEVERAL_TERMS: &str = "Several terminals match. Run `linkable list`.";
pub(crate) const HOST_LOST: &str = "linkable: The shared terminal stopped unexpectedly.";
pub(crate) const OTHER_WINDOW_SIZE: &str = "Sized for another window · press a key to use it here";
pub(crate) const TERM_NOT_FOUND: &str = "Shared terminal not found. Run `linkable list`.";
pub(crate) const NO_TERMINALS: &str = "No shared terminals.";
pub(crate) const DAEMON_OFFLINE: &str = "The daemon is not running. Run `linkable setup`.";
pub(crate) const DAEMON_TIMEOUT: &str = "The daemon did not respond. Run `linkable status`.";
pub(crate) const DAEMON_DENIED: &str = "The daemon socket belongs to another user.";
pub(crate) const DAEMON_RESPONSE: &str = "The daemon sent an invalid response.";
pub(crate) const DAEMON_REJECTED: &str = "The daemon rejected the request.";
pub(crate) const DAEMON_RUNNING: &str = "The Linkable daemon is running.";
pub(crate) const NO_PHONES: &str = "No phone paired. Run `linkable pair`.";
pub(crate) const FILES_QUEUED: &str = "Files queued for sending.";
pub(crate) const PAIR_WAITING: &str = "Open Linkable on your phone to pair.";
pub(crate) const PAIR_CONFIRMED: &str = "Now confirm on your phone.";
pub(crate) const PAIR_DONE: &str = "Phone paired.";
pub(crate) const PAIR_FAILED: &str = "Couldn't connect the phone.";
pub(crate) const PAIR_CHANGED: &str = "Another phone tried to pair. Run `linkable pair` to try again.";
pub(crate) const PAIR_CANCELLED: &str = "Pairing was closed.";
pub(crate) const PAIR_TIMEOUT: &str = "That took too long.";

pub(crate) fn shared(probe: Probe) -> &'static str {
    match probe {
        Probe::Ready | Probe::Starting => "Shared with your phone · type exit to stop",
        Probe::NoPhones => "Terminal shared · type exit to stop · run linkable pair to add a phone",
        Probe::Missing => "Terminal shared · type exit to stop · run linkable setup to connect your phone",
        Probe::Unavailable => "Terminal shared · type exit to stop · check linkable status",
    }
}

pub(crate) const SETUP_DONE: &str = "Linkable is set up and running.";
pub(crate) const SETUP_REMOVED: &str = "Linkable no longer starts with your session. Your paired phones are kept.";
pub(crate) const SETUP_UNIT: &str = "The service file is not as expected.";

pub(crate) fn setup_failed(path: &Path, error: impl Display) -> String {
    format!("Could not change {}: {error}", path.display())
}

pub(crate) fn systemctl_failed(arguments: &str, detail: &str) -> String {
    let detail = detail.trim();
    let separator = if detail.is_empty() { "" } else { ": " };
    format!("`systemctl --user {arguments}` failed{separator}{detail}")
}

pub(crate) fn version(version: &str) -> String {
    format!("linkable {version}")
}

pub(crate) fn error(error: impl Display) -> String {
    format!("linkable: {error}")
}

pub(crate) fn rejected(error: Option<String>) -> io::Error {
    // The daemon may include a file or device name in its explanation.
    let detail = error.filter(|message| !message.trim().is_empty());
    io::Error::other(detail.map_or_else(|| DAEMON_REJECTED.to_owned(), |message| device_name(&message)))
}

pub(crate) fn phone(phone: &Phone) -> String {
    let status = match phone {
        Phone { unsaved: true, .. } => "Couldn't be removed yet. Trying again.",
        Phone { online: true, .. } => "Connected",
        _ => "Disconnected",
    };
    format!("{} · {status}", device_name(&phone.name))
}

pub(crate) fn term(term: &TermInfo) -> String {
    let window = if term.pc_open { "" } else { " · PC window closed" };
    format!("{}  {}{window}", term.id, device_name(&term.title))
}

pub(crate) fn compare(first: &str, last: &str) -> String {
    format!("Compare {first} {last} with your phone. Do the codes match? [y/N]")
}
