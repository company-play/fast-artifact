//! `fast-artifact upload`, `fast-artifact download`, `fast-artifact pack` and
//! `fast-artifact --version`.

use std::process::ExitCode;
use std::sync::Arc;

use fast_artifact::context::system_now_ms;
use fast_artifact::{Context, Lines, Tuning, download, pack_command, upload};
use inputs::ProcessEnv;

const USAGE: &str = "usage: fast-artifact upload | download | pack <dir> <out.zip|-> [level] [threads] [chunk KiB] | --version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let command: fn(&Context) = match args.get(1).map(String::as_str) {
        Some("pack") => return pack_command::run(&args),
        Some("--version") => {
            println!("fast-artifact {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("upload") => upload::run,
        Some("download") => download::run,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd.to_string_lossy().into_owned(),
        Err(error) => {
            println!("::error::{error}, uv_cwd");
            return ExitCode::FAILURE;
        }
    };
    let lines = Arc::new(Lines::stdout());
    let cx = Context { env: &ProcessEnv, cwd, lines: Arc::clone(&lines), now_ms: system_now_ms, tuning: Tuning::default() };
    command(&cx);
    if lines.failed() { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}
