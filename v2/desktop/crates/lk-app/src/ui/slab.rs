//! The dark terminal surface, for the two things a person copies with their eyes.

use gtk::glib;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const BLINK: Duration = Duration::from_millis(600);
/// Like the text cursor of GTK, it stops after a while so that an idle window costs nothing.
const BLINKS: u32 = 16;

/// `$ linkable▮`
pub fn command(text: &str) -> gtk::Box {
    let slab = gtk::Box::builder().spacing(0).css_classes(["slab"]).build();
    let prompt = gtk::Label::builder().label("$ ").css_classes(["dim"]).build();
    prompt.set_accessible_role(gtk::AccessibleRole::Presentation);
    let command = gtk::Label::new(Some(text));
    let cursor = gtk::Box::builder().css_classes(["cursor"]).valign(gtk::Align::Center).build();
    cursor.set_accessible_role(gtk::AccessibleRole::Presentation);
    blink(&cursor);
    slab.append(&prompt);
    slab.append(&command);
    slab.append(&cursor);
    slab
}

fn blink(cursor: &gtk::Box) {
    let running = Rc::new(Cell::new(false));
    cursor.connect_map(move |cursor| {
        let settings = cursor.settings();
        if running.get() || !settings.is_gtk_cursor_blink() || !settings.is_gtk_enable_animations() {
            return;
        }
        running.set(true);
        let (weak, running, mut left) = (cursor.downgrade(), running.clone(), BLINKS);
        glib::timeout_add_local(BLINK, move || {
            left -= 1;
            match weak.upgrade() {
                Some(cursor) if left > 0 && cursor.is_mapped() => {
                    cursor.set_opacity(if left.is_multiple_of(2) { 1.0 } else { 0.0 });
                    glib::ControlFlow::Continue
                }
                cursor => {
                    cursor.inspect(|cursor| cursor.set_opacity(1.0));
                    running.set(false);
                    glib::ControlFlow::Break
                }
            }
        });
    });
}

/// The six pairing digits. The box can have the focus (a label cannot), so that a screen reader reads them.
pub struct Code {
    pub slab: gtk::Box,
    digits: gtk::Label,
}

impl Code {
    pub fn new() -> Self {
        let digits = gtk::Label::builder().hexpand(true).build();
        let slab = gtk::Box::builder().css_classes(["slab", "code"]).focusable(true).build();
        slab.set_accessible_role(gtk::AccessibleRole::Group);
        slab.append(&digits);
        Self { slab, digits }
    }

    /// `spoken` has the digits one by one.
    pub fn show(&self, digits: &str, spoken: &str) {
        self.digits.set_text(digits);
        self.slab.update_property(&[gtk::accessible::Property::Label(spoken)]);
    }
}
