//! Which program has the keyboard of a terminal.

use crate::sys;
use lk_proto::msg::TermKind;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::RawFd;
use std::path::Path;

/// Command names of AI tools, and what people call them.
const AI_TOOLS: &[(&str, &str)] = &[
    ("claude", "Claude"),
    ("codex", "Codex"),
    ("gemini", "Gemini"),
    ("aider", "Aider"),
    ("opencode", "OpenCode"),
    ("cursor-agent", "Cursor"),
    ("copilot", "Copilot"),
    ("amp", "Amp"),
    ("goose", "Goose"),
    ("crush", "Crush"),
    ("qwen", "Qwen"),
];

/// Package names that do not contain the command name as a part of their own.
const AI_PACKAGES: &[(&str, &str)] =
    &[("claude-code", "claude"), ("gemini-cli", "gemini"), ("aider-chat", "aider"), ("qwen-code", "qwen")];

const SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "tcsh", "csh", "nu", "elvish", "xonsh"];

/// Programs that only run another one, which is then the interesting one.
const WRAPPERS: &[&str] =
    &["node", "nodejs", "bun", "deno", "npm", "npx", "pnpm", "yarn", "bunx", "uv", "uvx", "pipx", "env"];

/// How far below the foreground process to look for an AI tool, and at how many processes.
const DEPTH: usize = 3;
const MOST: usize = 24;

const MAX_PATH: usize = 4096;
const MAX_NAME: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Foreground {
    pub(crate) group: i32,
    pub(crate) name: String,
    /// What to call the program in a message.
    pub(crate) label: String,
    pub(crate) cwd: String,
    pub(crate) kind: TermKind,
}

impl Foreground {
    pub(crate) fn shell(group: i32, name: &str, cwd: String) -> Self {
        let name = clean(name, MAX_NAME);
        Self { group, label: name.clone(), name, cwd, kind: TermKind::Shell }
    }

    /// Looks at `/proc`. `shell` is the process group of the shell that belongs to the terminal.
    pub(crate) fn of(terminal: RawFd, shell: i32, shell_name: &str) -> Option<Self> {
        let group = sys::foreground_group(terminal)?;
        // The first process of a pipeline may be gone while the others go on.
        let pid = if Path::new(&format!("/proc/{group}")).exists() { group } else { member(group)? };
        let cwd = fs::read_link(format!("/proc/{pid}/cwd")).ok()?;
        let cwd = clean(&cwd.to_string_lossy(), MAX_PATH);
        if group == shell {
            return Some(Self::shell(group, shell_name, cwd));
        }

        let process = Process::read(pid)?;
        if let Some((name, label)) = ai_tool(&process) {
            return Some(Self { group, name: name.into(), label: label.into(), cwd, kind: TermKind::Ai });
        }
        let name = clean(process.name(), MAX_NAME);
        let kind = if process.is_interactive_shell() { TermKind::Shell } else { TermKind::Program };
        Some(Self { group, label: name.clone(), name, cwd, kind })
    }
}

/// Removes what could break a line or reverse its direction.
pub(crate) fn clean(text: &str, most: usize) -> String {
    let hidden = |c: char| {
        c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.chars().filter(|&character| !hidden(character)).take(most).collect()
}

fn member(group: i32) -> Option<i32> {
    fs::read_dir("/proc").ok()?.flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok()).find(|&pid| {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        // After the name in parentheses: state, parent, group.
        stat.rsplit_once(')').and_then(|(_, rest)| rest.split_ascii_whitespace().nth(2)) == Some(&group.to_string())
    })
}

struct Process {
    pid: i32,
    /// Set by the kernel to the name of the executed file, also for scripts. Programs can change it.
    comm: String,
    arguments: Vec<String>,
}

fn base(path: &str) -> &str {
    Path::new(path).file_name().and_then(OsStr::to_str).unwrap_or(path)
}

impl Process {
    fn read(pid: i32) -> Option<Self> {
        let comm = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim_end().to_owned();
        let mut bytes = Vec::new();
        File::open(format!("/proc/{pid}/cmdline")).ok()?.take(16 * 1024).read_to_end(&mut bytes).ok()?;
        let arguments = bytes.split(|&byte| byte == 0).map(|part| String::from_utf8_lossy(part).into_owned()).collect();
        Some(Self { pid, comm, arguments })
    }

    /// The command as it was typed, without its directory.
    fn command(&self) -> &str {
        let first = self.arguments.first().map(|first| base(first.trim_start_matches('-'))).unwrap_or_default();
        if first.is_empty() { &self.comm } else { first }
    }

    /// The script that an interpreter runs, if any.
    fn script(&self) -> Option<&str> {
        let mut arguments = self.arguments.iter().skip(1);
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "" => (),
                "-m" => return arguments.next().map(String::as_str),
                // Code follows instead of a file.
                "-c" | "-e" | "-p" | "--eval" | "--print" => return None,
                option if option.starts_with('-') => (),
                script => return Some(script),
            }
        }
        None
    }

    fn name(&self) -> &str {
        let command = self.command();
        if !SHELLS.contains(&command) {
            return command;
        }
        // A shell script is better known by its own name.
        self.script().map_or(command, base)
    }

    fn is_interactive_shell(&self) -> bool {
        SHELLS.contains(&self.command()) && self.script().is_none() && !self.arguments.iter().any(|part| part == "-c")
    }

    fn is_wrapper(&self) -> bool {
        let command = self.command();
        WRAPPERS.contains(&command) || SHELLS.contains(&command) || command.starts_with("python")
    }

    fn children(&self) -> Vec<i32> {
        let children = fs::read_to_string(format!("/proc/{0}/task/{0}/children", self.pid)).unwrap_or_default();
        children.split_ascii_whitespace().filter_map(|pid| pid.parse().ok()).collect()
    }
}

