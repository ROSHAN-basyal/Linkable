//! The main window: which page is shown, its menu, shortcuts and dropped files.

use super::context::{Context, explain};
use super::home::Home;
use super::pair_dialog::PairDialog;
use super::recents::{OpenReply, Recents};
use super::sending;
use super::status::{Kind, Status};
use crate::client::{Answer, Link};
use crate::rates::Rates;
use crate::screen::{Screen, Screens};
use crate::service::{self, Unit};
use crate::view::{self, Target};
use crate::{settings, strings};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

const HOME: &str = "home";
const RECENT: &str = "recent";
/// After this a started service should be there.
const START_TIME: Duration = Duration::from_secs(10);
/// Below this width the two page buttons move to the bottom.
const NARROW: &str = "max-width: 430sp";

/// Short messages at the bottom of the window.
#[derive(Clone)]
pub struct Notifier(adw::ToastOverlay);

impl Notifier {
    pub fn say(&self, text: &str) {
        let toast = adw::Toast::builder().title(text).use_markup(false).timeout(5).build();
        self.0.dismiss_all();
        self.0.add_toast(toast);
    }

    pub fn on_failure(&self, what: &str, answer: &Answer) {
        if let Err(failure) = answer {
            self.say(&explain(what, failure));
        }
    }
}

/// Asks before something is ended or forgotten.
pub fn ask(parent: &impl IsA<gtk::Widget>, question: &str, body: &str, verb: &str, yes: impl FnOnce() + 'static) {
    let dialog = adw::AlertDialog::new(Some(question), Some(body));
    dialog.add_responses(&[("cancel", strings::CANCEL), ("yes", verb)]);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let yes = RefCell::new(Some(yes));
    dialog.connect_response(Some("yes"), move |_, _| {
        if let Some(yes) = yes.take() {
            yes();
        }
    });
    dialog.present(Some(parent));
}

pub struct MainWindow {
    context: Rc<Context>,
    window: adw::ApplicationWindow,
    notifier: Notifier,
    header: adw::HeaderBar,
    #[cfg(feature = "demo")]
    menu: gtk::MenuButton,
    switcher: adw::ViewSwitcher,
    title: adw::WindowTitle,
    bottom: adw::ViewSwitcherBar,
    stack: gtk::Stack,
    pages: adw::ViewStack,
    pub home: Home,
    pub recents: Recents,
    status: Status,
    drop_hint: gtk::Box,
    drop_label: gtk::Label,
    pairing: RefCell<Option<Rc<PairDialog>>>,
    screens: RefCell<Screens>,
    shown: Cell<Screen>,
    rates: RefCell<Rates>,
    unit: Cell<Option<Unit>>,
    starting: Cell<bool>,
    narrow: Cell<bool>,
    /// Files given on the command line before the service was reached.
    unsent: RefCell<Vec<PathBuf>>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Keeps all of this alive until the window is closed.
    open: RefCell<Option<Rc<Self>>>,
}

impl MainWindow {
    pub fn new(context: &Rc<Context>, open_reply: OpenReply) -> Rc<Self> {
        let toasts = adw::ToastOverlay::new();
        let notifier = Notifier(toasts.clone());
        let this = Rc::new_cyclic(|weak: &Weak<Self>| {
            let home = Home::new(context, &notifier);
            let recents = Recents::new(context, &notifier, open_reply);
            let pages = adw::ViewStack::new();
            pages.add_titled_with_icon(&home.page, Some(HOME), strings::HOME, "go-home-symbolic");
            let icon = "preferences-system-notifications-symbolic";
            pages.add_titled_with_icon(&recents.page, Some(RECENT), strings::NOTIFICATIONS, icon);

            let starter = weak.clone();
            let status = Status::new(move || _ = starter.upgrade().inspect(|this| this.start_service()));
            let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
            stack.set_transition_duration(150);
            stack.add_named(&gtk::Box::default(), Some("blank"));
            stack.add_named(&pages, Some("pages"));
            stack.add_named(&status.page, Some("status"));

            let drop_label = gtk::Label::builder().css_classes(["title-2"]).wrap(true).hexpand(true).build();
            let drop_hint = gtk::Box::builder().css_classes(["drop-hint"]).can_target(false).visible(false).build();
            drop_hint.append(&drop_label);
            let overlay = gtk::Overlay::builder().child(&stack).build();
            overlay.add_overlay(&drop_hint);

            let switcher = adw::ViewSwitcher::builder().stack(&pages).policy(adw::ViewSwitcherPolicy::Wide).build();
            let bottom = adw::ViewSwitcherBar::builder().stack(&pages).build();
            let title = adw::WindowTitle::new(strings::APP_NAME, "");
            let header = adw::HeaderBar::builder().title_widget(&title).build();
            let menu = main_menu();
            header.pack_end(&menu);
            let view = adw::ToolbarView::new();
            view.add_top_bar(&header);
            view.add_bottom_bar(&bottom);
            view.set_content(Some(&overlay));
            toasts.set_child(Some(&view));

            let size = settings::load();
            let window = adw::ApplicationWindow::builder()
                .application(&context.app)
                .title(strings::APP_NAME)
                .default_width(size.width)
                .default_height(size.height)
                .maximized(size.maximized)
                .width_request(360)
                .height_request(420)
                .content(&toasts)
                .build();
            Self {
                context: context.clone(),
                window,
                notifier,
                header,
                #[cfg(feature = "demo")]
                menu,
                switcher,
                title,
                bottom,
                stack,
                pages,
                home,
                recents,
                status,
                drop_hint,
                drop_label,
                pairing: RefCell::default(),
                screens: RefCell::new(Screens::new(Instant::now())),
                shown: Cell::new(Screen::Blank),
                rates: RefCell::default(),
                unit: Cell::new(None),
                starting: Cell::new(false),
                narrow: Cell::new(false),
                unsent: RefCell::default(),
                timer: RefCell::default(),
                open: RefCell::default(),
            }
        });
        this.open.replace(Some(this.clone()));
        this.add_actions();
        this.watch_width();
        this.accept_drops();
        this.watch_window();
        this.follow();
        this
    }

    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    #[cfg(feature = "demo")]
    pub fn say(&self, text: &str) {
        self.notifier.say(text);
    }

