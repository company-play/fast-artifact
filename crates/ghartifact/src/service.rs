//! The artifact service's Twirp JSON methods.

use std::fmt;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use ureq::Agent;

use crate::http::{self, network_code};
use crate::time::{format_timestamp, parse_timestamp};
use crate::{Error, Failure, Level, Log};

/// The Twirp service every method belongs to.
const SERVICE: &str = "github.actions.results.api.v1.ArtifactService";

/// The `@actions/artifact` release whose behaviour this client follows; its user agent leads ours.
const STOCK_VERSION: &str = "6.3.1";

/// The artifact format version `@actions/artifact` 6.2 and later creates, naming its MIME type.
const TYPED_ARTIFACT_VERSION: i32 = 7;

/// The artifact format version earlier clients create: a zip, with no MIME type.
const ZIP_ARTIFACT_VERSION: i32 = 4;

/// Statuses a service call tries again.
const RETRIED: [u16; 5] = [500, 502, 503, 504, 429];

/// The run and job a runtime token works for, in the service's backend ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendIds {
    /// The workflow run's backend id.
    pub run: String,
    /// The job's backend id.
    pub job: String,
}

impl BackendIds {
    /// The ids in the token's `scp` claim, from its `Actions.Results:<run>:<job>` scope.
    ///
    /// The token's signature is not checked: the service checks it.
    pub fn from_token(token: &str) -> Result<Self, Error> {
        #[derive(Deserialize)]
        struct Claims {
            #[serde(default)]
            scp: String,
        }
        let payload = token.split('.').nth(1).ok_or(Error::Token)?;
        let json = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).map_err(|_| Error::Token)?;
        let claims: Claims = serde_json::from_slice(&json).map_err(|_| Error::Token)?;
        let scope = claims.scp.split(' ').find(|scope| scope.split(':').next() == Some("Actions.Results")).ok_or(Error::Token)?;
        match scope.split(':').collect::<Vec<_>>()[..] {
            [_, run, job] => Ok(Self { run: run.to_owned(), job: job.to_owned() }),
            _ => Err(Error::Token),
        }
    }
}

/// How service calls are tried again, as `@actions/artifact` does.
///
/// A call is tried at most `attempts` times. The first wait is `base`; the wait after attempt
/// `n` (from 0) is random between `base * multiplier^n` and `base * multiplier^(n+1)`. With
/// `retry_after`, a `429` with a whole-seconds `Retry-After` waits that long instead. The call
/// fails when the waits would pass `max_total`.
#[derive(Clone, Copy, Debug)]
pub struct TwirpRetry {
    /// Attempts in all, the first included.
    pub attempts: u32,
    /// The first wait.
    pub base: Duration,
    /// How much each later wait grows.
    pub multiplier: f64,
    /// The most all waits may add up to.
    pub max_total: Duration,
    /// Whether a `429`'s `Retry-After` sets the wait.
    pub retry_after: bool,
}

impl Default for TwirpRetry {
    /// `@actions/artifact` 6.3 and later: 8 s first, `Retry-After` read, 120 s in all.
    fn default() -> Self {
        Self { attempts: 5, base: Duration::from_secs(8), multiplier: 1.5, max_total: Duration::from_secs(120), retry_after: true }
    }
}

impl TwirpRetry {
    /// `@actions/artifact` before 6.3: 3 s first, `Retry-After` not read, no bound on the waits.
    pub fn before_retry_after() -> Self {
        Self { attempts: 5, base: Duration::from_secs(3), multiplier: 1.5, max_total: Duration::MAX, retry_after: false }
    }

    /// The longest the waits of one call can add up to by these rules: every wait at its
    /// longest, at most `max_total`.
    pub fn longest_waits(&self) -> Duration {
        let longest = (1..self.attempts.saturating_sub(1))
            .map(|attempt| self.base.mul_f64(self.multiplier.powi(i32::try_from(attempt + 1).unwrap_or(i32::MAX))))
            .fold(self.base, Duration::saturating_add);
        longest.min(self.max_total)
    }

