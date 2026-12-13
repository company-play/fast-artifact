//! The upload action's inputs and what it says around its search.
//!
//! Inputs are read in the stock order. A missing `path` or a boolean input that is not a YAML
//! boolean stops the step. A bad `if-no-files-found`, `retention-days` or `compression-level`
//! does not: the stock action marks the step failed and uploads anyway, so those come back in
//! [`UploadInputs::failures`] for the command to write first and carry on.

use crate::Error;
use crate::js;
use crate::search::SearchResult;
use crate::workflow::{self, Env, Log, ProcessEnv};

/// What to do when the search finds nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfNoFilesFound {
    /// Warn and succeed.
    Warn,
    /// Fail.
    Error,
    /// Write a plain line and succeed.
    Ignore,
}

/// Names that look up a member of every JavaScript object, so the stock enum lookup finds
/// something for them and reports nothing.
const OBJECT_MEMBERS: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

/// The upload action's inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadInputs {
    /// `name`, default `artifact`; with `archive: false` the file's own name is used instead.
    pub name: String,
    /// `path`, required: the search patterns, one a line.
    pub path: String,
    /// `if-no-files-found`, default `warn`; `None` when the value is not one of the three, in
    /// which case finding nothing writes nothing.
    pub if_no_files_found: Option<IfNoFilesFound>,
    /// `retention-days`; `None` when empty, 0 or not a number: the repository's setting.
    pub retention_days: Option<i64>,
    /// `compression-level`, default 6; `None` when empty or not a number: zlib's default, 6.
    pub compression_level: Option<i64>,
    /// `overwrite`, default false: delete an artifact of this `name` first.
    pub overwrite: bool,
    /// `include-hidden-files`, default false.
    pub include_hidden_files: bool,
    /// `archive`, default true: false uploads one file as it is, unzipped.
    pub archive: bool,
    /// Messages for `core.setFailed`, in order, after which the stock action carries on.
    pub failures: Vec<String>,
}

impl UploadInputs {
    /// Reads the inputs from the process environment.
    pub fn from_env() -> Result<Self, Error> {
        Self::read(&ProcessEnv)
    }

    /// Reads the inputs from `env`.
    pub fn read(env: &(impl Env + ?Sized)) -> Result<Self, Error> {
        let name = workflow::get_input(env, "name", "artifact", false)?;
        let path = workflow::get_input(env, "path", "", true)?;
        let overwrite = workflow::get_boolean_input(env, "overwrite", "false")?;
        let include_hidden_files =
            workflow::get_boolean_input(env, "include-hidden-files", "false")?;
        let archive = workflow::get_boolean_input(env, "archive", "true")?;
        let mut failures = Vec::new();
        let behaviour = workflow::get_input(env, "if-no-files-found", "warn", false)?;
        let if_no_files_found = match behaviour.as_str() {
            "warn" => Some(IfNoFilesFound::Warn),
            "error" => Some(IfNoFilesFound::Error),
            "ignore" => Some(IfNoFilesFound::Ignore),
            other => {
                if !OBJECT_MEMBERS.contains(&other) {
                    failures.push(format!("Unrecognized if-no-files-found input. Provided: {other}. Available options: warn,error,ignore"));
                }
                None
            }
        };
        let mut retention_days = None;
        let retention = workflow::get_input(env, "retention-days", "", false)?;
        if !retention.is_empty() {
            match js::parse_int(&retention, None) {
                Some(days) => retention_days = Some(js::to_i64(days)).filter(|days| *days != 0),
                None => failures.push("Invalid retention-days".to_owned()),
            }
        }
        let mut compression_level = None;
        let level = workflow::get_input(env, "compression-level", "6", false)?;
        if !level.is_empty() {
            match js::parse_int(&level, None) {
                Some(level) => {
                    let level = js::to_i64(level);
                    if !(0..=9).contains(&level) {
                        failures.push("Invalid compression-level. Valid values are 0-9".to_owned());
                    }
                    compression_level = Some(level);
                }
                None => failures.push("Invalid compression-level".to_owned()),
            }
        }
        Ok(Self {
            name,
            path,
            if_no_files_found,
            retention_days,
            compression_level,
            overwrite,
            include_hidden_files,
            archive,
            failures,
        })
    }

    /// The level the stock zip writer compresses at: 0 stores, -1 is zlib's default (6), and a
    /// level zlib refuses fails as it fails in the stock compressor.
    pub fn zlib_level(&self) -> Result<u8, Error> {
        match self.compression_level {
            None | Some(-1) => Ok(6),
            Some(level) => u8::try_from(level)
                .ok()
                .filter(|level| *level <= 9)
                .ok_or(Error::LevelOutOfRange(level)),
        }
    }
}