    #[cfg(feature = "demo")]
    pub fn menu(&self) -> &gtk::MenuButton {
        &self.menu
    }

    #[cfg(feature = "demo")]
    pub fn show_drop_hint(&self) {
        self.drop_starts();
    }

    pub fn show_page(&self, recent: bool) {
        self.pages.set_visible_child_name(if recent { RECENT } else { HOME });
    }

    /// Sends now, or as soon as the service is there.
    pub fn send(&self, paths: Vec<PathBuf>) {
        self.show_page(false);
        self.unsent.borrow_mut().extend(paths);
        self.send_unsent();
    }

    fn send_unsent(&self) {
        if self.context.state().is_none() || self.unsent.borrow().is_empty() {
            return;
        }
        let paths = self.unsent.take();
        sending::send(&self.context, &self.notifier, self.window.upcast_ref(), paths);
        self.home.reveal_files();
    }

    fn follow(self: &Rc<Self>) {
        let mut link = self.context.client.watch();
        let weak = Rc::downgrade(self);
        self.take(link.borrow_and_update().clone());
        glib::spawn_future_local(async move {
            while link.changed().await.is_ok() {
                let Some(this) = weak.upgrade() else { return };
                let link = link.borrow_and_update().clone();
                this.take(link);
            }
        });
    }

    fn take(self: &Rc<Self>, link: Link) {
        let before = self.screens.borrow().state().cloned();
        if let (Link::Online(new), Some(old)) = (&link, before) {
            for text in view::announcements(&old, new) {
                self.stack.announce(&text, gtk::AccessibleAnnouncementPriority::Low);
            }
        }
        if matches!(link, Link::Online(_)) {
            self.starting.set(false);
        }
        self.screens.borrow_mut().update(link, Instant::now());
        self.render();
        self.send_unsent();
    }

    /// Shows what is known now, and plans the next look when time alone will change it.
    fn render(self: &Rc<Self>) {
        let now = Instant::now();
        let (screen, state, online, wait) = {
            let screens = self.screens.borrow();
            (screens.screen(now), screens.state().cloned(), screens.is_online(), screens.next_change(now))
        };
        let mut wait = wait;
        if let Some(state) = &state {
            let mut rates = self.rates.borrow_mut();
            rates.observe(view::active(state), now);
            self.home.show(state, &self.context, &rates);
            self.recents.show(view::recent(state, &self.context.clock()));
            if online && view::has_active(state) {
                wait = Some(wait.map_or(Duration::from_secs(1), |wait| wait.min(Duration::from_secs(1))));
            }
        }
        self.show_screen(screen);
        self.update_pairing(screen);

        let weak = Rc::downgrade(self);
        let timer = wait.map(|wait| {
            glib::timeout_add_local_once(wait, move || {
                if let Some(this) = weak.upgrade() {
                    this.timer.take();
                    this.render();
                }
            })
        });
        if let Some(old) = self.timer.replace(timer) {
            old.remove();
        }
    }

