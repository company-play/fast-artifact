//! The stock `actions/upload-artifact` and `actions/download-artifact`, unmodified: fetched at a
//! pinned release ([`fetch`]), read from their `action.yml` ([`Action`]) and run by Node with the
//! environment a runner gives a JavaScript action ([`Job`]), against a fake of GitHub's artifact
//! side.
//!
//! Tests take both actions from [`ready`], which says why and gives `None` when `node` is not
//! installed or GitHub cannot be reached.

mod action;
mod fetch;
mod job;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub use action::{Action, Input};
pub use fetch::fetch;
pub use job::{Job, Ran, runtime_token};

/// A stock action at a pinned release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pinned {
    /// The repository under `actions/`.
    pub repo: &'static str,
    /// The release tag.
    pub tag: &'static str,
    /// The commit the tag names.
    pub commit: &'static str,
}

/// `actions/upload-artifact`, the newest release.
pub const UPLOAD: Pinned = Pinned { repo: "upload-artifact", tag: "v7.0.2", commit: "cf430e030ddbb5b0abf93d22962f4752f3646cd9" };

/// `actions/download-artifact`, the newest release.
pub const DOWNLOAD: Pinned = Pinned { repo: "download-artifact", tag: "v8.0.2", commit: "9000827ccba6bdab643e8b6fd33ac0654aef8333" };

/// Every pinned action.
pub const PINNED: [Pinned; 2] = [UPLOAD, DOWNLOAD];

/// Where GitHub serves a tag's tarball.
pub const CODELOAD: &str = "https://codeload.github.com";

impl Pinned {
    /// The tarball of the tag at `base`, a host like [`CODELOAD`].
    pub fn url(&self, base: &str) -> String {
        format!("{base}/actions/{}/tar.gz/refs/tags/{}", self.repo, self.tag)
    }

    /// The directory the action is unpacked to: `<repo>-<tag>`.
    pub fn dir_name(&self) -> String {
        format!("{}-{}", self.repo, self.tag)
    }
}

/// What can fail.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The tarball could not be fetched.
    #[error("fetching {url} failed")]
    Fetch {
        /// The tarball.
        url: String,
        /// Why.
        #[source]
        source: Box<ureq::Error>,
    },
    /// The tarball could not be read or written out.
    #[error("unpacking {url} into {dir} failed")]
    Unpack {
        /// The tarball.
        url: String,
        /// Where it was going.
        dir: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// The tarball is of another commit than the one pinned.
    #[error("{url} holds commit {got}, not the pinned {want}")]
    Commit {
        /// The tarball.
        url: String,
        /// The pinned commit.
        want: &'static str,
        /// The commit its header names, or `none`.
        got: String,
    },
    /// A file of an action could not be read.
    #[error("reading {path} failed")]
    Read {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// An `action.yml` is not what a JavaScript action's is.
    #[error("{path}: {what}")]
    ActionFile {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        what: String,
    },
    /// A step was given an input its action does not declare.
    #[error("{action} declares no input {input}")]
    UnknownInput {
        /// The action's directory.
        action: PathBuf,
        /// The input.
        input: String,
    },
    /// An input's default uses an expression this runner cannot give.
    #[error("the default of input {input} is {expression}, which this runner does not evaluate")]
    Expression {
        /// The input.
        input: String,
        /// Its default.
        expression: String,
    },
    /// A step's files could not be made.
    #[error("preparing the step's {path} failed")]
    Prepare {
        /// The file or directory.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// `node` could not be started.
    #[error("starting node failed")]
    Node(#[source] std::io::Error),
    /// The step's outputs file is not in the runner's format.
    #[error("the outputs file {0} is not in the runner's format")]
    Outputs(PathBuf),
    /// A step failed.
    #[error("{entry} failed ({status})\n--- stdout\n{stdout}\n--- stderr\n{stderr}")]
    Failed {
        /// The action's entry file.
        entry: PathBuf,
        /// How it ended.
        status: String,
        /// What it printed.
        stdout: String,
        /// What it printed on standard error.
        stderr: String,
    },
    /// The fake holds no blob of this name after an upload.
    #[error("the fake holds no blob {0}")]
    NoBlob(String),
}

impl Error {
    /// Whether the failure is that GitHub could not be reached at all.
    pub fn offline(&self) -> bool {
        matches!(
            self,
            Self::Fetch { source, .. }
                if matches!(**source, ureq::Error::Io(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Timeout(_))
        )
    }
}

/// Where fetched actions are kept: `stock-actions` in the workspace's target directory, or in
/// `CARGO_TARGET_DIR` when that is set.
pub fn store() -> PathBuf {
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"), PathBuf::from);
    target.join("stock-actions")
}

/// The installed Node's version, as `node --version` prints it, or `None` without Node.
pub fn node_version() -> Option<String> {
    let out = Command::new("node").arg("--version").output().ok().filter(|out| out.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Both pinned actions, ready to run.
#[derive(Clone, Debug)]
pub struct Stock {
    /// [`UPLOAD`].
    pub upload: Action,
    /// [`DOWNLOAD`].
    pub download: Action,
}

impl Stock {
    /// Both pinned actions from [`CODELOAD`], fetched into `store` unless already there.
    pub fn fetch(store: &Path) -> Result<Self, Error> {
        Ok(Self { upload: fetch(&UPLOAD, CODELOAD, store)?, download: fetch(&DOWNLOAD, CODELOAD, store)? })
    }

    /// The zip the stock upload makes of `dir`, hidden files included, read back from a fresh
    /// fake; the step's files go under `scratch`.
    pub fn zip_of(&self, dir: &Path, scratch: &Path) -> Result<Vec<u8>, Error> {
        let fake = fake_github::Fake::start();
        let job = Job::on(&fake, scratch)?;
        let path = dir.to_string_lossy();
        job.run(&self.upload, &[("name", "zip"), ("path", &path), ("include-hidden-files", "true")])?.ok()?;
        let data = fake.inner().blobs.get("zip").map(|blob| blob.data.to_vec());
        data.ok_or_else(|| Error::NoBlob("zip".to_owned()))
    }

    /// `zip` unpacked into `dest` by the stock download, from a fresh fake; the step's files go
    /// under `scratch`.
    pub fn unzip(&self, zip: Vec<u8>, dest: &Path, scratch: &Path) -> Result<(), Error> {
        let fake = fake_github::Fake::start();
        fake.add_artifact("zip", zip, "application/zip");
        let job = Job::on(&fake, scratch)?;
        job.run(&self.download, &[("name", "zip"), ("path", &dest.to_string_lossy())])?.ok()?;
        Ok(())
    }
}

/// Both pinned actions in [`store`], for tests; `None`, saying why on standard error, when
/// `node` is missing or GitHub cannot be reached to fetch them.
///
/// # Panics
///
/// On any other failure to fetch them: a test must not pass on a broken fetch.
pub fn ready() -> Option<&'static Stock> {
    static READY: OnceLock<Option<Stock>> = OnceLock::new();
    READY
        .get_or_init(|| {
            if node_version().is_none() {
                eprintln!("SKIPPED: `node` is not installed, so the stock actions are not run");
                return None;
            }
            match Stock::fetch(&store()) {
                Ok(stock) => Some(stock),
                Err(error) if error.offline() => {
                    let cause = std::error::Error::source(&error).map(ToString::to_string).unwrap_or_default();
                    eprintln!("SKIPPED: the stock actions could not be fetched from GitHub: {error}: {cause}");
                    None
                }
                Err(error) => panic!("fetching the stock actions failed: {error:?}"),
            }
        })
        .as_ref()
}
