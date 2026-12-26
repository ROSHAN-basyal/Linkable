mod agent;
mod local;
mod pairing;
mod setup;
mod strings;
mod terminals;

use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path;

use lk_proto::APP_VERSION;
use lk_proto::ipc::Command;

fn main() {
    match run(&env::args_os().skip(1).collect::<Vec<_>>()) {
        Ok(code) => std::process::exit(code),
        // `linkable list | head -1` is not an error.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => std::process::exit(0),
        Err(error) => {
            let _ = writeln!(io::stderr(), "{}", strings::error(error));
            std::process::exit(1);
        }
    }
}

fn run(args: &[OsString]) -> io::Result<i32> {
    let Some((command, args)) = args.split_first() else {
        return terminals::share(true);
    };

    match (command.to_str(), args) {
        (Some("--help" | "-h" | "help"), []) => print_line(strings::HELP),
        (Some("--version" | "-V"), []) => print_line(&strings::version(APP_VERSION)),
        (Some("ready"), []) => terminals::share(false),
        (Some("agent"), args) => agent::run(args),
        (Some("list"), []) => terminals::list(),
        (Some("attach"), []) => terminals::attach(None),
        (Some("attach"), [id]) => terminals::attach(Some(id)),
        (Some("stop"), [id]) => terminals::stop(id),
        (Some("status"), []) => local::runtime()?.block_on(status()),
        (Some("pair"), []) => local::runtime()?.block_on(pairing::run()).map(|()| 0),
        (Some("send"), files) => send(files),
        (Some("setup"), []) => setup::install(),
        (Some("setup"), [option]) if option == "--remove" => setup::remove(),
        (Some("daemon"), []) => daemon(),
        (Some(lk_term::HOST_COMMAND), [id]) => lk_term::run_host(&id.to_string_lossy(), true).map(|()| 0),
        (Some(lk_term::HOST_COMMAND), [id, mode]) if mode == "--private" => {
            lk_term::run_host(&id.to_string_lossy(), false).map(|()| 0)
        }
        _ => Err(io::Error::other(strings::USAGE)),
    }
}

fn require_tty() -> io::Result<()> {
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        Ok(())
    } else {
        Err(io::Error::other(strings::NEED_TERMINAL))
    }
}

fn print_line(text: &str) -> io::Result<i32> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{text}")?;
    stdout.flush()?;
    Ok(0)
}

async fn status() -> io::Result<i32> {
    let state = local::state().await?;
    print_line(strings::DAEMON_RUNNING)?;
    if state.phones.is_empty() {
        return print_line(strings::NO_PHONES);
    }
    for phone in &state.phones {
        print_line(&strings::phone(phone))?;
    }
    Ok(0)
}

fn send(files: &[OsString]) -> io::Result<i32> {
    let files = match files {
        [first, rest @ ..] if first == "--" => rest,
        _ => files,
    };
    if files.is_empty() {
        return Err(io::Error::other(strings::SEND_USAGE));
    }
    let paths = files
        .iter()
        .map(|file| {
            if file.is_empty() {
                return Err(io::Error::other(strings::EMPTY_FILE_NAME));
            }
            path::absolute(file)?
                .into_os_string()
                .into_string()
                .map_err(|_| io::Error::other(strings::INVALID_FILE_NAME))
        })
        .collect::<io::Result<Vec<_>>>()?;
    local::runtime()?.block_on(local::command(Command::SendFiles { phone: None, paths }))?;
    print_line(strings::FILES_QUEUED)
}

/// The only place that knows about the daemon crate.
fn daemon() -> io::Result<i32> {
    // The journal adds the time itself.
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::WARN)
        .with_writer(io::stderr)
        .with_ansi(false)
        .with_target(false)
        .without_time()
        .init();
    // Two threads, so that hashing a large file never delays what is typed into a terminal.
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let run = async { lk_daemon::run(lk_daemon::Options::from_env()?).await };
    runtime.block_on(run).map(|()| 0).map_err(|error| io::Error::other(format!("{error:#}")))
}
