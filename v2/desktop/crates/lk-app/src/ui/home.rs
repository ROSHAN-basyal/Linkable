//! The first page: phones, terminals and files.

use super::context::Context;
use super::files::FileRow;
use super::phones::PhoneRow;
use super::rows::KeyedList;
use super::slab;
use super::terminals::TermRow;
use super::window::Notifier;
use crate::rates::Rates;
use crate::strings;
use crate::view;
use adw::prelude::*;
use lk_proto::ipc::{AppState, Command};
use std::rc::Rc;

const COLUMN_WIDTH: i32 = 560;
/// What the buttons beside a heading may take before the heading would be cut.
const SUFFIX_WIDTH: i32 = 250;

pub struct Home {
    pub page: gtk::ScrolledWindow,
    pub phones: KeyedList<PhoneRow>,
    pub terminals: KeyedList<TermRow>,
    pub files: KeyedList<FileRow>,
    phone_group: adw::PreferencesGroup,
    file_group: adw::PreferencesGroup,
    no_terminals: gtk::Box,
    no_files: gtk::Label,
    clear: gtk::Button,
}

/// A scrolling page with one column of limited width.
pub fn page() -> (gtk::ScrolledWindow, gtk::Box) {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(18)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    let clamp =
        adw::Clamp::builder().maximum_size(COLUMN_WIDTH).tightening_threshold(COLUMN_WIDTH).child(&column).build();
    let page = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    (page, column)
}

/// A titled group with buttons in its header, a list, and what is shown instead of an empty list.
pub fn section(
    title: &str,
    buttons: &[gtk::Button],
    list: &gtk::ListBox,
    empty: Option<&impl IsA<gtk::Widget>>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(title).build();
    // With very large text the buttons go below each other.
    let suffix = adw::WrapBox::builder()
        .child_spacing(6)
        .align(1.0)
        .natural_line_length(SUFFIX_WIDTH)
        .natural_line_length_unit(adw::LengthUnit::Px)
        .valign(gtk::Align::Center)
        .build();
    for button in buttons {
        suffix.append(button);
    }
    group.set_header_suffix(Some(&suffix));
    group.add(list);
    if let Some(empty) = empty {
        group.add(empty);
    }
    group
}

fn header_button(label: &str, action: Option<&str>) -> gtk::Button {
    let button = gtk::Button::builder().label(label).css_classes(["flat"]).build();
    button.set_action_name(action);
    button
}

fn hint(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).wrap(true).css_classes(["dim-label"]).build()
}

impl Home {
    pub fn new(context: &Rc<Context>, notifier: &Notifier) -> Self {
        let (page, column) = page();
        let (shared, toasts) = (context.clone(), notifier.clone());
        let phones = KeyedList::new(&page, strings::PHONES, move |item| PhoneRow::new(item, &shared, &toasts));
        let (shared, toasts) = (context.clone(), notifier.clone());
        let terminals = KeyedList::new(&page, strings::TERMINALS, move |item| TermRow::new(item, &shared, &toasts));
        let (shared, toasts) = (context.clone(), notifier.clone());
        let files = KeyedList::new(&page, strings::FILES, move |item| FileRow::new(item, &shared, &toasts));

        let no_terminals = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        no_terminals.append(&slab::command("linkable"));
        no_terminals.append(&hint(strings::NO_TERMINALS));
        let no_files = hint(strings::NO_FILES);

        let clear = header_button(strings::CLEAR_FINISHED, None);
        let (shared, toasts) = (context.clone(), notifier.clone());
        clear.connect_clicked(move |_| {
            let toasts = toasts.clone();
            shared.run(Command::ClearTransfers {}, move |answer| toasts.on_failure(strings::COULD_NOT_CLEAR, &answer));
        });

        let add_phone = header_button(strings::ADD_PHONE, Some("win.add-phone"));
        let send_files = header_button(strings::SEND_FILES, Some("win.send-files"));
        let phone_group = section(strings::PHONE, &[add_phone], &phones.list, None::<&gtk::Widget>);
        let terminal_group = section(strings::TERMINALS, &[], &terminals.list, Some(&no_terminals));
        let file_group = section(strings::FILES, &[clear.clone(), send_files], &files.list, Some(&no_files));
        for group in [&phone_group, &terminal_group, &file_group] {
            column.append(group);
        }
        Self { page, phones, terminals, files, phone_group, file_group, no_terminals, no_files, clear }
    }

    pub fn show(&self, state: &AppState, context: &Context, rates: &Rates) {
        let clock = context.clock();
        let phones = view::phones(state, &clock);
        self.phone_group.set_title(if phones.len() > 1 { strings::PHONES } else { strings::PHONE });
        self.phones.sync(phones.into_iter().map(|item| (item.id.clone(), item)).collect());

        let terminals = view::terms(state);
        self.terminals.list.set_visible(!terminals.is_empty());
        self.no_terminals.set_visible(terminals.is_empty());
        self.terminals.sync(terminals.into_iter().map(|item| (item.id.clone(), item)).collect());

        let files = view::files(state, &clock, rates);
        self.files.list.set_visible(!files.is_empty());
        self.no_files.set_visible(files.is_empty());
        self.files.sync(files.into_iter().map(|item| (item.id.clone(), item)).collect());
        self.clear.set_visible(view::has_finished(state));
    }

    /// Brings the files into view, for "send" from the file manager.
    pub fn reveal_files(&self) {
        if let Some(view) = self.page.child().and_downcast::<gtk::Viewport>() {
            view.scroll_to(&self.file_group, None);
        }
    }
}
