//! The application: one instance, its windows, and what the command line asks for.

use super::context::Context;
use super::reply_window::ReplyWindow;
use super::window::MainWindow;
use crate::args::{self, Action};
use crate::client::Client;
use crate::strings;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{OnceCell, RefCell};
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// The slowest command, a reply, waits for the phone.
const PATIENCE: Duration = Duration::from_secs(20);

pub struct App {
    context: Rc<Context>,
    window: RefCell<Weak<MainWindow>>,
    replies: RefCell<Vec<Weak<ReplyWindow>>>,
}

impl App {
    pub fn new(context: Context) -> Rc<Self> {
        Rc::new(Self { context: Rc::new(context), window: RefCell::default(), replies: RefCell::default() })
    }

    /// The main window; it is made when it is first needed.
    pub fn main_window(self: &Rc<Self>) -> Rc<MainWindow> {
        if let Some(window) = self.window.borrow().upgrade().filter(|w| w.window().application().is_some()) {
            return window;
        }
        let weak = Rc::downgrade(self);
        let open_reply = Rc::new(move |key: &str| _ = weak.upgrade().inspect(|app| _ = app.reply(key)));
        let window = MainWindow::new(&self.context, open_reply);
        self.window.replace(Rc::downgrade(&window));
        window
    }

    /// The window that answers this notification; asked for again, it only comes to the front.
    pub fn reply(&self, key: &str) -> Rc<ReplyWindow> {
        let mut replies = self.replies.borrow_mut();
        replies.retain(|window| window.strong_count() > 0);
        if let Some(window) = replies.iter().filter_map(Weak::upgrade).find(|window| window.is_for(key)) {
            window.present();
            return window;
        }
        let window = ReplyWindow::open(&self.context, key);
        replies.push(Rc::downgrade(&window));
        window
    }

    fn run(self: &Rc<Self>, action: Action, files: Vec<PathBuf>) {
        match action {
            Action::Reply(key) => _ = self.reply(&key),
            action => {
                let window = self.main_window();
                window.window().present();
                match action {
                    Action::Recent => window.show_page(true),
                    Action::Send(_) => window.send(files),
                    _ => {}
                }
            }
        }
    }
}

/// Styles, with the light or dark variant that the desktop asks for.
pub fn load_style(display: &gdk::Display) {
    let provider = gtk::CssProvider::new();
    let settings = gtk::Settings::for_display(display);
    for (from, to) in
        [("gtk-interface-color-scheme", "prefers-color-scheme"), ("gtk-interface-contrast", "prefers-contrast")]
    {
        settings.bind_property(from, &provider, to).sync_create().build();
    }
    provider.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

/// Runs the program with the arguments it was started with.
pub fn run(arguments: &[OsString]) -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(lk_proto::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    glib::set_application_name(strings::APP_NAME);

    let shared: Rc<OnceCell<Rc<App>>> = Rc::default();
    let started = shared.clone();
    app.connect_startup(move |app| {
        gtk::Window::set_default_icon_name(lk_proto::APP_ID);
        load_style(&gdk::Display::default().unwrap_or_else(|| unreachable!("GTK has started, so there is a display")));
        let client = lk_proto::paths::daemon_socket().and_then(|path| Client::start(path, PATIENCE));
        match client {
            Ok(client) => {
                let context = Context { app: app.clone(), client, icons: Default::default(), fixed_time: None };
                let _ = started.set(App::new(context));
            }
            Err(error) => {
                eprintln!("linkable-app: {error}");
                app.quit();
            }
        }
    });
    app.connect_command_line(move |_, line| {
        // The first argument is the program itself. The running instance may be another one than the
        // one the user started, so files are found from the folder the command was given in.
        let action = args::parse(line.arguments().into_iter().skip(1));
        match (action, shared.get()) {
            (Ok(action), Some(app)) => {
                let files = match &action {
                    Action::Send(files) => files.iter().filter_map(|f| line.create_file_for_arg(f).path()).collect(),
                    _ => Vec::new(),
                };
                app.run(action, files);
                glib::ExitCode::SUCCESS
            }
            _ => glib::ExitCode::FAILURE,
        }
    });
    // GLib takes text only. A file name that is not text cannot be sent anyway (PROTOCOL.md 7 has paths as strings).
    let arguments: Vec<_> = arguments.iter().map(|argument| argument.to_string_lossy()).collect();
    app.run_with_args(&arguments)
}