/// The lines the stock action writes once the search is done, and whether it goes on to upload.
pub fn search_outcome(inputs: &UploadInputs, result: &SearchResult) -> (Vec<Log>, bool) {
    let count = result.files_to_upload.len();
    if count == 0 {
        let text = format!(
            "No files were found with the provided path: {}. No artifacts will be uploaded.",
            inputs.path
        );
        let line = match inputs.if_no_files_found {
            Some(IfNoFilesFound::Warn) => Some(Log::Warning(text)),
            Some(IfNoFilesFound::Error) => Some(Log::Failed(text)),
            Some(IfNoFilesFound::Ignore) => Some(Log::Info(text)),
            None => None,
        };
        return (line.into_iter().collect(), false);
    }
    let plural = if count == 1 { "" } else { "s" };
    let mut log = vec![
        Log::Info(format!(
            "With the provided path, there will be {count} file{plural} uploaded"
        )),
        Log::Debug(format!(
            "Root artifact directory is {}",
            result.root_directory
        )),
    ];
    if !inputs.archive && count > 1 {
        log.push(Log::Failed(format!(
            "When 'archive' is set to false, only a single file can be uploaded. Found {count} files to upload."
        )));
        return (log, false);
    }
    (log, true)
}

/// The artifact's name: the `name` input, or with `archive: false` the file's own name.
pub fn artifact_name(inputs: &UploadInputs, result: &SearchResult) -> String {
    match result.files_to_upload.first() {
        Some(file) if !inputs.archive => js::basename(file).to_owned(),
        _ => inputs.name.clone(),
    }
}

/// The name of the uploaded blob, as the `Uploading artifact: ...` line gives it.
pub fn artifact_file_name(inputs: &UploadInputs, result: &SearchResult) -> String {
    if inputs.archive {
        format!("{}.zip", inputs.name)
    } else {
        artifact_name(inputs, result)
    }
}

