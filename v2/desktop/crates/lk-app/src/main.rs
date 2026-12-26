//! `linkable-app`: the window of Linkable. It only shows what the daemon reports and passes on what the user wants;
//! closing it stops nothing.

mod args;
mod client;
#[cfg(feature = "demo")]
mod demo;
#[cfg(any(test, feature = "demo"))]
mod fixtures;
mod format;
mod icons;
mod pairing;
mod rates;
mod reply;
mod screen;
mod service;
mod settings;
mod strings;
mod terminal;
mod text;
mod ui;
mod view;

use args::Action;
use gtk::glib::ExitCode;
use std::ffi::OsString;

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().collect();
    match args::parse(arguments.iter().skip(1).cloned()) {
        Ok(Action::Help) => println!("{}", args::USAGE),
        Ok(Action::Version) => println!("linkable-app {}", lk_proto::APP_VERSION),
        Ok(Action::Reply(_) | Action::Home | Action::Recent | Action::Send(_)) => return ui::app::run(&arguments),
        #[cfg(feature = "demo")]
        Ok(Action::Demo { name, picture, dark }) => return demo::run(&name, picture, dark),
        Err(mistake) => {
            eprintln!("linkable-app: {mistake}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
