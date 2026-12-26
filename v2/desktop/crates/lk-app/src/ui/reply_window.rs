//! The small window that answers one notification.

use super::context::{Context, explain};
use super::rows::set_spoken;
use crate::client::{Answer, Failure, Link};
use crate::reply::Thread;
use crate::strings;
use adw::prelude::*;
use gtk::{gdk, glib, pango};
use lk_proto::ipc::Command;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const WIDTH: i32 = 420;
const MESSAGE_LINES: i32 = 6;
const REPLY_LINES: i32 = 5;
/// The window opens with the message in it. Without a service it opens with the reason after this time.
const PATIENCE: Duration = Duration::from_millis(1500);
const MARGIN: i32 = 12;
/// As in `style.css`.
const FIELD_PADDING: i32 = 10;

pub struct ReplyWindow {
    context: Rc<Context>,
    window: adw::Window,
    title: adw::WindowTitle,
    message: gtk::Label,
    message_scroller: gtk::ScrolledWindow,
    field: gtk::TextView,
    field_scroller: gtk::ScrolledWindow,
    problem: gtk::Label,
    send: gtk::Button,
    send_content: gtk::Stack,
    thread: RefCell<Option<Thread>>,
    key: String,
    sending: Cell<bool>,
    /// Keeps all of this alive until the window is closed.
    open: RefCell<Option<Rc<Self>>>,
}

