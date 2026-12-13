//! A child's wall time and peak memory.
//!
//! The benchmark starts each step through itself (`fast-artifact-bench measure <report> --
//! <program> <args>`): that process starts the program, waits for it, and writes the time and
//! its children's peak resident memory to the report file. A process's children's usage counts
//! only the children it has waited for, so a fresh measuring process sees the step's processes
//! alone: Node, and for fast-artifact the binary Node waits for. The peak is the largest of
//! them, not their sum. The measuring process exits as the program did.

use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::Instant;

use nix::sys::resource::{UsageWho, getrusage};
use serde::{Deserialize, Serialize};

use crate::{Error, io};

/// What a measured child did.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    /// Wall time from its start to its end.
    pub seconds: f64,
    /// The largest resident memory of it or a child it waited for, when the system says.
    pub peak_rss_bytes: Option<u64>,
}

/// The children's peak resident memory in bytes.
fn children_peak() -> Option<u64> {
    let usage = getrusage(UsageWho::RUSAGE_CHILDREN).ok()?;
    let max = u64::try_from(usage.max_rss()).ok()?;
    // Linux counts kilobytes, macOS bytes.
    Some(if cfg!(target_os = "macos") { max } else { max * 1024 })
}

/// `measure <report> -- <program> <args>`: runs the program and writes [`Measured`] to `report`.
pub fn main(args: &[String]) -> ExitCode {
    let (Some(report), Some("--"), Some(program)) = (args.first(), args.get(1).map(String::as_str), args.get(2)) else {
        eprintln!("usage: fast-artifact-bench measure <report> -- <program> [args]");
        return ExitCode::from(2);
    };
    let started = Instant::now();
    let status = match Command::new(program).args(&args[3..]).status() {
        Ok(status) => status,
        Err(error) => {
            eprintln!("{program} did not start: {error}");
            return ExitCode::from(127);
        }
    };
    let measured = Measured { seconds: started.elapsed().as_secs_f64(), peak_rss_bytes: children_peak() };
    if let Err(error) = write(Path::new(report), &measured) {
        eprintln!("{error}");
        return ExitCode::from(125);
    }
    let code = status.code().unwrap_or(128);
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

fn write(report: &Path, measured: &Measured) -> Result<(), Error> {
    let text = serde_json::to_string(measured).map_err(|source| Error::Json { path: report.to_path_buf(), source })?;
    std::fs::write(report, text).map_err(io("writing", report))
}

/// Reads what `main` wrote to `report`.
pub fn read(report: &Path) -> Result<Measured, Error> {
    let text = std::fs::read_to_string(report).map_err(io("reading", report))?;
    serde_json::from_str(&text).map_err(|source| Error::Json { path: report.to_path_buf(), source })
}
