//! The command line. It is read twice: once to refuse mistakes early, once in the running instance.

use std::ffi::OsString;

pub const USAGE: &str = "\
Usage: linkable-app [OPTION]

  --recent           Open the window on recent notifications
  --reply KEY        Open a small window to answer a notification
  --send FILE…       Send files to a phone
  --version          Show the version
  --help             Show this help";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Home,
    Recent,
    Reply(String),
    Send(Vec<OsString>),
    Help,
    Version,
    #[cfg(feature = "demo")]
    Demo {
        name: String,
        picture: Option<OsString>,
        dark: bool,
    },
}

/// `args` without the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Action, String> {
    let mut args = args.into_iter();
    let Some(first) = args.next() else { return Ok(Action::Home) };
    let rest: Vec<OsString> = args.collect();
    let action = match first.to_str() {
        Some("--reply") => {
            let [key] = rest.as_slice() else { return Err("--reply needs exactly one key.".into()) };
            let key = key.to_str().filter(|key| !key.is_empty()).ok_or("--reply needs a valid key.")?;
            return Ok(Action::Reply(key.into()));
        }
        Some("--send") => {
            let paths: Vec<OsString> = match rest.split_first() {
                Some((dashes, paths)) if dashes == "--" => paths.to_vec(),
                _ => rest,
            };
            return if paths.is_empty() {
                Err("--send needs at least one file.".into())
            } else {
                Ok(Action::Send(paths))
            };
        }
        #[cfg(feature = "demo")]
        Some("--demo") => return demo(&rest),
        Some("--recent") => Action::Recent,
        Some("--help" | "-h") => Action::Help,
        Some("--version" | "-V") => Action::Version,
        _ => return Err(format!("Unknown option {}.", first.to_string_lossy())),
    };
    if rest.is_empty() { Ok(action) } else { Err("Too many arguments.".into()) }
}

/// `--demo NAME [--dark] [PICTURE]`
#[cfg(feature = "demo")]
fn demo(rest: &[OsString]) -> Result<Action, String> {
    let dark = rest.iter().any(|arg| arg == "--dark");
    let mut rest = rest.iter().filter(|arg| *arg != "--dark");
    let name = rest.next().and_then(|name| name.to_str()).ok_or("--demo needs the name of a state.")?;
    Ok(Action::Demo { name: name.into(), picture: rest.next().cloned(), dark })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Action, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn actions() {
        assert_eq!(read(&[]), Ok(Action::Home));
        assert_eq!(read(&["--recent"]), Ok(Action::Recent));
        assert_eq!(read(&["--reply", "0|com.whatsapp|1|--x|10"]), Ok(Action::Reply("0|com.whatsapp|1|--x|10".into())));
        assert_eq!(read(&["--reply", "--recent"]), Ok(Action::Reply("--recent".into())));
        assert_eq!(read(&["--send", "a b", "-c"]), Ok(Action::Send(vec!["a b".into(), "-c".into()])));
        assert_eq!(read(&["--send", "--", "--help"]), Ok(Action::Send(vec!["--help".into()])));
        assert_eq!(read(&["--version"]), Ok(Action::Version));
    }

    #[test]
    fn mistakes() {
        for args in [&["--reply"][..], &["--reply", ""], &["--reply", "a", "b"], &["--send"], &["--send", "--"]] {
            assert!(read(args).is_err(), "{args:?}");
        }
        for args in [&["file.txt"][..], &["--recent", "x"], &["--sned", "x"]] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }
}
