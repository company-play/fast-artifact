//! The action directories a release holds against the stock releases themselves: each one's
//! `action.yml` declares the inputs (names, defaults, required flags, in order), the outputs and
//! the Node of the stock release whose tag it takes, and its entry file runs the binary as that
//! release. Fails without `node` or without GitHub to fetch the stock releases from.

use std::fs;
use std::path::{Path, PathBuf};

use bench::launcher;

/// The repository, whose action definitions a release's are made from.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// An input as compared: its name, default and required flag.
fn inputs(action: &stock::Action) -> Vec<(String, Option<String>, bool)> {
    action.inputs.iter().map(|input| (input.name.clone(), input.default.clone(), input.required)).collect()
}

#[test]
fn each_release_s_action_declares_what_its_stock_release_declares_and_runs_the_binary_as_it() {
    let stock = stock::ready();
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("release-{}", std::process::id()));
    let _ = fs::remove_dir_all(&out);
    let binary = repo().join("LICENSE");
    launcher::release(&repo(), &out, &[("linux-x64".to_owned(), binary)]).unwrap();
    let fetched: Vec<&stock::Fetched> = stock.uploads.iter().chain(&stock.downloads).collect();
    assert_eq!(fetched.len(), releases::RELEASES.len());
    for fetched in fetched {
        let release = fetched.release;
        let dir = launcher::release_dir(&out, release);
        let ours = stock::Action::load(&dir).unwrap();
        assert_eq!(inputs(&ours), inputs(&fetched.action), "{release}: inputs");
        assert_eq!(ours.outputs, fetched.action.outputs, "{release}: outputs");
        assert_eq!(ours.using, fetched.action.using, "{release}: runs.using");
        assert_eq!(ours.entry, dir.join("index.js"), "{release}: runs.main");
        let entry = fs::read_to_string(&ours.entry).unwrap();
        let args = format!("spawnSync(binary, ['{}', '--as', '{}'],", release.action.command(), release.version);
        assert_eq!(entry.matches(&args).count(), 1, "{release}: {entry}");
    }
    fs::remove_dir_all(&out).unwrap();
}
