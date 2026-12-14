//! What a command is given: the environment, the working directory, where its lines go, a clock,
//! how hard it retries and the stock release it behaves as; and what both commands share around
//! them.

use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ghartifact::{Config, Level, RestRetry, Retry, Service, TwirpRetry};
use inputs::workflow::{self, Env, Log};
use releases::Behaviour;

use crate::Error;

/// The stock client's refusal on GitHub Enterprise Server.
pub const GHES: &str = "@actions/artifact v2.0.0+, upload-artifact@v4+ and download-artifact@v4+ are not currently supported on GHES.";

/// Where a command's lines go, and whether one of them failed the step.
///
/// A line is written whole, one at a time, also from many threads. The value of any `sig=` in a
/// line is replaced before it is written, so a signed URL never shows its signature.
pub struct Lines {
    write: Box<dyn Fn(&str) + Send + Sync>,
    failed: AtomicBool,
}

impl std::fmt::Debug for Lines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lines").field("failed", &self.failed()).finish_non_exhaustive()
    }
}

impl Lines {
    /// Lines to standard output, where the runner reads workflow commands.
    pub fn stdout() -> Self {
        Self::new(|line| {
            let mut out = std::io::stdout().lock();
            // A closed standard output leaves the runner nothing to read; the step's exit code
            // still says how it ended.
            let _ = writeln!(out, "{line}");
        })
    }

    /// Lines handed to `write`, one call a line.
    pub fn new(write: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self { write: Box::new(write), failed: AtomicBool::new(false) }
    }

    /// Writes `log`; a [`Log::Failed`] also fails the step.
    pub fn emit(&self, log: &Log) {
        if matches!(log, Log::Failed(_)) {
            self.failed.store(true, Ordering::SeqCst);
        }
        (self.write)(&redact(&log.line()));
    }

    /// Writes every line of `logs` in order.
    pub fn all<'a>(&self, logs: impl IntoIterator<Item = &'a Log>) {
        logs.into_iter().for_each(|log| self.emit(log));
    }

    /// `core.debug`.
    pub fn debug(&self, text: impl Into<String>) {
        self.emit(&Log::Debug(text.into()));
    }

    /// `core.info`.
    pub fn info(&self, text: impl Into<String>) {
        self.emit(&Log::Info(text.into()));
    }

    /// `core.warning`.
    pub fn warning(&self, text: impl Into<String>) {
        self.emit(&Log::Warning(text.into()));
    }

    /// `core.setFailed`.
    pub fn fail(&self, text: impl Into<String>) {
        self.emit(&Log::Failed(text.into()));
    }

    /// Whether the step failed.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// These lines as the service clients' log.
    pub fn log(self: &Arc<Self>) -> ghartifact::Log {
        let lines = Arc::clone(self);
        Arc::new(move |level, text| match level {
            Level::Debug => lines.debug(text),
            Level::Info => lines.info(text),
            Level::Warning => lines.warning(text),
        })
    }
}

/// `line` with the value of every `sig=` cut out.
fn redact(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find("sig=") {
        out.push_str(&rest[..at + 4]);
        rest = &rest[at + 4..];
        let end = rest.find(|c: char| c == '&' || c == '"' || c == '\'' || c.is_whitespace()).unwrap_or(rest.len());
        if end > 0 {
            out.push_str("REDACTED");
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// How hard the commands retry and how they cut an upload.
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// Service calls.
    pub twirp: TwirpRetry,
    /// Blob storage requests.
    pub storage: Retry,
    /// REST listing calls.
    pub rest: RestRetry,
    /// Bytes an upload block holds.
    pub block_size: usize,
    /// How long any request may go without a byte moving before it is a failed try; for a
    /// block upload's answer, how long past the time its body took to write before it is raced.
    pub silence: Duration,
}

impl Default for Tuning {
    /// The newest stock clients' retries, the stock upload's 8 MiB blocks, and the stock blob
    /// download's stall timeout as every request's silence.
    fn default() -> Self {
        Self {
            twirp: TwirpRetry::default(),
            storage: Retry::default(),
            rest: RestRetry::default(),
            block_size: 8 << 20,
            silence: ghartifact::STALL_TIMEOUT,
        }
    }
}

impl Tuning {
    /// The retries of the client `behaviour` follows, and the stock upload's 8 MiB blocks.
    pub fn of(behaviour: Behaviour) -> Self {
        let twirp = if behaviour.waits_by_retry_after() { TwirpRetry::default() } else { TwirpRetry::before_retry_after() };
        Self { twirp, ..Self::default() }
    }
}

/// What a command runs with.
pub struct Context<'a> {
    /// Where inputs and the runner's variables are read.
    pub env: &'a dyn Env,
    /// The directory relative paths start from.
    pub cwd: String,
    /// Where lines go.
    pub lines: Arc<Lines>,
    /// Milliseconds since 1970, now.
    pub now_ms: fn() -> i64,
    /// Retries and block size.
    pub tuning: Tuning,
    /// The stock release this command behaves as.
    pub behaviour: Behaviour,
}

impl std::fmt::Debug for Context<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("cwd", &self.cwd)
            .field("tuning", &self.tuning)
            .field("behaviour", &self.behaviour)
            .finish_non_exhaustive()
    }
}

/// Milliseconds since 1970 by the system clock.
pub fn system_now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

