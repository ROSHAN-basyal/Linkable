//! `--demo NAME`: shows a state of the window with made-up data, without any daemon. With a file name it saves a
//! picture of the window there and ends. Never part of a release build (cargo feature `demo`).

use crate::client::{Client, Link};
use crate::fixtures::{self, NOW};
use crate::service::Unit;
use crate::ui::app::{App, load_style};
use crate::ui::context::Context;
use crate::ui::{sending, window};
use crate::{strings, view};
use adw::prelude::*;
use gtk::{gdk, gio, glib, gsk};
use lk_proto::ipc::{AppState, Direction, PairStage, Pairing, Phone, Recent, Transfer, TransferState};
use lk_proto::msg::{TermInfo, TermKind};
use std::ffi::OsString;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

const MINUTE: u64 = 60_000;
/// Fonts, icons and transitions are done after this.
const SETTLE: Duration = Duration::from_millis(1700);

const LONG_REPLY: &str = "Yes, I will be there. I take the train at six, so it can be a little after seven.\n\nBread, milk \
                          and two jars of olives.\nAnything else?\nMore paper for the printer?";

/// The names, for the script that takes the pictures.
const NAMES: [&str; 39] = [
    "main-menu",
    "shortcuts",
    "about",
    "home",
    "home-empty",
    "home-full",
    "home-narrow",
    "home-long-text",
    "home-stale",
    "home-menu",
    "phone-open",
    "forget",
    "end-terminal",
    "drop",
    "choose-phone",
    "toast",
    "recent",
    "recent-empty",
    "no-phone",
    "stopped",
    "not-installed",
    "mismatch",
    "mismatch-newer",
    "pair-waiting",
    "pair-compare",
    "pair-confirmed",
    "pair-done",
    "pair-failed",
    "reply",
    "reply-failed",
    "reply-long",
    "reply-gone",
    "home-large-text",
    "recent-large-text",
    "pair-compare-large-text",
    "home-narrow-large-text",
    "recent-narrow-large-text",
    "pair-compare-narrow-large-text",
    "pair-failed-narrow-large-text",
];
const LARGE: &str = "-large-text";
/// As narrow as the window can be.
const NARROW: &str = "-narrow";

pub fn run(name: &str, picture: Option<OsString>, dark: bool) -> glib::ExitCode {
    if name == "list" {
        println!("{}", NAMES.join("\n"));
        return glib::ExitCode::SUCCESS;
    }
    if !NAMES.contains(&name) {
        eprintln!("There is no demo called {name}.");
        return glib::ExitCode::from(2);
    }
    let flags = gio::ApplicationFlags::NON_UNIQUE;
    let gtk_app = adw::Application::builder().application_id("dev.linkable.Demo").flags(flags).build();
    let name = name.to_owned();
    gtk_app.connect_activate(move |gtk_app| {
        let scheme = if dark { adw::ColorScheme::ForceDark } else { adw::ColorScheme::ForceLight };
        adw::StyleManager::default().set_color_scheme(scheme);
        if let Some(display) = gdk::Display::default() {
            load_style(&display);
        }
        if let Some(settings) = gtk::Settings::default().filter(|_| name.ends_with(LARGE)) {
            settings.set_gtk_xft_dpi(2 * 96 * 1024); // 200 %
        }
        let shown = show(gtk_app, name.trim_end_matches(LARGE));
        if let Some(picture) = picture.clone() {
            let gtk_app = gtk_app.clone();
            glib::timeout_add_local_once(SETTLE, move || {
                let saved = save(&shown, &picture);
                if !saved {
                    eprintln!("The picture could not be saved.");
                }
                gtk_app.quit();
            });
        }
    });
    gtk_app.run_with_args::<&str>(&[])
}

/// Draws a widget into a PNG file, the way the screen shows it.
pub fn save(widget: &gtk::Widget, file: &OsString) -> bool {
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let (width, height) = (f64::from(widget.width()), f64::from(widget.height()));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, width, height);
    let renderer = widget.native().and_then(|native| native.renderer());
    let (Some(node), Some(renderer)) = (snapshot.to_node(), renderer) else { return false };
    let area = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    renderer.upcast_ref::<gsk::Renderer>().render_texture(node, Some(&area)).save_to_png(file).is_ok()
}