    /// The wait after attempt `attempt`, counted from 0.
    fn wait(&self, attempt: u32) -> Duration {
        if attempt == 0 {
            return self.base;
        }
        let low = self.base.as_secs_f64() * self.multiplier.powi(attempt as i32);
        let high = low * self.multiplier;
        let share = (http::random() >> 11) as f64 / (1u64 << 53) as f64;
        Duration::from_secs_f64(low + share * (high - low))
    }
}

/// Where and as whom the service is called.
#[derive(Clone)]
pub struct Config {
    /// The results service's origin, such as `https://results-receiver.actions.githubusercontent.com`.
    pub results_url: String,
    /// The runtime token, sent as a bearer token.
    pub token: String,
    /// The run and job calls are made for.
    pub ids: BackendIds,
    /// The `User-Agent` header.
    pub user_agent: String,
    /// How calls are tried again.
    pub retry: TwirpRetry,
    /// How long a call may go without a byte moving before it fails, as [`crate::STALL_TIMEOUT`].
    pub silence: Duration,
    /// Whether the full-storage failure says usage is recalculated every 6 to 12 hours, as
    /// clients before 6.0 say.
    pub quota_says_recalculated: bool,
    /// Where the lines a user sees go, such as a retry's announcement.
    pub log: Log,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("results_url", &self.results_url)
            .field("ids", &self.ids)
            .field("user_agent", &self.user_agent)
            .field("retry", &self.retry)
            .finish_non_exhaustive()
    }
}

impl Config {
    /// The configuration a job's runner sets: `ACTIONS_RESULTS_URL`, `ACTIONS_RUNTIME_TOKEN` and
    /// `ACTIONS_ORCHESTRATION_ID`.
    pub fn from_env() -> Result<Self, Error> {
        Self::from_vars(|name| std::env::var(name).ok())
    }

    /// The configuration from variables `var` looks up by name.
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let present = |name: &'static str| var(name).filter(|v| !v.is_empty()).ok_or(Error::MissingEnv(name));
        let token = present("ACTIONS_RUNTIME_TOKEN")?;
        let results_url = origin(&present("ACTIONS_RESULTS_URL")?)?;
        let ids = BackendIds::from_token(&token)?;
        let user_agent = user_agent(var("ACTIONS_ORCHESTRATION_ID").as_deref());
        Ok(Self {
            results_url,
            token,
            ids,
            user_agent,
            retry: TwirpRetry::default(),
            silence: http::STALL_TIMEOUT,
            quota_says_recalculated: false,
            log: stderr(),
        })
    }
}

/// Lines to standard error, where a step's log shows them; debug lines are left out.
fn stderr() -> Log {
    Arc::new(|level, line| {
        if level != Level::Debug {
            eprintln!("{line}");
        }
    })
}

/// The `User-Agent` sent: the stock client's, this crate's, and the orchestration id the runner
/// sets, cleaned as `@actions/http-client` cleans it.
pub fn user_agent(orchestration_id: Option<&str>) -> String {
    user_agent_of(STOCK_VERSION, orchestration_id)
}

/// [`user_agent`] naming `@actions/artifact` at `client` (`2.3.2`), the release followed.
pub fn user_agent_of(client: &str, orchestration_id: Option<&str>) -> String {
    let mut agent = format!("@actions/artifact-{client} fast-artifact/{}", env!("CARGO_PKG_VERSION"));
    if let Some(id) = orchestration_id.filter(|id| !id.is_empty()) {
        let clean: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') { c } else { '_' }).collect();
        agent.push_str(&format!(" actions_orchestration_id/{clean}"));
    }
    agent
}

/// The scheme, host and port of an absolute URL, as JavaScript's `URL.origin`.
fn origin(url: &str) -> Result<String, Error> {
    let bad = || Error::ResultsUrl(url.to_owned());
    let (scheme, rest) = url.split_once("://").ok_or_else(bad)?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(bad());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty() {
        return Err(bad());
    }
    Ok(format!("{scheme}://{}", host.to_ascii_lowercase()))
}

/// Which artifacts [`Service::list`] returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Filter {
    /// All of the run's.
    All,
    /// Those of this name.
    Name(String),
}

