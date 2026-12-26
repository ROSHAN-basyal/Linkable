//! The pairing dialog. What it shows is decided in `pairing`.

use super::context::{Context, explain};
use super::slab::Code;
use crate::client::Failure;
use crate::pairing::{Flow, Page};
use crate::strings;
use crate::view;
use adw::prelude::*;
use gtk::glib;
use lk_proto::ipc::{AppState, Command, PairStage};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const WIDTH: i32 = 360;
const DONE_TIME: Duration = Duration::from_secs(2);
/// A code cannot be answered before this: a click that was meant for what stood there before must not hit it.
const LOOK_FIRST: Duration = Duration::from_millis(500);
/// The same for a code that takes the place of another one. The daemon refuses such a click for 1.5 seconds.
const LOOK_AGAIN: Duration = Duration::from_millis(1700);

pub struct PairDialog {
    context: Rc<Context>,
    dialog: adw::Dialog,
    stack: gtk::Stack,
    closes_in: gtk::Label,
    cancel: gtk::Button,
    choose: gtk::Label,
    question: gtk::Label,
    code: Code,
    /// The two buttons, or the sentence that replaces them.
    answer: gtk::Stack,
    buttons: adw::WrapBox,
    no: gtk::Button,
    yes: gtk::Button,
    confirm_on: gtk::Label,
    finished: gtk::Box,
    done: gtk::Label,
    reason: gtk::Label,
    again: gtk::Button,
    flow: RefCell<Flow>,
    shown: RefCell<Option<Page>>,
    /// This window has shown a code before.
    code_shown: Cell<bool>,
    closed: Cell<bool>,
}

fn title(text: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).build();
    label.add_css_class("title-2");
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label
}

fn text() -> gtk::Label {
    gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .justify(gtk::Justification::Center)
        .build()
}

fn column(children: &[&gtk::Widget]) -> gtk::Box {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .valign(gtk::Align::Center)
        .margin_start(24)
        .margin_end(24)
        .margin_bottom(24)
        .build();
    for child in children {
        column.append(*child);
    }
    column
}

fn button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).css_classes(["pill"]).halign(gtk::Align::Center).build()
}

/// Two buttons next to each other, or below each other when the text is very large.
fn pair_of(first: &gtk::Button, second: &gtk::Button) -> adw::WrapBox {
    let buttons = adw::WrapBox::builder().child_spacing(12).line_spacing(12).align(0.5).build();
    let same_width = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    for button in [first, second] {
        button.set_halign(gtk::Align::Fill);
        same_width.add_widget(button);
        buttons.append(button);
    }
    buttons
}

impl PairDialog {
    pub fn open(context: &Rc<Context>, parent: &impl IsA<gtk::Widget>) -> Rc<Self> {
        let choose = text();
        let closes_in = gtk::Label::builder().css_classes(["caption", "dim-label", "numeric-text"]).build();
        let spinner = adw::Spinner::builder().width_request(32).height_request(32).build();
        let cancel = button(strings::CANCEL);
        let waiting = column(&[
            title(strings::PAIR_WAITING).upcast_ref(),
            choose.upcast_ref(),
            spinner.upcast_ref(),
            closes_in.upcast_ref(),
            cancel.upcast_ref(),
        ]);

        let question = title("");
        let code = Code::new();
        let yes = button(strings::YES_SAME);
        yes.add_css_class("suggested-action");
        let no = button(strings::NO);
        let buttons = pair_of(&no, &yes);
        let confirm_on = text();
        let answer = gtk::Stack::new();
        answer.add_named(&buttons, Some("ask"));
        answer.add_named(&confirm_on, Some("confirmed"));
        let compare = column(&[question.upcast_ref(), code.slab.upcast_ref(), answer.upcast_ref()]);

        let done = title("");
        let check =
            gtk::Image::builder().icon_name("object-select-symbolic").pixel_size(48).css_classes(["accent"]).build();
        let finished = column(&[check.upcast_ref(), done.upcast_ref()]);
        finished.set_focusable(true);

        let reason = title("");
        let again = button(strings::TRY_AGAIN);
        again.add_css_class("suggested-action");
        let close = button(strings::CLOSE);
        let failed_buttons = pair_of(&close, &again);
        let failed = column(&[reason.upcast_ref(), failed_buttons.upcast_ref()]);

        let stack =
            gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(150).build();
        for (name, page) in [("waiting", &waiting), ("compare", &compare), ("done", &finished), ("failed", &failed)] {
            stack.add_named(page, Some(name));
        }
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
        view.set_content(Some(&stack));
        let dialog = adw::Dialog::builder().title(strings::ADD_PHONE).content_width(WIDTH).child(&view).build();
        dialog.set_focus(Some(&cancel));

        let this = Rc::new(Self {
            context: context.clone(),
            dialog,
            stack,
            closes_in,
            cancel: cancel.clone(),
            choose,
            question,
            code,
            answer,
            buttons,
            no,
            yes,
            confirm_on,
            finished,
            done,
            reason,
            again,
            flow: RefCell::default(),
            shown: RefCell::default(),
            code_shown: Cell::new(false),
            closed: Cell::new(false),
        });
        for button in [&cancel, &close] {
            let weak = this.dialog.downgrade();
            button.connect_clicked(move |_| _ = weak.upgrade().is_some_and(|dialog| dialog.close()));
        }
        this.connect();
        this.start();
        this.dialog.present(Some(parent));
        this
    }

