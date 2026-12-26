//! Lists that are changed in place. A row lives as long as its item, so keyboard focus, open menus and the
//! scroll position survive every update from the daemon.

use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub trait Row {
    type Item: Clone + PartialEq;
    fn widget(&self) -> &gtk::ListBoxRow;
    fn update(&self, item: &Self::Item);
}

struct Entry<R: Row> {
    key: String,
    item: R::Item,
    row: R,
}

type Create<R> = Box<dyn Fn(&<R as Row>::Item) -> R>;

pub struct KeyedList<R: Row> {
    pub list: gtk::ListBox,
    scroller: gtk::ScrolledWindow,
    create: Create<R>,
    entries: RefCell<Vec<Entry<R>>>,
    order: Rc<RefCell<HashMap<gtk::ListBoxRow, usize>>>,
}

impl<R: Row> KeyedList<R> {
    /// `scroller` holds the page this list is a part of. `create` makes a row; `update` fills it afterwards.
    pub fn new(scroller: &gtk::ScrolledWindow, name: &str, create: impl Fn(&R::Item) -> R + 'static) -> Self {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.update_property(&[gtk::accessible::Property::Label(name)]);
        let order: Rc<RefCell<HashMap<gtk::ListBoxRow, usize>>> = Rc::default();
        let positions = order.clone();
        list.set_sort_func(move |a, b| {
            let positions = positions.borrow();
            positions.get(a).cmp(&positions.get(b)).into()
        });
        Self { list, scroller: scroller.clone(), create: Box::new(create), entries: RefCell::default(), order }
    }

    /// Runs `f` on the row of one item.
    #[cfg(all(test, feature = "demo"))]
    pub fn with<T>(&self, key: &str, f: impl FnOnce(&R) -> T) -> Option<T> {
        self.entries.borrow().iter().find(|entry| entry.key == key).map(|entry| f(&entry.row))
    }

    #[cfg(feature = "demo")]
    pub fn first<T>(&self, f: impl FnOnce(&R) -> T) -> Option<T> {
        self.entries.borrow().first().map(|entry| f(&entry.row))
    }

    /// Makes the list show exactly `items`, in this order. Of items with the same key only the first counts.
    pub fn sync(&self, mut items: Vec<(String, R::Item)>) {
        let mut seen = HashSet::new();
        items.retain(|(key, _)| seen.insert(key.clone()));
        let mut shift = self.remove_missing(&items.iter().map(|(key, _)| key.as_str()).collect());
        let mut old: HashMap<String, Entry<R>> =
            self.entries.take().into_iter().map(|entry| (entry.key.clone(), entry)).collect();
        let known: HashSet<String> = old.keys().cloned().collect();

        let mut entries: Vec<Entry<R>> = Vec::with_capacity(items.len());
        for (key, item) in items {
            entries.push(match old.remove(&key) {
                Some(entry) if entry.item == item => entry,
                Some(entry) => {
                    entry.row.update(&item);
                    Entry { item, ..entry }
                }
                None => {
                    let row = (self.create)(&item);
                    row.update(&item);
                    Entry { key, item, row }
                }
            });
        }

        *self.order.borrow_mut() =
            entries.iter().enumerate().map(|(index, entry)| (entry.row.widget().clone(), index)).collect();
        // Only when rows really moved: sorting costs time.
        if known.len() > 1 {
            self.list.invalidate_sort();
        }
        // From the end, so that the next row is always in the list and tells where a new one goes.
        let mut below = self.edge();
        for entry in entries.iter().rev() {
            let widget = entry.row.widget();
            if known.contains(&entry.key) {
                below = self.top_of(widget);
                continue;
            }
            self.list.append(widget);
            if self.is_above(below) {
                shift += self.room_of(widget);
            }
        }
        self.entries.replace(entries);
        self.scroll_by(shift);
    }

