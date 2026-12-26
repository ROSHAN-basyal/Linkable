//! `linkable setup`: the daemon starts with the session, and the app is in the menu.
//!
//! Everything is for the current user only and needs no root.

use std::env;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{print_line, strings};

const UNIT: &str = "linkable.service";
const DESKTOP_ENTRY: &str = "applications/dev.linkable.Linkable.desktop";
const ICON: &str = "icons/hicolor/scalable/apps/dev.linkable.Linkable.svg";
const SYMBOLIC_ICON: &str = "icons/hicolor/symbolic/apps/dev.linkable.Linkable-symbolic.svg";

/// The files to install, as they are in desktop/data.
struct Contents<'a> {
    unit: &'a str,
    desktop_entry: &'a str,
    icon: &'a str,
    symbolic_icon: &'a str,
}

const CONTENTS: Contents<'static> = Contents {
    unit: include_str!("../../../data/linkable.service"),
    desktop_entry: include_str!("../../../data/dev.linkable.Linkable.desktop"),
    icon: include_str!("../../../data/icons/hicolor/scalable/apps/dev.linkable.Linkable.svg"),
    symbolic_icon: include_str!("../../../data/icons/hicolor/symbolic/apps/dev.linkable.Linkable-symbolic.svg"),
};

struct Setup {
    config: PathBuf,
    data: PathBuf,
    /// The `linkable` that is running. The app is next to it.
    executable: PathBuf,
    systemctl: PathBuf,
}

pub(crate) fn install() -> io::Result<i32> {
    Setup::for_user()?.install(&CONTENTS)?;
    print_line(strings::SETUP_DONE)
}

pub(crate) fn remove() -> io::Result<i32> {
    Setup::for_user()?.remove()?;
    print_line(strings::SETUP_REMOVED)
}