impl ReplyWindow {
    /// Shows itself as soon as the message is known.
    pub fn open(context: &Rc<Context>, key: &str) -> Rc<Self> {
        let title = adw::WindowTitle::new(strings::REPLY, "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();

        let message = gtk::Label::builder()
            .xalign(0.0)
            .yalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .selectable(true)
            .build();
        let message_scroller = scroller(&message);
        let field = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).build();
        set_spoken(&field, strings::REPLY);
        let field_scroller = scroller(&field);
        field_scroller.add_css_class("reply-field");

        let problem = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .hexpand(true)
            .css_classes(["error"])
            .accessible_role(gtk::AccessibleRole::Alert)
            .build();
        let send_content = gtk::Stack::new();
        send_content.add_named(&gtk::Label::new(Some(strings::REPLY)), Some("text"));
        send_content.add_named(&adw::Spinner::new(), Some("spinner"));
        let send = gtk::Button::builder()
            .child(&send_content)
            .valign(gtk::Align::End)
            .css_classes(["suggested-action"])
            .build();
        set_spoken(&send, strings::REPLY);
        let bottom = gtk::Box::builder().spacing(12).build();
        bottom.append(&problem);
        bottom.append(&send);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_start(MARGIN)
            .margin_end(MARGIN)
            .margin_bottom(MARGIN)
            .build();
        content.append(&message_scroller);
        content.append(&field_scroller);
        content.append(&bottom);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&content));
        let window = adw::Window::builder()
            .application(&context.app)
            .title(strings::REPLY)
            .default_width(WIDTH)
            .width_request(WIDTH)
            .height_request(1) // Adwaita asks for 200 otherwise
            .resizable(false)
            .content(&view)
            .build();

        let this = Rc::new(Self {
            context: context.clone(),
            window,
            title,
            message,
            message_scroller,
            field,
            field_scroller,
            problem,
            send,
            send_content,
            thread: RefCell::default(),
            key: key.into(),
            sending: Cell::new(false),
            open: RefCell::default(),
        });
        this.open.replace(Some(this.clone()));
        this.fit();
        this.connect();
        this.follow();
        this
    }

    /// Whether this window already answers the notification with this key.
    pub fn is_for(&self, key: &str) -> bool {
        self.open.borrow().is_some()
            && self.thread.borrow().as_ref().map_or(self.key == key, |thread| thread.can_reply() && thread.key() == key)
    }

    pub fn present(&self) {
        self.window.present();
    }

    #[cfg(feature = "demo")]
    pub fn window(&self) -> &adw::Window {
        &self.window
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn field(&self) -> &gtk::TextView {
        &self.field
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn send_button(&self) -> &gtk::Button {
        &self.send
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn problem(&self) -> String {
        self.problem.text().into()
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn message(&self) -> String {
        self.message.text().into()
    }

    /// Gives both texts the height they need, up to a limit; only then there is a scroll bar.
    ///
    /// The scrolled windows cannot do this themselves: a text view knows its height only after it was drawn, and
    /// a scroll bar alone is already higher than one line.
    fn fit(&self) {
        let message = self.message.text();
        let reply = self.text();
        let inner = WIDTH - 2 * MARGIN;
        for (scroller, text, width, lines) in [
            (&self.message_scroller, message.as_str(), inner, MESSAGE_LINES),
            (&self.field_scroller, reply.as_str(), inner - 2 * FIELD_PADDING, REPLY_LINES),
        ] {
            let layout = self.message.create_pango_layout(Some("X"));
            let limit = layout.pixel_size().1 * lines;
            layout.set_wrap(pango::WrapMode::WordChar);
            layout.set_width(width * pango::SCALE);
            layout.set_text(text);
            let height = layout.pixel_size().1;
            let long = height > limit;
            scroller.set_vscrollbar_policy(if long { gtk::PolicyType::Automatic } else { gtk::PolicyType::External });
            scroller.set_min_content_height(height.min(limit));
        }
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.send.connect_clicked(move |_| _ = weak.upgrade().inspect(|this| this.submit()));
        let weak = Rc::downgrade(self);
        self.field.buffer().connect_changed(move |buffer| {
            if let Some(this) = weak.upgrade() {
                this.show_ready();
                this.fit();
                this.field.scroll_mark_onscreen(&buffer.get_insert());
            }
        });

        // While an input method still composes a word, Enter belongs to it.
        let composing = Rc::new(Cell::new(false));
        let state = composing.clone();
        self.field.connect_preedit_changed(move |_, preedit| state.set(!preedit.is_empty()));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter);
            let new_line = modifiers.intersects(gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::ALT_MASK);
            match weak.upgrade() {
                Some(this) if enter && !new_line && !composing.get() => {
                    this.submit();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.field.add_controller(keys);

        let shortcuts = gtk::ShortcutController::new();
        for keys in ["Escape", "<Control>w"] {
            let close = gtk::NamedAction::new("window.close");
            shortcuts.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(keys), Some(close)));
        }
        self.window.add_controller(shortcuts);
        // Closed while the reply is on its way, the window only hides: it comes back when sending fails.
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |window| {
            if weak.upgrade().is_some_and(|this| this.sending.get()) {
                window.set_visible(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        self.window.connect_unrealize(move |_| _ = weak.upgrade().and_then(|this| this.open.take()));
    }

    /// Follows the state until the window is closed.
    fn follow(self: &Rc<Self>) {
        let mut link = self.context.client.watch();
        let weak = Rc::downgrade(self);
        let hold = self.context.app.hold();
        glib::spawn_future_local(async move {
            if let Some(this) = weak.upgrade() {
                let known = async { link.wait_for(|link| matches!(link, Link::Online(_))).await.is_ok() };
                let _ = glib::future_with_timeout(PATIENCE, known).await;
                this.take_state();
                if this.thread.borrow().is_none() && this.context.state().is_none() {
                    this.problem.set_text(strings::NOT_RUNNING);
                }
                this.window.present();
                this.field.grab_focus();
            }
            drop(hold);
            while link.changed().await.is_ok() {
                let Some(this) = weak.upgrade() else { return };
                this.take_state();
            }
        });
    }

    fn take_state(&self) {
        if let Some(state) = self.context.state() {
            let mut thread = self.thread.borrow_mut();
            match thread.as_mut() {
                Some(thread) => thread.update(&state),
                None => *thread = Thread::open(&state, &self.key),
            }
            let possible = thread.as_ref().is_some_and(Thread::can_reply);
            drop(thread);
            // Said at once, not only after the user has typed an answer. While one is being sent its answer decides.
            let shown = self.problem.text();
            if possible && (shown == strings::NOT_RUNNING || shown == strings::REPLY_GONE) {
                self.problem.set_text("");
            } else if !possible && shown != strings::REPLY_GONE && !self.sending.get() {
                self.problem.set_text(strings::REPLY_GONE);
            }
        }
        if let Some(thread) = self.thread.borrow().as_ref() {
            let heading = thread.heading();
            self.title.set_title(&heading);
            self.window.set_title(Some(&heading));
            let message = thread.message();
            let before = self.message.text();
            if before != message {
                self.message.set_text(&message);
                self.fit();
                // A long message is read from its beginning; a new one below it should not be missed.
                if !before.is_empty() {
                    self.show_end_of_message();
                }
            }
        }
        self.message_scroller.set_visible(self.thread.borrow().is_some());
        self.show_ready();
    }

    /// The newest message is the last one.
    fn show_end_of_message(&self) {
        let adjustment = self.message_scroller.vadjustment();
        glib::idle_add_local_once(move || adjustment.set_value(adjustment.upper()));
    }

    fn text(&self) -> String {
        let buffer = self.field.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).into()
    }

    fn show_ready(&self) {
        let ready = self.thread.borrow().is_some() && !self.sending.get() && !self.text().trim().is_empty();
        self.send.set_sensitive(ready || self.sending.get());
    }

    fn submit(self: &Rc<Self>) {
        let text = self.text().trim().to_owned();
        if text.is_empty() || self.sending.get() {
            return;
        }
        // The newest state may not have been shown yet; the key must be the right one in it.
        self.take_state();
        let key =
            self.thread.borrow().as_ref().filter(|thread| thread.can_reply()).map(|thread| thread.key().to_owned());
        let Some(key) = key else {
            let gone = self.context.state().is_some() || self.thread.borrow().is_some();
            return self.show_problem(if gone { strings::REPLY_GONE } else { strings::NOT_RUNNING });
        };
        self.set_sending(true);
        self.problem.set_text("");
        let this = self.clone();
        self.context.run(Command::NotifReply { key, text }, move |answer| this.answered(&answer));
    }

    fn answered(&self, answer: &Answer) {
        self.set_sending(false);
        let Err(failure) = answer else {
            if !self.context.is_demo() {
                self.window.destroy();
            }
            return;
        };
        let thread = self.thread.borrow();
        let problem = match (failure, thread.as_ref()) {
            (_, Some(thread)) if !thread.can_reply() => strings::REPLY_GONE.into(),
            (Failure::Refused(told), Some(thread)) => thread.failure(self.context.state().as_deref(), told),
            _ => explain(strings::COULD_NOT_SEND, failure),
        };
        if !self.window.is_visible() {
            self.window.present();
        }
        self.show_problem(&problem);
    }

    pub fn show_problem(&self, problem: &str) {
        self.problem.set_text(problem);
        self.field.announce(problem, gtk::AccessibleAnnouncementPriority::Medium);
        self.field.grab_focus();
    }

    pub fn set_sending(&self, sending: bool) {
        self.sending.set(sending);
        // Not insensitive: that would take the focus away from someone whose reply may fail.
        self.field.set_editable(!sending);
        self.send_content.set_visible_child_name(if sending { "spinner" } else { "text" });
        self.show_ready();
    }

    #[cfg(feature = "demo")]
    pub fn type_text(&self, text: &str) {
        self.field.buffer().set_text(text);
    }
}

fn scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(child).build()
}
