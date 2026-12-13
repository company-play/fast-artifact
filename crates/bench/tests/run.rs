//! A whole quick run through every arm with the real stock bundles, then the README block made
//! from its results. Skipped, saying so, without `node` or GitHub to fetch the bundles from.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use bench::results::{self, Arm};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A debug `fast-artifact`, built for this test.
fn fast_artifact() -> PathBuf {
    let status = Command::new(env!("CARGO"))
        .current_dir(repo())
        .args(["build", "--quiet", "-p", "fast-artifact", "--bin", "fast-artifact"])
        .status()
        .unwrap();
    assert!(status.success(), "building fast-artifact failed");
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| repo().join("target"), PathBuf::from);
    target.join("debug/fast-artifact")
}

#[test]
fn a_quick_run_takes_every_arm_and_every_pairing_gives_the_source_back() {
    if stock::ready().is_none() {
        return;
    }
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("bench-run-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let out = Command::new(env!("CARGO_BIN_EXE_fast-artifact-bench"))
        .args(["--quick", "--only", "log,random", "--machine", "test-machine"])
        .arg("--work")
        .arg(root.join("work"))
        .arg("--results")
        .arg(root.join("results"))
        .arg("--fast-artifact")
        .arg(fast_artifact())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let rows = results::read(&root.join("results/test-machine.json")).unwrap();
    for input in ["log", "random"] {
        let arms: Vec<Arm> = rows.iter().filter(|row| row.input == input).map(|row| row.arm).collect();
        assert_eq!(
            arms,
            [
                Arm::UploadStock,
                Arm::UploadFast,
                Arm::DownloadStockOfStock,
                Arm::DownloadFastOfStock,
                Arm::DownloadStockOfFast,
                Arm::DownloadFastOfFast
            ]
        );
    }
    for row in &rows {
        assert_eq!(row.input_bytes, 16 << 20, "{row:?}");
        assert!(row.seconds > 0.0 && row.artifact_bytes.is_some_and(|bytes| bytes > 0), "{row:?}");
        assert!(!row.setup.modelled_network && row.setup.stock.len() == 2);
    }
    let report = fs::read_to_string(root.join("results/test-machine.md")).unwrap();
    assert!(report.contains("## Upload") && report.contains("| One 16 MiB build log | 16.00 |"), "{report}");

    let readme = root.join("README.md");
    fs::write(&readme, "# x\n\n<!-- bench:start -->\nold\n<!-- bench:end -->\n").unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_fast-artifact-bench"))
        .arg("--readme")
        .arg(root.join("results/test-machine.json"))
        .arg("--readme-file")
        .arg(&readme)
        .status()
        .unwrap();
    assert!(status.success());
    let rewritten = fs::read_to_string(&readme).unwrap();
    assert!(rewritten.contains("### Upload") && rewritten.contains("16 MiB of random bytes") && !rewritten.contains("old"), "{rewritten}");
}