    /// The attempt whose code is on the screen, while it waits for the user's answer.
    fn asked(&self) -> Option<String> {
        match &*self.shown.borrow() {
            Some(Page::Compare { attempt, .. }) => Some(attempt.clone()),
            _ => None,
        }
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.yes.connect_clicked(move |_| {
            let Some((this, attempt)) = weak.upgrade().and_then(|this| Some((this.clone(), this.asked()?))) else {
                return;
            };
            // Without a focus inside, a dialog no longer hears Esc.
            this.code.slab.grab_focus();
            this.buttons.set_sensitive(false);
            let weak = weak.clone();
            this.context.run(Command::PairConfirm { attempt: attempt.clone() }, move |answer| {
                let Some(this) = weak.upgrade() else { return };
                this.refresh();
                // When another attempt has taken its place by now, this answer no longer matters.
                match answer {
                    _ if this.asked().as_ref() != Some(&attempt) => {}
                    Ok(()) => {}
                    // The attempt goes on all the same, so the question stays.
                    Err(Failure::Refused(_)) if this.context.state().is_some() => this.wait_for_a_look(&attempt),
                    Err(failure) => this.fail(&failure),
                }
            });
        });
        let weak = Rc::downgrade(self);
        self.no.connect_clicked(move |_| {
            let Some((this, attempt)) = weak.upgrade().and_then(|this| Some((this.clone(), this.asked()?))) else {
                return;
            };
            this.flow.borrow_mut().declined();
            this.context.run(Command::PairCancel { attempt }, |_| {});
            this.refresh();
        });
        let weak = Rc::downgrade(self);
        self.again.connect_clicked(move |_| _ = weak.upgrade().inspect(|this| this.start()));

        // Keeps the rest alive until the dialog is closed.
        let open = RefCell::new(Some(self.clone()));
        self.dialog.connect_closed(move |_| {
            let Some(this) = open.take() else { return };
            this.closed.set(true);
            let context = this.context.clone();
            let close = move || context.run(Command::PairClose {}, |_| {});
            match this.shown.take() {
                Some(Page::Compare { attempt, .. } | Page::Confirmed { attempt, .. }) => {
                    this.context.run(Command::PairCancel { attempt }, move |_| close());
                }
                Some(Page::Done { .. }) => {}
                _ => close(),
            }
        });

        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_secs(1), move || match weak.upgrade() {
            Some(this) if !this.closed.get() => {
                this.refresh();
                glib::ControlFlow::Continue
            }
            _ => glib::ControlFlow::Break,
        });
    }

    /// Opens pairing on the PC. A failed run is closed first, so that the daemon starts with a clean one.
    fn start(self: &Rc<Self>) {
        self.flow.replace(Flow::default());
        self.refresh();
        let weak = Rc::downgrade(self);
        let context = self.context.clone();
        let open = move || {
            context.run(Command::PairOpen {}, move |answer| {
                let Some(this) = weak.upgrade() else { return };
                match answer {
                    // The window was closed before the daemon answered.
                    Ok(()) if this.closed.get() => this.context.run(Command::PairClose {}, |_| {}),
                    Ok(()) => {
                        this.flow.borrow_mut().opened();
                        this.refresh();
                    }
                    Err(failure) => this.fail(&failure),
                }
            });
        };
        let failed_before = self.context.state().is_some_and(|state| state.pairing.stage == PairStage::Failed);
        if failed_before {
            self.context.run(Command::PairClose {}, move |_| open());
        } else {
            open();
        }
    }

    fn fail(self: &Rc<Self>, failure: &Failure) {
        self.flow.borrow_mut().failed(&explain(strings::PAIR_FAILED, failure));
        self.refresh();
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn yes_and_no(&self) -> (&gtk::Button, &gtk::Button) {
        (&self.yes, &self.no)
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn close(&self) {
        self.dialog.close();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.get()
    }

    /// The service went away for longer than a restart takes.
    pub fn service_stopped(self: &Rc<Self>) {
        self.fail(&Failure::Offline);
    }

    fn refresh(self: &Rc<Self>) {
        if let Some(state) = self.context.state() {
            self.update(&state);
        } else if self.shown.borrow().is_none() {
            self.show(Page::Waiting { closes_in: None });
        } else if let Page::Failed { reason } = self.flow.borrow_mut().page(&Default::default(), 0) {
            self.show(Page::Failed { reason });
        }
    }

    pub fn update(self: &Rc<Self>, state: &AppState) {
        self.choose.set_text(&strings::choose_this_pc(&view::pc_name(state)));
        let page = self.flow.borrow_mut().page(&state.pairing, self.context.clock().now_ms);
        self.show(page);
    }

    fn show(self: &Rc<Self>, page: Page) {
        let before = self.shown.replace(Some(page.clone()));
        if before.as_ref() == Some(&page) || self.closed.get() {
            return;
        }
        match &page {
            Page::Waiting { closes_in } => {
                self.closes_in.set_text(&closes_in.as_deref().map(strings::closes_in).unwrap_or_default());
                self.stack.set_visible_child_name("waiting");
                if !matches!(before, Some(Page::Waiting { .. })) {
                    self.cancel.grab_focus();
                }
            }
            Page::Compare { phone, code, attempt } => {
                self.show_code(phone, code);
                self.answer.set_visible_child_name("ask");
                self.stack.set_visible_child_name("compare");
                self.wait_for_a_look(attempt);
                // The code has the focus, not a button: Enter alone must never confirm.
                self.code.slab.grab_focus();
                self.say(&format!("{} {}", strings::same_number(phone), spelled(code)));
            }
            Page::Confirmed { phone, code, .. } => {
                self.show_code(phone, code);
                self.confirm_on.set_text(&strings::confirm_on(phone));
                self.answer.set_visible_child_name("confirmed");
                self.stack.set_visible_child_name("compare");
                self.code.slab.grab_focus();
                self.say(&strings::confirm_on(phone));
            }
            Page::Done { phone } => {
                self.done.set_text(&strings::is_connected(phone));
                self.stack.set_visible_child_name("done");
                self.finished.grab_focus();
                self.say(&strings::is_connected(phone));
                let dialog = self.dialog.downgrade();
                if !self.context.is_demo() {
                    glib::timeout_add_local_once(DONE_TIME, move || _ = dialog.upgrade().is_some_and(|d| d.close()));
                }
            }
            Page::Failed { reason } => {
                self.reason.set_text(reason);
                self.stack.set_visible_child_name("failed");
                self.again.grab_focus();
                self.say(reason);
            }
        }
    }

    fn wait_for_a_look(self: &Rc<Self>, attempt: &str) {
        self.buttons.set_sensitive(false);
        let (weak, attempt) = (Rc::downgrade(self), attempt.to_owned());
        let time = if self.code_shown.replace(true) { LOOK_AGAIN } else { LOOK_FIRST };
        glib::timeout_add_local_once(time, move || {
            // A newer attempt has a time of its own.
            if let Some(this) = weak.upgrade().filter(|this| this.asked().as_ref() == Some(&attempt)) {
                this.buttons.set_sensitive(true);
            }
        });
    }

    fn show_code(&self, phone: &str, code: &str) {
        self.question.set_text(&strings::same_number(phone));
        self.code.show(code, &spelled(code));
    }

    fn say(&self, text: &str) {
        self.stack.announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }
}

/// Digit by digit, so that a screen reader does not read a large number.
fn spelled(code: &str) -> String {
    let digits: Vec<String> = code.chars().filter(char::is_ascii_digit).map(String::from).collect();
    digits.join(" ")
}