fn ai_tool(process: &Process) -> Option<(&'static str, &'static str)> {
    let mut found = known_tool(process);
    let mut level = vec![process.pid];
    let mut looked_at = 0;
    let mut wrapped = process.is_wrapper();
    for _ in 0..DEPTH {
        // An editor that happens to run an AI tool in the background is still an editor.
        if found.is_some() || !wrapped {
            break;
        }
        let children: Vec<Process> = level
            .iter()
            .flat_map(|&pid| Process { pid, comm: String::new(), arguments: Vec::new() }.children())
            .take(MOST - looked_at)
            .filter_map(Process::read)
            .collect();
        looked_at += children.len();
        found = children.iter().find_map(known_tool);
        wrapped = children.iter().any(Process::is_wrapper);
        level = children.iter().map(|child| child.pid).collect();
    }
    found
}

fn known_tool(process: &Process) -> Option<(&'static str, &'static str)> {
    if let Some(tool) = tool_named(process.command()).or_else(|| tool_named(&process.comm)) {
        return Some(tool);
    }
    if !process.is_wrapper() || SHELLS.contains(&process.command()) {
        return None;
    }
    // Such as `node /usr/lib/node_modules/@openai/codex/bin/codex.js` or `python -m aider`.
    let script = process.script()?;
    tool_named(base(script))
        .or_else(|| Path::new(script).iter().rev().skip(1).take(4).find_map(|part| tool_named(part.to_str()?)))
}

fn tool_named(name: &str) -> Option<(&'static str, &'static str)> {
    let name = [".js", ".mjs", ".cjs", ".py"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name);
    let name = AI_PACKAGES.iter().find(|(package, _)| *package == name).map_or(name, |(_, tool)| tool);
    AI_TOOLS.iter().find(|(tool, _)| *tool == name).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(comm: &str, arguments: &[&str]) -> Process {
        Process { pid: -1, comm: comm.into(), arguments: arguments.iter().map(|&part| part.into()).collect() }
    }

    fn tool(comm: &str, arguments: &[&str]) -> Option<&'static str> {
        ai_tool(&process(comm, arguments)).map(|(_, label)| label)
    }

    #[test]
    fn ai_tools_are_found_behind_their_interpreters() {
        assert_eq!(tool("claude", &["claude", "--resume"]), Some("Claude"));
        assert_eq!(
            tool("node-MainThread", &["node", "/usr/lib/node_modules/@openai/codex/bin/codex.js"]),
            Some("Codex")
        );
        assert_eq!(tool("node", &["node", "--no-warnings", "/x/@anthropic-ai/claude-code/cli.js"]), Some("Claude"));
        assert_eq!(tool("python3", &["/usr/bin/python3", "/home/me/.local/bin/aider"]), Some("Aider"));
        assert_eq!(tool("python3.13", &["python3.13", "-m", "aider"]), Some("Aider"));
    }

    #[test]
    fn mentioning_an_ai_tool_is_not_running_it() {
        assert_eq!(tool("vi", &["vi", "claude"]), None);
        assert_eq!(tool("bash", &["bash", "claude"]), None);
        assert_eq!(tool("grep", &["grep", "-r", "codex", "."]), None);
        assert_eq!(tool("python3", &["python3", "-c", "aider"]), None);
        assert_eq!(tool("node", &["node", "/home/me/claude-tests/a/b/c/d/index.js"]), None);
    }

    #[test]
    fn scripts_have_their_own_names() {
        let build = process("build.sh", &["/bin/bash", "./build.sh", "--release"]);
        assert_eq!((build.name(), build.is_interactive_shell()), ("build.sh", false));
        let nested = process("zsh", &["-zsh"]);
        assert_eq!((nested.name(), nested.is_interactive_shell()), ("zsh", true));
        let code = process("sh", &["sh", "-c", "sleep 1; true"]);
        assert_eq!((code.name(), code.is_interactive_shell()), ("sh", false));
        assert_eq!(process("sleep", &["sleep", "5"]).name(), "sleep");
        assert_eq!(process("kworker", &[""]).name(), "kworker");
    }

    #[test]
    fn a_wrapper_leads_to_its_child() {
        // A real process tree: a shell script that runs something called like an AI tool.
        let directory = tempfile::tempdir().unwrap();
        let tool = directory.path().join("codex");
        std::os::unix::fs::symlink("/usr/bin/sleep", &tool).unwrap();
        let script = format!("{} 30; true", tool.display());
        let mut child = std::process::Command::new("/bin/sh").args(["-c", &script]).spawn().unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut found = None;
        while found.is_none() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(5));
            found = Process::read(child.id() as i32).and_then(|process| ai_tool(&process));
        }
        for pid in Process::read(child.id() as i32).unwrap().children() {
            // SAFETY: a process this test started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = child.wait();
        assert_eq!(found, Some(("codex", "Codex")));
    }

    #[test]
    fn text_for_other_devices_is_clean() {
        assert_eq!(clean("a\nb\u{202e}c\u{7}d", 3), "abc");
    }
}