    /// Returns by how much the page above the visible part became shorter (as a negative number).
    fn remove_missing(&self, wanted: &HashSet<&str>) -> f64 {
        let mut shift = 0.0;
        let gone: Vec<Entry<R>> =
            self.entries.borrow_mut().extract_if(.., |e| !wanted.contains(e.key.as_str())).collect();
        for entry in gone {
            let widget = entry.row.widget();
            if self.is_above(self.top_of(widget)) {
                shift -= self.room_of(widget);
            }
            let index = widget.index();
            let had_focus = contains_focus(widget);
            self.list.remove(widget);
            if had_focus {
                // Someone who works with the keyboard goes on with the next row.
                let next = self.list.row_at_index(index).or_else(|| self.list.row_at_index(index - 1));
                let _ = next.is_some_and(|row| row.grab_focus());
            }
        }
        shift
    }

    /// What a row takes in the list, its borders included. A list box gives every row its smallest height.
    fn room_of(&self, widget: &gtk::ListBoxRow) -> f64 {
        f64::from(widget.measure(gtk::Orientation::Vertical, self.list.width()).0)
    }

    /// Where the widget starts, measured from the top of the visible part.
    fn top_of(&self, widget: &gtk::ListBoxRow) -> Option<f64> {
        widget.compute_bounds(&self.scroller).map(|bounds| f64::from(bounds.y()))
    }

    /// The end of the list, for rows that are added after the last one.
    fn edge(&self) -> Option<f64> {
        self.list.compute_bounds(&self.scroller).map(|bounds| f64::from(bounds.y() + bounds.height()))
    }

    fn is_above(&self, y: Option<f64>) -> bool {
        // At the very top new rows should be seen, so nothing counts as "above" there.
        self.scroller.vadjustment().value() > 0.0 && y.is_some_and(|y| y < 0.0)
    }

    fn scroll_by(&self, shift: f64) {
        if shift == 0.0 {
            return;
        }
        // The page gets its new height only with the next frame; until then the limit is moved as well.
        let adjustment = self.scroller.vadjustment();
        adjustment.set_upper((adjustment.upper() + shift).max(adjustment.page_size()));
        adjustment.set_value(adjustment.value() + shift);
    }
}

pub fn contains_focus(widget: &impl IsA<gtk::Widget>) -> bool {
    let focus = widget.root().and_then(|root| root.focus());
    focus.is_some_and(|focus| &focus == widget.upcast_ref::<gtk::Widget>() || focus.is_ancestor(widget))
}

/// Hides or shows a button. The focus moves to its row instead of getting lost.
pub fn show_button(button: &impl IsA<gtk::Widget>, row: &gtk::ListBoxRow, visible: bool) {
    let had_focus = !visible && button.is_visible() && contains_focus(button);
    button.set_visible(visible);
    if had_focus {
        row.grab_focus();
    }
}

/// The parts of an Adwaita row for contents that `AdwActionRow` has no place for.
pub struct RowParts {
    pub row: gtk::ListBoxRow,
    pub header: gtk::Box,
    pub text: gtk::Box,
    pub title: gtk::Label,
    pub subtitle: gtk::Label,
}

pub fn row_parts() -> RowParts {
    let title = gtk::Label::builder().xalign(0.0).css_classes(["title"]).build();
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let subtitle = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["subtitle"]).build();
    subtitle.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .css_classes(["title"])
        .build();
    let header = gtk::Box::builder().spacing(12).css_classes(["header"]).build();
    header.append(&text);
    let row = gtk::ListBoxRow::builder().child(&header).activatable(false).build();
    RowParts { row, header, text, title, subtitle }
}

/// A button in a row. `spoken` names the row too, because a screen reader reads it alone.
pub fn row_button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).valign(gtk::Align::Center).build()
}

pub fn row_menu(label: &str, action: &str) -> gtk::MenuButton {
    let menu = gtk::gio::Menu::new();
    menu.append(Some(label), Some(&format!("row.{action}")));
    gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .menu_model(&menu)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build()
}

/// The action behind `row_menu`.
pub fn add_row_action(row: &impl IsA<gtk::Widget>, action: &str, run: impl Fn() + 'static) {
    let group = gtk::gio::SimpleActionGroup::new();
    let action = gtk::gio::SimpleAction::new(action, None);
    action.connect_activate(move |_, _: Option<&glib::Variant>| run());
    group.add_action(&action);
    row.insert_action_group("row", Some(&group));
}

pub fn set_spoken(widget: &impl IsA<gtk::Accessible>, name: &str) {
    widget.update_property(&[gtk::accessible::Property::Label(name)]);
}