    fn show_screen(self: &Rc<Self>, screen: Screen) {
        let before = self.shown.replace(screen);
        let (page, stale) = match screen {
            Screen::Blank => ("blank", false),
            Screen::Main { stale } => ("pages", stale),
            Screen::NoPhone { stale } => ("status", stale),
            Screen::Stopped | Screen::Mismatch { .. } => ("status", false),
        };
        if screen == Screen::Stopped && before != Screen::Stopped {
            self.look_for_unit();
        }
        match screen {
            Screen::NoPhone { .. } => self.status.show(Kind::NoPhone, false),
            Screen::Stopped => self.status.show(Kind::Stopped(self.unit.get()), self.starting.get()),
            Screen::Mismatch { daemon_is_newer } => {
                self.status.show(Kind::Mismatch { daemon_is_newer }, self.starting.get());
            }
            Screen::Blank | Screen::Main { .. } => {}
        }
        if stale {
            self.stack.add_css_class("stale");
        } else {
            self.stack.remove_css_class("stale");
        }
        if self.stack.visible_child_name().as_deref() != Some(page) {
            self.stack.set_visible_child_name(page);
            if page == "status" {
                self.status.focus();
            }
        }
        self.show_switcher();
        let has_phone = matches!(screen, Screen::Main { .. });
        self.enable("send-files", has_phone);
        self.enable("add-phone", has_phone || matches!(screen, Screen::NoPhone { .. }));
        self.enable("page", has_phone);
    }

    fn show_switcher(&self) {
        let pages = matches!(self.shown.get(), Screen::Main { .. });
        let on_top = pages && !self.narrow.get();
        let wanted: &gtk::Widget = if on_top { self.switcher.upcast_ref() } else { self.title.upcast_ref() };
        if self.header.title_widget().as_ref() != Some(wanted) {
            self.header.set_title_widget(Some(wanted));
        }
        self.bottom.set_reveal(pages && self.narrow.get());
    }

    fn enable(&self, action: &str, on: bool) {
        if let Some(action) = self.window.lookup_action(action).and_downcast::<gio::SimpleAction>() {
            action.set_enabled(on);
        }
    }

