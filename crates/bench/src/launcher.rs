//! The JavaScript entry file of the actions, kept here as text and written out where it is run:
//! a runner gives the artifact service's token only to a JavaScript or a container action, so
//! each action needs a file for Node to start. The repository holds none.
//!
//! [`write`] puts the file into this repository's two action directories, which run the binary
//! as the newest stock releases, for a job that builds the binary itself. [`release`] makes a
//! release's files: for each stock release in [`releases::RELEASES`], one action directory at
//! `<out>/<upload-artifact or download-artifact>/<our exact tag>/` (`v4.0.0`), which becomes
//! that exact tag of that release repository, and beside the directories [`MANIFEST`], which
//! lists them. Each directory holds an `action.yml` with exactly its stock release's inputs and
//! outputs, the entry file that starts `fast-artifact <command> --as <stock version>`, the
//! binaries in `dist/`, the license and a README.

use std::fs;
use std::path::{Path, PathBuf};

use releases::{Action, Behaviour, Release};
use serde::{Deserialize, Serialize};

use crate::{Error, github, io};

/// The entry file: it starts the binary with its own directory's name, `upload` or `download`,
/// and looks for the release's binaries in `dist` beside that directory.
pub const ENTRY: &str = r#"// The fast-artifact step: runs the native binary with this action's command, upload or download,
// and in a release the stock release it behaves as. The binary reads the inputs (INPUT_*), the
// runtime token and results URL, GITHUB_OUTPUT and the rest from this action's environment. A
// runner hands that token only to a JavaScript or a container action, so this file is the whole
// of the JavaScript: it is written out when a release is cut. The step ends as the binary ends;
// a step the binary does not cover as the stock release has its one error line, written by the
// binary, and a status that is not 0.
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
/// repository, and the action's arguments there.
const NESTED: [&str; 2] = ["path.join(__dirname, '..', 'dist',", "[path.basename(__dirname)]"];

/// The organization the release repositories belong to.
pub const OWNER: &str = "company-play";

/// The file beside a release's action directories that lists them ([`Listed`]).
pub const MANIFEST: &str = "manifest.json";

/// One action directory of a release as [`MANIFEST`] lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// The directory under the release's `out`: `upload-artifact/v4.0.0`.
    pub directory: String,
    /// The release repository it becomes a tag of: `company-play/upload-artifact`.
    pub repository: String,
    /// The exact tag it becomes, which never moves: `v4.0.0`.
    pub tag: String,
    /// The major's tag, which moves to the newest exact release of the major: `v4`.
    pub major: String,
    /// The stock release it behaves as: `actions/upload-artifact@v4.6.2`.
    pub stock: String,
    /// The commit of that stock release.
    pub stock_commit: String,
}

impl Listed {
    /// How [`MANIFEST`] lists `release`'s directory.
    pub fn of(release: &Release) -> Self {
        let repo = release.action.repo();
        Self {
            directory: format!("{repo}/{}", release.ours_tag()),
            repository: format!("{OWNER}/{repo}"),
            tag: release.ours_tag(),
            major: release.major_tag(),
            stock: format!("actions/{repo}@{}", release.tag()),
            stock_commit: release.commit.to_owned(),
        }
    }
}

/// The directory of `release`'s action under a release's `out`: `<out>/upload-artifact/v4.0.0`,
/// which is exact tag `v4.0.0` of `company-play/upload-artifact`.
pub fn release_dir(out: &Path, release: &Release) -> PathBuf {
    out.join(release.action.repo()).join(release.ours_tag())
}

/// The entry file of `release`'s action, at the root of its directory with the binaries in
/// `dist` under it: it starts `fast-artifact <command> --as <stock version>`.
pub fn entry(release: &Release) -> String {
    assert!(NESTED.iter().all(|part| ENTRY.matches(part).count() == 1), "the entry file names its place once");
    let args = format!("['{}', '--as', '{}']", release.action.command(), release.version);
    ENTRY.replace(NESTED[0], "path.join(__dirname, 'dist',").replace(NESTED[1], &args)
}