/// Opens the demo and returns what the picture should show.
fn show(gtk_app: &adw::Application, name: &str) -> gtk::Widget {
    let narrow = name.ends_with(NARROW) || name == "home-long-text";
    let name = name.trim_end_matches(NARROW);
    let (link, sender) = match name {
        "stopped" | "not-installed" => fake(Link::Offline),
        "mismatch" => fake(Link::Mismatch { daemon_is_newer: false }),
        "mismatch-newer" => fake(Link::Mismatch { daemon_is_newer: true }),
        _ => fake(Link::Online(Arc::new(state_for(name)))),
    };
    let context = Context { app: gtk_app.clone(), client: link, icons: Default::default(), fixed_time: Some(NOW) };
    let app = App::new(context);
    keep(gtk_app, app.clone());
    if let Some(kind) = name.strip_prefix("reply") {
        let key = match kind {
            "-long" => "k2",
            "-gone" => "k0",
            _ => "k1",
        };
        let reply = app.reply(key);
        reply.type_text(if kind == "-long" { LONG_REPLY } else { "On my way" });
        if kind == "-failed" {
            let problem = strings::phone_offline("Pixel 8");
            let failed = reply.clone();
            glib::idle_add_local_once(move || failed.show_problem(&problem));
        }
        keep(gtk_app, sender);
        return reply.window().clone().upcast();
    }

    let window = app.main_window();
    let gtk_window = window.window().clone();
    if narrow {
        gtk_window.set_default_size(360, 700);
    } else {
        gtk_window.set_default_size(460, if name == "home-full" { 1100 } else { 640 });
    }
    gtk_window.present();
    let mut shown: gtk::Widget = gtk_window.clone().upcast();
    match name {
        "recent" | "recent-empty" => window.show_page(true),
        "stopped" => window.pretend_unit(Unit::Present),
        "not-installed" => window.pretend_unit(Unit::Missing),
        "drop" => window.show_drop_hint(),
        "toast" => window.say(&strings::folders_not_sent("Holiday pictures")),
        "home-stale" => _ = sender.send(Link::Offline),
        "forget" => {
            window::ask(
                &gtk_window,
                &strings::forget_question("Pixel 8"),
                strings::FORGET_TEXT,
                strings::FORGET,
                || {},
            );
        }
        "end-terminal" => {
            let text = strings::end_text("claude", "Linkable-v2");
            window::ask(&gtk_window, strings::END_QUESTION, &text, strings::END, || {});
        }
        "choose-phone" => {
            let phones = view::phones(&state_for(name), &crate::format::Clock::utc(NOW));
            sending::choose(gtk_window.upcast_ref(), phones, |_| {});
        }
        "phone-open" => _ = window.home.phones.first(|row| row.expander().set_expanded(true)),
        "home-menu" => {
            let menu = window.home.terminals.first(|row| row.menu().clone());
            if let Some((menu, popover)) = menu.and_then(|menu| Some((menu.clone(), menu.popover()?))) {
                glib::timeout_add_local_once(Duration::from_millis(400), move || menu.popup());
                shown = popover.upcast();
            }
        }
        "main-menu" => {
            let menu = window.menu().clone();
            if let Some(popover) = menu.popover() {
                glib::timeout_add_local_once(Duration::from_millis(400), move || menu.popup());
                shown = popover.upcast();
            }
        }
        "shortcuts" | "about" => _ = WidgetExt::activate_action(&gtk_window, &format!("win.{name}"), None),
        _ if name.starts_with("pair-") => window.add_phone(),
        _ => {}
    }
    let sender = Rc::new(sender);
    keep(gtk_app, sender.clone());
    keep(gtk_app, window);
    if name.starts_with("home") && name != "home-stale" {
        let state = state_for(name);
        glib::timeout_add_local_once(Duration::from_secs(1), move || {
            _ = sender.send(Link::Online(Arc::new(moved(state))))
        });
    }
    shown
}

/// The same state a second later, so that running transfers have a speed.
fn moved(mut state: AppState) -> AppState {
    for transfer in state.transfers.iter_mut().filter(|transfer| transfer.state == TransferState::Active) {
        transfer.done += 11_500_000;
    }
    state
}

fn fake(link: Link) -> (Client, watch::Sender<Link>) {
    Client::fake(link, |_| Ok(()))
}

/// Keeps something alive until the demo ends.
fn keep<T: 'static>(gtk_app: &adw::Application, thing: T) {
    let thing = Rc::new(thing);
    gtk_app.connect_shutdown(move |_| {
        let _keep = &thing;
    });
}

fn state_for(name: &str) -> AppState {
    let mut state = fixtures::state();
    match name {
        "home-empty" => {}
        "no-phone" => state.phones.clear(),
        "recent-empty" => {}
        "home-long-text" => long_text(&mut state),
        "home-full" => full(&mut state),
        "choose-phone" => state.phones.push(fixtures::phone("b", "Galaxy Tab", false)),
        _ => everyday(&mut state),
    }
    if let Some(stage) = name.strip_prefix("pair-") {
        state.pairing = pairing(stage);
    }
    state
}

