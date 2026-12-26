//! Every text the user can read, in one place (docs/DESIGN.md 5 and 7).

pub const APP_NAME: &str = "Linkable";

// Buttons and menus.
pub const ADD_PHONE: &str = "Add phone";
pub const SEND_FILES: &str = "Send files";
pub const SEND_FILES_MENU: &str = "Send files…";
pub const SEND: &str = "Send";
pub const SHORTCUTS: &str = "Keyboard shortcuts";
pub const ABOUT: &str = "About Linkable";
pub const MAIN_MENU: &str = "Main menu";
pub const REPLY: &str = "Reply";
pub const RETRY: &str = "Retry";
pub const CANCEL: &str = "Cancel";
pub const CLOSE: &str = "Close";
pub const OPEN: &str = "Open";
pub const SHOW_IN_FOLDER: &str = "Show in folder";
pub const REMOVE_UNSAVED: &str = "Couldn't be removed yet. Trying again.";
pub const END: &str = "End";
pub const END_MENU: &str = "End…";
pub const FORGET: &str = "Forget";
pub const FORGET_PHONE: &str = "Forget phone";
pub const CLEAR: &str = "Clear";
pub const CLEAR_FINISHED: &str = "Clear finished";
pub const START: &str = "Start";
pub const RESTART: &str = "Restart";
pub const TRY_AGAIN: &str = "Try again";
pub const YES_SAME: &str = "Yes, same";
pub const NO: &str = "No";

// Pages and groups.
pub const HOME: &str = "Home";
pub const NOTIFICATIONS: &str = "Notifications";
pub const RECENT: &str = "Recent";
pub const PHONE: &str = "Phone";
pub const PHONES: &str = "Phones";
pub const TERMINALS: &str = "Terminals";
pub const FILES: &str = "Files";
pub const CLOSE_WINDOW: &str = "Close window";

// States.
pub const CONNECTED: &str = "Connected";
pub const NOT_CONNECTED_YET: &str = "Not connected yet";
pub const NEEDS_YOU: &str = "Needs you";
pub const RUNNING: &str = "Running";
pub const READY: &str = "Ready";
pub const WAITING: &str = "Waiting";
pub const CONTINUES: &str = "Continues when connected";
pub const CANCELLED: &str = "Cancelled";
pub const RECEIVING: &str = "Receiving";
pub const SENDING: &str = "Sending";
pub const RECEIVED: &str = "Received";
pub const SENT: &str = "Sent";
pub const MISSED: &str = "Missed";
pub const A_PHONE: &str = "a phone";
pub const PROGRAM: &str = "The program";

// Empty lists.
pub const NO_TERMINALS: &str = "Type this in any terminal to use it on your phone too.";
pub const NO_FILES: &str = "Drop files anywhere in this window.";
pub const NO_NOTIFICATIONS: &str = "Notifications from your phone show up here.";

// States of the whole window.
pub const NO_PHONE_TITLE: &str = "Connect your phone";
pub const NO_PHONE_TEXT: &str = "Install Linkable on an Android phone on the same Wi-Fi, then pair it.";
pub const STOPPED_TITLE: &str = "Linkable is not running";
pub const STOPPED_TEXT: &str = "Phones can only connect while its background service runs.";
pub const NOT_INSTALLED_TEXT: &str = "The background service is not installed. Run linkable setup in a terminal.";
pub const SETUP: &str = "linkable setup";
pub const MISMATCH_TITLE: &str = "Linkable was updated";
pub const MISMATCH_TEXT: &str = "Its background service still runs the old version.";
pub const REOPEN_TEXT: &str = "Close this window and open it again.";
pub const START_FAILED: &str = "Linkable didn't start. Run linkable setup in a terminal.";

