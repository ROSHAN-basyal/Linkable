//! One row per phone, with its three permissions.

use super::context::{Context, explain};
use super::rows::Row;
use super::window::{Notifier, ask};
use crate::client::Answer;
use crate::strings;
use crate::view::PhoneItem;
use adw::prelude::*;
use gtk::glib;
use lk_proto::ipc::{Command, Perm};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct PhoneRow {
    row: adw::ExpanderRow,
    switches: [Rc<PermSwitch>; 3],
    /// Its name, and whether it is connected.
    shown: Rc<RefCell<(String, bool)>>,
}

/// A switch that shows the daemon's value, except while a change by the user is on its way.
struct PermSwitch {
    row: adw::SwitchRow,
    on_the_way: Cell<u32>,
    remote: Cell<bool>,
    handler: RefCell<Option<glib::SignalHandlerId>>,
}

impl PermSwitch {
    fn new(title: &str, phone: &str, perm: Perm, context: &Rc<Context>, notifier: &Notifier) -> Rc<Self> {
        let row = adw::SwitchRow::builder().title(title).build();
        let this =
            Rc::new(Self { row, on_the_way: Cell::new(0), remote: Cell::new(false), handler: RefCell::default() });
        let (phone, context, notifier) = (phone.to_owned(), context.clone(), notifier.clone());
        let weak = Rc::downgrade(&this);
        let handler = this.row.connect_active_notify(move |row| {
            let Some(switch) = weak.upgrade() else { return };
            switch.on_the_way.set(switch.on_the_way.get() + 1);
            let notifier = notifier.clone();
            let command = Command::SetPerm { phone: phone.clone(), perm, on: row.is_active() };
            context.run(command, move |answer| switch.answered(&answer, &notifier));
        });
        this.handler.replace(Some(handler));
        this
    }

    fn answered(&self, answer: &Answer, notifier: &Notifier) {
        self.on_the_way.set(self.on_the_way.get().saturating_sub(1));
        if let Err(failure) = answer {
            notifier.say(&explain(strings::COULD_NOT_CHANGE, failure));
            self.show();
        }
    }

    fn update(&self, on: bool) {
        self.remote.set(on);
        self.show();
    }

    fn show(&self) {
        if self.on_the_way.get() > 0 || self.row.is_active() == self.remote.get() {
            return;
        }
        let handler = self.handler.borrow();
        if let Some(handler) = handler.as_ref() {
            self.row.block_signal(handler);
            self.row.set_active(self.remote.get());
            self.row.unblock_signal(handler);
        }
    }
}

impl PhoneRow {
    pub fn new(item: &PhoneItem, context: &Rc<Context>, notifier: &Notifier) -> Self {
        let row = adw::ExpanderRow::builder().use_markup(false).title_lines(2).build();
        let switch = |title: &str, perm| PermSwitch::new(title, &item.id, perm, context, notifier);
        let switches = [
            switch(strings::NOTIFICATIONS, Perm::Notifications),
            switch(strings::FILES, Perm::Files),
            switch(strings::TERMINALS, Perm::Terminals),
        ];
        for switch in &switches {
            row.add_row(&switch.row);
        }
        let forget = adw::ButtonRow::builder().title(strings::FORGET_PHONE).build();
        forget.add_css_class("destructive-action");
        row.add_row(&forget);

        let shown: Rc<RefCell<(String, bool)>> = Rc::default();
        let (context, notifier, phone) = (context.clone(), notifier.clone(), item.id.clone());
        let current = shown.clone();
        forget.connect_activated(move |button| {
            let (name, online) = current.borrow().clone();
            let text = if online { strings::FORGET_TEXT } else { strings::FORGET_AWAY_TEXT };
            let (context, notifier, phone) = (context.clone(), notifier.clone(), phone.clone());
            ask(button, &strings::forget_question(&name), text, strings::FORGET, move || {
                context.run(Command::Unpair { phone }, move |answer| {
                    notifier.on_failure(strings::COULD_NOT_FORGET, &answer);
                });
            });
        });
        Self { row, switches, shown }
    }

    #[cfg(feature = "demo")]
    pub fn expander(&self) -> &adw::ExpanderRow {
        &self.row
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn switch(&self, index: usize) -> &adw::SwitchRow {
        &self.switches[index].row
    }
}

impl Row for PhoneRow {
    type Item = PhoneItem;

    fn widget(&self) -> &gtk::ListBoxRow {
        self.row.upcast_ref()
    }

    fn update(&self, item: &PhoneItem) {
        self.row.set_title(&item.name);
        self.row.set_subtitle(&item.status);
        self.shown.replace((item.name.clone(), item.online));
        let perms = [item.perms.notifications, item.perms.files, item.perms.terminals];
        for (switch, on) in self.switches.iter().zip(perms) {
            switch.update(on);
        }
    }
}
