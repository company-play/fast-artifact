//! The download action's inputs, and which artifacts it downloads to where.
//!
//! Every failure the stock action reports is written as `Unable to download artifact(s): `
//! followed by the error's text ([`failure_message`]).
//!
//! Selection goes in two steps around the service: [`query`] says what to ask for (one name,
//! some ids, or the whole run's list), and [`select`] turns the answer into the artifacts to
//! fetch and the directory each lands in.

use releases::Behaviour;

use crate::Error;
use crate::js;
use crate::name_pattern::{EXPANSION_MAX, NamePattern};
use crate::workflow::{self, Env, Log, ProcessEnv};

/// What to do when a downloaded artifact's digest is not the one listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigestMismatch {
    /// Say nothing.
    Ignore,
    /// A plain line.
    Info,
    /// A warning.
    Warn,
    /// Fail once every download is done.
    Error,
}

/// Where to find artifacts of another run or repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindBy {
    /// `github-token`.
    pub token: String,
    /// The part of `repository` before the first `/`.
    pub owner: String,
    /// The part of `repository` between the first and second `/`.
    pub repo: String,
    /// `run-id` as `parseInt` reads it; `None` for `NaN`.
    pub run_id: Option<i64>,
}

/// The download action's inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadInputs {
    /// `name`: one artifact; empty for none.
    pub name: String,
    /// `artifact-ids`, as given: comma-separated ids; empty for none.
    pub artifact_ids: String,
    /// `path` made absolute: empty means `GITHUB_WORKSPACE` (or the working directory), and a
    /// leading `~` is replaced by the home directory. This is the `download-path` output.
    pub path: String,
    /// `pattern`: a minimatch pattern for artifact names; ignored with `name` or `artifact-ids`.
    pub pattern: String,
    /// `merge-multiple`, default false.
    pub merge_multiple: bool,
    /// `github-token`, `repository` and `run-id`, when a token is given.
    pub find_by: Option<FindBy>,
    /// `skip-decompress`, default false: keep a zip as it came. False where the release has no
    /// such input.
    pub skip_decompress: bool,
    /// `digest-mismatch`, default `error`. Where the release has no such input, a mismatch
    /// warns.
    pub digest_mismatch: DigestMismatch,
    /// The release the inputs were read as, which decides the rest of the download.
    pub behaviour: Behaviour,
}

impl DownloadInputs {
    /// Reads the inputs from the process environment, from the working directory, as the newest
    /// release does.
    pub fn from_env() -> Result<Self, Error> {
        let cwd = std::env::current_dir().map_err(|source| Error::Fs { op: "uv_cwd", path: String::new(), source })?;
        Self::read(&ProcessEnv, &cwd.to_string_lossy(), Behaviour::NEWEST)
    }

    /// Reads the inputs from `env` as the release `behaviour` reads them, relative paths taken
    /// from `cwd`.
    pub fn read(env: &(impl Env + ?Sized), cwd: &str, behaviour: Behaviour) -> Result<Self, Error> {
        let name = workflow::get_input(env, "name", "", false)?;
        let path = workflow::get_input(env, "path", "", false)?;
        let token = workflow::get_input(env, "github-token", "", false)?;
        let repository = workflow::get_input(env, "repository", &env.var("GITHUB_REPOSITORY").unwrap_or_default(), false)?;
        let run_id = js::parse_int(&workflow::get_input(env, "run-id", &env.var("GITHUB_RUN_ID").unwrap_or_default(), false)?, None);
        let pattern = workflow::get_input(env, "pattern", "", false)?;
        let merge_multiple = workflow::get_boolean_input(env, "merge-multiple", "false")?;
        let artifact_ids = workflow::get_input(env, "artifact-ids", "", false)?;
        let skip_decompress = behaviour.reads_skip_decompress() && workflow::get_boolean_input(env, "skip-decompress", "false")?;
        let digest_mismatch = if behaviour.reads_digest_mismatch() {
            match workflow::get_input(env, "digest-mismatch", "error", false)?.as_str() {
                "ignore" => DigestMismatch::Ignore,
                "info" => DigestMismatch::Info,
                "warn" => DigestMismatch::Warn,
                "error" | "" => DigestMismatch::Error,
                other => return Err(Error::DigestMismatchValue(other.to_owned())),
            }
        } else {
            DigestMismatch::Warn
        };
        let mut path = if path.is_empty() {
            env.var("GITHUB_WORKSPACE").filter(|workspace| !workspace.is_empty()).unwrap_or_else(|| cwd.to_owned())
        } else {
            path
        };
        if path.starts_with('~') {
            let home = env.var("HOME").filter(|home| !home.is_empty()).ok_or(Error::NoHome)?;
            path = path.replacen('~', &home, 1);
        }
        if !name.is_empty() && !artifact_ids.is_empty() {
            return Err(Error::NameAndIds);
        }
        let path = js::resolve(cwd, &path);
        let find_by = if token.is_empty() {
            None
        } else {
            let mut parts = repository.split('/');
            let (owner, repo) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
            if owner.is_empty() || repo.is_empty() {
                return Err(Error::Repository(repository));
            }
            Some(FindBy { token, owner: owner.to_owned(), repo: repo.to_owned(), run_id: run_id.map(js::to_i64) })
        };
        Ok(Self { name, artifact_ids, path, pattern, merge_multiple, find_by, skip_decompress, digest_mismatch, behaviour })
    }

