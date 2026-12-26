//! The page shown instead of the lists: no phone yet, or no service.

use crate::service::Unit;
use crate::strings;
use adw::prelude::*;
use gtk::glib;

const FALLBACK_ICON: &str = "phone-symbolic";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    NoPhone,
    /// `None` = systemd has not answered yet.
    Stopped(Option<Unit>),
    Mismatch {
        daemon_is_newer: bool,
    },
}

pub struct Status {
    pub page: adw::StatusPage,
    button: gtk::Button,
    label: gtk::Label,
    spinner: adw::Spinner,
}

impl Status {
    pub fn new(on_start: impl Fn() + 'static) -> Self {
        let label = gtk::Label::new(None);
        let spinner = adw::Spinner::builder().visible(false).build();
        let content = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).build();
        content.append(&spinner);
        content.append(&label);
        let button = gtk::Button::builder()
            .child(&content)
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        let page = adw::StatusPage::builder().child(&button).vexpand(true).build();
        button.connect_clicked(move |button| {
            // "Add phone" runs the window's action; the other buttons concern the service.
            if button.action_name().is_none() {
                on_start();
            }
        });
        Self { page, button, label, spinner }
    }

    pub fn show(&self, kind: Kind, busy: bool) {
        let (title, text, action) = match kind {
            Kind::NoPhone => (strings::NO_PHONE_TITLE, strings::NO_PHONE_TEXT, Some(strings::ADD_PHONE)),
            Kind::Stopped(None) => (strings::STOPPED_TITLE, strings::STOPPED_TEXT, None),
            Kind::Stopped(Some(Unit::Present)) => (strings::STOPPED_TITLE, strings::STOPPED_TEXT, Some(strings::START)),
            Kind::Stopped(Some(Unit::Missing)) => (strings::STOPPED_TITLE, strings::NOT_INSTALLED_TEXT, None),
            Kind::Mismatch { daemon_is_newer: false } => {
                (strings::MISMATCH_TITLE, strings::MISMATCH_TEXT, Some(strings::RESTART))
            }
            // This window is the old part; only a new start helps.
            Kind::Mismatch { daemon_is_newer: true } => (strings::MISMATCH_TITLE, strings::REOPEN_TEXT, None),
        };
        self.page.set_icon_name(Some(self.icon()));
        // Both are read as markup by Adwaita.
        self.page.set_title(&glib::markup_escape_text(title));
        // Commands look like in a terminal.
        let text = glib::markup_escape_text(text).replace(strings::SETUP, &format!("<tt>{}</tt>", strings::SETUP));
        self.page.set_description(Some(&text));
        self.button.set_visible(action.is_some());
        self.button.set_action_name((kind == Kind::NoPhone).then_some("win.add-phone"));
        self.label.set_text(action.unwrap_or_default());
        self.spinner.set_visible(busy);
        if kind != Kind::NoPhone {
            self.button.set_sensitive(!busy);
        }
    }

    /// The icon of an app that runs without being installed is not in the theme.
    fn icon(&self) -> &'static str {
        let theme = gtk::IconTheme::for_display(&self.page.display());
        if theme.has_icon(lk_proto::APP_ID) { lk_proto::APP_ID } else { FALLBACK_ICON }
    }

    pub fn focus(&self) {
        self.button.grab_focus();
    }
}
