//! The calls of GitHub's REST API the stock download makes when it is given a token: a run's
//! artifact list, and an artifact's download location.
//!
//! Requests carry `Authorization: token <token>`, Octokit's `Accept`, the REST API version and
//! the artifact client's user agent. Listing calls are tried again as Octokit's retry plugin
//! tries them: a failed connection, or a status of 400 or more other than 400, 401, 403, 404 and
//! 422, up to `retries` more times, the `n`th retry after `n * n` units. The download call is
//! made once and its redirect is not followed: its `Location` is the signed blob URL, which is
//! read without the token.

use std::fmt;
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use ureq::Agent;
use ureq::http::Response;

use crate::http::{self, scrub};
use crate::{Error, Level, Log};

/// Artifacts a listing page asks for, as `@actions/artifact` asks.
const PER_PAGE: u64 = 100;

/// The media type Octokit asks for.
const ACCEPT: &str = "application/vnd.github.v3+json";

/// The REST API version asked for.
const API_VERSION: &str = "2022-11-28";

/// Statuses a listing call does not try again, as `@actions/artifact` sets them.
const NOT_RETRIED: [u16; 5] = [400, 401, 403, 404, 422];

/// How many of a run's artifacts a listing reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listing {
    /// Every page that holds the first `n` artifacts, as `@actions/artifact` 4.0 and later read.
    UpTo(u64),
    /// As `@actions/artifact` before 4.0 reads: the pages of the first 1000 artifacts but the
    /// last of them.
    LastPageSkipped,
}

/// The most artifacts a listing of `@actions/artifact` before 4.0 reads.
const OLD_MAX_COUNT: u64 = 1000;

/// How listing calls are tried again.
#[derive(Clone, Copy, Debug)]
pub struct RestRetry {
    /// Tries after the first.
    pub retries: u32,
    /// The wait before the first retry; the `n`th waits `n * n` of these.
    pub unit: Duration,
}

impl Default for RestRetry {
    /// Five retries, after 1, 4, 9, 16 and 25 seconds.
    fn default() -> Self {
        Self { retries: 5, unit: Duration::from_secs(1) }
    }
}

/// Where and as whom the REST API is called.
#[derive(Clone)]
pub struct RestConfig {
    /// The API's base, `GITHUB_API_URL`, such as `https://api.github.com`.
    pub api_url: String,
    /// The `github-token` input.
    pub token: String,
    /// The `User-Agent` header.
    pub user_agent: String,
    /// How listing calls are tried again.
    pub retry: RestRetry,
    /// How long a call may go without a byte moving before it fails, as [`crate::STALL_TIMEOUT`].
    pub silence: Duration,
    /// Where the lines a user sees go.
    pub log: Log,
}

impl fmt::Debug for RestConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RestConfig")
            .field("api_url", &self.api_url)
            .field("user_agent", &self.user_agent)
            .field("retry", &self.retry)
            .finish_non_exhaustive()
    }
}

/// A workflow run of a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// The repository's owner.
    pub owner: String,
    /// The repository's name.
    pub repo: String,
    /// The run's id; `None` stands for JavaScript's `NaN`, which is sent as it prints.
    pub run_id: Option<i64>,
}

impl Run {
    /// The run id as it goes in a path.
    fn id(&self) -> String {
        self.run_id.map_or_else(|| "NaN".to_owned(), |id| id.to_string())
    }

    /// `/repos/{owner}/{repo}`.
    fn repo_path(&self) -> String {
        format!("/repos/{}/{}", component(&self.owner), component(&self.repo))
    }
}

/// An artifact as the REST API lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestArtifact {
    /// Its name.
    pub name: String,
    /// Its id.
    pub id: u64,
    /// Its size in bytes.
    pub size: u64,
    /// `sha256:<hex>` when it has one.
    pub digest: Option<String>,
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    total_count: u64,
    #[serde(default)]
    artifacts: Vec<WireArtifact>,
}

#[derive(Deserialize)]
struct WireArtifact {
    id: u64,
    name: String,
    #[serde(default)]
    size_in_bytes: u64,
    #[serde(default)]
    digest: Option<String>,
}

impl From<WireArtifact> for RestArtifact {
    fn from(wire: WireArtifact) -> Self {
        Self { name: wire.name, id: wire.id, size: wire.size_in_bytes, digest: wire.digest }
    }
}

/// A client of the REST API for one token.
#[derive(Debug)]
pub struct Rest {
    agent: Agent,
    config: RestConfig,
}

impl Rest {
    /// A client calling as `config` says; it follows no redirect.
    pub fn new(config: RestConfig) -> Self {
        let builder = Agent::config_builder().http_status_as_error(false).max_redirects(0).user_agent(config.user_agent.as_str());
        let agent = http::silent_after(builder, config.silence).build().into();
        Self { agent, config }
    }