    /// Whether `pattern` picks the artifacts: neither `name` nor `artifact-ids` is given and it
    /// is not empty.
    fn pattern_used(&self) -> bool {
        self.name.is_empty() && self.artifact_ids.is_empty() && !self.pattern.is_empty()
    }

    /// The `pattern` compiled as the release matches it.
    fn name_pattern(&self) -> Result<NamePattern, Error> {
        NamePattern::new(&self.pattern, self.behaviour.braces_escape_any_character())
    }

    /// What keeps fast-artifact from picking the artifacts the stock release picks, if anything:
    /// a `pattern` that picks them with syntax fast-artifact refuses (extglobs, POSIX classes, a
    /// brace sequence with a step of 0) or whose braces expand past the most patterns it expands
    /// to.
    pub fn pattern_uncovered(&self) -> Option<String> {
        if !self.pattern_used() {
            return None;
        }
        match self.name_pattern() {
            Err(Error::Unsupported { what, pattern }) => Some(format!("{what} in the pattern input '{pattern}'")),
            Ok(pattern) if pattern.capped() => {
                Some(format!("braces in the pattern input '{}' that expand past {EXPANSION_MAX} patterns", self.pattern))
            }
            Ok(_) | Err(_) => None,
        }
    }
}

/// The text the stock action fails with for `error`.
pub fn failure_message(error: &Error) -> String {
    format!("Unable to download artifact(s): {error}")
}

/// An artifact as the service lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    /// Its name.
    pub name: String,
    /// Its id.
    pub id: i64,
    /// Its size in bytes.
    pub size: u64,
    /// `sha256:<hex>` when the service has one.
    pub digest: Option<String>,
}

/// What to ask the service for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    /// The artifacts of this name (the service filters by name).
    ByName(String),
    /// The run's list, kept to these ids.
    ByIds(Vec<i64>),
    /// The run's list, kept to `pattern` if there is one.
    All,
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What to ask for, with the lines the stock action writes before asking.
pub fn query(inputs: &DownloadInputs, log: &mut Vec<Log>) -> Result<Query, Error> {
    if !inputs.name.is_empty() {
        log.push(Log::Info("Downloading single artifact".to_owned()));
        return Ok(Query::ByName(inputs.name.clone()));
    }
    if inputs.artifact_ids.is_empty() {
        return Ok(Query::All);
    }
    log.push(Log::Info("Downloading artifacts by ID".to_owned()));
    let listed: Vec<&str> = inputs.artifact_ids.split(',').map(js::trim).filter(|id| !id.is_empty()).collect();
    if listed.is_empty() {
        return Err(Error::NoArtifactIds);
    }
    let json: Vec<String> = listed.iter().map(|id| json_string(id)).collect();
    log.push(Log::Debug(format!("Parsed artifact IDs: [{}]", json.join(","))));
    let ids = listed
        .iter()
        .map(|id| js::parse_int(id, Some(10)).map(js::to_i64).ok_or_else(|| Error::ArtifactId((*id).to_owned())))
        .collect::<Result<_, _>>()?;
    Ok(Query::ByIds(ids))
}

