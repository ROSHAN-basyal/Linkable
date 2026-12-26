//! Tests with real widgets. They need a display, so they are skipped by default; `ui-test.sh` runs them in an
//! invisible session of their own and never on the user's desktop.

#![allow(clippy::unwrap_used)]

use super::app::{App, load_style};
use super::context::Context;
use super::rows::contains_focus;
use super::window::MainWindow;
use crate::client::{Answer, Client, Failure, Link};
use crate::fixtures::{self, NOW};
use crate::screen::Screen;
use crate::strings;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use lk_proto::ipc::{AppState, Command, Direction, PairStage, Pairing, Perm, Recent, Transfer, TransferState};
use lk_proto::msg::{TermInfo, TermKind};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

struct Rig {
    app: Rc<App>,
    link: watch::Sender<Link>,
    sent: Arc<Mutex<Vec<Command>>>,
}

/// Two applications in one process need different names.
static NEXT: AtomicU32 = AtomicU32::new(0);

/// Runs the main loop for a while.
fn run_for(ms: u64) {
    let (context, end) = (glib::MainContext::default(), Instant::now() + Duration::from_millis(ms));
    while Instant::now() < end {
        if !context.iteration(false) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < end, "timed out: {what}");
        run_for(10);
    }
}

impl Rig {
    fn new(state: &AppState, answer: impl Fn(&Command) -> Answer + Send + 'static) -> Self {
        assert!(std::env::var_os("LINKABLE_UI_TEST").is_some(), "run these with ui-test.sh");
        adw::init().unwrap();
        load_style(&gdk::Display::default().unwrap());
        let gtk_app = adw::Application::builder()
            .application_id(format!("dev.linkable.Test{}", NEXT.fetch_add(1, Ordering::Relaxed)))
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        gtk_app.register(gio::Cancellable::NONE).unwrap();
        let sent: Arc<Mutex<Vec<Command>>> = Arc::default();
        let log = sent.clone();
        let (client, link) = Client::fake(Link::Online(Arc::new(state.clone())), move |command| {
            let answer = answer(&command);
            if command != (Command::State {}) {
                log.lock().unwrap().push(command);
            }
            answer
        });
        let context = Context { app: gtk_app, client, icons: Default::default(), fixed_time: None };
        Self { app: App::new(context), link, sent }
    }

    fn window(&self) -> Rc<MainWindow> {
        let window = self.app.main_window();
        window.window().present();
        wait_until("the window is there", || window.window().is_mapped());
        run_for(100);
        window
    }

    fn show(&self, state: &AppState) {
        self.link.send(Link::Online(Arc::new(state.clone()))).unwrap();
        run_for(60);
    }