/// An artifact the service lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    /// Its name.
    pub name: String,
    /// Its id, the one GitHub's REST API uses.
    pub id: u64,
    /// Its size in bytes.
    pub size: u64,
    /// When it was created.
    pub created_at: Option<SystemTime>,
    /// Its digest as stored, such as `sha256:<hex>`.
    pub digest: Option<String>,
    /// The run and job that uploaded it.
    pub ids: BackendIds,
}

/// The newest artifact of each name, newest first, as `@actions/artifact`'s `latest` list.
pub fn latest(mut artifacts: Vec<Artifact>) -> Vec<Artifact> {
    artifacts.sort_by_key(|a| std::cmp::Reverse(a.id));
    let mut seen = std::collections::HashSet::new();
    artifacts.retain(|artifact| seen.insert(artifact.name.clone()));
    artifacts
}

/// A client of the artifact service for one job.
#[derive(Debug)]
pub struct Service {
    agent: Agent,
    config: Config,
}

impl Service {
    /// A client calling as `config` says.
    pub fn new(config: Config) -> Self {
        Self { agent: http::agent(&config.user_agent, 1, config.silence), config }
    }

    /// A client for the job the runner's variables name.
    pub fn from_env() -> Result<Self, Error> {
        Config::from_env().map(Self::new)
    }

    /// The run and job this client calls for.
    pub fn ids(&self) -> &BackendIds {
        &self.config.ids
    }

    /// Creates artifact `name`, kept until `expires_at` or the repository's default; answers the
    /// signed URL its bytes go to. With a `mime_type` it is a version 7 artifact of that type, as
    /// `@actions/artifact` 6.2 and later create; without, a version 4 zip, as earlier ones do.
    pub fn create(&self, name: &str, mime_type: Option<&str>, expires_at: Option<SystemTime>) -> Result<String, Error> {
        let request = CreateRequest {
            ids: self.wire_ids(),
            name,
            expires_at: expires_at.map(format_timestamp),
            version: if mime_type.is_some() { TYPED_ARTIFACT_VERSION } else { ZIP_ARTIFACT_VERSION },
            mime_type,
        };
        let answer: CreateResponse = self.call("CreateArtifact", &request)?;
        if !answer.ok {
            return Err(Error::NotOk("CreateArtifact"));
        }
        Ok(answer.signed_upload_url)
    }

    /// Finalizes artifact `name` of `size` bytes whose SHA-256 is `sha256_hex`; answers its id.
    pub fn finalize(&self, name: &str, size: u64, sha256_hex: &str) -> Result<u64, Error> {
        let request = FinalizeRequest {
            ids: self.wire_ids(),
            name,
            size: (size > 0).then(|| size.to_string()),
            hash: format!("sha256:{sha256_hex}"),
        };
        let answer: FinalizeResponse = self.call("FinalizeArtifact", &request)?;
        if !answer.ok {
            return Err(Error::NotOk("FinalizeArtifact"));
        }
        Ok(answer.artifact_id)
    }

    /// The run's artifacts that `filter` picks.
    pub fn list(&self, filter: &Filter) -> Result<Vec<Artifact>, Error> {
        let name_filter = match filter {
            Filter::All => None,
            Filter::Name(name) => Some(name.as_str()),
        };
        let request = ListRequest { ids: self.wire_ids(), name_filter };
        let answer: ListResponse = self.call("ListArtifacts", &request)?;
        Ok(answer.artifacts.into_iter().map(WireArtifact::into_artifact).collect())
    }

    /// The run's artifacts named `name`, also just after the artifact was finalized: the
    /// listing can lag behind finalizing, while signing a URL for the name does not. So when the
    /// listing holds none, a URL is asked for `name`; only when one is signed, the artifact
    /// exists, and the run is listed again, back to back, until it is listed or the longest
    /// waits of the retry rules ([`TwirpRetry::longest_waits`]) pass. Any failure to sign, the
    /// service's `not_found` above all, answers none, as the listing did.
    pub fn find(&self, name: &str) -> Result<Vec<Artifact>, Error> {
        let filter = Filter::Name(name.to_owned());
        let found = self.list(&filter)?;
        if !found.is_empty() || self.signed_url(name).is_err() {
            return Ok(found);
        }
        (self.config.log)(Level::Debug, &format!("Artifact '{name}' is signed but not listed yet; listing it again"));
        let start = Instant::now();
        loop {
            let found = self.list(&filter)?;
            if !found.is_empty() || start.elapsed() > self.config.retry.longest_waits() {
                return Ok(found);
            }
        }
    }