/// `listArtifacts({ latest: true })`: the newest artifact of each name, newest first, and the
/// line the listing writes.
pub fn latest(mut artifacts: Vec<Artifact>, log: &mut Vec<Log>) -> Vec<Artifact> {
    artifacts.sort_by_key(|artifact| std::cmp::Reverse(artifact.id));
    let mut seen = std::collections::HashSet::new();
    artifacts.retain(|artifact| seen.insert(artifact.name.clone()));
    log.push(Log::Info(format!("Found {} artifact(s)", artifacts.len())));
    artifacts
}

/// An artifact to download and the directory it goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    /// The artifact.
    pub artifact: Artifact,
    /// The directory its files land in, created if missing.
    pub path: String,
}

/// The artifacts to download for `query`, given what the service answered: for
/// [`Query::ByName`] the artifacts it found by that name, for the others the run's list
/// through [`latest`].
pub fn select(inputs: &DownloadInputs, query: &Query, listed: Vec<Artifact>, log: &mut Vec<Log>) -> Result<Vec<Planned>, Error> {
    let artifacts = match query {
        Query::ByName(name) => {
            let mut found = listed;
            if found.is_empty() {
                return Err(Error::ArtifactNotFound(name.clone()));
            }
            if found.len() > 1 {
                found.sort_by_key(|artifact| std::cmp::Reverse(artifact.id));
                log.push(Log::Debug(format!("More than one artifact found for a single name, returning newest (id: {})", found[0].id)));
            }
            found.truncate(1);
            let artifact = &found[0];
            log.push(Log::Debug(format!("Found named artifact '{name}' (ID: {}, Size: {})", artifact.id, artifact.size)));
            found
        }
        Query::ByIds(ids) => {
            let found: Vec<Artifact> = listed.into_iter().filter(|artifact| ids.contains(&artifact.id)).collect();
            if found.is_empty() {
                return Err(Error::NoArtifactIdFound);
            }
            if found.len() < ids.len() {
                let missing: Vec<String> =
                    ids.iter().filter(|id| !found.iter().any(|artifact| artifact.id == **id)).map(ToString::to_string).collect();
                log.push(Log::Warning(format!("Could not find the following artifact IDs: {}", missing.join(", "))));
            }
            log.push(Log::Debug(format!("Found {} artifacts by ID", found.len())));
            found
        }
        Query::All => {
            let total = listed.len();
            log.push(Log::Debug(format!("Found {total} artifacts in run")));
            if inputs.pattern.is_empty() {
                log.push(Log::Info("No input name, artifact-ids or pattern filtered specified, downloading all artifacts".to_owned()));
                if !inputs.merge_multiple {
                    log.push(Log::Info("An extra directory with the artifact name will be created for each download".to_owned()));
                }
                listed
            } else {
                log.push(Log::Info(format!("Filtering artifacts by pattern '{}'", inputs.pattern)));
                let pattern = inputs.name_pattern()?;
                let kept: Vec<Artifact> = listed.into_iter().filter(|artifact| pattern.matches(&artifact.name)).collect();
                log.push(Log::Debug(format!("Filtered from {total} to {} artifacts", kept.len())));
                kept
            }
        }
    };
    if !artifacts.is_empty() {
        log.push(Log::Info("Preparing to download the following artifacts:".to_owned()));
        for artifact in &artifacts {
            log.push(Log::Info(format!(
                "- {} (ID: {}, Size: {}, Expected Digest: {})",
                artifact.name,
                artifact.id,
                artifact.size,
                artifact.digest.as_deref().unwrap_or("undefined")
            )));
        }
    }
    let lone = artifacts.len() == 1 && inputs.behaviour.lone_artifact_into_path();
    let one_directory = matches!(query, Query::ByName(_)) || inputs.merge_multiple || lone;
    Ok(artifacts
        .into_iter()
        .map(|artifact| {
            let path = if one_directory { inputs.path.clone() } else { js::join(&inputs.path, &artifact.name) };
            Planned { artifact, path }
        })
        .collect())
}

