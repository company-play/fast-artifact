//! The JavaScript entry file of the two actions, kept here as text and written out where it is
//! run: a runner gives the artifact service's token only to a JavaScript or a container action, so
//! each action needs a file for Node to start. The repository holds none.
//!
//! [`write`] puts the file into this repository's two action directories, for a job that builds
//! the binary itself. [`release`] makes the two release repositories' files: each action at its
//! repository's root with its entry file and the binaries, which is what `uses:` names.

use std::fs;
use std::path::{Path, PathBuf};

use crate::{Error, github, io};

/// The entry file: it starts the binary with its own directory's name, `upload` or `download`,
/// and looks for the release's binaries in `dist` beside that directory.
pub const ENTRY: &str = r#"// The fast-artifact step: runs the native binary with this action's name, upload or download. The
// binary reads the inputs (INPUT_*), the runtime token and results URL, GITHUB_OUTPUT and the rest
// from this action's environment. A runner hands that token only to a JavaScript or a container
// action, so this file is the whole of the JavaScript: it is written out when a release is cut.
'use strict'

const fs = require('fs')
const path = require('path')
const {spawnSync} = require('child_process')

// Writes a workflow error and ends the step failed.
function fail(message) {
  const text = message.replace(/%/g, '%25').replace(/\r/g, '%0D').replace(/\n/g, '%0A')
  process.stdout.write(`::error::${text}\n`)
  process.exit(1)
}

// The binary this release carries for this machine, beside the action: dist/fast-artifact-<os>-<cpu>.
const bundled = path.join(__dirname, '..', 'dist', `fast-artifact-${process.platform}-${process.arch}`)

// Whether `file` is a program this step can run.
function runnable(file) {
  try {
    fs.accessSync(file, fs.constants.X_OK)
    return fs.statSync(file).isFile()
  } catch {
    return false
  }
}

// The binary: FAST_ARTIFACT_BIN if set, else the one this release carries, else fast-artifact on
// PATH; null when none is there.
function locate() {
  if (process.env.FAST_ARTIFACT_BIN) {
    return process.env.FAST_ARTIFACT_BIN
  }
  if (runnable(bundled)) {
    return bundled
  }
  for (const dir of (process.env.PATH || '').split(path.delimiter)) {
    if (dir && runnable(path.join(dir, 'fast-artifact'))) {
      return path.join(dir, 'fast-artifact')
    }
  }
  return null
}

const binary = locate()
if (!binary) {
  fail(
    `fast-artifact has no binary for ${process.platform} ${process.arch} in this release (${bundled} is not there). ` +
      'It is also looked for at the path in FAST_ARTIFACT_BIN and as fast-artifact in each directory of PATH.'
  )
}
const run = spawnSync(binary, [path.basename(__dirname)], {stdio: 'inherit', env: process.env})
if (run.error) {
  fail(`Running ${binary} failed: ${run.error.message}`)
}
if (run.status === null) {
  fail(`${binary} was ended by ${run.signal}`)
}
process.exit(run.status)
"#;

/// The two actions' directories under the repository.
pub const ACTIONS: [&str; 2] = ["upload", "download"];

/// Where the entry file finds a release's binaries when its action is a directory of this
/// repository, and the action's name there.
const NESTED: [&str; 2] = ["path.join(__dirname, '..', 'dist',", "[path.basename(__dirname)]"];

/// The organization the release repositories belong to.
pub const OWNER: &str = "company-play";

/// The release repository of `action`: `upload-artifact` or `download-artifact`.
pub fn repository(action: &str) -> String {
    format!("{action}-artifact")
}

/// The entry file of `action` at the root of its release repository, the binaries in `dist`
/// under it.
pub fn entry(action: &str) -> String {
    assert!(NESTED.iter().all(|part| ENTRY.matches(part).count() == 1), "the entry file names its place once");
    ENTRY.replace(NESTED[0], "path.join(__dirname, 'dist',").replace(NESTED[1], &format!("['{action}']"))
}

/// Where this repository's files are read from in a release repository's README.
const RAW: &str = "https://raw.githubusercontent.com/company-play/fast-artifact/main";

/// The README of `action`'s release repository: Play Compute's mark as a link, the chart with
/// `chart` as its text, and the line to change.
fn readme(action: &str, chart: &str) -> String {
    let name = repository(action);
    let stock = if action == "upload" { "actions/upload-artifact@v7" } else { "actions/download-artifact@v8" };
    let version = env!("CARGO_PKG_VERSION");
    let source = format!("https://github.com/{OWNER}/fast-artifact");
    format!(
        "<p align=\"center\">\n  <a href=\"https://compute.play.fast\">\n    <picture>\n      \
         <source media=\"(prefers-color-scheme: dark)\" srcset=\"{RAW}/docs/play-compute-dark.svg\">\n      \
         <img src=\"{RAW}/docs/play-compute-light.svg\" alt=\"Play Compute\" width=\"172\">\n    </picture>\n  </a>\n</p>\n\n\
         # {name}\n\n\
         A drop-in replacement for `actions/{name}`, several times faster: the same inputs, the same\n\
         outputs, and an ordinary zip that the stock actions, `gh run download` and the browser read.\n\n\
         <a href=\"{source}/blob/main/bench/README.md#numbers\">\n  <picture>\n    \
         <source media=\"(prefers-color-scheme: dark)\" srcset=\"{RAW}/docs/bench-dark.svg\">\n    \
         <img src=\"{RAW}/docs/bench-light.svg\" alt=\"{chart}\" width=\"900\">\n  </picture>\n</a>\n\n\
         ```diff\n- - uses: {stock}\n+ - uses: {OWNER}/{name}@v{version}\n```\n\n\
         This repository is a release of [fast-artifact]({source}): the\n\
         action's definition, the file that starts it, and its binaries for Linux and macOS, x64 and\n\
         arm64. The source, the benchmark and its numbers are there.\n\n\
         Built by [Play Compute](https://compute.play.fast): GitHub Actions runners you switch to by\n\
         changing `runs-on`, billed per millisecond.\n"
    )
}

