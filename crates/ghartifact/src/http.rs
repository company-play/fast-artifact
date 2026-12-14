//! What the service client, the upload and the blob reader share: agents, retries, URLs.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ureq::Agent;
use ureq::config::ConfigBuilder;
use ureq::http::Response;
use ureq::typestate::AgentScope;

use crate::Error;

/// The Azure Blob Storage REST version sent with block uploads.
pub(crate) const STORAGE_VERSION: &str = "2024-11-04";

/// Bytes of a failed answer's body kept for its error.
const SNIPPET: u64 = 512;

/// How long a request may go without a byte moving before it is given up: the stall timeout of
/// the stock clients' blob download, `streamExtractExternal`'s `timeout` of 30 000 ms in
/// `@actions/artifact` 2.3.2 through 6.3.1. Every request here is held to it while it connects
/// and sends, and every request but a block upload while it waits for or reads its answer; a
/// request given up counts as a failed try. A block upload's wait for its answer is never cut:
/// silence there starts a race ([`crate::BlockUpload`]).
pub const STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// When blob storage requests are tried again, as the Azure storage SDK's exponential policy does.
///
/// A request is tried at most `tries` times. After the `n`th failure it waits
/// `(2^(n-1) - 1) * delay`, at most `max_delay`: no wait, then `delay`, then `3 * delay`; with
/// the defaults 0 s, 4 s and 12 s.
#[derive(Clone, Copy, Debug)]
pub struct Retry {
    /// Tries in all, the first included.
    pub tries: u32,
    /// The step of the exponential wait.
    pub delay: Duration,
    /// The longest wait.
    pub max_delay: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self { tries: 4, delay: Duration::from_secs(4), max_delay: Duration::from_secs(120) }
    }
}

impl Retry {
    /// The wait after the `failed`th failed try, counted from 1.
    pub(crate) fn wait(&self, failed: u32) -> Duration {
        let steps = 2u32.saturating_pow(failed.saturating_sub(1)).saturating_sub(1);
        self.delay.saturating_mul(steps).min(self.max_delay)
    }
}

/// An agent that hands back every status as an answer, keeps up to `idle` connections open, and
/// gives up a request on which no byte moves for `silence` ([`silent_after`]).
pub(crate) fn agent(user_agent: &str, idle: usize, silence: Duration) -> Agent {
    let builder = Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(user_agent)
        .max_idle_connections(idle.max(1))
        .max_idle_connections_per_host(idle.max(1));
    silent_after(builder, silence).build().into()
}

/// `builder` giving up a request when resolving its host, connecting, or any one read or write
/// of it waits `silence`: a transfer that keeps moving is never cut, one that stops is.
pub(crate) fn silent_after(builder: ConfigBuilder<AgentScope>, silence: Duration) -> ConfigBuilder<AgentScope> {
    builder.timeout_resolve(Some(silence)).timeout_connect(Some(silence)).timeout_per_read(Some(silence)).timeout_per_write(Some(silence))
}

/// An agent for block uploads, keeping one connection open: given up when resolving, connecting
/// or one write waits `silence`, but never while it waits for its answer, which a block upload's
/// race watches instead.
pub(crate) fn sending_agent(user_agent: &str, silence: Duration) -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(user_agent)
        .max_idle_connections(1)
        .max_idle_connections_per_host(1)
        .timeout_resolve(Some(silence))
        .timeout_connect(Some(silence))
        .timeout_per_write(Some(silence))
        .build()
        .into()
}

/// An agent like `agent` with no open connections, for a retry that must not reuse one.
pub(crate) fn fresh(agent: &Agent) -> Agent {
    agent.config().new_agent()
}

/// The URL without its query, which holds the signature.
pub(crate) fn scrub(url: &str) -> String {
    url.split('?').next().unwrap_or(url).to_owned()
}

/// `url` with `extra` added to its query.
pub(crate) fn with_query(url: &str, extra: &str) -> String {
    let joint = if url.contains('?') { '&' } else { '?' };
    format!("{url}{joint}{extra}")
}