/// What a top-level key of an `action.yml` starts with: a name and a `:` at the line's start.
fn top_level(line: &str) -> bool {
    line.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

/// The name an input's first line declares, `  name:`, if the line is one.
fn input_name(line: &str) -> Option<&str> {
    let name = line.strip_prefix("  ")?.strip_suffix(':')?;
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then_some(name)
}

/// The description of the `name` input of an upload that has no `archive` input, which this
/// repository's description of it names.
const NAME_WITHOUT_ARCHIVE: &str = "    description: 'Artifact name.'";

/// `release`'s `action.yml`, made from `ours`, the text of this repository's action of the
/// same command, which declares every input of the newest release: the inputs `release` reads,
/// in the same order and with the same defaults and required flags; the same outputs; and
/// `runs.using` as the stock release's, `runs.main` the entry file. Its description names the
/// release. `path` names `ours` in errors.
pub fn action_yml(release: &'static Release, (ours, path): (&str, &Path)) -> Result<String, Error> {
    let wrong = |what: String| Error::ActionFile { path: path.to_path_buf(), what };
    let behaviour = Behaviour::of(release);
    let stock = format!("actions/{}", release.action.repo());
    let mut out = String::with_capacity(ours.len());
    let mut section = String::new();
    let mut keep = true;
    let (mut described, mut using, mut main) = (0, 0, 0);
    for line in ours.lines() {
        let mut line = line.to_owned();
        if top_level(&line) {
            section = line.split(':').next().unwrap_or_default().to_owned();
            keep = true;
        } else if section == "inputs"
            && let Some(name) = input_name(&line)
        {
            keep = behaviour.reads_input(name);
        }
        if section == "description" && line.contains(&format!("like {stock},")) {
            line = line.replace(&format!("like {stock},"), &format!("like {stock} v{},", release.version));
            described += 1;
        }
        if section == "runs" && line.trim_start().starts_with("using:") {
            line = format!("  using: '{}'", release.node);
            using += 1;
        }
        if section == "runs" && line.trim_start().starts_with("main:") {
            line = "  main: 'index.js'".to_owned();
            main += 1;
        }
        if !keep {
            continue;
        }
        out.push_str(&line);
        out.push('\n');
    }
    if (described, using, main) != (1, 1, 1) {
        return Err(wrong(format!(
            "a release's action.yml is made from one description naming `like {stock},`, one runs.using and one runs.main; \
             found {described}, {using} and {main}"
        )));
    }
    if release.action == Action::Upload && !behaviour.reads_archive() {
        let named = "  name:\n";
        let at = out.find(named).ok_or_else(|| wrong("no name input".to_owned()))? + named.len();
        let end = out[at..].find('\n').map(|end| at + end).ok_or_else(|| wrong("the name input ends the file".to_owned()))?;
        if !out[at..end].trim_start().starts_with("description:") {
            return Err(wrong("the name input does not start with its description".to_owned()));
        }
        out.replace_range(at..end, NAME_WITHOUT_ARCHIVE);
    }
    Ok(out)
}

/// Where this repository's files are read from in a release repository's README.
const RAW: &str = "https://raw.githubusercontent.com/company-play/fast-artifact/main";

/// The README of `release`'s action: the chart with `chart` as its text, then the title and the
/// line to change, which names the major's tag.
fn readme(release: &Release, chart: &str) -> String {
    let step = release.action.command();
    let name = release.action.repo();
    let (tag, ours, major) = (release.tag(), release.ours_tag(), release.major_tag());
    let source = format!("https://github.com/{OWNER}/fast-artifact");
    format!(
        "<a href=\"{source}/blob/main/bench/README.md#numbers\">\n  <picture>\n    \
         <source media=\"(prefers-color-scheme: dark)\" srcset=\"{RAW}/docs/bench-{step}-dark.svg\">\n    \
         <img src=\"{RAW}/docs/bench-{step}-light.svg\" alt=\"{chart}\" width=\"900\">\n  </picture>\n</a>\n\n\
         # {name} {major}\n\n\
         A drop-in replacement for `actions/{name}@{major}`, several times faster: the same inputs, the\n\
         same outputs, and an ordinary zip that the stock actions, `gh run download` and the browser read.\n\n\
         ```diff\n- - uses: actions/{name}@{major}\n+ - uses: {OWNER}/{name}@{major}\n```\n\n\
         This is {ours}, the {major} line: it behaves as `actions/{name}@{tag}`, the newest stock\n\
         {major} release ([compatibility]({source}/blob/main/docs/compatibility.md)).\n\n\
         It is a release of [fast-artifact]({source}): the\n\
         action's definition, the file that starts it, and its binaries for Linux and macOS, x64 and\n\
         arm64. The source, the benchmark and its numbers are there.\n\n\
         Built by [Zipline](https://compute.play.fast): GitHub Actions runners you switch to by\n\
         changing `runs-on`, billed per millisecond.\n"
    )
}

/// Writes one action directory under `out` for each stock release ([`release_dir`]): its
/// `action.yml` ([`action_yml`]), its entry file ([`entry`]), the license, a README, and in
/// `dist/` each of `binaries` as `fast-artifact-<platform>`, the platform as Node names it
/// (`linux-x64`); then [`MANIFEST`] in `out`, listing them in [`releases::RELEASES`]' order.
pub fn release(repo: &Path, out: &Path, binaries: &[(String, PathBuf)]) -> Result<(), Error> {
    if binaries.is_empty() {
        return Err(Error::Usage("a release needs a binary: <platform>=<file>, as in linux-x64=target/release/fast-artifact".to_owned()));
    }
    let readme_file = repo.join("README.md");
    let main_readme = fs::read_to_string(&readme_file).map_err(io("reading", &readme_file))?;
    for release in &releases::RELEASES {
        let chart = github::read_chart_text(&main_readme, &format!("bench-{}", release.action.command()))?;
        let ours_file = repo.join(release.action.command()).join("action.yml");
        let ours = fs::read_to_string(&ours_file).map_err(io("reading", &ours_file))?;
        let root = release_dir(out, release);
        let dist = root.join("dist");
        fs::create_dir_all(&dist).map_err(io("creating", &dist))?;
        let texts = [
            ("action.yml", action_yml(release, (&ours, &ours_file))?),
            ("index.js", entry(release)),
            ("README.md", readme(release, chart)),
        ];
        for (file, text) in texts {
            let file = root.join(file);
            fs::write(&file, text).map_err(io("writing", &file))?;
        }
        let license = repo.join("LICENSE");
        fs::copy(&license, root.join("LICENSE")).map_err(io("copying", &license))?;
        for (platform, binary) in binaries {
            fs::copy(binary, dist.join(format!("fast-artifact-{platform}"))).map_err(io("copying", binary))?;
        }
    }
    let listed: Vec<Listed> = releases::RELEASES.iter().map(Listed::of).collect();
    let manifest = out.join(MANIFEST);
    let text = serde_json::to_string_pretty(&listed).map_err(|source| Error::Json { path: manifest.clone(), source })?;
    fs::write(&manifest, text + "\n").map_err(io("writing", &manifest))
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

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn a_release_entry_names_its_command_its_release_and_the_binaries_beside_it() {
        let release = releases::release(Action::Download, "4.3.0").unwrap();
        let entry = entry(release);
        assert!(
            entry.contains("const bundled = path.join(__dirname, 'dist', `fast-artifact-${process.platform}-${process.arch}`)"),
            "{entry}"
        );
        assert!(entry.contains("spawnSync(binary, ['download', '--as', '4.3.0'], {stdio: 'inherit', env: process.env})"), "{entry}");
        assert!(!entry.contains("basename") && !entry.contains("'..'"), "{entry}");
        assert!(entry.is_ascii());
    }

    #[test]
    fn an_action_yml_without_its_runs_lines_is_refused() {
        let release = releases::release(Action::Upload, "4.6.2").unwrap();
        let error = action_yml(release, ("description: 'x'\ninputs:\n  path:\n    required: true\n", Path::new("a.yml"))).unwrap_err();
        assert!(error.to_string().starts_with("a.yml: a release's action.yml is made from one description"), "{error}");
    }

    #[test]
    fn an_upload_before_v7_has_no_archive_input_and_names_none() {
        let ours = fs::read_to_string(repo().join("upload/action.yml")).unwrap();
        let release = releases::release(Action::Upload, "6.0.0").unwrap();
        let text = action_yml(release, (&ours, Path::new("upload/action.yml"))).unwrap();
        assert!(!text.contains("  archive:") && !text.contains("`archive`"), "{text}");
        assert!(text.contains(&format!("  name:\n{NAME_WITHOUT_ARCHIVE}\n    default: 'artifact'\n")), "{text}");
        assert!(text.contains("like actions/upload-artifact v6.0.0,"), "{text}");
        assert!(text.ends_with("runs:\n  using: 'node24'\n  main: 'index.js'\n"), "{text}");
        let newest = releases::release(Action::Upload, "7.0.2").unwrap();
        let text = action_yml(newest, (&ours, Path::new("upload/action.yml"))).unwrap();
        assert_eq!(text.replace(" v7.0.2,", ","), ours, "the newest release's is ours with its number");
    }

    #[test]
    fn a_release_holds_one_action_directory_per_exact_tag_with_the_binaries_and_a_manifest_that_lists_them() {
        let repo = repo();
        let out = std::env::temp_dir().join(format!("fast-artifact-bench-release-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        let binary = repo.join("LICENSE");
        release(&repo, &out, &[("linux-x64".to_owned(), binary.clone()), ("darwin-arm64".to_owned(), binary.clone())]).unwrap();
        let mut entries: Vec<String> = fs::read_dir(&out).unwrap().map(|item| item.unwrap().file_name().into_string().unwrap()).collect();
        entries.sort();
        assert_eq!(entries, ["download-artifact", MANIFEST, "upload-artifact"]);
        let listed: Vec<Listed> = serde_json::from_str(&fs::read_to_string(out.join(MANIFEST)).unwrap()).unwrap();
        let mut directories: Vec<String> = Action::ALL
            .iter()
            .flat_map(|action| {
                fs::read_dir(out.join(action.repo()))
                    .unwrap()
                    .map(|item| format!("{}/{}", action.repo(), item.unwrap().file_name().into_string().unwrap()))
            })
            .collect();
        directories.sort();
        let mut named: Vec<String> = listed.iter().map(|listed| listed.directory.clone()).collect();
        named.sort();
        assert_eq!(directories, named, "the manifest lists every directory and no other");
        assert_eq!(listed.len(), releases::RELEASES.len());
        let source_readme = fs::read_to_string(repo.join("README.md")).unwrap();
        for (release, listed) in releases::RELEASES.iter().zip(&listed) {
            let root = release_dir(&out, release);
            assert_eq!(root, out.join(&listed.directory));
            let (repository, stock) =
                (format!("company-play/{}", release.action.repo()), format!("actions/{}@{}", release.action.repo(), release.tag()));
            assert_eq!(
                (
                    listed.repository.as_str(),
                    listed.tag.as_str(),
                    listed.major.as_str(),
                    listed.stock.as_str(),
                    listed.stock_commit.as_str()
                ),
                (
                    repository.as_str(),
                    format!("v{}.0.0", release.version.major).as_str(),
                    format!("v{}", release.version.major).as_str(),
                    stock.as_str(),
                    release.commit
                ),
                "{listed:?}"
            );
            assert!(listed.directory.ends_with(&format!("/{}", listed.tag)), "{listed:?}");
            let mut files: Vec<String> =
                fs::read_dir(&root).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
            files.sort();
            assert_eq!(files, ["LICENSE", "README.md", "action.yml", "dist", "index.js"]);
            assert_eq!(fs::read_to_string(root.join("index.js")).unwrap(), entry(release));
            assert_eq!(fs::read(root.join("dist/fast-artifact-linux-x64")).unwrap(), fs::read(&binary).unwrap());
            assert!(root.join("dist/fast-artifact-darwin-arm64").is_file());
            let readme = fs::read_to_string(root.join("README.md")).unwrap();
            let (name, major) = (release.action.repo(), &listed.major);
            assert!(
                readme.contains(&format!("```diff\n- - uses: actions/{name}@{major}\n+ - uses: company-play/{name}@{major}\n```")),
                "{readme}"
            );
            assert!(readme.contains(&format!("This is {}, the {major} line", listed.tag)), "{readme}");
            assert!(readme.contains(&format!("`{}`", listed.stock)), "{readme}");
            let step = release.action.command();
            let chart = github::read_chart_text(&source_readme, &format!("bench-{step}")).unwrap();
            assert!(readme.contains(&format!("{RAW}/docs/bench-{step}-dark.svg")));
            assert!(readme.contains(&format!("{RAW}/docs/bench-{step}-light.svg\" alt=\"{chart}\"")), "{readme}");
            assert!(
                readme.starts_with("<a href=\"https://github.com/company-play/fast-artifact/blob/main/bench/README.md#numbers\">"),
                "{readme}"
            );
            assert!(readme.is_ascii() && readme.contains("Built by [Zipline]"), "{readme}");
        }
        fs::remove_dir_all(&out).unwrap();
        assert!(matches!(release(&repo, &out, &[]), Err(Error::Usage(_))));
    }
}
