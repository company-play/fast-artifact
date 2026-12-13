//! What the stock `actions/upload-artifact` and `actions/download-artifact` do with their
//! inputs, ported so fast-artifact chooses the same files, names them the same in the zip,
//! picks the same artifacts and says the same things.
//!
//! - [`upload`] and [`download`]: the inputs, read from `INPUT_*` as the runner sets them.
//! - [`search`]: the files a `path` input uploads and the directory their names start from.
//! - [`zip`]: the names those files get in the zip, and the name and path checks.
//! - [`retention`]: when an artifact expires.
//! - [`workflow`]: outputs and workflow commands (`::warning::` and the rest).
//!
//! Only Linux and macOS runners are covered; the Windows rules of the stock code are left out.

pub mod download;
mod glob;
pub mod js;
mod minimatch;
mod name_pattern;
pub mod retention;
pub mod search;
mod segment;
pub mod upload;
pub mod workflow;
pub mod zip;

pub use search::{SearchOptions, SearchResult, search};
pub use workflow::{Env, Log, ProcessEnv};
pub use zip::{ZipEntry, zip_entries};

use std::io;

/// What can fail. The text of each is the text the stock actions show for the same failure.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A required input is empty.
    #[error("Input required and not supplied: {0}")]
    Required(String),
    /// A boolean input is not one of the six YAML spellings.
    #[error(
        "Input does not meet YAML 1.2 \"Core Schema\" specification: {0}\nSupport boolean input list: `true | True | TRUE | false | False | FALSE`"
    )]
    NotBoolean(String),
    /// The `GITHUB_OUTPUT` file is named but missing.
    #[error("Missing file at path: {0}")]
    MissingOutputFile(String),
    /// An output name holds the delimiter chosen for it.
    #[error("Unexpected input: name should not contain the delimiter \"{0}\"")]
    DelimiterInName(String),
    /// An output value holds the delimiter chosen for it.
    #[error("Unexpected input: value should not contain the delimiter \"{0}\"")]
    DelimiterInValue(String),
    /// A file operation failed; `op` is the call, as Node names it.
    #[error("{source}, {op} '{path}'")]
    Fs {
        /// The call: `stat`, `lstat`, `scandir`, `realpath`, `open`.
        op: &'static str,
        /// The path it was given.
        path: String,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// A search pattern holds a `.` or `..` part.
    #[error("Invalid pattern '{0}'. Relative pathing '.' and '..' is not allowed.")]
    RelativePattern(String),
    /// A search pattern is only `!`.
    #[error("pattern cannot be empty")]
    EmptyPattern,
    /// `HOME` is not set and a pattern starts with `~`.
    #[error("Unable to determine HOME directory")]
    NoHome,
    /// `HOME` is not an absolute path.
    #[error("Expected HOME directory to be a rooted path. Actual '{0}'")]
    HomeNotRooted(String),
    /// The artifact name is empty.
    #[error("Provided artifact name input during validation is empty")]
    EmptyArtifactName,
    /// The artifact name holds a character the service refuses.
    #[error(
        "The artifact name is not valid: {name}. Contains the following character: {what}\n          \nInvalid characters include: {all}\n          \nThese characters are not allowed in the artifact name due to limitations with certain file systems such as NTFS. To maintain file system agnostic behavior, these characters are intentionally not allowed to prevent potential problems with downloads on different file systems."
    )]
    ArtifactName {
        /// The name.
        name: String,
        /// The character, as the stock list describes it.
        what: &'static str,
        /// Every refused character, as the stock list describes them.
        all: String,
    },
    /// A file's path in the zip is empty.
    #[error("Provided file path input during validation is empty")]
    EmptyFilePath,
    /// A file's path in the zip holds a character the service refuses.
    #[error(
        "The path for one of the files in artifact is not valid: {path}. Contains the following character: {what}\n          \nInvalid characters include: {all}\n          \nThe following characters are not allowed in files that are uploaded due to limitations with certain file systems such as NTFS. To maintain file system agnostic behavior, these characters are intentionally not allowed to prevent potential problems with downloads on different file systems.\n          "
    )]
    FilePath {
        /// The path, from the root directory, with its leading `/`.
        path: String,
        /// The character, as the stock list describes it.
        what: &'static str,
        /// Every refused character, as the stock list describes them.
        all: String,
    },
    /// The root directory does not exist.
    #[error("The provided rootDirectory {0} does not exist")]
    RootMissing(String),
    /// The root directory is not a directory.
    #[error("The provided rootDirectory {0} is not a valid directory")]
    RootNotDirectory(String),
    /// A file is outside the root directory.
    #[error("The rootDirectory: {root} is not a parent directory of the file: {file}")]
    NotUnderRoot {
        /// The root directory.
        root: String,
        /// The file.
        file: String,
    },
    /// A listed file is gone.
    #[error("File {0} does not exist")]
    FileMissing(String),
    /// A compression level zlib refuses; the stock action fails in its compressor with this text.
    #[error(
        "The value of \"options.level\" is out of range. It must be >= -1 and <= 9. Received {0}"
    )]
    LevelOutOfRange(i64),
    /// An expiry past what a date holds.
    #[error("retention-days {0} puts the expiry past the dates a timestamp holds")]
    RetentionOutOfRange(i64),
    /// `GITHUB_REPOSITORY` is not set, so the artifact URL has no repository.
    #[error("context.repo requires a GITHUB_REPOSITORY environment variable like 'owner/repo'")]
    NoRepository,
    /// `digest-mismatch` is not one of its four values.
    #[error(
        "Invalid value for 'digest-mismatch': '{0}'. Valid options are: ignore, info, warn, error"
    )]
    DigestMismatchValue(String),
    /// Both `name` and `artifact-ids` are given.
    #[error("Inputs 'name' and 'artifact-ids' cannot be used together. Please specify only one.")]
    NameAndIds,
    /// `repository` is not `owner/repo` while a token is given.
    #[error("Invalid repository: '{0}'. Must be in format owner/repo")]
    Repository(String),
    /// `artifact-ids` holds only commas and spaces.
    #[error("No valid artifact IDs provided in 'artifact-ids' input")]
    NoArtifactIds,
    /// An entry of `artifact-ids` does not start with a number.
    #[error("Invalid artifact ID: '{0}'. Must be a number.")]
    ArtifactId(String),
    /// None of `artifact-ids` is an artifact of the run.
    #[error("None of the provided artifact IDs were found")]
    NoArtifactIdFound,
    /// No artifact has the name asked for.
    #[error(
        "Artifact not found for name: {0}\n        Please ensure that your artifact is not expired and the artifact was uploaded using a compatible version of toolkit/upload-artifact.\n        For more information, visit the GitHub Artifacts FAQ: https://github.com/actions/toolkit/blob/main/packages/artifact/docs/faq.md"
    )]
    ArtifactNotFound(String),
    /// Downloaded artifacts whose digest is not the one listed, with `digest-mismatch: error`.
    #[error(
        "Digest validation failed for artifact(s): {}. Use 'digest-mismatch: warn' to continue on mismatch.",
        .0.join(", ")
    )]
    Digest(Vec<String>),
    /// A `pattern` input longer than minimatch takes.
    #[error("pattern is too long")]
    PatternTooLong,
    /// A `pattern` input using minimatch syntax fast-artifact does not implement.
    #[error("fast-artifact does not support {what} in the pattern input: '{pattern}'")]
    Unsupported {
        /// The syntax.
        what: &'static str,
        /// The pattern.
        pattern: String,
    },
    /// Random bytes for an output delimiter could not be read.
    #[error("reading random bytes for the output delimiter failed")]
    Random(#[source] io::Error),
    /// The `GITHUB_OUTPUT` file could not be written.
    #[error("writing the output file {path} failed")]
    Output {
        /// The file.
        path: String,
        /// Why.
        #[source]
        source: io::Error,
    },
}