    /// The run's newest artifact named `name`.
    pub fn get(&self, name: &str) -> Result<Artifact, Error> {
        self.newest(name).ok_or_else(|| {
            Error::NotFound(format!(
                "Artifact not found for name: {name}
        Please ensure that your artifact is not expired and the artifact was uploaded using a compatible version of toolkit/upload-artifact.
        For more information, visit the GitHub Artifacts FAQ: https://github.com/actions/toolkit/blob/main/packages/artifact/docs/faq.md"
            ))
        })?
    }

    /// A signed download URL of this job's run's artifact `name`.
    pub fn signed_url(&self, name: &str) -> Result<String, Error> {
        let request = NamedRequest { ids: self.wire_ids(), name };
        let answer: SignedUrlResponse = self.call("GetSignedArtifactURL", &request)?;
        Ok(answer.signed_url)
    }

    /// A signed download URL of `artifact`, under the run and job that uploaded it.
    pub fn signed_url_of(&self, artifact: &Artifact) -> Result<String, Error> {
        let request = NamedRequest { ids: WireIds::of(&artifact.ids), name: &artifact.name };
        let answer: SignedUrlResponse = self.call("GetSignedArtifactURL", &request)?;
        Ok(answer.signed_url)
    }

    /// Deletes the run's newest artifact named `name`; answers its id.
    pub fn delete(&self, name: &str) -> Result<u64, Error> {
        let artifact = self.newest(name).ok_or_else(|| Error::NotFound(format!("Artifact not found for name: {name}")))??;
        let request = NamedRequest { ids: WireIds::of(&artifact.ids), name: &artifact.name };
        let answer: DeleteResponse = self.call("DeleteArtifact", &request)?;
        (self.config.log)(Level::Info, &format!("Artifact '{name}' (ID: {}) deleted", answer.artifact_id));
        Ok(answer.artifact_id)
    }

    /// The newest artifact named `name`, `None` when there is none; several write the debug
    /// line `@actions/artifact` writes.
    fn newest(&self, name: &str) -> Option<Result<Artifact, Error>> {
        let found = match self.list(&Filter::Name(name.to_owned())) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let several = found.len() > 1;
        let newest = found.into_iter().max_by_key(|artifact| artifact.id)?;
        if several {
            (self.config.log)(
                Level::Debug,
                &format!("More than one artifact found for a single name, returning newest (id: {})", newest.id),
            );
        }
        Some(Ok(newest))
    }

