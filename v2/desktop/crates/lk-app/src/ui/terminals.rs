//! One row per shared terminal.

use super::context::Context;
use super::rows::{Row, add_row_action, row_button, row_menu, set_spoken, show_button};
use super::window::{Notifier, ask};
use crate::strings;
use crate::terminal::{self, Failure};
use crate::view::TermItem;
use adw::prelude::*;
use gtk::glib;
use lk_proto::ipc::Command;
use std::cell::RefCell;
use std::rc::Rc;

pub struct TermRow {
    row: adw::ActionRow,
    dot: gtk::Box,
    open: gtk::Button,
    menu: gtk::MenuButton,
    end_text: Rc<RefCell<String>>,
}

impl TermRow {
    pub fn new(item: &TermItem, context: &Rc<Context>, notifier: &Notifier) -> Self {
        let row = adw::ActionRow::builder().use_markup(false).title_lines(1).build();
        row.add_css_class("terminal");
        // The word below the name says the same, so the dot itself stays silent.
        let dot = gtk::Box::builder()
            .css_classes(["signal-dot"])
            .valign(gtk::Align::Center)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .margin_end(6)
            .build();
        let open = row_button(strings::OPEN);
        let menu = row_menu(strings::END_MENU, "end");
        row.add_suffix(&dot);
        row.add_suffix(&open);
        row.add_suffix(&menu);

        let (id, shown_context, shown_notifier) = (item.id.clone(), context.clone(), notifier.clone());
        open.connect_clicked(move |button| {
            if shown_context.is_demo() {
                return;
            }
            let (id, notifier, display) = (id.clone(), shown_notifier.clone(), button.display());
            glib::spawn_future_local(async move {
                match terminal::attach(&id, &display).await {
                    Ok(()) => {}
                    Err(Failure::NoTerminal) => notifier.say(&strings::no_terminal_app(&id)),
                    Err(Failure::Failed) => notifier.say(strings::COULD_NOT_OPEN_TERMINAL),
                }
            });
        });

        let end_text: Rc<RefCell<String>> = Rc::default();
        let (id, context, notifier, body) = (item.id.clone(), context.clone(), notifier.clone(), end_text.clone());
        let weak = row.downgrade();
        add_row_action(&row, "end", move || {
            let Some(row) = weak.upgrade() else { return };
            let (id, context, notifier) = (id.clone(), context.clone(), notifier.clone());
            ask(&row, strings::END_QUESTION, &body.borrow(), strings::END, move || {
                context.run(Command::TermEnd { id }, move |answer| {
                    notifier.on_failure(strings::COULD_NOT_END, &answer);
                });
            });
        });
        Self { row, dot, open, menu, end_text }
    }

    #[cfg(feature = "demo")]
    pub fn menu(&self) -> &gtk::MenuButton {
        &self.menu
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn open(&self) -> &gtk::Button {
        &self.open
    }
}

impl Row for TermRow {
    type Item = TermItem;

    fn widget(&self) -> &gtk::ListBoxRow {
        self.row.upcast_ref()
    }

    fn update(&self, item: &TermItem) {
        self.row.set_title(&item.name);
        self.row.set_subtitle(item.status);
        self.dot.set_visible(item.needs_you);
        if item.needs_you {
            self.row.add_css_class("needs-you");
        } else {
            self.row.remove_css_class("needs-you");
        }
        show_button(&self.open, self.widget(), item.can_open);
        set_spoken(&self.open, &strings::action_for(strings::OPEN, &item.name));
        set_spoken(&self.menu, &strings::more_for(&item.name));
        self.end_text.replace(item.end_text.clone());
    }
}