    /// The artifacts of `run`, a page of 100 at a time, as `listArtifactsPublic` reads them: past
    /// the listing's most artifacts it warns and reads only the pages that hold that many.
    pub fn list(&self, run: &Run, listing: Listing) -> Result<Vec<RestArtifact>, Error> {
        let id = run.id();
        self.log(Level::Info, &format!("Fetching artifact list for workflow run {id} in repository {}/{}", run.owner, run.repo));
        self.retry_note();
        let path = format!("{}/actions/runs/{id}/artifacts", run.repo_path());
        let page = |number: u64| self.get::<Page>("listing the run's artifacts", &format!("{path}?per_page={PER_PAGE}&page={number}"));
        let first = page(1)?;
        let mut pages = first.total_count.div_ceil(PER_PAGE);
        let max_count = match listing {
            Listing::UpTo(max_count) => max_count,
            Listing::LastPageSkipped => OLD_MAX_COUNT,
        };
        if first.total_count > max_count {
            self.log(Level::Warning, &match listing {
                Listing::UpTo(_) => format!(
                    "Workflow run {id} has {} artifacts, exceeding the limit of {max_count}. Results will be incomplete as only the first {max_count} artifacts will be returned",
                    first.total_count
                ),
                Listing::LastPageSkipped => format!(
                    "Workflow run {id} has more than 1000 artifacts. Results will be incomplete as only the first {max_count} artifacts will be returned"
                ),
            });
            pages = max_count.div_ceil(PER_PAGE);
        }
        if listing == Listing::LastPageSkipped {
            pages = pages.saturating_sub(1);
        }
        let mut artifacts: Vec<RestArtifact> = first.artifacts.into_iter().map(Into::into).collect();
        for number in 2..=pages {
            self.log(Level::Debug, &format!("Fetching page {number} of artifact list"));
            artifacts.extend(page(number)?.artifacts.into_iter().map(Into::into));
        }
        Ok(artifacts)
    }

    /// The artifacts of `run` named `name`, from one page, as `getArtifactPublic` reads them.
    pub fn by_name(&self, run: &Run, name: &str) -> Result<Vec<RestArtifact>, Error> {
        self.retry_note();
        let path = format!("{}/actions/runs/{}/artifacts?name={}", run.repo_path(), run.id(), component(name));
        let page: Page = self.get("finding the artifact by name", &path)?;
        Ok(page.artifacts.into_iter().map(Into::into).collect())
    }

    /// The signed blob URL artifact `id` of `run`'s repository downloads from: the `Location` of
    /// the download call's redirect, which is not followed.
    pub fn download_url(&self, run: &Run, id: u64) -> Result<String, Error> {
        let url = format!("{}{}/actions/artifacts/{id}/zip", self.base(), run.repo_path());
        let response = self.request(&url).call().map_err(|source| Error::Transport { action: "calling", url: scrub(&url), source })?;
        let status = response.status().as_u16();
        if status == 302 {
            return response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .filter(|location| !location.is_empty())
                .map(str::to_owned)
                .ok_or(Error::NoLocation);
        }
        if status >= 400 {
            return Err(Error::Rest(octokit_message(response)));
        }
        Err(Error::RestStatus(status))
    }

    /// The debug line `getRetryOptions` writes.
    fn retry_note(&self) {
        let exempt: Vec<String> = NOT_RETRIED.iter().map(u16::to_string).collect();
        self.log(
            Level::Debug,
            &format!(
                "GitHub client configured with: (retries: {}, retry-exempt-status-code: {})",
                self.config.retry.retries,
                exempt.join(",")
            ),
        );
    }

    fn log(&self, level: Level, line: &str) {
        (self.config.log)(level, line);
    }

    fn base(&self) -> &str {
        self.config.api_url.trim_end_matches('/')
    }

    fn request(&self, url: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        self.agent
            .get(url)
            .header("Authorization", format!("token {}", self.config.token))
            .header("Accept", ACCEPT)
            .header("X-GitHub-Api-Version", API_VERSION)
    }

    /// A GET of `path`, read as JSON, tried again as the retry plugin does.
    fn get<T: DeserializeOwned>(&self, what: &'static str, path: &str) -> Result<T, Error> {
        let url = format!("{}{path}", self.base());
        let retry = self.config.retry;
        let mut failed = 0;
        loop {
            let (again, error) = match self.request(&url).call() {
                Ok(response) if response.status().is_success() => {
                    let text = response.into_body().read_to_string().map_err(|source| Error::Transport {
                        action: what,
                        url: scrub(&url),
                        source,
                    })?;
                    return serde_json::from_str(&text).map_err(|source| Error::RestDecode { what, source });
                }
                Ok(response) => {
                    let status = response.status().as_u16();
                    (status >= 400 && !NOT_RETRIED.contains(&status), Error::Rest(octokit_message(response)))
                }
                Err(source) => (true, Error::Transport { action: what, url: scrub(&url), source }),
            };
            failed += 1;
            if !again || failed > retry.retries {
                return Err(error);
            }
            thread::sleep(retry.unit.saturating_mul(failed * failed));
        }
    }
}

/// The message Octokit gives a failed request: the body's `message` and its
/// `documentation_url`, or a body that is not JSON as it is.
fn octokit_message(response: Response<ureq::Body>) -> String {
    let status = response.status().as_u16();
    let text = response.into_body().read_to_string().unwrap_or_default();
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(map)) if map.contains_key("message") => {
            let message = match &map["message"] {
                serde_json::Value::String(message) => message.clone(),
                other => other.to_string(),
            };
            match map.get("documentation_url").and_then(serde_json::Value::as_str) {
                Some(url) => format!("{message} - {url}"),
                None => message,
            }
        }
        Ok(value) => format!("Unknown error: {value}"),
        Err(_) if text.is_empty() => format!("HTTP {status}"),
        Err(_) => text,
    }
}

/// JavaScript's `encodeURIComponent`.
fn component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_are_encoded_as_javascript_encodes_them() {
        assert_eq!(component("my artifact/1"), "my%20artifact%2F1");
        assert_eq!(component("a-b_c.d!~*'()"), "a-b_c.d!~*'()");
        assert_eq!(component("é"), "%C3%A9");
    }

    #[test]
    fn a_nan_run_id_goes_in_the_path_as_it_prints() {
        let run = Run { owner: "o".into(), repo: "r".into(), run_id: None };
        assert_eq!(run.id(), "NaN");
    }
}
