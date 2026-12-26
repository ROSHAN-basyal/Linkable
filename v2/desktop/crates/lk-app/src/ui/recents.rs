//! The page with recent notifications.

use super::context::Context;
use super::home::{page, section};
use super::rows::{KeyedList, Row, RowParts, row_button, row_parts, set_spoken, show_button};
use super::window::Notifier;
use crate::strings;
use crate::view::RecentItem;
use adw::prelude::*;
use gtk::{gdk, glib, pango};
use lk_proto::ipc::Command;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

const ICON: &str = "preferences-system-notifications-symbolic";

/// Opens the reply window for the notification with this key.
pub type OpenReply = Rc<dyn Fn(&str)>;

pub struct RecentRow {
    parts: RowParts,
    icon: gtk::Image,
    icon_path: Rc<RefCell<Option<PathBuf>>>,
    time: gtk::Label,
    reply: gtk::Button,
    context: Rc<Context>,
}

impl RecentRow {
    fn new(item: &RecentItem, context: &Rc<Context>, open_reply: &OpenReply) -> Self {
        let parts = row_parts();
        let icon = gtk::Image::builder()
            .pixel_size(32)
            .icon_name(ICON)
            .css_classes(["missing-icon"])
            .valign(gtk::Align::Start)
            .margin_top(9)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        parts.header.prepend(&icon);

        let time = gtk::Label::builder()
            .css_classes(["caption", "dim-label", "numeric-text"])
            .halign(gtk::Align::End)
            .valign(gtk::Align::Baseline)
            .wrap(true)
            .xalign(1.0)
            .justify(gtk::Justification::Right)
            .build();
        // Who it is from is never cut off when the text is large.
        parts.title.set_wrap(true);
        parts.title.set_wrap_mode(pango::WrapMode::WordChar);
        parts.title.set_lines(2);
        parts.title.set_width_chars(8); // else the time takes its room first
        parts.title.set_hexpand(true);
        parts.title.set_valign(gtk::Align::Baseline);
        let top = gtk::Box::builder().spacing(12).build();
        top.append(&parts.title);
        top.append(&time);

        parts.subtitle.set_ellipsize(pango::EllipsizeMode::End);
        parts.subtitle.set_hexpand(true);
        parts.subtitle.set_valign(gtk::Align::Start);
        let reply = row_button(strings::REPLY);
        reply.set_valign(gtk::Align::End);
        reply.set_margin_top(4);
        let below = gtk::Box::builder().spacing(12).build();
        below.append(&parts.subtitle);
        below.append(&reply);
        parts.text.append(&top);
        parts.text.append(&below);

        let (key, open_reply) = (item.key.clone(), open_reply.clone());
        reply.connect_clicked(move |_| open_reply(&key));
        Self { parts, icon, icon_path: Rc::default(), time, reply, context: context.clone() }
    }

    fn show_icon(&self, path: Option<PathBuf>) {
        if *self.icon_path.borrow() == path {
            return;
        }
        self.icon_path.replace(path.clone());
        let Some(path) = path else { return show_texture(&self.icon, None) };
        let (icons, icon, wanted) = (self.context.icons.clone(), self.icon.clone(), self.icon_path.clone());
        glib::spawn_future_local(async move {
            let texture = icons.load(path.clone()).await;
            // The row may show another icon by now.
            if wanted.borrow().as_ref() == Some(&path) {
                show_texture(&icon, texture.as_ref());
            }
        });
    }
}

fn show_texture(icon: &gtk::Image, texture: Option<&gdk::Texture>) {
    if texture.is_some() {
        icon.set_paintable(texture);
        icon.remove_css_class("missing-icon");
    } else {
        icon.set_icon_name(Some(ICON));
        icon.add_css_class("missing-icon");
    }
}

impl Row for RecentRow {
    type Item = RecentItem;

    fn widget(&self) -> &gtk::ListBoxRow {
        &self.parts.row
    }

    fn update(&self, item: &RecentItem) {
        self.parts.title.set_text(&item.heading);
        self.parts.subtitle.set_lines(item.lines_each);
        self.parts.subtitle.set_text(&item.text);
        self.time.set_text(&item.when);
        self.show_icon(item.icon.clone());
        show_button(&self.reply, self.widget(), item.can_reply);
        set_spoken(&self.reply, &strings::action_for(strings::REPLY, &item.heading));
    }
}

pub struct Recents {
    pub page: gtk::ScrolledWindow,
    pub list: KeyedList<RecentRow>,
    empty: gtk::Widget,
    group: adw::PreferencesGroup,
}

impl Recents {
    pub fn new(context: &Rc<Context>, notifier: &Notifier, open_reply: OpenReply) -> Self {
        let (page, column) = page();
        let shared = context.clone();
        let list = KeyedList::new(&page, strings::RECENT, move |item| RecentRow::new(item, &shared, &open_reply));
        let empty =
            adw::StatusPage::builder().icon_name(ICON).description(strings::NO_NOTIFICATIONS).vexpand(true).build();
        empty.add_css_class("compact");
        let clear = gtk::Button::builder().label(strings::CLEAR).css_classes(["flat"]).build();
        let (context, notifier) = (context.clone(), notifier.clone());
        clear.connect_clicked(move |_| {
            let notifier = notifier.clone();
            context.run(Command::ClearRecent {}, move |answer| notifier.on_failure(strings::COULD_NOT_CLEAR, &answer));
        });
        let group = section(strings::RECENT, &[clear], &list.list, None::<&gtk::Widget>);
        column.append(&group);
        column.append(&empty);
        Self { page, list, empty: empty.upcast(), group }
    }

    pub fn show(&self, items: Vec<RecentItem>) {
        self.empty.set_visible(items.is_empty());
        self.group.set_visible(!items.is_empty());
        self.list.sync(items.into_iter().map(|item| (item.id.clone(), item)).collect());
    }
}
