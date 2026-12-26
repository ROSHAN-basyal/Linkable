//! One row per file on its way or done.

use super::context::Context;
use super::rows::{
    Row, RowParts, add_row_action, contains_focus, row_button, row_menu, row_parts, set_spoken, show_button,
};
use super::window::Notifier;
use crate::strings;
use crate::view::{Bar, FileItem};
use gtk::prelude::*;
use gtk::{gio, glib, pango};
use lk_proto::ipc::{Command, TransferState};
use std::cell::RefCell;
use std::rc::Rc;

pub struct FileRow {
    parts: RowParts,
    arrow: gtk::Label,
    bar: gtk::ProgressBar,
    cancel: gtk::Button,
    retry: gtk::Button,
    file_action: gtk::Button,
    menu: gtk::MenuButton,
    item: Rc<RefCell<FileItem>>,
}

impl FileRow {
    pub fn new(item: &FileItem, context: &Rc<Context>, notifier: &Notifier) -> Self {
        let parts = row_parts();
        // The end of a file name tells what kind of file it is.
        parts.title.set_ellipsize(pango::EllipsizeMode::Middle);
        parts.subtitle.add_css_class("numeric-text");
        let bar = gtk::ProgressBar::builder().margin_top(4).margin_bottom(2).pulse_step(0.05).build();
        parts.text.append(&parts.title);
        parts.text.append(&parts.subtitle);
        parts.text.append(&bar);

        // Said in words as well, for a screen reader.
        let arrow = gtk::Label::builder()
            .css_classes(["dim-label", "direction"])
            .accessible_role(gtk::AccessibleRole::Img)
            .build();
        parts.header.prepend(&arrow);
        let cancel = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(strings::CANCEL)
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let retry = row_button(strings::RETRY);
        let file_action = row_button(strings::OPEN);
        let menu = row_menu(strings::SHOW_IN_FOLDER, "show");
        let buttons = gtk::Box::builder().spacing(6).build();
        for button in
            [cancel.upcast_ref::<gtk::Widget>(), retry.upcast_ref(), file_action.upcast_ref(), menu.upcast_ref()]
        {
            buttons.append(button);
        }
        parts.header.append(&buttons);

        let this =
            Self { parts, arrow, bar, cancel, retry, file_action, menu, item: Rc::new(RefCell::new(item.clone())) };
        this.connect(context, notifier);
        this
    }

    fn connect(&self, context: &Rc<Context>, notifier: &Notifier) {
        let (item, shared, toasts) = (self.item.clone(), context.clone(), notifier.clone());
        self.cancel.connect_clicked(move |_| {
            let toasts = toasts.clone();
            shared.run(Command::CancelTransfer { id: item.borrow().id.clone() }, move |answer| {
                toasts.on_failure(strings::COULD_NOT_CANCEL, &answer);
            });
        });

        let (item, shared, toasts) = (self.item.clone(), context.clone(), notifier.clone());
        let row = self.parts.row.downgrade();
        self.retry.connect_clicked(move |button| {
            let Some(again) = item.borrow().retry.clone().filter(|_| button.is_sensitive()) else { return };
            // The file gets a row of its own when it is sent again, so once is enough.
            if let Some(row) = row.upgrade().filter(|_| contains_focus(button)) {
                row.grab_focus();
            }
            button.set_sensitive(false);
            let (toasts, button) = (toasts.clone(), button.downgrade());
            let command = Command::SendFiles { phone: Some(again.phone), paths: vec![again.path] };
            shared.run(command, move |answer| {
                toasts.on_failure(strings::COULD_NOT_SEND, &answer);
                if let Some(button) = button.upgrade().filter(|_| answer.is_err()) {
                    button.set_sensitive(true);
                }
            });
        });

        let is_demo = context.is_demo();
        for show_in_folder in [false, true] {
            let (item, toasts, row) = (self.item.clone(), notifier.clone(), self.parts.row.downgrade());
            let run = move || {
                let (Some(row), false) = (row.upgrade(), is_demo) else { return };
                let item = item.borrow().clone();
                let Some(path) = item.path else { return };
                let open_folder = show_in_folder || !item.opens;
                let window = row.root().and_downcast::<gtk::Window>();
                let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
                let toasts = toasts.clone();
                glib::spawn_future_local(async move {
                    let result = if open_folder {
                        launcher.open_containing_folder_future(window.as_ref()).await
                    } else {
                        launcher.launch_future(window.as_ref()).await
                    };
                    if result.is_err_and(|error| !error.matches(gtk::DialogError::Dismissed)) {
                        toasts.say(&strings::could_not_open(&item.name));
                    }
                });
            };
            if show_in_folder {
                add_row_action(&self.parts.row, "show", run);
            } else {
                self.file_action.connect_clicked(move |_| run());
            }
        }
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn retry(&self) -> &gtk::Button {
        &self.retry
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn cancel(&self) -> &gtk::Button {
        &self.cancel
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn file_actions(&self) -> (&gtk::Button, &gtk::MenuButton) {
        (&self.file_action, &self.menu)
    }
}

impl Row for FileRow {
    type Item = FileItem;

    fn widget(&self) -> &gtk::ListBoxRow {
        &self.parts.row
    }

    fn update(&self, item: &FileItem) {
        self.item.replace(item.clone());
        self.parts.title.set_text(&item.name);
        self.parts.title.set_tooltip_text(Some(&item.name));
        self.parts.subtitle.set_text(&item.detail);
        let failed = item.state == TransferState::Failed;
        for (class, on) in [("error", failed), ("subtitle", !failed), ("caption", failed)] {
            if on {
                self.parts.subtitle.add_css_class(class);
            } else {
                self.parts.subtitle.remove_css_class(class);
            }
        }
        self.arrow.set_text(if item.incoming { "↓" } else { "↑" });
        set_spoken(
            &self.arrow,
            match (item.state, item.incoming) {
                (TransferState::Done, true) => strings::RECEIVED,
                (TransferState::Done, false) => strings::SENT,
                (_, true) => strings::RECEIVING,
                (_, false) => strings::SENDING,
            },
        );
        self.bar.set_visible(item.bar.is_some());
        set_spoken(&self.bar, &item.name);
        match item.bar {
            Some(Bar::Part(part)) => self.bar.set_fraction(part),
            Some(Bar::Moving) => self.bar.pulse(),
            None => {}
        }
        let row = self.widget();
        if item.retry.is_none() {
            self.retry.set_sensitive(true); // for the next failure
        }
        show_button(&self.cancel, row, item.can_cancel);
        show_button(&self.retry, row, item.retry.is_some());
        let action = if item.opens { strings::OPEN } else { strings::SHOW_IN_FOLDER };
        self.file_action.set_label(action);
        show_button(&self.file_action, row, item.path.is_some());
        show_button(&self.menu, row, item.opens);
        set_spoken(&self.cancel, &strings::action_for(strings::CANCEL, &item.name));
        set_spoken(&self.retry, &strings::action_for(strings::RETRY, &item.name));
        set_spoken(&self.file_action, &strings::action_for(action, &item.name));
        set_spoken(&self.menu, &strings::more_for(&item.name));
    }
}