impl Context<'_> {
    /// The variable `key`, empty when unset.
    pub(crate) fn var(&self, key: &str) -> String {
        self.env.var(key).unwrap_or_default()
    }

    /// The artifact service client of this job, from `ACTIONS_RUNTIME_TOKEN` and
    /// `ACTIONS_RESULTS_URL`, writing its lines here.
    pub(crate) fn service(&self) -> Result<Arc<Service>, Error> {
        let mut config = Config::from_vars(|key| self.env.var(key))?;
        config.retry = self.tuning.twirp;
        config.silence = self.tuning.silence;
        config.user_agent = ghartifact::user_agent_of(&self.behaviour.client().to_string(), self.orchestration_id().as_deref());
        config.quota_says_recalculated = self.behaviour.quota_says_recalculated();
        config.log = self.lines.log();
        Ok(Arc::new(Service::new(config)))
    }

    /// The `User-Agent` of every request, naming the artifact client followed.
    pub(crate) fn user_agent(&self) -> String {
        let client = self.behaviour.client().to_string();
        ghartifact::user_agent_of(&client, self.orchestration_id().as_deref().map(str::trim))
    }

    /// `ACTIONS_ORCHESTRATION_ID`, when the client followed names it in its `User-Agent`.
    fn orchestration_id(&self) -> Option<String> {
        self.env.var("ACTIONS_ORCHESTRATION_ID").filter(|_| self.behaviour.sends_orchestration_id())
    }

    /// The stock client's check before every call: on GitHub Enterprise Server, or with a
    /// server URL that is not one, it warns as the client method `call` warns and fails.
    pub(crate) fn client_check(&self, call: &str) -> Result<(), Error> {
        let (name, message) = match ghes(&self.var("GITHUB_SERVER_URL")) {
            Some(false) => return Ok(()),
            Some(true) => ("GHESNotSupportedError", GHES),
            None => ("TypeError", "Invalid URL"),
        };
        let health = if call == "Artifact upload" { "Actions is" } else { "Actions and API requests are" };
        self.lines.warning(format!(
            "{call} failed with error: {name}: {message}.\n\nErrors can be temporary, so please try again and optionally run the action with debug mode enabled for more information.\n\nIf the error persists, please check whether {health} operating normally at [https://githubstatus.com](https://www.githubstatus.com)."
        ));
        Err(Error::Stock(message.to_owned()))
    }

    /// `core.setOutput`: appended to the `GITHUB_OUTPUT` file, or without one written as the
    /// old `::set-output` command after an empty line.
    pub(crate) fn set_output(&self, name: &str, value: &str) -> Result<(), Error> {
        if !self.var("GITHUB_OUTPUT").is_empty() {
            return Ok(workflow::set_output(self.env, name, value)?);
        }
        self.lines.info("");
        self.lines.info(workflow::command("set-output", &[("name", name)], value));
        Ok(())
    }
}

/// Whether `server_url` (`GITHUB_SERVER_URL`, default `https://github.com`) names GitHub
/// Enterprise Server, as `isGhes` decides: any host but `github.com`, `*.ghe.com` and
/// `*.localhost`. `None` for a URL JavaScript's `URL` refuses.
fn ghes(server_url: &str) -> Option<bool> {
    let url = if server_url.is_empty() { "https://github.com" } else { server_url };
    let (scheme, rest) = url.trim().split_once("://")?;
    if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().map(|h| format!("{h}]")).unwrap_or_default()
    } else {
        host_port.split(':').next().unwrap_or_default().to_owned()
    };
    if host.is_empty() {
        return None;
    }
    let host = host.to_uppercase();
    Some(!(host == "GITHUB.COM" || host.ends_with(".GHE.COM") || host.ends_with(".LOCALHOST")))
}

/// `ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT` read as `getMaxArtifactListCount` reads it: 1000 when
/// unset or empty, a failure when not a number of at least 1.
pub(crate) fn max_artifact_count(env: &dyn Env) -> Result<u64, Error> {
    let text = env.var("ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT").filter(|text| !text.is_empty()).unwrap_or_else(|| "1000".to_owned());
    inputs::js::parse_int(&text, None)
        .filter(|count| *count >= 1.0)
        .map(|count| inputs::js::to_i64(count).unsigned_abs())
        .ok_or_else(|| Error::Stock("Invalid value set for ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT env variable".to_owned()))
}

/// A timestamp from [`inputs::retention`] as a system time; one before 1970 is 1970.
pub(crate) fn system_time(at: inputs::retention::Timestamp) -> SystemTime {
    match (u64::try_from(at.seconds), u32::try_from(at.nanos)) {
        (Ok(seconds), Ok(nanos)) => UNIX_EPOCH + Duration::new(seconds, nanos),
        _ => UNIX_EPOCH,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghes_is_any_host_but_github_ghe_com_and_localhost() {
        assert_eq!(ghes(""), Some(false));
        assert_eq!(ghes("https://github.com"), Some(false));
        assert_eq!(ghes("https://GitHub.com:443/x"), Some(false));
        assert_eq!(ghes("https://acme.ghe.com"), Some(false));
        assert_eq!(ghes("http://api.localhost:8080"), Some(false));
        assert_eq!(ghes("https://github.acme.internal"), Some(true));
        assert_eq!(ghes("github.com"), None);
    }

    #[test]
    fn signatures_are_cut_out_of_lines() {
        assert_eq!(redact("GET https://b/x?sv=1&sig=abc%3D&se=2 failed"), "GET https://b/x?sv=1&sig=REDACTED&se=2 failed");
        assert_eq!(redact("sig=a sig= b"), "sig=REDACTED sig= b");
        assert_eq!(redact("no query"), "no query");
    }

    #[test]
    fn the_listing_limit_is_read_with_parse_int() {
        let env = |value: &str| std::collections::BTreeMap::from([("ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT".to_owned(), value.to_owned())]);
        assert_eq!(max_artifact_count(&env("")).unwrap(), 1000);
        assert_eq!(max_artifact_count(&env("250 artifacts")).unwrap(), 250);
        assert!(max_artifact_count(&env("0")).is_err());
        assert!(max_artifact_count(&env("lots")).is_err());
    }
}
