//! The benchmark of fast-artifact against the stock actions it replaces.
//!
//! - [`inputs`]: the inputs, built once under a work directory from fixed seeds and pinned
//!   packages.
//! - [`arms`]: each input uploaded by the real stock upload and by fast-artifact through its
//!   action, then downloaded in all four pairings, against one in-process fake of GitHub's
//!   artifact side; or, with `--pack-only`, fast-artifact's packer alone at several settings.
//! - [`tree`]: what a download must leave, and the check that it did.
//! - [`results`]: the rows written as JSON, and the machine they were taken on.
//! - [`report`]: the Markdown report and the README's benchmark block, made from the rows.
//! - [`measure`]: a child's wall time and peak memory.
//! - [`github`]: one job of the `e2e` workflow, against GitHub itself, made into the published
//!   numbers and the README's chart.

pub mod arms;
pub mod github;
pub mod inputs;
pub mod launcher;
pub mod measure;
pub mod report;
pub mod results;
pub mod tree;

use std::path::PathBuf;

/// What can fail.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file operation failed.
    #[error("{what} {path} failed")]
    Io {
        /// The operation.
        what: &'static str,
        /// The path.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// A program could not be started or failed.
    #[error("{0}")]
    Program(String),
    /// A stock action could not be fetched or run.
    #[error(transparent)]
    Stock(#[from] stock::Error),
    /// The search of an input failed.
    #[error(transparent)]
    Search(#[from] ::inputs::Error),
    /// An input could not be listed for packing.
    #[error(transparent)]
    Entries(#[from] fast_artifact::Error),
    /// Packing failed.
    #[error(transparent)]
    Pack(#[from] pack::Error),
    /// A JSON file, results or a release's manifest, could not be read or written.
    #[error("the JSON file {path} could not be read or written")]
    Json {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: serde_json::Error,
    },
    /// A download left something other than the source.
    #[error("{arm} of {input} differs from the source: {mismatch}")]
    Mismatch {
        /// The arm.
        arm: String,
        /// The input.
        input: String,
        /// The first difference.
        mismatch: tree::Mismatch,
    },
    /// GitHub's API did not answer.
    #[error("asking GitHub for {url} failed")]
    Github {
        /// The request.
        url: String,
        /// Why.
        #[source]
        source: Box<ureq::Error>,
    },
    /// The run is not one the report can be made from.
    #[error("{0}")]
    Run(String),
    /// The README has no benchmark block to rewrite.
    #[error("{0}")]
    Readme(String),
    /// A command line the program does not take.
    #[error("{0}")]
    Usage(String),
    /// An action's `action.yml` is not in the shape a release's action is made from.
    #[error("{path}: {what}")]
    ActionFile {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        what: String,
    },
}

/// An [`Error::Io`] maker for `map_err`.
pub(crate) fn io(what: &'static str, path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.into();
    move |source| Error::Io { what, path, source }
}
