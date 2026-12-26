//! The terminal a viewer runs in.

use super::checked;
use crate::Size;
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;

/// The size of the window as it is, not limited to what Linkable shares.
pub(crate) fn window_size(fd: RawFd) -> io::Result<Size> {
    let mut size = MaybeUninit::<libc::winsize>::zeroed();
    // SAFETY: TIOCGWINSZ fills in the structure, and zeroes are valid too.
    let size = unsafe {
        checked(libc::ioctl(fd, libc::TIOCGWINSZ, size.as_mut_ptr()))?;
        size.assume_init()
    };
    // Serial lines and some containers do not know their size.
    let or = |value, other| if value == 0 { other } else { value };
    Ok(Size { cols: or(size.ws_col, 80), rows: or(size.ws_row, 24) })
}

/// Opens the terminal behind a standard stream once more. Making the original non-blocking would also
/// change it for the shell that started us.
pub(crate) fn reopen(fd: RawFd, options: &mut OpenOptions) -> io::Result<File> {
    options.custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK).open(format!("/proc/self/fd/{fd}"))
}

pub(super) fn settings(fd: RawFd) -> io::Result<libc::termios> {
    let mut settings = MaybeUninit::<libc::termios>::uninit();
    // SAFETY: on success tcgetattr has filled in the structure.
    unsafe {
        checked(libc::tcgetattr(fd, settings.as_mut_ptr()))?;
        Ok(settings.assume_init())
    }
}

pub(super) fn apply(fd: RawFd, settings: &libc::termios) -> io::Result<()> {
    // SAFETY: only reads the structure.
    checked(unsafe { libc::tcsetattr(fd, libc::TCSANOW, settings) }).map(drop)
}

/// What the user set with `stty`: special characters, echo and so on. The shared terminal gets the same.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Settings {
    input: libc::tcflag_t,
    output: libc::tcflag_t,
    control: libc::tcflag_t,
    local: libc::tcflag_t,
    characters: [u8; libc::NCCS],
}

impl Settings {
    pub(super) fn apply(&self, fd: RawFd) -> io::Result<()> {
        let mut settings = settings(fd)?;
        settings.c_iflag = self.input;
        settings.c_oflag = self.output;
        settings.c_cflag = self.control;
        settings.c_lflag = self.local;
        settings.c_cc = self.characters;
        apply(fd, &settings)
    }
}

/// Keeps the terminal in raw mode, and gives it back as it was, also after a panic.
pub(crate) struct RawTty {
    file: File,
    original: libc::termios,
    raw: libc::termios,
}

impl RawTty {
    /// `emergency` is written after a panic, when nothing is known about the screen.
    pub(crate) fn enter(file: &File, output: &File, emergency: &'static [u8]) -> io::Result<Self> {
        let (file, output) = (file.try_clone()?, output.try_clone()?);
        let original = settings(file.as_raw_fd())?;
        let mut raw = original;
        // SAFETY: only changes the structure.
        unsafe { libc::cfmakeraw(&mut raw) };

        // A destructor is not enough: release builds may abort on a panic.
        let (previous, fd) = (std::panic::take_hook(), file.try_clone()?);
        std::panic::set_hook(Box::new(move |info| {
            use std::io::Write;
            let _ = apply(fd.as_raw_fd(), &original);
            let _ = (&output).write(emergency);
            previous(info);
        }));

        let tty = Self { file, original, raw };
        tty.resume()?;
        Ok(tty)
    }

    /// Back to raw mode after the shell stopped and continued this process.
    pub(crate) fn resume(&self) -> io::Result<()> {
        apply(self.file.as_raw_fd(), &self.raw)
    }

    pub(crate) fn original(&self) -> Settings {
        Settings {
            input: self.original.c_iflag,
            output: self.original.c_oflag,
            control: self.original.c_cflag,
            local: self.original.c_lflag,
            characters: self.original.c_cc,
        }
    }
}

impl Drop for RawTty {
    fn drop(&mut self) {
        let _ = apply(self.file.as_raw_fd(), &self.original);
        if !std::thread::panicking() {
            drop(std::panic::take_hook());
        }
    }
}
