//! The built binary: its commands and exit codes.

mod common;

use std::process::{Command, Output};

use common::Job;

fn binary() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fast-artifact"));
    command.env_clear();
    command
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Runs `fast-artifact <command>` in `job`'s workspace with only `job`'s variables and `inputs`.
fn run(job: &Job, command: &str, inputs: &[(&str, &str)]) -> Output {
    binary().arg(command).envs(job.env(inputs)).current_dir(&job.workspace).output().unwrap()
}

#[test]
fn the_exit_code_is_1_after_a_failure_and_0_otherwise() {
    let job = Job::new("binary");
    common::write_files(&job.workspace, &[("f.txt", b"x")]);
    let first = run(&job, "upload", &[("name", "once"), ("path", "f.txt")]);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first.stdout));
    assert!(text(&first.stdout).contains("Artifact once has been successfully uploaded!"));

    let refused = run(&job, "upload", &[("name", "once"), ("path", "f.txt")]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(text(&refused.stdout).ends_with(
        "::error::Failed to CreateArtifact: Received non-retryable error: Failed request: (409) Conflict: an artifact with this name already exists on the workflow run\n"
    ));

    let down = run(&job, "download", &[("name", "once"), ("path", "out")]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down.stdout));
    assert_eq!(std::fs::read(job.workspace.join("out/f.txt")).unwrap(), b"x");

    let missing = run(&job, "download", &[("name", "never")]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(text(&missing.stdout).contains("::error::Unable to download artifact(s): Artifact not found for name: never%0A"));
}

#[test]
fn version_and_usage() {
    let version = binary().arg("--version").output().unwrap();
    assert_eq!(text(&version.stdout), format!("fast-artifact {}\n", env!("CARGO_PKG_VERSION")));
    let unknown = binary().arg("unpack").output().unwrap();
    assert_eq!(unknown.status.code(), Some(2));
    assert_eq!(text(&unknown.stderr), "usage: fast-artifact upload [--as <release>] | download [--as <release>] | --version\n");
}