    fn wire_ids(&self) -> WireIds<'_> {
        WireIds::of(&self.config.ids)
    }

    /// Calls `method` with `request`, trying again as `@actions/artifact` does.
    fn call<Q: Serialize, A: DeserializeOwned>(&self, method: &'static str, request: &Q) -> Result<A, Error> {
        let url = format!("{}/twirp/{SERVICE}/{method}", self.config.results_url);
        let body = serde_json::to_string(request).map_err(|source| Error::Decode { method, source })?;
        let retry = &self.config.retry;
        let fail = |failure| Error::Twirp { method, failure };
        let mut waited = Duration::ZERO;
        for attempt in 0..retry.attempts {
            let (retryable, message, retry_after) = match self.attempt(&url, &body) {
                Answer::Done(value) => {
                    return serde_json::from_value(value).map_err(|source| Error::Decode { method, source });
                }
                Answer::Usage => return Err(fail(Failure::Usage { recalculated: self.config.quota_says_recalculated })),
                Answer::Unreachable(code) => return Err(fail(Failure::Network(code))),
                Answer::Failed { retryable, message, retry_after } => (retryable, message, retry_after),
            };
            if !retryable {
                return Err(fail(Failure::NonRetryable(message)));
            }
            if attempt + 1 == retry.attempts {
                return Err(fail(Failure::Exhausted { attempts: retry.attempts, last: message }));
            }
            let wait = retry_after.filter(|_| retry.retry_after).unwrap_or_else(|| retry.wait(attempt));
            if waited.saturating_add(wait) > retry.max_total {
                return Err(fail(Failure::WaitExceeded { wait_ms: wait.as_millis(), max_ms: retry.max_total.as_millis(), last: message }));
            }
            (self.config.log)(
                Level::Info,
                &format!(
                    "Attempt {} of {} failed with error: {message}. Retrying request in {} ms...",
                    attempt + 1,
                    retry.attempts,
                    wait.as_millis()
                ),
            );
            thread::sleep(wait);
            waited += wait;
        }
        Err(fail(Failure::Exhausted { attempts: retry.attempts, last: "no attempt was allowed".to_owned() }))
    }

    /// One attempt of a call.
    fn attempt(&self, url: &str, body: &str) -> Answer {
        let sent = self
            .agent
            .post(url)
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {}", self.config.token))
            .send(body);
        let response = match sent {
            Ok(response) => response,
            Err(error) => {
                return match network_code(&error) {
                    Some(code) => Answer::Unreachable(code),
                    None => Answer::Failed { retryable: true, message: error.to_string(), retry_after: None },
                };
            }
        };
        let status = response.status();
        let retry_after = (status.as_u16() == 429).then(|| retry_after(&response)).flatten();
        let text = match response.into_body().read_to_string() {
            Ok(text) => text,
            Err(error) => {
                return Answer::Failed { retryable: true, message: error.to_string(), retry_after };
            }
        };
        let value: serde_json::Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => {
                return Answer::Failed { retryable: true, message: error.to_string(), retry_after };
            }
        };
        if status.is_success() {
            return Answer::Done(value);
        }
        let mut message = format!("Failed request: ({}) {}", status.as_u16(), status.canonical_reason().unwrap_or_default());
        if let Some(msg) = value.get("msg").and_then(|m| m.as_str()).filter(|m| !m.is_empty()) {
            if msg.contains("insufficient usage") {
                return Answer::Usage;
            }
            message = format!("{message}: {msg}");
        }
        Answer::Failed { retryable: RETRIED.contains(&status.as_u16()), message, retry_after }
    }
}

/// The outcome of one attempt of a call.
enum Answer {
    /// A success with its JSON.
    Done(serde_json::Value),
    /// The account's storage is full.
    Usage,
    /// The service could not be reached.
    Unreachable(&'static str),
    /// Any other failure.
    Failed { retryable: bool, message: String, retry_after: Option<Duration> },
}

/// A positive whole number of seconds in `Retry-After`; dates are not read.
fn retry_after(response: &ureq::http::Response<ureq::Body>) -> Option<Duration> {
    let value = response.headers().get("retry-after")?.to_str().ok()?.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|&secs| secs > 0).map(Duration::from_secs)
}

#[derive(Serialize)]
struct WireIds<'a> {
    workflow_run_backend_id: &'a str,
    workflow_job_run_backend_id: &'a str,
}

impl<'a> WireIds<'a> {
    fn of(ids: &'a BackendIds) -> Self {
        Self { workflow_run_backend_id: &ids.run, workflow_job_run_backend_id: &ids.job }
    }
}

#[derive(Serialize)]
struct CreateRequest<'a> {
    #[serde(flatten)]
    ids: WireIds<'a>,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<String>,
    version: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    mime_type: Option<&'a str>,
}

#[derive(Serialize)]
struct FinalizeRequest<'a> {
    #[serde(flatten)]
    ids: WireIds<'a>,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<String>,
    hash: String,
}

#[derive(Serialize)]
struct ListRequest<'a> {
    #[serde(flatten)]
    ids: WireIds<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name_filter: Option<&'a str>,
}

#[derive(Serialize)]
struct NamedRequest<'a> {
    #[serde(flatten)]
    ids: WireIds<'a>,
    name: &'a str,
}

#[derive(Deserialize)]
struct CreateResponse {
    #[serde(default)]
    ok: bool,
    #[serde(default, alias = "signedUploadUrl")]
    signed_upload_url: String,
}

#[derive(Deserialize)]
struct FinalizeResponse {
    #[serde(default)]
    ok: bool,
    #[serde(default, alias = "artifactId", deserialize_with = "int64")]
    artifact_id: u64,
}

