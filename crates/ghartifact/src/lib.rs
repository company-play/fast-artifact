//! A blocking client of the GitHub Actions artifact service, version 4, as `@actions/artifact`
//! speaks it.
//!
//! [`Service`] makes the service calls: create an artifact, finalize it, list, sign a download
//! URL and delete. [`BlockUpload`] writes the artifact's bytes to its signed upload URL as Azure
//! block blob blocks on many connections. [`Blob`] reads ranges of a signed download URL on many
//! threads at once, races stalled ranges and signs a new URL when the old one expires. [`Rest`]
//! lists another run's artifacts and finds their download URLs through GitHub's REST API, as the
//! stock download does when it is given a token.

mod blob;
mod http;
mod names;
mod rest;
mod service;
mod time;
mod upload;

pub use blob::{Blob, BlobOptions, Head, Resign};
pub use http::{Retry, STALL_TIMEOUT};
pub use names::{mime_type, validate_name, validate_path};
pub use rest::{Listing, Rest, RestArtifact, RestConfig, RestRetry, Run};
pub use service::{Artifact, BackendIds, Config, Filter, Service, TwirpRetry, latest, user_agent, user_agent_of};
pub use time::{Retention, format_timestamp, parse_timestamp};
pub use upload::{BlockUpload, Progress, Stopper, UploadOptions, Uploaded};

use std::sync::Arc;

/// How much a line matters, as `@actions/core` writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// `core.debug`: shown only with step debug logging on.
    Debug,
    /// `core.info`: a plain line.
    Info,
    /// `core.warning`.
    Warning,
}

/// Where the lines a user sees go.
pub type Log = Arc<dyn Fn(Level, &str) + Send + Sync>;

/// Why a service call gave up, in the words `@actions/artifact` uses.
#[derive(Debug, thiserror::Error)]
pub enum Failure {
    /// The service answered with a status that is not retried.
    #[error("Received non-retryable error: {0}")]
    NonRetryable(String),
    /// Every attempt failed.
    #[error("Failed to make request after {attempts} attempts: {last}")]
    Exhausted {
        /// Attempts made.
        attempts: u32,
        /// The last attempt's failure.
        last: String,
    },
    /// The next wait would pass the total wait allowed.
    #[error("Retry wait of {wait_ms} ms would exceed the maximum total retry wait of {max_ms} ms: {last}")]
    WaitExceeded {
        /// The wait the next attempt needed.
        wait_ms: u128,
        /// The total wait allowed.
        max_ms: u128,
        /// The last attempt's failure.
        last: String,
    },
    /// The account's artifact storage is full; clients before 6.0 add that usage is
    /// `recalculated` every 6 to 12 hours.
    #[error(
        "Artifact storage quota has been hit. Unable to upload any new artifacts.{}\nMore info on storage limits: https://docs.github.com/en/billing/managing-billing-for-github-actions/about-billing-for-github-actions#calculating-minute-and-storage-spending",
        if *recalculated { " Usage is recalculated every 6-12 hours." } else { "" }
    )]
    Usage {
        /// Whether the text says usage is recalculated.
        recalculated: bool,
    },
    /// The service could not be reached; not retried.
    #[error(
        "Unable to make request: {0}\nIf you are using self-hosted runners, please make sure your runner has access to all GitHub endpoints: https://docs.github.com/en/actions/hosting-your-own-runners/managing-self-hosted-runners/about-self-hosted-runners#communication-between-self-hosted-runners-and-github"
    )]
    Network(&'static str),
}

/// What can fail here.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A variable the runner sets is missing.
    #[error("Unable to get the {0} env variable")]
    MissingEnv(&'static str),
    /// `ACTIONS_RESULTS_URL` is not an absolute http or https URL.
    #[error("ACTIONS_RESULTS_URL is not an absolute URL: {0}")]
    ResultsUrl(String),
    /// The runtime token has no `Actions.Results:<run>:<job>` scope.
    #[error("Failed to get backend IDs: The provided JWT token is invalid and/or missing claims")]
    Token,
    /// A service call failed.
    #[error("Failed to {method}: {failure}")]
    Twirp {
        /// The service method.
        method: &'static str,
        /// Why.
        failure: Failure,
    },
    /// A service answer did not have the shape of its message.
    #[error("{method}: the answer is not a valid {method} response")]
    Decode {
        /// The service method.
        method: &'static str,
        /// Why.
        #[source]
        source: serde_json::Error,
    },
    /// The service answered `ok: false`.
    #[error("{0}: response from backend was not ok")]
    NotOk(&'static str),
    /// No artifact matched.
    #[error("{0}")]
    NotFound(String),
    /// An artifact name or path has a character the service refuses.
    #[error("{0}")]
    Invalid(String),
    /// Blob storage answered with a status that is not success.
    #[error("{action} {url}: HTTP {status}: {body}")]
    Status {
        /// What was being done.
        action: &'static str,
        /// The URL without its query, which holds the signature.
        url: String,
        /// The HTTP status.
        status: u16,
        /// The first bytes of the answer's body.
        body: String,
    },
    /// Blob storage could not be reached or the connection broke.
    #[error("{action} {url} failed")]
    Transport {
        /// What was being done.
        action: &'static str,
        /// The URL without its query.
        url: String,
        /// Why.
        #[source]
        source: ureq::Error,
    },
    /// Reading an answer's body broke off.
    #[error("{action} {url}: reading the answer failed")]
    Read {
        /// What was being done.
        action: &'static str,
        /// The URL without its query.
        url: String,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// Blob storage answered success with other bytes than asked for.
    #[error("{action} {url}: {problem}")]
    Answer {
        /// What was being done.
        action: &'static str,
        /// The URL without its query.
        url: String,
        /// What was wrong.
        problem: String,
    },
    /// Signing a new download URL failed.
    #[error("signing a new download URL failed")]
    Resign(#[source] Box<Error>),
    /// A REST call failed; the text is the one Octokit gives its request error.
    #[error("{0}")]
    Rest(String),
    /// The download redirect answered neither a redirect nor an error.
    #[error("Unable to download artifact. Unexpected status: {0}")]
    RestStatus(u16),
    /// The download redirect named no location.
    #[error("Unable to redirect to artifact download url")]
    NoLocation,
    /// A REST answer did not have the shape of its type.
    #[error("{what}: the answer is not valid JSON of its type")]
    RestDecode {
        /// The call.
        what: &'static str,
        /// Why.
        #[source]
        source: serde_json::Error,
    },
    /// An upload thread could not start or ended in a panic.
    #[error("an upload thread {0}")]
    Thread(&'static str),
    /// No block of an upload was sent for longer than `ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS` allows,
    /// in the stock upload's words.
    #[error("Upload progress stalled.")]
    Stalled,
}