/// Whether a download whose bytes hash to `sha256_hex` mismatches the listed `expected` digest;
/// an artifact listed without one is not checked.
pub fn digest_mismatched(expected: Option<&str>, sha256_hex: &str) -> bool {
    expected.is_some_and(|expected| !expected.is_empty() && expected != format!("sha256:{sha256_hex}"))
}

impl DigestMismatch {
    /// The line written for a mismatch of the artifact `name`, if any.
    pub fn line(self, name: &str) -> Option<Log> {
        let text = format!("Artifact '{name}' digest validation failed. Please verify the integrity of the artifact.");
        match self {
            Self::Info => Some(Log::Info(text)),
            Self::Warn => Some(Log::Warning(text)),
            Self::Ignore | Self::Error => None,
        }
    }

    /// The failure once all downloads are done, if mismatches fail the step.
    pub fn failure(self, mismatched: &[String]) -> Option<Error> {
        (self == Self::Error && !mismatched.is_empty()).then(|| Error::Digest(mismatched.to_vec()))
    }
}

/// The lines after every download finished.
pub fn finished(count: usize) -> [Log; 2] {
    [Log::Info(format!("Total of {count} artifact(s) downloaded")), Log::Info("Download artifact has finished successfully".to_owned())]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(env: &[(&str, &str)]) -> Result<DownloadInputs, Error> {
        DownloadInputs::read(env, "/cwd", Behaviour::NEWEST)
    }

    fn read_as(env: &[(&str, &str)], version: &str) -> DownloadInputs {
        DownloadInputs::read(env, "/cwd", Behaviour::of(releases::release(releases::Action::Download, version).unwrap())).unwrap()
    }

    #[test]
    fn a_release_before_v8_reads_neither_skip_decompress_nor_digest_mismatch() {
        let env = [("INPUT_SKIP-DECOMPRESS", "maybe"), ("INPUT_DIGEST-MISMATCH", "loud")];
        let inputs = read_as(&env, "7.0.0");
        assert!(!inputs.skip_decompress);
        assert_eq!(inputs.digest_mismatch, DigestMismatch::Warn, "a mismatch warns");
        assert!(matches!(read(&env), Err(Error::NotBoolean(_))));
    }

    #[test]
    fn v4_puts_a_lone_artifact_in_a_directory_of_its_name() {
        let listed = vec![artifact("x", 2), artifact("y", 1)];
        let env = [("INPUT_PATH", "/d"), ("INPUT_PATTERN", "x*")];
        let plan = select(&read_as(&env, "4.3.0"), &Query::All, listed.clone(), &mut Vec::new()).unwrap();
        assert_eq!(plan, [Planned { artifact: artifact("x", 2), path: "/d/x".into() }]);
        let plan = select(&read_as(&env, "5.0.0"), &Query::All, listed, &mut Vec::new()).unwrap();
        assert_eq!(plan, [Planned { artifact: artifact("x", 2), path: "/d".into() }]);
    }

    #[test]
    fn a_pattern_fast_artifact_cannot_match_as_stock_is_named() {
        let uncovered = |env: &[(&str, &str)]| read(env).unwrap().pattern_uncovered();
        assert_eq!(uncovered(&[("INPUT_PATTERN", "build-*")]), None);
        assert_eq!(uncovered(&[("INPUT_PATTERN", "@(a|b)")]).unwrap(), "extglob groups in the pattern input '@(a|b)'");
        assert!(uncovered(&[("INPUT_PATTERN", "[[:alpha:]]*")]).unwrap().starts_with("POSIX "));
        assert!(uncovered(&[("INPUT_PATTERN", "v{1..9..0}")]).unwrap().starts_with("a brace sequence with a step of 0 "));
        assert_eq!(
            uncovered(&[("INPUT_PATTERN", "v{1..200000}")]).unwrap(),
            "braces in the pattern input 'v{1..200000}' that expand past 100000 patterns"
        );
        assert_eq!(uncovered(&[("INPUT_PATTERN", "@(a|b)"), ("INPUT_NAME", "a")]), None, "a pattern beside a name is not read");
        assert_eq!(uncovered(&[("INPUT_PATTERN", "@(a|b)"), ("INPUT_ARTIFACT-IDS", "1")]), None);
    }

    fn artifact(name: &str, id: i64) -> Artifact {
        Artifact { name: name.to_owned(), id, size: 10, digest: None }
    }

    #[test]
    fn the_path_defaults_to_the_workspace_and_resolves() {
        assert_eq!(read(&[("GITHUB_WORKSPACE", "/ws")]).unwrap().path, "/ws");
        assert_eq!(read(&[]).unwrap().path, "/cwd");
        assert_eq!(read(&[("INPUT_PATH", "out/../dist/")]).unwrap().path, "/cwd/dist");
        // Only the first `~` is replaced, wherever the next `/` is.
        assert_eq!(read(&[("INPUT_PATH", "~x/~"), ("HOME", "/home/u")]).unwrap().path, "/home/ux/~");
    }

    #[test]
    fn inputs_fail_in_the_stock_order() {
        let error = read(&[("INPUT_MERGE-MULTIPLE", "1"), ("INPUT_DIGEST-MISMATCH", "loud")]).unwrap_err();
        assert!(matches!(error, Error::NotBoolean(name) if name == "merge-multiple"));
        let error = read(&[("INPUT_DIGEST-MISMATCH", "loud"), ("INPUT_NAME", "a"), ("INPUT_ARTIFACT-IDS", "1")]).unwrap_err();
        assert_eq!(error.to_string(), "Invalid value for 'digest-mismatch': 'loud'. Valid options are: ignore, info, warn, error");
        let error = read(&[("INPUT_NAME", "a"), ("INPUT_ARTIFACT-IDS", "1")]).unwrap_err();
        assert_eq!(
            failure_message(&error),
            "Unable to download artifact(s): Inputs 'name' and 'artifact-ids' cannot be used together. Please specify only one."
        );
    }

    #[test]
    fn a_token_takes_owner_and_repo_from_repository() {
        let inputs = read(&[("INPUT_GITHUB-TOKEN", "t"), ("GITHUB_REPOSITORY", "o/r/extra"), ("GITHUB_RUN_ID", "42x")]).unwrap();
        assert_eq!(inputs.find_by, Some(FindBy { token: "t".into(), owner: "o".into(), repo: "r".into(), run_id: Some(42) }));
        let error = read(&[("INPUT_GITHUB-TOKEN", "t"), ("INPUT_REPOSITORY", "solo")]).unwrap_err();
        assert_eq!(error.to_string(), "Invalid repository: 'solo'. Must be in format owner/repo");
        assert_eq!(read(&[("INPUT_REPOSITORY", "solo")]).unwrap().find_by, None);
    }

    #[test]
    fn ids_are_split_trimmed_and_read_as_numbers() {
        let inputs = read(&[("INPUT_ARTIFACT-IDS", " 12, 7abc ,,")]).unwrap();
        let mut log = Vec::new();
        assert_eq!(query(&inputs, &mut log).unwrap(), Query::ByIds(vec![12, 7]));
        assert_eq!(log, [Log::Info("Downloading artifacts by ID".into()), Log::Debug("Parsed artifact IDs: [\"12\",\"7abc\"]".into())]);
        let inputs = read(&[("INPUT_ARTIFACT-IDS", " , ")]).unwrap();
        assert!(matches!(query(&inputs, &mut log), Err(Error::NoArtifactIds)));
        let inputs = read(&[("INPUT_ARTIFACT-IDS", "1,x")]).unwrap();
        assert_eq!(query(&inputs, &mut log).unwrap_err().to_string(), "Invalid artifact ID: 'x'. Must be a number.");
    }

    #[test]
    fn latest_keeps_the_newest_of_each_name() {
        let mut log = Vec::new();
        let kept = latest(vec![artifact("a", 1), artifact("b", 2), artifact("a", 3)], &mut log);
        assert_eq!(kept, [artifact("a", 3), artifact("b", 2)]);
        assert_eq!(log, [Log::Info("Found 2 artifact(s)".into())]);
    }

    #[test]
    fn by_name_takes_the_newest_into_the_path_itself() {
        let inputs = read(&[("INPUT_NAME", "a"), ("INPUT_PATH", "/d")]).unwrap();
        let mut log = Vec::new();
        let plan = select(&inputs, &Query::ByName("a".into()), vec![artifact("a", 1), artifact("a", 5)], &mut log).unwrap();
        assert_eq!(plan, [Planned { artifact: artifact("a", 5), path: "/d".into() }]);
        assert_eq!(log[0], Log::Debug("More than one artifact found for a single name, returning newest (id: 5)".into()));
        assert_eq!(log.last(), Some(&Log::Info("- a (ID: 5, Size: 10, Expected Digest: undefined)".into())));
        let error = select(&inputs, &Query::ByName("a".into()), vec![], &mut log).unwrap_err();
        assert!(error.to_string().starts_with("Artifact not found for name: a\n        Please ensure"));
    }

    #[test]
    fn several_artifacts_get_a_directory_each_unless_merged() {
        let listed = vec![artifact("x", 2), artifact("y", 1)];
        let inputs = read(&[("INPUT_PATH", "/d")]).unwrap();
        let mut log = Vec::new();
        let plan = select(&inputs, &Query::All, listed.clone(), &mut log).unwrap();
        assert_eq!(plan.iter().map(|planned| planned.path.as_str()).collect::<Vec<_>>(), ["/d/x", "/d/y"]);
        assert_eq!(log[1], Log::Info("No input name, artifact-ids or pattern filtered specified, downloading all artifacts".into()));
        assert_eq!(log[2], Log::Info("An extra directory with the artifact name will be created for each download".into()));
        let inputs = read(&[("INPUT_PATH", "/d"), ("INPUT_MERGE-MULTIPLE", "true")]).unwrap();
        let plan = select(&inputs, &Query::All, listed.clone(), &mut log).unwrap();
        assert!(plan.iter().all(|planned| planned.path == "/d"));
        // One artifact left after the pattern lands in the path itself.
        let inputs = read(&[("INPUT_PATH", "/d"), ("INPUT_PATTERN", "x*")]).unwrap();
        let mut log = Vec::new();
        let plan = select(&inputs, &Query::All, listed, &mut log).unwrap();
        assert_eq!(plan, [Planned { artifact: artifact("x", 2), path: "/d".into() }]);
        assert_eq!(log[1], Log::Info("Filtering artifacts by pattern 'x*'".into()));
        assert_eq!(log[2], Log::Debug("Filtered from 2 to 1 artifacts".into()));
    }

    #[test]
    fn missing_ids_warn_and_none_found_fails() {
        let inputs = read(&[("INPUT_PATH", "/d")]).unwrap();
        let mut log = Vec::new();
        let plan = select(&inputs, &Query::ByIds(vec![2, 9]), vec![artifact("x", 2), artifact("y", 1)], &mut log).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(log[0], Log::Warning("Could not find the following artifact IDs: 9".into()));
        assert!(matches!(select(&inputs, &Query::ByIds(vec![9]), vec![artifact("x", 2)], &mut log), Err(Error::NoArtifactIdFound)));
        // A repeated id counts twice, so the warning lists nothing.
        let mut log = Vec::new();
        select(&inputs, &Query::ByIds(vec![2, 2]), vec![artifact("x", 2)], &mut log).unwrap();
        assert_eq!(log[0], Log::Warning("Could not find the following artifact IDs: ".into()));
    }

    #[test]
    fn digests_compare_with_their_prefix() {
        assert!(!digest_mismatched(Some("sha256:ab"), "ab"));
        assert!(digest_mismatched(Some("sha256:ab"), "cd"));
        assert!(!digest_mismatched(None, "cd"));
        assert_eq!(
            DigestMismatch::Warn.line("a"),
            Some(Log::Warning("Artifact 'a' digest validation failed. Please verify the integrity of the artifact.".into()))
        );
        let error = DigestMismatch::Error.failure(&["a".into(), "b".into()]).unwrap();
        assert_eq!(
            error.to_string(),
            "Digest validation failed for artifact(s): a, b. Use 'digest-mismatch: warn' to continue on mismatch."
        );
        assert!(DigestMismatch::Warn.failure(&["a".into()]).is_none());
    }
}
