//! `fast-artifact upload`, `fast-artifact download` and `fast-artifact --version`.
//!
//! `upload` and `download` take `--as <release>` to behave as that stock release does. A step
//! one of them does not cover for that release, or a release that is not pinned for the command,
//! writes one error line that names what is not covered and exits [`releases::UNCOVERED`]
//! having done nothing else: no request, no file and no output.

use std::process::ExitCode;
use std::sync::Arc;

use fast_artifact::context::system_now_ms;
use fast_artifact::{Context, Lines, Tuning, download, upload};
use inputs::ProcessEnv;
use releases::{Action, Behaviour};

const USAGE: &str = "usage: fast-artifact upload [--as <release>] | download [--as <release>] | --version";

/// The exit status of a command line that is not one of the usage's.
const USAGE_STATUS: u8 = 2;

/// What a command runs, and what it does not cover.
struct Command {
    /// The stock action it does.
    action: Action,
    /// Runs it.
    run: fn(&Context),
    /// What in the step keeps it from giving the named release's result, if anything.
    uncovered: fn(&Context) -> Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let command = match args.first().copied() {
        Some("--version") if args.len() == 1 => {
            println!("fast-artifact {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("upload") => Command { action: Action::Upload, run: upload::run, uncovered: upload::uncovered },
        Some("download") => Command { action: Action::Download, run: download::run, uncovered: download::uncovered },
        _ => return usage(),
    };
    let behaviour = match args[1..] {
        [] => Behaviour::NEWEST,
        ["--as", version] => match releases::release(command.action, version) {
            Some(release) => Behaviour::of(release),
            None => return uncovered(&releases::unknown(command.action, version)),
        },
        _ => return usage(),
    };
    run(&command, behaviour)
}

/// Runs `command` as `behaviour` says, or ends it uncovered.
fn run(command: &Command, behaviour: Behaviour) -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd.to_string_lossy().into_owned(),
        Err(error) => {
            if let Some(release) = behaviour.release() {
                return uncovered(&release.uncovered("the working directory is gone"));
            }
            println!("::error::{error}, uv_cwd");
            return ExitCode::FAILURE;
        }
    };
    let lines = Arc::new(Lines::stdout());
    let tuning = Tuning::of(behaviour);
    let cx = Context { env: &ProcessEnv, cwd, lines: Arc::clone(&lines), now_ms: system_now_ms, tuning, behaviour };
    if let Some(release) = behaviour.release()
        && let Some(what) = (command.uncovered)(&cx)
    {
        return uncovered(&release.uncovered(&what));
    }
    (command.run)(&cx);
    if lines.failed() { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// Writes `text` as the step's one error line and exits [`releases::UNCOVERED`].
fn uncovered(text: &str) -> ExitCode {
    Lines::stdout().fail(text);
    ExitCode::from(releases::UNCOVERED)
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(USAGE_STATUS)
}