fn pairing(stage: &str) -> Pairing {
    let open = Pairing {
        open: true,
        until: Some(NOW + 161_000),
        stage: PairStage::Waiting,
        attempt: Some("a1".into()),
        code: None,
        phone_name: Some("Pixel 8".into()),
        error: None,
    };
    let code = Some("123456".to_owned());
    match stage {
        "compare" => Pairing { stage: PairStage::Compare, code, ..open },
        "confirmed" => Pairing { stage: PairStage::Confirmed, code, ..open },
        "done" => Pairing { stage: PairStage::Done, open: false, until: None, ..open },
        "failed" => Pairing { stage: PairStage::Failed, error: Some("The phone is already gone.".into()), ..open },
        _ => open,
    }
}

fn everyday(state: &mut AppState) {
    let claude = fixtures::term("aaaa", "Linkable-v2 · claude", TermKind::Ai);
    let cargo = fixtures::term("bbbb", "api · cargo", TermKind::Program);
    state.terms = vec![
        TermInfo { attention: true, created: NOW - 9 * MINUTE, ..claude },
        TermInfo { busy: true, created: NOW - 5 * MINUTE, ..cargo },
    ];
    state.transfers = vec![
        Transfer {
            done: 500_000,
            ..fixtures::transfer("t1", "Holiday.mp4", Direction::ToPhone, TransferState::Active)
        },
        Transfer {
            time: NOW - MINUTE,
            ..fixtures::transfer("t2", "IMG_2041.jpg", Direction::ToPc, TransferState::Done)
        },
    ];
    let message = "Can you bring bread and milk on the way? The shop at the station is open until eight, and if they \
                   have the good olives, take two jars. Dad comes at seven, so do not be late this time. Call me when \
                   you are on the train. And bring the charger that I left at your place last week. The white one, not the \
                   black one, that is for the old phone. See you!";
    state.recent = vec![
        fixtures::recent("k1", "WhatsApp", "Mom", "Are you home?"),
        Recent { time: NOW - 4 * MINUTE, ..fixtures::recent("k2", "Signal", "Climbing group", message) },
        Recent {
            time: NOW - 90 * MINUTE,
            can_reply: false,
            ..fixtures::recent("k3", "Calendar", "Dentist", "Tomorrow at 09:30\nMain Street 12")
        },
        Recent {
            time: NOW - 300 * MINUTE,
            missed: true,
            ..fixtures::recent("k4", "Gmail", "Your parcel arrives today", "Between 14:00 and 16:00.")
        },
    ];
    if let Some(icon) = std::env::var_os("LINKABLE_DEMO_ICON").and_then(|path| path.into_string().ok()) {
        for item in &mut state.recent {
            item.icon_path = (item.key != "k3").then(|| icon.clone());
        }
    }
}

fn full(state: &mut AppState) {
    everyday(state);
    state.phones.push(fixtures::phone("b", "Galaxy Tab", false));
    state.phones.push(Phone { last_seen: None, ..fixtures::phone("c", "Work phone", false) });
    state.terms.push(TermInfo { pc_open: true, ..fixtures::term("cccc", "docs · bash", TermKind::Shell) });
    let file = fixtures::transfer;
    let (up, down) = (Direction::ToPhone, Direction::ToPc);
    state.transfers.extend([
        Transfer {
            error: Some("Not enough space on Pixel 8".into()),
            time: NOW - 2 * MINUTE,
            ..file("t3", "backup.zip", up, TransferState::Failed)
        },
        Transfer { time: NOW - 3 * MINUTE, done: 9_000_000, ..file("t4", "talk.mkv", up, TransferState::Waiting) },
        Transfer { time: NOW - 4 * MINUTE, ..file("t5", "notes.txt", up, TransferState::Cancelled) },
        Transfer { time: NOW - 2000 * MINUTE, ..file("t6", "report.pdf", up, TransferState::Done) },
        Transfer {
            time: NOW - 5 * MINUTE,
            size: None,
            done: 3_400_000,
            ..file("t7", "stream", down, TransferState::Active)
        },
    ]);
}

fn long_text(state: &mut AppState) {
    everyday(state);
    state.phones[0].name = "The old phone of my grandmother with a name that is far too long <b>".into();
    state.terms[0].title = "a-project-with-a-very-long-folder-name-that-never-ends · claude".into();
    state.transfers[1].name = "Screenshot from 2026-12-26 13-59-59 with a very long description & more.png".into();
    let failed = fixtures::transfer("t9", "x.iso", Direction::ToPhone, TransferState::Failed);
    let error = Some("The phone stopped the transfer because there is not enough space left for this file".into());
    state.transfers.push(Transfer { error, time: NOW - 2 * MINUTE, ..failed });
}