fn base_directory(variable: &str, fallback: &str) -> io::Result<PathBuf> {
    let absolute = |name: &str| env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    absolute(variable)
        .or_else(|| absolute("HOME").map(|home| home.join(fallback)))
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

impl Setup {
    fn for_user() -> io::Result<Self> {
        Ok(Self {
            config: base_directory("XDG_CONFIG_HOME", ".config")?,
            data: base_directory("XDG_DATA_HOME", ".local/share")?,
            executable: env::current_exe()?,
            systemctl: "systemctl".into(),
        })
    }

    fn unit(&self) -> PathBuf {
        self.config.join("systemd/user").join(UNIT)
    }

    fn install(&self, contents: &Contents) -> io::Result<()> {
        // First everything that can be wrong, then the changes.
        let program = quote(&self.executable)?;
        let unit = set_line(contents.unit, "ExecStart=", &format!("{program} daemon"))?;
        let app = self.executable.with_file_name("linkable-app");
        let desktop_entry = if app.exists() {
            set_line(contents.desktop_entry, "Exec=", &quote(&app)?)?
        } else {
            contents.desktop_entry.to_owned()
        };

        write(&self.unit(), &unit)?;
        write(&self.data.join(DESKTOP_ENTRY), &desktop_entry)?;
        write(&self.data.join(ICON), contents.icon)?;
        write(&self.data.join(SYMBOLIC_ICON), contents.symbolic_icon)?;
        self.refresh_menu();
        self.systemctl(&["daemon-reload"])?;
        self.systemctl(&["enable", UNIT])?;
        // Also when it is running already: this may be a new version.
        self.systemctl(&["restart", UNIT])
    }

    /// Removes what `install` has put there. Keys, paired phones and received files stay.
    fn remove(&self) -> io::Result<()> {
        if self.unit().exists() {
            self.systemctl(&["disable", "--now", UNIT])?;
            delete(&self.unit())?;
            self.systemctl(&["daemon-reload"])?;
        }
        for file in [DESKTOP_ENTRY, ICON, SYMBOLIC_ICON] {
            delete(&self.data.join(file))?;
        }
        self.refresh_menu();
        Ok(())
    }

    fn systemctl(&self, arguments: &[&str]) -> io::Result<()> {
        let output = Command::new(&self.systemctl).arg("--user").args(arguments).stdin(Stdio::null()).output()?;
        if output.status.success() {
            return Ok(());
        }
        let detail = String::from_utf8_lossy(&output.stderr);
        Err(io::Error::other(strings::systemctl_failed(&arguments.join(" "), &detail)))
    }

    /// Desktops notice new icons and menu entries when these directories change.
    fn refresh_menu(&self) {
        for directory in ["applications", "icons/hicolor"] {
            if let Ok(directory) = fs::File::open(self.data.join(directory)) {
                let _ = directory.set_modified(std::time::SystemTime::now());
            }
        }
    }
}

/// A path as systemd units and desktop entries understand it.
fn quote(path: &Path) -> io::Result<String> {
    let path = path.to_str().ok_or_else(|| io::Error::other(strings::INVALID_FILE_NAME))?;
    let plain = |character: char| character.is_alphanumeric() || matches!(character, '/' | '.' | '-' | '_' | '+' | ' ');
    if !path.chars().all(plain) {
        // Both formats give other characters a meaning, and not the same one.
        return Err(io::Error::other(strings::setup_failed(Path::new(path), "unusual characters in the path")));
    }
    Ok(if path.contains(' ') { format!("\"{path}\"") } else { path.to_owned() })
}

fn set_line(text: &str, key: &str, value: &str) -> io::Result<String> {
    if text.lines().filter(|line| line.starts_with(key)).count() != 1 {
        return Err(io::Error::other(strings::SETUP_UNIT));
    }
    let lines =
        text.lines().map(|line| if line.starts_with(key) { format!("{key}{value}\n") } else { format!("{line}\n") });
    Ok(lines.collect())
}

/// Replaces the file in one step, so that nobody reads half of it.
fn write(path: &Path, contents: &str) -> io::Result<()> {
    let replace = || {
        fs::create_dir_all(path.parent().unwrap_or(path))?;
        let new = path.with_extension("linkable-new");
        fs::write(&new, contents)?;
        fs::rename(&new, path).inspect_err(|_| {
            let _ = fs::remove_file(&new);
        })
    };
    replace().map_err(|error| io::Error::new(error.kind(), strings::setup_failed(path, error)))
}

fn delete(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(io::Error::new(error.kind(), strings::setup_failed(path, error)))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const CONTENTS: Contents = Contents {
        unit: "[Service]\nExecSearchPath=/usr/bin\nExecStart=linkable daemon\nRestart=on-failure\n",
        desktop_entry: "[Desktop Entry]\nName=Linkable\nExec=linkable-app\n",
        icon: "<svg/>",
        symbolic_icon: "<svg id=\"symbolic\"/>",
    };

    /// Directories that disappear after the test, and a systemctl that only writes down its arguments.
    fn setup(directory: &Path, systemctl: &str) -> Setup {
        let bin = directory.join("my programs");
        fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("systemctl");
        fs::write(&fake, format!("#!/bin/sh\necho \"$*\" >> '{}/log'\n{systemctl}\n", directory.display())).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        Setup {
            config: directory.join("config"),
            data: directory.join("data"),
            executable: bin.join("linkable"),
            systemctl: fake,
        }
    }

    fn files(directory: &Path) -> Vec<PathBuf> {
        let entries = fs::read_dir(directory).map(|entries| entries.flatten().map(|entry| entry.path()).collect());
        let entries: Vec<PathBuf> = entries.unwrap_or_default();
        entries.into_iter().flat_map(|path| if path.is_dir() { files(&path) } else { vec![path] }).collect()
    }

    #[test]
    fn installs_and_removes_everything() {
        let temporary = tempfile::tempdir().unwrap();
        let directory = temporary.path();
        let setup = setup(directory, "");
        fs::write(directory.join("my programs/linkable-app"), "").unwrap();
        setup.install(&CONTENTS).unwrap();
        // Twice is fine: an update does it again.
        setup.install(&CONTENTS).unwrap();

        let programs = directory.join("my programs").display().to_string();
        let unit = fs::read_to_string(directory.join("config/systemd/user/linkable.service")).unwrap();
        assert_eq!(
            unit,
            format!(
                "[Service]\nExecSearchPath=/usr/bin\nExecStart=\"{programs}/linkable\" daemon\nRestart=on-failure\n"
            )
        );
        let entry = fs::read_to_string(directory.join("data").join(DESKTOP_ENTRY)).unwrap();
        assert_eq!(entry, format!("[Desktop Entry]\nName=Linkable\nExec=\"{programs}/linkable-app\"\n"));
        assert_eq!(fs::read_to_string(directory.join("data").join(ICON)).unwrap(), CONTENTS.icon);
        assert_eq!(fs::read_to_string(directory.join("data").join(SYMBOLIC_ICON)).unwrap(), CONTENTS.symbolic_icon);
        let calls = fs::read_to_string(directory.join("log")).unwrap();
        let once = "--user daemon-reload\n--user enable linkable.service\n--user restart linkable.service\n";
        assert_eq!(calls, once.repeat(2));

        fs::remove_file(directory.join("log")).unwrap();
        fs::write(directory.join("data/applications/other.desktop"), "").unwrap();
        setup.remove().unwrap();
        assert_eq!(files(&directory.join("config")), Vec::<PathBuf>::new());
        assert_eq!(files(&directory.join("data")), [directory.join("data/applications/other.desktop")]);
        let calls = fs::read_to_string(directory.join("log")).unwrap();
        assert_eq!(calls, "--user disable --now linkable.service\n--user daemon-reload\n");
        // Nothing is left to do, and that is no error.
        setup.remove().unwrap();
    }

    #[test]
    fn says_what_went_wrong() {
        let temporary = tempfile::tempdir().unwrap();
        let mut setup = setup(temporary.path(), "echo 'No medium found' >&2; exit 1");
        let error = setup.install(&CONTENTS).unwrap_err().to_string();
        assert_eq!(error, "`systemctl --user daemon-reload` failed: No medium found");

        setup.config = temporary.path().join("log");
        assert!(setup.install(&CONTENTS).unwrap_err().to_string().starts_with("Could not change "));

        setup.executable = "/tmp/50%/linkable".into();
        assert!(setup.install(&CONTENTS).is_err());
        assert!(set_line("ExecStart=a\nExecStart=b\n", "ExecStart=", "c").is_err());
    }
}