    fn look_for_unit(self: &Rc<Self>) {
        if self.context.is_demo() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let unit = service::unit().await;
            if let Some(this) = weak.upgrade() {
                this.unit.set(Some(unit));
                this.render();
            }
        });
    }

    #[cfg(feature = "demo")]
    pub fn pretend_unit(self: &Rc<Self>, unit: Unit) {
        self.unit.set(Some(unit));
        self.render();
    }

    fn start_service(self: &Rc<Self>) {
        if self.context.is_demo() || self.starting.replace(true) {
            return;
        }
        self.render();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let accepted = service::restart().await;
            if accepted {
                // The state arrives by itself when the service is ready.
                glib::timeout_future(START_TIME).await;
            }
            let Some(this) = weak.upgrade() else { return };
            if this.starting.replace(false) {
                this.notifier.say(strings::START_FAILED);
                this.look_for_unit();
                this.render();
            }
        });
    }

    fn update_pairing(&self, screen: Screen) {
        let dialog = self.pairing.borrow().clone();
        let Some(dialog) = dialog else { return };
        if dialog.is_closed() {
            self.pairing.take();
        } else if let Some(state) = self.context.state() {
            dialog.update(&state);
        } else if matches!(screen, Screen::Stopped | Screen::Mismatch { .. }) {
            dialog.service_stopped();
        }
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn pair_dialog(&self) -> Option<Rc<PairDialog>> {
        self.pairing.borrow().clone()
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn context(&self) -> &Rc<Context> {
        &self.context
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn notifier(&self) -> &Notifier {
        &self.notifier
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn screen(&self) -> Screen {
        self.shown.get()
    }

    pub fn add_phone(&self) {
        let open = self.pairing.borrow().as_ref().is_some_and(|dialog| !dialog.is_closed());
        if !open {
            self.pairing.replace(Some(PairDialog::open(&self.context, &self.window)));
        }
    }

    fn add_actions(self: &Rc<Self>) {
        let add = |name: &str, run: fn(&Rc<Self>)| {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| _ = weak.upgrade().inspect(run));
            self.window.add_action(&action);
        };
        add("add-phone", |this| this.add_phone());
        add("send-files", |this| sending::pick(&this.context, &this.notifier, &this.window));
        add("shortcuts", |this| shortcuts().present(Some(&this.window)));
        add("about", |this| about().present(Some(&this.window)));
        let page = gio::SimpleAction::new("page", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(self);
        page.connect_activate(move |_, name| {
            let recent = name.and_then(glib::Variant::str) == Some(RECENT);
            weak.upgrade().inspect(|this| this.show_page(recent));
        });
        self.window.add_action(&page);
        for (action, keys) in [
            ("win.send-files", "<Control>o"),
            ("win.add-phone", "<Control>n"),
            ("win.page::home", "<Control>1"),
            ("win.page::recent", "<Control>2"),
            ("window.close", "<Control>w"),
            ("win.shortcuts", "<Control>question"),
        ] {
            self.context.app.set_accels_for_action(action, &[keys]);
        }
    }

    fn watch_width(self: &Rc<Self>) {
        let Ok(condition) = adw::BreakpointCondition::parse(NARROW) else { return };
        let breakpoint = adw::Breakpoint::new(condition);
        let set = |weak: Weak<Self>, narrow: bool| {
            if let Some(this) = weak.upgrade() {
                this.narrow.set(narrow);
                this.show_switcher();
            }
        };
        let weak = Rc::downgrade(self);
        breakpoint.connect_apply(move |_| set(weak.clone(), true));
        let weak = Rc::downgrade(self);
        breakpoint.connect_unapply(move |_| set(weak.clone(), false));
        self.window.add_breakpoint(breakpoint);
    }

    fn watch_window(self: &Rc<Self>) {
        self.window.connect_close_request(|window| {
            let (width, height) = window.default_size();
            settings::save(settings::Size { width, height, maximized: window.is_maximized() });
            glib::Propagation::Proceed
        });
        // Texts like "today" go stale while nobody looks.
        let weak = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |window| {
            if let Some(this) = weak.upgrade().filter(|_| window.is_active()) {
                this.render();
            }
        });
        let weak = Rc::downgrade(self);
        self.window.connect_unrealize(move |_| {
            let Some(this) = weak.upgrade() else { return };
            this.pairing.take();
            if let Some(timer) = this.timer.take() {
                timer.remove();
            }
            this.open.take();
        });
    }

    fn accept_drops(self: &Rc<Self>) {
        let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let weak = Rc::downgrade(self);
        target.connect_enter(move |_, _, _| {
            let starts = weak.upgrade().is_some_and(|this| this.drop_starts());
            if starts { gdk::DragAction::COPY } else { gdk::DragAction::empty() }
        });
        // Asked on every movement, and its answer counts, not the one of `enter`.
        let weak = Rc::downgrade(self);
        target.connect_motion(move |_, _, _| match weak.upgrade() {
            Some(this) if this.drop_hint.is_visible() => gdk::DragAction::COPY,
            _ => gdk::DragAction::empty(),
        });
        let weak = Rc::downgrade(self);
        target.connect_leave(move |_| _ = weak.upgrade().inspect(|this| this.drop_hint.set_visible(false)));
        let weak = Rc::downgrade(self);
        target.connect_drop(move |_, value, _, _| {
            let Some(this) = weak.upgrade() else { return false };
            this.drop_hint.set_visible(false);
            let Ok(files) = value.get::<gdk::FileList>() else { return false };
            sending::send_files(&this.context, &this.notifier, this.window.upcast_ref(), &files.files());
            true
        });
        self.window.add_controller(target);
    }

    /// Shows where dropped files go. `false` when they cannot go anywhere.
    fn drop_starts(&self) -> bool {
        let Some(state) = self.context.state() else { return false };
        let text = match view::target(&state, &self.context.clock()) {
            Target::NoPhone | Target::Off(_) => return false,
            Target::One(phone) => strings::send_to(&phone.name),
            Target::Ask(_) => strings::SEND_FILES.into(),
        };
        self.drop_label.set_text(&text);
        self.drop_hint.set_visible(true);
        true
    }
}

fn main_menu() -> gtk::MenuButton {
    let menu = gio::Menu::new();
    let work = gio::Menu::new();
    work.append(Some(strings::ADD_PHONE), Some("win.add-phone"));
    work.append(Some(strings::SEND_FILES_MENU), Some("win.send-files"));
    let help = gio::Menu::new();
    help.append(Some(strings::SHORTCUTS), Some("win.shortcuts"));
    help.append(Some(strings::ABOUT), Some("win.about"));
    menu.append_section(None, &work);
    menu.append_section(None, &help);
    gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .primary(true)
        .tooltip_text(strings::MAIN_MENU)
        .build()
}

fn shortcuts() -> adw::ShortcutsDialog {
    let dialog = adw::ShortcutsDialog::new();
    let section = adw::ShortcutsSection::new(None);
    for (title, keys) in [
        (strings::SEND_FILES, "<Control>o"),
        (strings::ADD_PHONE, "<Control>n"),
        (strings::HOME, "<Control>1"),
        (strings::NOTIFICATIONS, "<Control>2"),
        (strings::CLOSE_WINDOW, "<Control>w"),
        (strings::SHORTCUTS, "<Control>question"),
    ] {
        section.add(adw::ShortcutsItem::new(title, keys));
    }
    dialog.add(section);
    dialog
}

fn about() -> adw::AboutDialog {
    adw::AboutDialog::builder()
        .application_name(strings::APP_NAME)
        .application_icon(lk_proto::APP_ID)
        .version(lk_proto::APP_VERSION)
        .license_type(gtk::License::MitX11)
        .build()
}
