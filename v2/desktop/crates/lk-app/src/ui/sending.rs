//! Sending files: which files, to which phone.

use super::context::Context;
use super::window::Notifier;
use crate::strings;
use crate::text;
use crate::view::{self, PhoneItem, Target};
use adw::prelude::*;
use gtk::{gio, glib};
use lk_proto::ipc::Command;
use std::path::PathBuf;
use std::rc::Rc;

/// What was chosen, sorted out away from the main thread: a network drive can be slow.
struct Chosen {
    files: Vec<String>,
    problem: Option<String>,
}

fn check(paths: Vec<PathBuf>) -> Chosen {
    let mut chosen = Chosen { files: Vec::new(), problem: None };
    for path in paths {
        let name = text::name_or(&path.file_name().unwrap_or(path.as_os_str()).to_string_lossy(), "file");
        let usable = std::fs::metadata(&path);
        match (usable, path.into_os_string().into_string()) {
            (Ok(kind), _) if kind.is_dir() => chosen.problem = Some(strings::folders_not_sent(&name)),
            (Ok(kind), Ok(path)) if kind.is_file() => chosen.files.push(path),
            _ => chosen.problem = Some(strings::could_not_open(&name)),
        }
    }
    chosen
}

pub fn send(context: &Rc<Context>, notifier: &Notifier, parent: &gtk::Widget, paths: Vec<PathBuf>) {
    let (context, notifier, parent) = (context.clone(), notifier.clone(), parent.clone());
    glib::spawn_future_local(async move {
        let Ok(Chosen { files, problem }) = gio::spawn_blocking(move || check(paths)).await else { return };
        if let Some(problem) = problem {
            notifier.say(&problem);
        }
        if files.is_empty() {
            return;
        }
        // It can stop while a file dialog is open.
        let Some(state) = context.state() else { return notifier.say(strings::NOT_RUNNING) };
        match view::target(&state, &context.clock()) {
            Target::NoPhone => notifier.say(strings::PAIR_FIRST),
            Target::Off(phone) => notifier.say(&strings::files_off(&phone)),
            Target::One(phone) => submit(&context, &notifier, phone.id, files),
            Target::Ask(phones) => choose(&parent, phones, move |phone| submit(&context, &notifier, phone, files)),
        }
    });
}

fn submit(context: &Rc<Context>, notifier: &Notifier, phone: String, paths: Vec<String>) {
    let notifier = notifier.clone();
    context.run(Command::SendFiles { phone: Some(phone), paths }, move |answer| {
        notifier.on_failure(strings::COULD_NOT_SEND, &answer);
    });
}

/// Asks which phone; choosing one sends at once.
pub fn choose(parent: &gtk::Widget, phones: Vec<PhoneItem>, then: impl FnOnce(String) + 'static) {
    let dialog = adw::AlertDialog::new(Some(strings::WHICH_PHONE), None);
    dialog.add_response("cancel", strings::CANCEL);
    dialog.set_close_response("cancel");
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    for phone in &phones {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&phone.name)
            .subtitle(&phone.status)
            .title_lines(2)
            .activatable(true)
            .build();
        list.append(&row);
    }
    let then = std::cell::RefCell::new(Some(then));
    let weak = dialog.downgrade();
    list.connect_row_activated(move |_, row| {
        let phone = usize::try_from(row.index()).ok().and_then(|index| phones.get(index));
        if let (Some(phone), Some(then), Some(dialog)) = (phone, then.take(), weak.upgrade()) {
            dialog.close();
            then(phone.id.clone());
        }
    });
    dialog.set_extra_child(Some(&list));
    dialog.set_focus(list.row_at_index(0).as_ref());
    dialog.present(Some(parent));
}

/// The dialog of the "Send files" button.
pub fn pick(context: &Rc<Context>, notifier: &Notifier, window: &adw::ApplicationWindow) {
    if context.is_demo() {
        return;
    }
    let dialog = gtk::FileDialog::builder().title(strings::SEND_FILES).accept_label(strings::SEND).modal(true).build();
    let (context, notifier, window) = (context.clone(), notifier.clone(), window.clone());
    glib::spawn_future_local(async move {
        let Ok(files) = dialog.open_multiple_future(Some(&window)).await else { return };
        let files: Vec<gio::File> = files.iter::<gio::File>().flatten().collect();
        send_files(&context, &notifier, window.upcast_ref(), &files);
    });
}

/// Files from a dialog or a drop. Some may be somewhere on the network, without a path here.
pub fn send_files(context: &Rc<Context>, notifier: &Notifier, parent: &gtk::Widget, files: &[gio::File]) {
    let paths: Vec<PathBuf> = files.iter().filter_map(FileExt::path).collect();
    if paths.len() < files.len() {
        notifier.say(strings::ONLY_LOCAL_FILES);
    }
    if !paths.is_empty() {
        send(context, notifier, parent, paths);
    }
}
