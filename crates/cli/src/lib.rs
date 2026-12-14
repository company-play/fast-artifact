//! The `fast-artifact` command.
//!
//! - [`upload`]: `actions/upload-artifact` v7, from the step's environment.
//! - [`download`]: `actions/download-artifact` v8, from the step's environment.
//!
//! Both actions get what they need passed in as a [`Context`]: the environment, the working
//! directory, where lines go, a clock, how hard to retry and the stock release they behave as
//! (the newest when none), so tests drive them without the process environment. Each has an
//! `uncovered` check, asked first when a release is named.

pub mod context;
pub mod download;
pub mod stall;
pub mod upload;

pub use context::{Context, Lines, Tuning};

/// What makes a command fail. Each text is the stock action's for the same failure, where the
/// stock action has one.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An input, the search, a name check or an output.
    #[error(transparent)]
    Inputs(#[from] inputs::Error),
    /// A service, REST or blob storage call.
    #[error(transparent)]
    Service(#[from] ghartifact::Error),
    /// A failure the stock code throws as a plain `Error` with this text.
    #[error("{0}")]
    Stock(String),
    /// A file could not be read into the zip; the cause was written before.
    #[error("An error has occurred during zip creation for the artifact")]
    Zip(#[source] pack::Error),
    /// The file to upload unzipped could not be read; the cause was written before.
    #[error("An error has occurred during file read for the artifact")]
    FileRead(#[source] std::io::Error),
    /// The bytes could not be handed to the upload; the upload's own failure replaces this
    /// when it has one.
    #[error("sending the artifact to blob storage failed")]
    Send(#[source] std::io::Error),
    /// An artifact could not be fetched, unpacked or saved.
    #[error("Unable to download and extract artifact")]
    Extract(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A download thread ended in a panic.
    #[error("a download thread panicked")]
    Panicked,
    /// An artifact planned for download that this download did not list: a fault of its own.
    #[error("artifact {0} is planned for download but was not listed")]
    Unlisted(u64),
}

impl Error {
    /// The text written for the failure: the error and each cause its text does not already
    /// hold, joined by `: `. Zip and file read failures give the stock text alone, their cause
    /// having been written before.
    pub fn text(&self) -> String {
        if matches!(self, Self::Zip(_) | Self::FileRead(_)) {
            return self.to_string();
        }
        chain(self)
    }
}

/// `error` and each cause its text does not already hold, joined by `: `.
pub(crate) fn chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        let more = error.to_string();
        if !text.contains(&more) {
            text.push_str(": ");
            text.push_str(&more);
        }
        cause = error.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_adds_causes_not_already_said() {
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        let fs = Error::from(inputs::Error::Fs { op: "stat", path: "/x".into(), source: io });
        assert_eq!(fs.text(), "gone, stat '/x'");
        let extract = Error::Extract(Box::new(std::io::Error::other("reading 5 bytes failed")));
        assert_eq!(extract.text(), "Unable to download and extract artifact: reading 5 bytes failed");
        let zip = Error::Zip(pack::Error::Read { path: "/x".into(), source: std::io::Error::other("bad") });
        assert_eq!(zip.text(), "An error has occurred during zip creation for the artifact");
    }
}