// Pairing.
pub const PAIR_WAITING: &str = "Open Linkable on your phone";
pub const PAIR_TIMEOUT: &str = "That took too long.";
pub const PAIR_NO_MATCH: &str = "The numbers didn't match, so nothing was connected.";
pub const PAIR_CLOSED: &str = "Pairing was closed.";
pub const PAIR_FAILED: &str = "Couldn't connect the phone.";

// Failures.
pub const NOT_RUNNING: &str = "Linkable is not running.";
pub const NO_ANSWER: &str = "Linkable did not answer.";
pub const TOO_MUCH: &str = "That is too much at once.";
pub const COULD_NOT_SEND: &str = "Couldn't send.";
pub const COULD_NOT_SEND_FILE: &str = "Couldn't send this file.";
pub const COULD_NOT_RECEIVE_FILE: &str = "Couldn't receive this file.";
pub const COULD_NOT_END: &str = "Couldn't end the terminal.";
pub const COULD_NOT_CHANGE: &str = "Couldn't change that.";
pub const COULD_NOT_FORGET: &str = "Couldn't forget the phone.";
pub const COULD_NOT_CLEAR: &str = "Couldn't clear the list.";
pub const COULD_NOT_CANCEL: &str = "Couldn't cancel the transfer.";
pub const COULD_NOT_OPEN_TERMINAL: &str = "Couldn't open a terminal window.";
pub const REPLY_GONE: &str = "You can't reply to this message any more.";
pub const ONLY_LOCAL_FILES: &str = "Only files on this PC can be sent.";
pub const PAIR_FIRST: &str = "Pair a phone before you send files.";

// Questions.
pub const END_QUESTION: &str = "End this terminal?";
pub const FORGET_TEXT: &str = "It will have to pair again.";
/// The phone cannot be told now (PROTOCOL.md 3.5).
pub const FORGET_AWAY_TEXT: &str = "It isn't connected, so remove this PC in Linkable on the phone too.";
pub const WHICH_PHONE: &str = "Send to which phone?";

pub fn end_text(program: &str, folder: &str) -> String {
    format!("{program} in {folder} will be stopped.")
}

pub fn forget_question(phone: &str) -> String {
    format!("Forget {phone}?")
}

pub fn last_seen(when: &str) -> String {
    format!("Last seen {when}")
}

pub fn from_phone(phone: &str, when: &str) -> String {
    format!("From {phone} · {when}")
}

pub fn to_phone(phone: &str, when: &str) -> String {
    format!("To {phone} · {when}")
}

pub fn send_to(phone: &str) -> String {
    format!("Send to {phone}")
}

pub fn choose_this_pc(pc: &str) -> String {
    format!("Choose this PC: {pc}")
}

pub fn closes_in(countdown: &str) -> String {
    format!("Closes in {countdown}")
}

pub fn same_number(phone: &str) -> String {
    format!("Same number on {phone}?")
}

pub fn confirm_on(phone: &str) -> String {
    format!("Now confirm on {phone}.")
}

pub fn is_connected(phone: &str) -> String {
    format!("{phone} is connected")
}

pub fn phone_offline(phone: &str) -> String {
    format!("{COULD_NOT_SEND} {phone} isn't connected.")
}

pub fn files_off(phone: &str) -> String {
    format!("Files is turned off for {phone}.")
}

pub fn folders_not_sent(name: &str) -> String {
    format!("{name} is a folder. Only files can be sent.")
}

pub fn could_not_open(name: &str) -> String {
    format!("Couldn't open {name}.")
}

pub fn no_terminal_app(id: &str) -> String {
    format!("No terminal app found. Run linkable attach {id} in any terminal.")
}

pub fn terminal_shared(name: &str) -> String {
    format!("{name} is shared")
}

pub fn terminal_needs_you(name: &str) -> String {
    format!("{name} needs you")
}

/// Spoken names of buttons that repeat in every row.
pub fn action_for(action: &str, name: &str) -> String {
    format!("{action} {name}")
}

pub fn more_for(name: &str) -> String {
    format!("More for {name}")
}
