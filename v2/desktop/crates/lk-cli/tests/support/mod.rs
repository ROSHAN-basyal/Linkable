//! The real program in a simulated window, with directories of its own.
#![allow(dead_code)]

use lk_proto::msg::{FromHost, TermInfo, ToHost, ViewerKind};
use lk_proto::{Frame, kind};
use lk_term::testing::{Phone, Terminal};
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const DEADLINE: Duration = Duration::from_secs(8);
pub const PROMPT: &str = "LkTest>";

pub struct Env(tempfile::TempDir);

impl Env {
    pub fn new() -> Self {
        let env = Self(tempfile::tempdir().unwrap());
        DirBuilder::new().mode(0o700).create(env.path("run")).unwrap();
        fs::create_dir(env.path("bin")).unwrap();
        env.program("systemctl", "printf '%s\\n' \"$*\" >> \"$HOME/systemctl.log\"");
        env
    }

    /// Puts a shell script into the PATH.
    pub fn program(&self, name: &str, script: &str) {
        let path = self.path("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    pub fn path(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.path().join(path)
    }

    pub fn external(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", self.0.path())
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.path("bin").display()))
            .env("SHELL", "/bin/sh")
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "C.UTF-8")
            .env("PS1", format!("{PROMPT} "))
            .current_dir(self.0.path());
        command
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = self.external(env!("CARGO_BIN_EXE_linkable"));
        command.args(args);
        command
    }

    pub fn output(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Shares a terminal in a new window, and waits for the first prompt.
    pub fn share(&self, cols: u16, rows: u16) -> Window {
        let mut window = Window::open(self.command(&[]), cols, rows);
        window.wait_for("the prompt", |terminal| terminal.text().iter().any(|line| line == PROMPT));
        window
    }

    pub fn only_id(&self) -> String {
        let output = self.output(&["list"]);
        assert!(output.status.success());
        let listing = String::from_utf8(output.stdout).unwrap();
        let id = listing.split_whitespace().next().unwrap().to_owned();
        assert!(lk_proto::paths::is_term_id(&id), "no terminal in the list");
        id
    }

    pub fn socket(&self, id: &str) -> PathBuf {
        self.path(format!("run/linkable/terms/{id}.sock"))
    }

    pub fn observe(&self, id: &str) -> Observer {
        Observer(attach(&self.socket(id), ViewerKind::Observer, 0, 0))
    }

    pub fn phone(&self, id: &str, cols: u16, rows: u16) -> Remote {
        let stream = attach(&self.socket(id), ViewerKind::Phone, cols, rows);
        Remote { stream, phone: Phone::default() }
    }

    pub fn daemon_listener(&self) -> UnixListener {
        DirBuilder::new().mode(0o700).recursive(true).create(self.path("run/linkable")).unwrap();
        let listener = UnixListener::bind(self.path("run/linkable/daemon.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        listener
    }
}

impl Drop for Env {
    /// Whatever a failed test leaves running.
    fn drop(&mut self) {
        for entry in fs::read_dir(self.path("run/linkable/terms")).into_iter().flatten().flatten() {
            if let Some(id) = entry.path().file_stem().and_then(|id| id.to_str()) {
                let _ = self.command(&["stop", id]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
        }
    }
}

fn attach(socket: &Path, viewer: ViewerKind, cols: u16, rows: u16) -> UnixStream {
    let mut stream = UnixStream::connect(socket).unwrap();
    stream.set_read_timeout(Some(DEADLINE)).unwrap();
    stream.set_write_timeout(Some(DEADLINE)).unwrap();
    Frame::json(&ToHost::Attach { viewer, cols, rows }).unwrap().write_to(&mut stream).unwrap();
    stream
}

pub struct Observer(pub UnixStream);

impl Observer {
    pub fn next(&mut self) -> FromHost {
        Frame::read_from(&mut self.0).unwrap().parse().unwrap()
    }

    pub fn wait_for(&mut self, matches: impl Fn(&TermInfo) -> bool) -> TermInfo {
        let deadline = Instant::now() + DEADLINE;
        let mut last = None;
        while Instant::now() < deadline {
            if let FromHost::Meta { info, .. } = self.next() {
                if matches(&info) {
                    return info;
                }
                last = Some(info);
            }
        }
        panic!("the terminal never looked like that, but like {last:?}");
    }
}

pub struct Remote {
    pub stream: UnixStream,
    pub phone: Phone,
}

impl Remote {
    pub fn tell(&mut self, message: &ToHost) {
        Frame::json(message).unwrap().write_to(&mut self.stream).unwrap();
    }

    pub fn input(&mut self, bytes: &[u8]) {
        Frame::new(kind::INPUT, bytes.to_vec()).write_to(&mut self.stream).unwrap();
    }

    pub fn wait_for(&mut self, what: &str, matches: impl Fn(&mut Phone) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !matches(&mut self.phone) {
            assert!(Instant::now() < deadline, "the phone never showed {what}, but {:#?}", self.phone.text());
            match Frame::read_from(&mut self.stream) {
                Ok(frame) => self.phone.receive(&frame),
                Err(error) => panic!("the phone was waiting for {what}: {error}, it shows {:#?}", self.phone.text()),
            }
        }
    }

    pub fn wait_for_line(&mut self, line: &str) {
        self.wait_for(line, |phone| phone.text().iter().any(|text| text == line));
    }
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 }
}

/// A terminal window with a program in it.
pub struct Window {
    master: Option<File>,
    pub child: Child,
    pub terminal: Terminal,
    /// Everything the program printed.
    pub raw: Vec<u8>,
}

impl Window {
    pub fn open(command: Command, cols: u16, rows: u16) -> Self {
        Self::open_in(Terminal::new(cols, rows), command, cols, rows)
    }

    pub fn open_in(terminal: Terminal, mut command: Command, cols: u16, rows: u16) -> Self {
        // Both ends are close-on-exec, so that no program of another test inherits them.
        let flags = libc::O_RDWR | libc::O_CLOEXEC | libc::O_NOCTTY;
        // SAFETY: plain system calls. The descriptors they return are owned from here on.
        let (master, slave) = unsafe {
            let raw = libc::posix_openpt(flags);
            assert!(raw >= 0, "{}", io::Error::last_os_error());
            assert_eq!((libc::grantpt(raw), libc::unlockpt(raw)), (0, 0));
            assert_eq!(libc::ioctl(raw, libc::TIOCSWINSZ, &winsize(cols, rows)), 0);
            let slave = libc::ioctl(raw, libc::TIOCGPTPEER, flags);
            assert!(slave >= 0, "{}", io::Error::last_os_error());
            (File::from_raw_fd(raw), File::from_raw_fd(slave))
        };
        command.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave);
        // SAFETY: only system calls that are allowed between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Self { master: Some(master), child: command.spawn().unwrap(), terminal, raw: Vec::new() }
    }

    pub fn input(&mut self, input: &[u8]) {
        self.master.as_mut().unwrap().write_all(input).unwrap();
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.terminal.resize(cols, rows);
        let master = self.master.as_ref().unwrap().as_raw_fd();
        // SAFETY: only reads the structure.
        assert_eq!(unsafe { libc::ioctl(master, libc::TIOCSWINSZ, &winsize(cols, rows)) }, 0);
    }

    pub fn settings(&self) -> (libc::tcflag_t, libc::tcflag_t, libc::tcflag_t, [u8; libc::NCCS]) {
        let mut settings = std::mem::MaybeUninit::<libc::termios>::zeroed();
        // SAFETY: tcgetattr fills in the structure.
        let settings = unsafe {
            assert_eq!(libc::tcgetattr(self.master.as_ref().unwrap().as_raw_fd(), settings.as_mut_ptr()), 0);
            settings.assume_init()
        };
        (settings.c_iflag, settings.c_oflag, settings.c_lflag, settings.c_cc)
    }

    /// Shows what the program prints for a while. Returns whether there was anything.
    pub fn show(&mut self, wait: Duration) -> bool {
        let Some(master) = &mut self.master else { return false };
        let mut poll = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one structure, as stated.
        let ready = unsafe { libc::poll(&mut poll, 1, wait.as_millis() as libc::c_int) };
        if ready <= 0 {
            return false;
        }
        let mut bytes = [0; 16 * 1024];
        // EIO: nothing has the terminal open any more.
        let Ok(count @ 1..) = master.read(&mut bytes) else {
            thread::sleep(Duration::from_millis(2));
            return false;
        };
        self.raw.extend_from_slice(&bytes[..count]);
        self.terminal.print(&bytes[..count]);
        let replies = self.terminal.take_replies();
        master.write_all(&replies).unwrap();
        true
    }

    /// Shows everything until nothing comes for a moment.
    pub fn settle(&mut self) {
        while self.show(Duration::from_millis(150)) {}
    }

    pub fn wait_for(&mut self, what: &str, matches: impl Fn(&mut Terminal) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !matches(&mut self.terminal) {
            assert!(Instant::now() < deadline, "the window never showed {what}, but {:#?}", self.terminal.text());
            self.show(Duration::from_millis(50));
        }
    }

    pub fn wait_for_line(&mut self, line: &str) {
        self.wait_for(line, |terminal| terminal.text().iter().any(|text| text == line));
    }

    pub fn wait_for_text(&mut self, part: &str) {
        self.wait_for(part, |terminal| terminal.text().iter().any(|text| text.contains(part)));
    }

    /// Types a command and waits until the next prompt is there.
    pub fn run(&mut self, command: &str) {
        self.input(command.as_bytes());
        self.input(b"\r");
        self.settle();
        self.wait_for("a prompt", |terminal| {
            terminal.text().iter().rfind(|line| !line.is_empty()).is_some_and(|line| line == PROMPT)
        });
    }

    pub fn wait(&mut self) -> ExitStatus {
        let deadline = Instant::now() + DEADLINE;
        loop {
            self.show(Duration::from_millis(10));
            if let Some(status) = self.child.try_wait().unwrap() {
                while self.show(Duration::ZERO) {}
                return status;
            }
            assert!(Instant::now() < deadline, "the program did not end, the window shows {:#?}", self.terminal.text());
        }
    }

    pub fn close(&mut self) {
        self.master = None;
        self.wait();
    }

    pub fn signal(&self, signal: libc::c_int) {
        // SAFETY: a process this test started and has not waited for.
        assert_eq!(unsafe { libc::kill(self.child.id() as i32, signal) }, 0);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + DEADLINE;
    while !condition() {
        assert!(Instant::now() < deadline, "waited too long: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}