/// The first bytes of an answer's body, as text.
pub(crate) fn snippet(response: Response<ureq::Body>) -> String {
    let mut bytes = Vec::new();
    // A body that cannot be read leaves the snippet short; the status already says what failed.
    let _ = response.into_body().into_reader().take(SNIPPET).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Whether a request that failed with `error` before an answer is tried again.
pub(crate) fn transient(error: &ureq::Error) -> bool {
    matches!(
        error,
        ureq::Error::Io(_)
            | ureq::Error::Timeout(_)
            | ureq::Error::HostNotFound
            | ureq::Error::ConnectionFailed
            | ureq::Error::Protocol(_)
            | ureq::Error::Tls(_)
            | ureq::Error::Rustls(_)
    )
}

/// The Node.js code of a failure `@actions/artifact` does not retry and names as unreachable.
pub(crate) fn network_code(error: &ureq::Error) -> Option<&'static str> {
    match error {
        ureq::Error::HostNotFound => Some("ENOTFOUND"),
        ureq::Error::ConnectionFailed => Some("ECONNREFUSED"),
        ureq::Error::Timeout(_) => Some("ETIMEDOUT"),
        ureq::Error::Io(io) => match io.kind() {
            io::ErrorKind::ConnectionRefused => Some("ECONNREFUSED"),
            io::ErrorKind::ConnectionReset => Some("ECONNRESET"),
            io::ErrorKind::TimedOut => Some("ETIMEDOUT"),
            io::ErrorKind::HostUnreachable | io::ErrorKind::NetworkUnreachable => Some("EHOSTUNREACH"),
            _ => None,
        },
        _ => None,
    }
}

/// 64 random bits, from the standard library's per-process random hash keys.
pub(crate) fn random() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    hasher.write_u128(now.as_nanos());
    hasher.finish()
}

/// The lock, also when a thread panicked holding it: every value behind these locks stays whole.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One `PUT` to blob storage.
pub(crate) struct Put<'a> {
    /// What it does, for errors.
    pub action: &'static str,
    /// The signed URL with the operation's query.
    pub url: &'a str,
    /// The body.
    pub body: &'a [u8],
    /// Headers besides the length.
    pub headers: &'a [(&'a str, &'a str)],
}

/// Sends `put`, trying again by `retry` on what the Azure storage SDK retries: connection
/// failures, 500 and 503. Each retry opens a connection of its own.
pub(crate) fn put(agent: &Agent, put: &Put<'_>, retry: &Retry) -> Result<(), Error> {
    let mut failed = 0;
    loop {
        let tried = if failed == 0 { put_once(agent, put) } else { put_once(&fresh(agent), put) };
        let Err(failure) = tried else { return Ok(()) };
        let (again, error) = *failure;
        failed += 1;
        if !again || failed >= retry.tries {
            return Err(error);
        }
        thread::sleep(retry.wait(failed));
    }
}

/// A failed send: whether it is worth another try, and the error; boxed, as an error is large.
pub(crate) type PutFailure = Box<(bool, Error)>;

/// Sends `put` once on `agent`.
pub(crate) fn put_once(agent: &Agent, put: &Put<'_>) -> Result<(), PutFailure> {
    let mut request = agent.put(put.url);
    for (name, value) in put.headers {
        request = request.header(*name, *value);
    }
    answered(put, request.send(put.body))
}

/// Sends `put` once on `agent`, its body taken from `body`, which gives the bytes of `put.body`;
/// an error `body` gives ends the request.
pub(crate) fn put_once_from(agent: &Agent, put: &Put<'_>, body: &mut dyn Read) -> Result<(), PutFailure> {
    let mut request = agent.put(put.url).header("Content-Length", put.body.len().to_string());
    for (name, value) in put.headers {
        request = request.header(*name, *value);
    }
    answered(put, request.send(ureq::SendBody::from_reader(body)))
}

/// What a sent `put` came to.
fn answered(put: &Put<'_>, sent: Result<Response<ureq::Body>, ureq::Error>) -> Result<(), PutFailure> {
    match sent {
        Ok(response) if response.status().is_success() => {
            // Reading the empty body to its end hands the connection back for reuse.
            let _ = io::copy(&mut response.into_body().into_reader(), &mut io::sink());
            Ok(())
        }
        Ok(response) => {
            let status = response.status().as_u16();
            let error = Error::Status { action: put.action, url: scrub(put.url), status, body: snippet(response) };
            Err(Box::new((matches!(status, 500 | 503), error)))
        }
        Err(source) => Err(Box::new((transient(&source), Error::Transport { action: put.action, url: scrub(put.url), source }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_waits_grow_like_the_azure_sdk() {
        let retry = Retry::default();
        let waits: Vec<u64> = (1..=4).map(|n| retry.wait(n).as_secs()).collect();
        assert_eq!(waits, [0, 4, 12, 28]);
        assert_eq!(retry.wait(10).as_secs(), 120);
    }
}