/// Writes each action's release repository under `out`: `<action>-artifact/` with the action's
/// definition, its entry file, the license, a README, and in `dist/` each of `binaries` as
/// `fast-artifact-<platform>`, the platform as Node names it (`linux-x64`).
pub fn release(repo: &Path, out: &Path, binaries: &[(String, PathBuf)]) -> Result<(), Error> {
    if binaries.is_empty() {
        return Err(Error::Usage("a release needs a binary: <platform>=<file>, as in linux-x64=target/release/fast-artifact".to_owned()));
    }
    let readme_file = repo.join("README.md");
    let main_readme = fs::read_to_string(&readme_file).map_err(io("reading", &readme_file))?;
    let chart = github::read_chart_text(&main_readme)?;
    for action in ACTIONS {
        let root = out.join(repository(action));
        let dist = root.join("dist");
        fs::create_dir_all(&dist).map_err(io("creating", &dist))?;
        for (file, text) in [("index.js", entry(action)), ("README.md", readme(action, chart))] {
            let file = root.join(file);
            fs::write(&file, text).map_err(io("writing", &file))?;
        }
        for (from, to) in [(repo.join(action).join("action.yml"), root.join("action.yml")), (repo.join("LICENSE"), root.join("LICENSE"))] {
            fs::copy(&from, &to).map_err(io("copying", &from))?;
        }
        for (platform, binary) in binaries {
            fs::copy(binary, dist.join(format!("fast-artifact-{platform}"))).map_err(io("copying", binary))?;
        }
    }
    Ok(())
}

/// Writes `index.js` into each action's directory under `repo`.
pub fn write(repo: &Path) -> Result<(), Error> {
    for action in ACTIONS {
        let file = repo.join(action).join("index.js");
        fs::write(&file, ENTRY).map_err(io("writing", &file))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_entry_names_its_action_and_the_binaries_beside_it() {
        let entry = entry("download");
        assert!(
            entry.contains("const bundled = path.join(__dirname, 'dist', `fast-artifact-${process.platform}-${process.arch}`)"),
            "{entry}"
        );
        assert!(entry.contains("spawnSync(binary, ['download'], {stdio: 'inherit', env: process.env})"), "{entry}");
        assert!(!entry.contains("basename") && !entry.contains("'..'"), "{entry}");
    }

    #[test]
    fn a_release_holds_each_action_at_its_repository_root_with_the_binaries() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = std::env::temp_dir().join(format!("fast-artifact-bench-release-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        let binary = repo.join("LICENSE");
        release(&repo, &out, &[("linux-x64".to_owned(), binary.clone()), ("darwin-arm64".to_owned(), binary.clone())]).unwrap();
        for (name, action) in [("upload-artifact", "upload"), ("download-artifact", "download")] {
            let root = out.join(name);
            let mut files: Vec<String> =
                fs::read_dir(&root).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
            files.sort();
            assert_eq!(files, ["LICENSE", "README.md", "action.yml", "dist", "index.js"]);
            assert_eq!(fs::read(root.join("action.yml")).unwrap(), fs::read(repo.join(action).join("action.yml")).unwrap());
            assert_eq!(fs::read_to_string(root.join("index.js")).unwrap(), entry(action));
            assert_eq!(fs::read(root.join("dist/fast-artifact-linux-x64")).unwrap(), fs::read(&binary).unwrap());
            assert!(root.join("dist/fast-artifact-darwin-arm64").is_file());
            let readme = fs::read_to_string(root.join("README.md")).unwrap();
            assert!(readme.contains(&format!("+ - uses: company-play/{name}@v{}\n", env!("CARGO_PKG_VERSION"))), "{readme}");
            let chart = github::read_chart_text(&fs::read_to_string(repo.join("README.md")).unwrap()).unwrap().to_owned();
            assert!(readme.contains(&format!("{RAW}/docs/bench-light.svg\" alt=\"{chart}\"")), "{readme}");
            assert!(readme.starts_with("<p align=\"center\">\n  <a href=\"https://compute.play.fast\">"), "{readme}");
        }
        fs::remove_dir_all(&out).unwrap();
        assert!(matches!(release(&repo, &out, &[]), Err(Error::Usage(_))));
    }
}