#[derive(Deserialize)]
struct ListResponse {
    #[serde(default)]
    artifacts: Vec<WireArtifact>,
}

#[derive(Deserialize)]
struct WireArtifact {
    #[serde(default, alias = "workflowRunBackendId")]
    workflow_run_backend_id: String,
    #[serde(default, alias = "workflowJobRunBackendId")]
    workflow_job_run_backend_id: String,
    #[serde(default, alias = "databaseId", deserialize_with = "int64")]
    database_id: u64,
    #[serde(default)]
    name: String,
    #[serde(default, deserialize_with = "int64")]
    size: u64,
    #[serde(default, alias = "createdAt")]
    created_at: Option<String>,
    #[serde(default, deserialize_with = "string_value")]
    digest: Option<String>,
}

impl WireArtifact {
    fn into_artifact(self) -> Artifact {
        Artifact {
            name: self.name,
            id: self.database_id,
            size: self.size,
            created_at: self.created_at.as_deref().and_then(parse_timestamp),
            digest: self.digest,
            ids: BackendIds { run: self.workflow_run_backend_id, job: self.workflow_job_run_backend_id },
        }
    }
}

#[derive(Deserialize)]
struct SignedUrlResponse {
    #[serde(default, alias = "signedUrl")]
    signed_url: String,
}

#[derive(Deserialize)]
struct DeleteResponse {
    #[serde(default, alias = "artifactId", deserialize_with = "int64")]
    artifact_id: u64,
}

/// A protobuf JSON int64: a string of digits, or a number.
fn int64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Int64 {
        Number(u64),
        Text(String),
    }
    match Int64::deserialize(deserializer)? {
        Int64::Number(n) => Ok(n),
        Int64::Text(text) => text.parse().map_err(serde::de::Error::custom),
    }
}

/// A protobuf JSON `StringValue`: a string, or `{"value": ...}`.
fn string_value<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wrapped {
        Plain(String),
        Object { value: String },
    }
    Ok(Option::<Wrapped>::deserialize(deserializer)?.map(|w| match w {
        Wrapped::Plain(value) | Wrapped::Object { value } => value,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(claims: &str) -> String {
        format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims))
    }

    #[test]
    fn backend_ids_come_from_the_results_scope() {
        let ids = BackendIds::from_token(&token(r#"{"scp":"Actions.ExampleScope Actions.Results:run-1:job-2"}"#));
        assert_eq!(ids.unwrap(), BackendIds { run: "run-1".into(), job: "job-2".into() });
        assert!(BackendIds::from_token(&token(r#"{"scp":"Actions.Results:run-1"}"#)).is_err());
        assert!(BackendIds::from_token(&token(r#"{"sub":"x"}"#)).is_err());
        assert!(BackendIds::from_token("not a token").is_err());
    }

    #[test]
    fn config_reads_the_runner_variables() {
        let token = token(r#"{"scp":"Actions.Results:r:j"}"#);
        let vars = |name: &str| match name {
            "ACTIONS_RUNTIME_TOKEN" => Some(token.clone()),
            "ACTIONS_RESULTS_URL" => Some("https://Results.example.com:8443/twirp/x?y=1".to_owned()),
            "ACTIONS_ORCHESTRATION_ID" => Some("abc/1 2".to_owned()),
            _ => None,
        };
        let config = Config::from_vars(vars).unwrap();
        assert_eq!(config.results_url, "https://results.example.com:8443");
        assert!(config.user_agent.starts_with("@actions/artifact-"));
        assert!(config.user_agent.ends_with(" actions_orchestration_id/abc_1_2"));
        let missing = Config::from_vars(|_| None).unwrap_err().to_string();
        assert_eq!(missing, "Unable to get the ACTIONS_RUNTIME_TOKEN env variable");
    }

    #[test]
    fn twirp_waits_grow_by_the_multiplier() {
        let retry = TwirpRetry::default();
        assert_eq!(retry.wait(0), Duration::from_secs(8));
        let second = retry.wait(1).as_secs_f64();
        assert!((12.0..18.0).contains(&second), "{second}");
    }
}