    fn sent(&self) -> Vec<Command> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

fn accept(_: &Command) -> Answer {
    Ok(())
}

fn with_terms() -> AppState {
    let mut state = fixtures::state();
    state.terms = vec![
        fixtures::term("aaaa", "api · cargo", TermKind::Program),
        fixtures::term("bbbb", "docs · bash", TermKind::Shell),
    ];
    state
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn focus_and_open_menus_survive_updates() {
    let mut state = with_terms();
    let rig = Rig::new(&state, accept);
    let window = rig.window();
    let (open, menu) = window.home.terminals.with("aaaa", |row| (row.open().clone(), row.menu().clone())).unwrap();
    open.grab_focus();
    assert!(contains_focus(&open));

    state.terms[0].attention = true;
    let earlier = TermInfo { created: 1, ..fixtures::term("cccc", "first · vim", TermKind::Program) };
    state.terms.push(earlier);
    state.terms.remove(1);
    rig.show(&state);
    assert!(contains_focus(&open), "the focus stays on the same button");
    assert_eq!(window.home.terminals.with("cccc", |row| super::rows::Row::widget(row).index()), Some(0));
    assert_eq!(window.home.terminals.with("aaaa", |row| super::rows::Row::widget(row).index()), Some(1));
    assert!(window.home.terminals.with("bbbb", |_| ()).is_none());

    menu.popup();
    run_for(200);
    state.terms[0].title = "api · rustc".into();
    rig.show(&state);
    assert!(menu.popover().unwrap().is_visible(), "the menu stays open");
    menu.popdown();

    // The button disappears because a window on the PC shows the terminal now: its row takes the focus.
    open.grab_focus();
    state.terms[0].pc_open = true;
    rig.show(&state);
    let row_has_focus = window.home.terminals.with("aaaa", |row| contains_focus(super::rows::Row::widget(row)));
    assert_eq!(row_has_focus, Some(true));
    // The row disappears: the next one takes it.
    state.terms.remove(0);
    rig.show(&state);
    let next_has_focus = window.home.terminals.with("cccc", |row| contains_focus(super::rows::Row::widget(row)));
    assert_eq!(next_has_focus, Some(true));
    window.window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn new_notifications_do_not_move_what_is_being_read() {
    let mut state = fixtures::state();
    let message = |n: u64| Recent {
        time: NOW + n,
        ..fixtures::recent(&format!("k{n}"), "Signal", "Ann", &format!("Message {n}"))
    };
    state.recent = (0..100).rev().map(message).collect();
    let rig = Rig::new(&state, accept);
    let window = rig.window();
    window.show_page(true);
    run_for(300);
    let page = &window.recents.page;
    let k70 = format!("{}:1:k70", NOW + 70);
    let place = |key: &str| {
        let bounds = window.recents.list.with(key, |row| super::rows::Row::widget(row).compute_bounds(page)).unwrap();
        bounds.unwrap().y()
    };

    // At the top the new one is seen.
    state.recent.insert(0, message(100));
    state.recent.truncate(100);
    rig.show(&state);
    assert_eq!(page.vadjustment().value(), 0.0);

    page.vadjustment().set_value(1500.0);
    run_for(100);
    let before = place(&k70);
    state.recent.insert(0, message(101));
    state.recent.insert(0, Recent { text: "One\nTwo\nThree".into(), ..message(102) });
    state.recent.truncate(100);
    rig.show(&state);
    let after = place(&k70);
    assert!((before - after).abs() < 1.0, "the page moved from {before} to {after}");
    // And back, when they go away again.
    state.recent.drain(..2);
    rig.show(&state);
    let last = place(&k70);
    assert!((before - last).abs() < 1.0, "the page moved back from {before} to {last}");
    window.window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn permission_switches() {
    let mut state = fixtures::state();
    let refuse = |command: &Command| match command {
        Command::SetPerm { perm: Perm::Files, .. } => Err(Failure::Refused("No".into())),
        _ => Ok(()),
    };
    let rig = Rig::new(&state, refuse);
    let window = rig.window();
    let id = "a".repeat(64);
    let switches = window.home.phones.with(&id, |row| {
        row.expander().set_expanded(true);
        [row.switch(0).clone(), row.switch(1).clone(), row.switch(2).clone()]
    });
    let [notifications, files, _] = switches.unwrap();

    // Changes of the daemon are only shown, not sent back.
    state.phones[0].perms.notifications = false;
    rig.show(&state);
    assert!(!notifications.is_active() && rig.sent().is_empty());

    notifications.set_active(true);
    wait_until("the change is sent", || !rig.sent.lock().unwrap().is_empty());
    assert_eq!(rig.sent(), [Command::SetPerm { phone: id, perm: Perm::Notifications, on: true }]);
    assert!(notifications.is_active());

    files.set_active(false);
    wait_until("the switch goes back", || files.is_active());
    window.window().close();
}

fn compare(attempt: &str, code: &str) -> Pairing {
    Pairing {
        open: true,
        until: Some(crate::format::Clock::system().now_ms + 170_000),
        stage: PairStage::Compare,
        attempt: Some(attempt.into()),
        code: Some(code.into()),
        phone_name: Some("Pixel 8".into()),
        error: None,
    }
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn a_click_confirms_only_the_attempt_on_the_screen() {
    let mut state = fixtures::state();
    let rig = Rig::new(&state, accept);
    let window = rig.window();
    window.add_phone();
    let dialog = window.pair_dialog().unwrap();
    wait_until("pairing is opened", || rig.sent.lock().unwrap().contains(&Command::PairOpen {}));
    run_for(50);
    rig.sent();
    let (yes, no) = dialog.yes_and_no();

    state.pairing = compare("a1", "111111");
    rig.show(&state);
    assert!(!yes.is_sensitive() && !no.is_sensitive(), "a click that is already on its way hits nothing");
    wait_until("the buttons work", || yes.is_sensitive());
    assert!(!contains_focus(yes) && !contains_focus(no), "Enter alone never confirms");

    // Another attempt takes its place just before the click.
    state.pairing = compare("a2", "222222");
    rig.show(&state);
    yes.emit_clicked();
    // `emit_clicked` works on insensitive buttons too, so this also shows which attempt a click names.
    wait_until("the answer is sent", || !rig.sent.lock().unwrap().is_empty());
    assert_eq!(rig.sent(), [Command::PairConfirm { attempt: "a2".into() }]);

    state.pairing = compare("a3", "333333");
    rig.show(&state);
    wait_until("the buttons work", || no.is_sensitive());
    no.emit_clicked();
    wait_until("the answer is sent", || !rig.sent.lock().unwrap().is_empty());
    assert_eq!(rig.sent(), [Command::PairCancel { attempt: "a3".into() }]);

    // The phone tries again; closing the dialog declines that and closes pairing.
    state.pairing = compare("a4", "444444");
    rig.show(&state);
    dialog.close();
    wait_until("pairing is closed", || rig.sent.lock().unwrap().contains(&Command::PairClose {}));
    assert_eq!(rig.sent(), [Command::PairCancel { attempt: "a4".into() }, Command::PairClose {}]);
    window.window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn a_refused_answer_can_be_given_again() {
    let mut state = fixtures::state();
    let refuse = |command: &Command| match command {
        Command::PairConfirm { .. } => Err(Failure::Refused("The code has just changed. Compare it again.".into())),
        _ => Ok(()),
    };
    let rig = Rig::new(&state, refuse);
    let window = rig.window();
    window.add_phone();
    let dialog = window.pair_dialog().unwrap();
    wait_until("pairing is opened", || rig.sent.lock().unwrap().contains(&Command::PairOpen {}));
    run_for(50);
    state.pairing = compare("a1", "111111");
    rig.show(&state);
    let (yes, _) = dialog.yes_and_no();
    wait_until("the buttons work", || yes.is_sensitive());
    yes.emit_clicked();
    assert!(!yes.is_sensitive());
    wait_until("the buttons work again", || yes.is_sensitive());
    assert!(yes.is_mapped(), "the code and the question are still there");
    dialog.close();
    window.window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn closing_the_window_ends_pairing() {
    let mut state = fixtures::state();
    let rig = Rig::new(&state, accept);
    let window = rig.window();
    state.pairing = Pairing { stage: PairStage::Waiting, ..compare("a1", "") };
    rig.show(&state);
    window.add_phone();
    wait_until("pairing is opened", || rig.sent.lock().unwrap().contains(&Command::PairOpen {}));
    run_for(300);
    rig.sent();
    // Adwaita closes the dialog first and the window with the next request.
    window.window().close();
    wait_until("pairing is closed", || !rig.sent.lock().unwrap().is_empty());
    assert_eq!(rig.sent(), [Command::PairClose {}]);
    window.window().close();
    wait_until("the window is closed", || !window.window().is_visible());
}

/// Texts of a private message must not stay in memory, and nobody must go on drawing, after a window is closed.
#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn closed_windows_are_freed() {
    let mut state = with_terms();
    state.recent = vec![fixtures::recent("k1", "WhatsApp", "Mom", "Are you home?")];
    let rig = Rig::new(&state, accept);
    let window = rig.window();
    window.add_phone();
    run_for(200);
    let dialog = Rc::downgrade(&window.pair_dialog().unwrap());
    window.pair_dialog().unwrap().close();
    run_for(400);
    rig.show(&fixtures::state());
    assert!(dialog.upgrade().is_none(), "the dialog is freed");

    rig.show(&state);
    let reply = rig.app.reply("k1");
    wait_until("the reply window opens", || reply.window().is_visible());
    assert!(Rc::ptr_eq(&reply, &rig.app.reply("k1")), "one window for one notification");
    for window in [reply.window().upcast_ref::<gtk::Window>(), window.window().upcast_ref()] {
        window.close();
    }
    let (old_reply, old_window) = (Rc::downgrade(&reply), Rc::downgrade(&window));
    drop((reply, window));
    wait_until("both are freed", || old_reply.strong_count() + old_window.strong_count() == 0);
    // And they can be opened again.
    let reply = rig.app.reply("k1");
    wait_until("the reply window opens again", || reply.window().is_visible());
    reply.window().close();
    rig.window().window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn a_reply_never_reaches_another_chat() {
    let mut state = fixtures::state();
    state.recent = vec![fixtures::recent("k1", "WhatsApp", "Mom", "Are you home?")];
    let rig = Rig::new(&state, accept);
    let reply = rig.app.reply("k1");
    wait_until("the window opens", || contains_focus(reply.field()));
    reply.field().buffer().insert_at_cursor("On my way");
    // The service starts again and counts its keys from the beginning.
    state.recent = vec![Recent { time: NOW + 9, ..fixtures::recent("k1", "Slack", "Boss", "Status?") }];
    // Right before the click, so that the window has not shown it yet.
    rig.link.send(Link::Online(Arc::new(state.clone()))).unwrap();
    reply.send_button().emit_clicked();
    run_for(200);
    assert_eq!(rig.sent(), []);
    assert_eq!((reply.message().as_str(), reply.problem().as_str()), ("Are you home?", strings::REPLY_GONE));
    let other = rig.app.reply("k1");
    assert!(!Rc::ptr_eq(&reply, &other), "the new notification gets a window of its own");
    wait_until("it opens", || other.window().is_visible());
    assert_eq!(other.message(), "Status?");
    reply.window().close();
    other.window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn a_failed_reply_brings_its_window_back() {
    let mut state = fixtures::state();
    state.recent = vec![fixtures::recent("k1", "WhatsApp", "Mom", "Are you home?")];
    let fail_slowly = |command: &Command| match command {
        Command::NotifReply { text, .. } => {
            std::thread::sleep(Duration::from_millis(300));
            if text == "Yes" { Ok(()) } else { Err(Failure::NoAnswer) }
        }
        _ => Ok(()),
    };
    let rig = Rig::new(&state, fail_slowly);
    let reply = rig.app.reply("k1");
    wait_until("the window opens", || contains_focus(reply.field()));
    reply.field().buffer().set_text("No");
    reply.send_button().emit_clicked();
    reply.window().close();
    assert!(!reply.window().is_visible());
    wait_until("the window comes back", || reply.window().is_visible());
    assert!(reply.problem().starts_with(strings::COULD_NOT_SEND));
    reply.field().buffer().set_text("Yes");
    reply.send_button().emit_clicked();
    reply.window().close();
    let sent = Rc::downgrade(&reply);
    drop(reply);
    wait_until("it is freed after it was sent", || sent.strong_count() == 0);
}

fn shows(widget: &gtk::Widget, text: &str) -> bool {
    if widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.is_mapped() && label.text() == text) {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if shows(&widget, text) {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn files_are_never_dropped_silently() {
    let mut state = fixtures::state();
    let failed = fixtures::transfer("t1", "a.zip", Direction::ToPhone, TransferState::Failed);
    state.transfers = vec![Transfer { path: Some("/tmp/a.zip".into()), ..failed }];
    let rig = Rig::new(&state, accept);
    let window = rig.window();
    // Two clicks send it once.
    let retry = window.home.files.with("t1", |row| row.retry().clone()).unwrap();
    retry.emit_clicked();
    retry.emit_clicked();
    run_for(200);
    assert_eq!(rig.sent().len(), 1);

    // The service went away while files were chosen.
    let file = gio::File::for_path(std::env::current_exe().unwrap());
    rig.link.send(Link::Offline).unwrap();
    super::sending::send_files(window.context(), window.notifier(), window.window().upcast_ref(), &[file]);
    wait_until("the user is told", || shows(window.window().upcast_ref(), strings::NOT_RUNNING));
    assert_eq!(rig.sent(), []);
    window.window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn a_reply_is_never_lost() {
    let mut state = fixtures::state();
    state.recent = vec![fixtures::recent("k1", "WhatsApp", "Mom", "Are you home?")];
    let refuse_short = |command: &Command| match command {
        Command::NotifReply { text, .. } if text.len() < 12 => Err(Failure::Refused("The phone did not answer".into())),
        _ => Ok(()),
    };
    let rig = Rig::new(&state, refuse_short);
    let reply = rig.app.reply("k1");
    wait_until("the window has the focus", || contains_focus(reply.field()));
    assert_eq!(reply.message(), "Are you home?");
    assert!(!reply.send_button().is_sensitive());
    let buffer = reply.field().buffer();
    buffer.insert_at_cursor("On my way");
    let text = || buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();

    rig.link.send(Link::Offline).unwrap();
    run_for(100);
    state.recent[0].can_reply = false;
    state.recent.insert(0, Recent { time: NOW + 5, ..fixtures::recent("k2", "WhatsApp", "Mom", "Hello?") });
    rig.show(&state);
    assert_eq!((text().as_str(), reply.message().as_str()), ("On my way", "Are you home?\nHello?"));
    assert!(contains_focus(reply.field()));

    reply.send_button().emit_clicked();
    wait_until("the failure is shown", || !reply.problem().is_empty());
    assert_eq!(reply.problem(), "Couldn't send. The phone did not answer.");
    assert_eq!(text(), "On my way");
    buffer.insert_at_cursor(" now");
    reply.send_button().emit_clicked();
    wait_until("the window closes", || !reply.window().is_visible());
    let sent = |text: &str| Command::NotifReply { key: "k2".into(), text: text.into() };
    assert_eq!(rig.sent(), [sent("On my way"), sent("On my way now")]);
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn a_reply_to_something_that_is_gone() {
    let rig = Rig::new(&fixtures::state(), accept);
    let reply = rig.app.reply("k1");
    wait_until("the window opens", || reply.window().is_visible());
    assert_eq!(reply.problem(), "You can't reply to this message any more.");
    assert!(!reply.send_button().is_sensitive());
    reply.window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn the_service_restarts() {
    let state = with_terms();
    let rig = Rig::new(&state, accept);
    let window = rig.window();
    let open = window.home.terminals.with("aaaa", |row| row.open().clone()).unwrap();
    open.grab_focus();
    rig.link.send(Link::Offline).unwrap();
    run_for(300);
    assert_eq!(window.screen(), Screen::Main { stale: true });
    rig.show(&state);
    assert_eq!(window.screen(), Screen::Main { stale: false });
    assert!(contains_focus(&open));
    window.window().close();
}

/// `ui-test.sh` puts a terminal app in front of the real ones that only writes down what it was asked to run.
#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn opening_a_terminal() {
    let written = std::path::PathBuf::from(std::env::var_os("LINKABLE_TEST_TERMINAL").unwrap());
    let rig = Rig::new(&with_terms(), accept);
    let window = rig.window();
    let _ = std::fs::remove_file(&written);
    window.home.terminals.with("aaaa", |row| row.open().emit_clicked());
    wait_until("the terminal app runs", || std::fs::read_to_string(&written).is_ok_and(|text| text.ends_with("end\n")));
    let text = std::fs::read_to_string(&written).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].ends_with("linkable"), "{text}");
    assert_eq!(lines[1..], ["attach", "aaaa", "end"]);
    window.window().close();
}

#[gtk::test]
#[ignore = "needs a display, see ui-test.sh"]
fn cancelling_and_finishing_a_transfer() {
    let mut state = fixtures::state();
    let transfer = Transfer { done: 5, ..fixtures::transfer("t1", "a.zip", Direction::ToPhone, TransferState::Active) };
    state.transfers = vec![transfer];
    let rig = Rig::new(&state, accept);
    let window = rig.window();
    let cancel = window.home.files.with("t1", |row| row.cancel().clone()).unwrap();
    cancel.grab_focus();
    cancel.emit_clicked();
    wait_until("the cancel is sent", || !rig.sent.lock().unwrap().is_empty());
    assert_eq!(rig.sent(), [Command::CancelTransfer { id: "t1".into() }]);
    state.transfers[0].state = TransferState::Cancelled;
    rig.show(&state);
    assert!(!cancel.is_visible());
    let row_has_focus = window.home.files.with("t1", |row| contains_focus(super::rows::Row::widget(row)));
    assert_eq!(row_has_focus, Some(true));

    state.transfers[0] = fixtures::transfer("t1", "archive.zip", Direction::ToPc, TransferState::Done);
    state.transfers[0].opens = false;
    rig.show(&state);
    let (action, menu) = window
        .home
        .files
        .with("t1", |row| {
            let (action, menu) = row.file_actions();
            (action.clone(), menu.clone())
        })
        .unwrap();
    assert!(action.is_visible() && !menu.is_visible());
    assert_eq!(action.label().as_deref(), Some("Show in folder"));

    state.transfers[0] = fixtures::transfer("t1", "note.txt", Direction::ToPc, TransferState::Done);
    rig.show(&state);
    assert!(action.is_visible() && menu.is_visible());
    assert_eq!(action.label().as_deref(), Some("Open"));
    window.window().close();
}