/// The `artifact-url` output: `{server}/{owner}/{repo}/actions/runs/{run id}/artifacts/{id}`.
pub fn artifact_url(env: &(impl Env + ?Sized), id: i64) -> Result<String, Error> {
    let server = env
        .var("GITHUB_SERVER_URL")
        .unwrap_or_else(|| "https://github.com".to_owned());
    let repository = env
        .var("GITHUB_REPOSITORY")
        .filter(|repository| !repository.is_empty())
        .ok_or(Error::NoRepository)?;
    let mut parts = repository.split('/');
    let owner = parts.next().unwrap_or_default();
    let repo = parts.next().unwrap_or("undefined");
    let run = js::number_to_string(js::parse_int(
        &env.var("GITHUB_RUN_ID")
            .unwrap_or_else(|| "undefined".to_owned()),
        Some(10),
    ));
    Ok(format!(
        "{server}/{owner}/{repo}/actions/runs/{run}/artifacts/{id}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(env: &[(&str, &str)]) -> Result<UploadInputs, Error> {
        UploadInputs::read(env)
    }

    #[test]
    fn defaults_fill_inputs_the_runner_did_not_set() {
        let inputs = read(&[("INPUT_PATH", "dist")]).unwrap();
        assert_eq!(inputs.name, "artifact");
        assert_eq!(inputs.if_no_files_found, Some(IfNoFilesFound::Warn));
        assert_eq!(
            (inputs.retention_days, inputs.compression_level),
            (None, Some(6))
        );
        assert!(!inputs.overwrite && !inputs.include_hidden_files && inputs.archive);
        assert!(inputs.failures.is_empty());
    }

    #[test]
    fn path_is_required_and_read_before_the_booleans() {
        let error = read(&[("INPUT_PATH", ""), ("INPUT_OVERWRITE", "yes")]).unwrap_err();
        assert_eq!(error.to_string(), "Input required and not supplied: path");
        let error = read(&[
            ("INPUT_PATH", "x"),
            ("INPUT_OVERWRITE", "yes"),
            ("INPUT_ARCHIVE", "no"),
        ])
        .unwrap_err();
        assert!(matches!(error, Error::NotBoolean(name) if name == "overwrite"));
    }

    #[test]
    fn bad_soft_inputs_fail_the_step_but_carry_on() {
        let env = [
            ("INPUT_PATH", "x"),
            ("INPUT_IF-NO-FILES-FOUND", "fail"),
            ("INPUT_RETENTION-DAYS", "soon"),
            ("INPUT_COMPRESSION-LEVEL", "12"),
        ];
        let inputs = read(&env).unwrap();
        assert_eq!(inputs.if_no_files_found, None);
        assert_eq!(inputs.retention_days, None);
        assert_eq!(inputs.compression_level, Some(12));
        assert_eq!(
            inputs.failures,
            [
                "Unrecognized if-no-files-found input. Provided: fail. Available options: warn,error,ignore",
                "Invalid retention-days",
                "Invalid compression-level. Valid values are 0-9",
            ]
        );
        assert_eq!(
            inputs.zlib_level().unwrap_err().to_string(),
            "The value of \"options.level\" is out of range. It must be >= -1 and <= 9. Received 12"
        );
        let inputs = read(&[
            ("INPUT_PATH", "x"),
            ("INPUT_COMPRESSION-LEVEL", "fast"),
            ("INPUT_IF-NO-FILES-FOUND", "toString"),
        ])
        .unwrap();
        assert_eq!(inputs.failures, ["Invalid compression-level"]);
        assert_eq!(inputs.zlib_level().unwrap(), 6);
    }

    #[test]
    fn numbers_are_read_as_parse_int_reads_them() {
        let inputs = read(&[
            ("INPUT_PATH", "x"),
            ("INPUT_RETENTION-DAYS", "7 days"),
            ("INPUT_COMPRESSION-LEVEL", "0x9"),
        ])
        .unwrap();
        assert_eq!(
            (inputs.retention_days, inputs.compression_level),
            (Some(7), Some(9))
        );
        let inputs = read(&[
            ("INPUT_PATH", "x"),
            ("INPUT_RETENTION-DAYS", "0"),
            ("INPUT_COMPRESSION-LEVEL", "-1"),
        ])
        .unwrap();
        assert_eq!(inputs.retention_days, None);
        assert_eq!(
            inputs.failures,
            ["Invalid compression-level. Valid values are 0-9"]
        );
        assert_eq!(inputs.zlib_level().unwrap(), 6);
    }

    fn result(files: &[&str]) -> SearchResult {
        SearchResult {
            files_to_upload: files.iter().map(|file| (*file).to_owned()).collect(),
            root_directory: "/w".to_owned(),
            log: Vec::new(),
        }
    }

    #[test]
    fn finding_nothing_follows_if_no_files_found() {
        let mut inputs = read(&[("INPUT_PATH", "out/")]).unwrap();
        let text =
            "No files were found with the provided path: out/. No artifacts will be uploaded."
                .to_owned();
        assert_eq!(
            search_outcome(&inputs, &result(&[])),
            (vec![Log::Warning(text.clone())], false)
        );
        inputs.if_no_files_found = Some(IfNoFilesFound::Error);
        assert_eq!(
            search_outcome(&inputs, &result(&[])),
            (vec![Log::Failed(text.clone())], false)
        );
        inputs.if_no_files_found = Some(IfNoFilesFound::Ignore);
        assert_eq!(
            search_outcome(&inputs, &result(&[])),
            (vec![Log::Info(text)], false)
        );
        inputs.if_no_files_found = None;
        assert_eq!(search_outcome(&inputs, &result(&[])), (vec![], false));
    }

    #[test]
    fn finding_files_counts_them_and_archive_false_takes_one() {
        let mut inputs = read(&[("INPUT_PATH", "x")]).unwrap();
        let (log, upload) = search_outcome(&inputs, &result(&["/w/a"]));
        assert!(upload);
        assert_eq!(
            log[0],
            Log::Info("With the provided path, there will be 1 file uploaded".to_owned())
        );
        assert_eq!(
            log[1],
            Log::Debug("Root artifact directory is /w".to_owned())
        );
        inputs.archive = false;
        let (log, upload) = search_outcome(&inputs, &result(&["/w/a", "/w/b"]));
        assert!(!upload);
        assert_eq!(
            log[0],
            Log::Info("With the provided path, there will be 2 files uploaded".to_owned())
        );
        assert_eq!(log[2], Log::Failed("When 'archive' is set to false, only a single file can be uploaded. Found 2 files to upload.".to_owned()));
        assert_eq!(
            artifact_name(&inputs, &result(&["/w/report.html"])),
            "report.html"
        );
        assert_eq!(
            artifact_file_name(&inputs, &result(&["/w/report.html"])),
            "report.html"
        );
        inputs.archive = true;
        assert_eq!(
            artifact_file_name(&inputs, &result(&["/w/report.html"])),
            "artifact.zip"
        );
    }

    #[test]
    fn the_artifact_url_is_built_from_the_run() {
        let env = [
            ("GITHUB_SERVER_URL", "https://github.com"),
            ("GITHUB_REPOSITORY", "o/r"),
            ("GITHUB_RUN_ID", "123"),
        ];
        assert_eq!(
            artifact_url(&env[..], 9).unwrap(),
            "https://github.com/o/r/actions/runs/123/artifacts/9"
        );
        let env = [("GITHUB_REPOSITORY", "solo")];
        assert_eq!(
            artifact_url(&env[..], 9).unwrap(),
            "https://github.com/solo/undefined/actions/runs/NaN/artifacts/9"
        );
        assert!(matches!(artifact_url(&[][..], 9), Err(Error::NoRepository)));
    }
}
