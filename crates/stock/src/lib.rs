//! The stock `actions/upload-artifact` and `actions/download-artifact`, unmodified: fetched at a
//! pinned release ([`fetch`]), read from their `action.yml` ([`Action`]) and run by Node with the
//! environment a runner gives a JavaScript action ([`Job`]), against a fake of GitHub's artifact
//! side.
//!
//! Every release fast-artifact behaves as is pinned ([`UPLOADS`], [`DOWNLOADS`]), each the same
//! release and commit as in the `releases` crate's table. Tests take the actions from [`ready`],
//! which panics when `node` is not installed or GitHub cannot be reached.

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

/// `actions/upload-artifact`, the newest release of each major from v4, oldest first.
pub const UPLOADS: [Pinned; 4] = [
    Pinned { repo: "upload-artifact", tag: "v4.6.2", commit: "ea165f8d65b6e75b540449e92b4886f43607fa02" },
    Pinned { repo: "upload-artifact", tag: "v5.0.0", commit: "330a01c490aca151604b8cf639adc76d48f6c5d4" },
    Pinned { repo: "upload-artifact", tag: "v6.0.0", commit: "b7c566a772e6b6bfb58ed0dc250532a479d7789f" },
    Pinned { repo: "upload-artifact", tag: "v7.0.2", commit: "cf430e030ddbb5b0abf93d22962f4752f3646cd9" },
];

/// `actions/download-artifact`, the newest release of each major from v4, oldest first.
pub const DOWNLOADS: [Pinned; 5] = [
    Pinned { repo: "download-artifact", tag: "v4.3.0", commit: "d3f86a106a0bac45b974a628896c90dbdf5c8093" },
    Pinned { repo: "download-artifact", tag: "v5.0.0", commit: "634f93cb2916e3fdff6788551b99b062d0335ce0" },
    Pinned { repo: "download-artifact", tag: "v6.0.0", commit: "018cc2cf5baa6db3ef3c5f8a56943fffe632ef53" },
    Pinned { repo: "download-artifact", tag: "v7.0.0", commit: "37930b1c2abaa49bbe596cd826c3c89aef350131" },
    Pinned { repo: "download-artifact", tag: "v8.0.2", commit: "9000827ccba6bdab643e8b6fd33ac0654aef8333" },
];

/// `actions/upload-artifact`, the newest release.
pub const UPLOAD: Pinned = UPLOADS[UPLOADS.len() - 1];

/// `actions/download-artifact`, the newest release.
pub const DOWNLOAD: Pinned = DOWNLOADS[DOWNLOADS.len() - 1];

/// The newest release of each action, which fast-artifact follows when it is named no release.
pub const NEWEST: [Pinned; 2] = [UPLOAD, DOWNLOAD];

/// Every pinned release: the uploads, then the downloads.
pub fn pinned() -> impl Iterator<Item = &'static Pinned> {
    UPLOADS.iter().chain(DOWNLOADS.iter())
}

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
    /// A program run as a step could not be started.
    #[error("starting {program} failed")]
    Program {
        /// The program.
        program: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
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
    /// A pin is not in the `releases` crate's table.
    #[error("actions/{repo}@{tag} {commit} is not in the releases table")]
    Unlisted {
        /// The repository.
        repo: &'static str,
        /// The tag.
        tag: &'static str,
        /// The commit.
        commit: &'static str,
    },
}

impl Pinned {
    /// The release the `releases` crate lists for this pin, or [`Error::Unlisted`].
    pub fn release(&self) -> Result<&'static releases::Release, Error> {
        releases::RELEASES
            .iter()
            .find(|release| release.action.repo() == self.repo && release.tag() == self.tag && release.commit == self.commit)
            .ok_or(Error::Unlisted { repo: self.repo, tag: self.tag, commit: self.commit })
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

/// A pinned release, fetched and ready to run.
#[derive(Clone, Debug)]
pub struct Fetched {
    /// The release.
    pub release: &'static releases::Release,
    /// The action as fetched.
    pub action: Action,
}

/// Every pinned release, ready to run.
#[derive(Clone, Debug)]
pub struct Stock {
    /// [`UPLOAD`], the newest upload.
    pub upload: Action,
    /// [`DOWNLOAD`], the newest download.
    pub download: Action,
    /// Every upload of [`UPLOADS`], in its order.
    pub uploads: Vec<Fetched>,
    /// Every download of [`DOWNLOADS`], in its order.
    pub downloads: Vec<Fetched>,
}

impl Stock {
    /// Every pinned release from [`CODELOAD`], fetched into `store` unless already there, each
    /// found in the `releases` crate's table.
    pub fn fetch(store: &Path) -> Result<Self, Error> {
        let fetched = |pins: &[Pinned]| -> Result<Vec<Fetched>, Error> {
            pins.iter()
                .map(|pin| {
                    let release = pin.release()?;
                    Ok(Fetched { release, action: fetch(pin, CODELOAD, store)? })
                })
                .collect()
        };
        let (uploads, downloads) = (fetched(&UPLOADS)?, fetched(&DOWNLOADS)?);
        let newest = |all: &[Fetched]| all.last().map(|fetched| fetched.action.clone()).expect("a pinned release of each action");
        Ok(Self { upload: newest(&uploads), download: newest(&downloads), uploads, downloads })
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

/// Every pinned release in [`store`], for tests.
///
/// # Panics
///
/// When `node` is not installed or the actions cannot be fetched: a test that compares with the
/// stock actions fails without them, it never passes unrun.
pub fn ready() -> &'static Stock {
    static READY: OnceLock<Stock> = OnceLock::new();
    READY.get_or_init(|| {
        assert!(node_version().is_some(), "`node` is not installed; the tests run the stock actions with it");
        Stock::fetch(&store()).unwrap_or_else(|error| panic!("fetching the stock actions from GitHub failed: {error:?}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pins_are_the_releases_table_each_once() {
        let mut listed: Vec<&'static releases::Release> = pinned().map(|pin| pin.release().unwrap()).collect();
        assert_eq!(listed.len(), releases::RELEASES.len());
        listed.dedup();
        assert_eq!(listed, releases::RELEASES.iter().collect::<Vec<_>>(), "the same releases, in the same order");
        let other = Pinned { repo: "upload-artifact", tag: "v4.6.2", commit: "0000000000000000000000000000000000000000" };
        assert!(matches!(other.release(), Err(Error::Unlisted { .. })));
        assert_eq!(NEWEST.map(|pin| pin.tag), ["v7.0.2", "v8.0.2"]);
    }
}
