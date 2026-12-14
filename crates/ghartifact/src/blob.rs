//! Ranges of a signed download URL, read by many threads at once.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use ureq::Agent;
use ureq::http::Response;

use crate::Error;
use crate::http::{self, Retry, lock, scrub, snippet, transient};

/// Signs a new download URL of the same blob, for when the old one expired.
pub type Resign = Box<dyn Fn() -> Result<String, Error> + Send + Sync>;

/// A range, or an uploaded block, still running after this many times the time the recent ones'
/// median says it needs is raced by a second request.
pub(crate) const HEDGE_AFTER: u32 = 4;

/// Requests that race for one range or block at most.
pub(crate) const RACERS: usize = 3;

/// Recent times kept for the median.
pub(crate) const WINDOW: usize = 64;

/// Times needed before a range or block is raced.
const MIN_SAMPLES: usize = 3;

/// Bytes read from an answer's body at a time, between looks at whether the race was won.
const READ_STEP: usize = 256 << 10;

/// How a [`Blob`] connects and tries again.
#[derive(Clone, Debug)]
pub struct BlobOptions {
    /// Threads expected to read at once; this many connections, and as many more for races,
    /// are kept open for reuse.
    pub connections: usize,
    /// How a failed range is tried again.
    pub retry: Retry,
    /// How long a request may go without a byte moving before it is a failed try, as
    /// [`crate::STALL_TIMEOUT`].
    pub silence: Duration,
    /// The `User-Agent` header.
    pub user_agent: String,
}

impl Default for BlobOptions {
    fn default() -> Self {
        Self { connections: 32, retry: Retry::default(), silence: http::STALL_TIMEOUT, user_agent: crate::user_agent(None) }
    }
}

/// Random-access reads of a blob behind a signed download URL.
///
/// Many threads may call [`Blob::read_range`] at once; each request takes a kept-alive
/// connection of its own. A range that runs four times longer than the median of the recent
/// ranges says it needs is raced by another request for it, and again after as long, up to three
/// requests; the first whole answer wins and the others stop reading and drop their connections.
/// A request on which no byte moves for [`BlobOptions::silence`] fails, so a first range, which
/// has no recent ones to be raced by, is freed too. A `403` signs a new URL once and tries
/// again. Other failures are tried again by [`BlobOptions::retry`], each try on another
/// connection.
pub struct Blob {
    agent: Agent,
    /// The URL and how many times it was signed anew.
    url: RwLock<(u64, String)>,
    resign: Resign,
    /// Held while a new URL is signed, so threads refused at once sign it once.
    resigning: Mutex<()>,
    times: Arc<Times>,
    retry: Retry,
    head: OnceLock<Head>,
}

/// What blob storage says of a blob besides its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    /// Its size in bytes.
    pub size: u64,
    /// Its `Content-Type`, if the answer has one.
    pub content_type: Option<String>,
    /// Its `Content-Disposition`, if the answer has one.
    pub content_disposition: Option<String>,
}

impl std::fmt::Debug for Blob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let url = self.url.read().map(|u| scrub(&u.1)).unwrap_or_default();
        f.debug_struct("Blob").field("url", &url).finish_non_exhaustive()
    }
}

impl Blob {
    /// A reader of the blob at the signed URL `url`; `resign` signs a new URL of it.
    pub fn new(url: String, resign: Resign, options: &BlobOptions) -> Self {
        let connections = options.connections.max(1);
        Self {
            agent: http::agent(&options.user_agent, connections * 2, options.silence),
            url: RwLock::new((0, url)),
            resign,
            resigning: Mutex::new(()),
            times: Arc::new(Times::default()),
            retry: options.retry,
            head: OnceLock::new(),
        }
    }

    /// The blob's size in bytes, asked of the server once.
    pub fn size(&self) -> io::Result<u64> {
        Ok(self.head()?.size)
    }

    /// The blob's size, content type and file name, asked of the server once.
    pub fn head(&self) -> io::Result<&Head> {
        if let Some(head) = self.head.get() {
            return Ok(head);
        }
        let head = self.tried(|agent, url| probe(agent, url, true)).map_err(io::Error::other)?;
        Ok(self.head.get_or_init(|| head))
    }

    /// The `len` bytes at `offset`, exactly.
    pub fn read_range(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let range = Range { offset, len };
        self.tried(|agent, url| self.race(agent, url, range)).map_err(io::Error::other)
    }

    /// `attempt` on the current URL, signing a new one on the first `403` and trying again on
    /// other failures by the retry rules, each retry on a connection of its own.
    fn tried<T>(&self, attempt: impl Fn(&Agent, &str) -> Result<T, Miss>) -> Result<T, Error> {
        let mut failed = 0;
        let mut resigned = false;
        loop {
            let (signed, url) = self.url.read().map(|u| u.clone()).unwrap_or_else(|e| e.into_inner().clone());
            let fresh;
            let agent = if failed == 0 {
                &self.agent
            } else {
                fresh = http::fresh(&self.agent);
                &fresh
            };
            match attempt(agent, &url) {
                Ok(value) => return Ok(value),
                Err(Miss::Refused(error)) if resigned => return Err(error),
                Err(Miss::Refused(_)) => {
                    self.resign(signed)?;
                    resigned = true;
                }
                Err(Miss::Again(error)) => {
                    failed += 1;
                    if failed >= self.retry.tries {
                        return Err(error);
                    }
                    thread::sleep(self.retry.wait(failed));
                }
                Err(Miss::Fatal(error)) => return Err(error),
            }
        }
    }

    /// Signs a new URL, unless another thread did since `signed`.
    fn resign(&self, signed: u64) -> Result<(), Error> {
        let _one = lock(&self.resigning);
        if self.url.read().map(|u| u.0).unwrap_or_else(|e| e.into_inner().0) != signed {
            return Ok(());
        }
        let fresh = (self.resign)().map_err(|e| Error::Resign(Box::new(e)))?;
        let mut url = self.url.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        *url = (signed + 1, fresh);
        Ok(())
    }

    /// Reads `range` from `url`, racing it with another request when it runs long.
    fn race(&self, agent: &Agent, url: &str, range: Range) -> Result<Vec<u8>, Miss> {
        let race = Arc::new(Race {
            agent: agent.clone(),
            url: url.to_owned(),
            range,
            over: AtomicBool::new(false),
            outcomes: Mutex::new(Vec::new()),
        });
        self.launch(&race);
        let mut launched = 1;
        let mut last = Instant::now();
        let mut held = lock(&self.times.recent);
        loop {
            {
                let mut outcomes = lock(&race.outcomes);
                if let Some(won) = outcomes.iter().position(Result::is_ok) {
                    race.over.store(true, Ordering::SeqCst);
                    return outcomes.swap_remove(won);
                }
                if outcomes.len() == launched {
                    race.over.store(true, Ordering::SeqCst);
                    return outcomes.remove(0);
                }
            }
            let due = (launched < RACERS).then(|| expected(&held, range.len)).flatten().map(|e| last + e * HEDGE_AFTER);
            match due {
                Some(due) if Instant::now() >= due => {
                    drop(held);
                    self.launch(&race);
                    launched += 1;
                    last = Instant::now();
                    held = lock(&self.times.recent);
                }
                Some(due) => {
                    let wait = due.saturating_duration_since(Instant::now());
                    held = self.times.wake.wait_timeout(held, wait).unwrap_or_else(|e| e.into_inner()).0;
                }
                None => held = self.times.wake.wait(held).unwrap_or_else(|e| e.into_inner()),
            }
        }
    }

    /// Starts one more request of `race` on its own thread; its outcome joins the race's.
    fn launch(&self, race: &Arc<Race>) {
        let times = Arc::clone(&self.times);
        let racer = Arc::clone(race);
        let spawned = thread::Builder::new().name("blob-range".into()).spawn(move || {
            let start = Instant::now();
            let outcome = fetch(&racer);
            times.finished(&racer, outcome, start.elapsed());
        });
        if let Err(error) = spawned {
            let failure = Miss::Again(Error::Read { action: "starting a reader for", url: scrub(&race.url), source: error });
            self.times.finished(race, Err(failure), Duration::ZERO);
        }
    }
}

/// Bytes `offset..offset + len` of a blob.
#[derive(Clone, Copy, Debug)]
struct Range {
    offset: u64,
    len: usize,
}

/// Why one request for a range failed.
enum Miss {
    /// `403`: the URL expired.
    Refused(Error),
    /// Worth trying again on another connection.
    Again(Error),
    /// Not worth trying again.
    Fatal(Error),
}

/// The requests racing for one range, and their outcomes.
struct Race {
    /// The agent whose connections the requests take.
    agent: Agent,
    url: String,
    range: Range,
    /// Set once the reader has its answer: the requests still running stop reading.
    over: AtomicBool,
    outcomes: Mutex<Vec<Result<Vec<u8>, Miss>>>,
}

/// The recent range times, and the signal that a request ended.
#[derive(Default)]
struct Times {
    /// The time and bytes of each recent whole answer.
    recent: Mutex<VecDeque<(Duration, usize)>>,
    wake: Condvar,
}

impl Times {
    /// Records a request's outcome in its race and wakes every waiting reader.
    fn finished(&self, race: &Race, outcome: Result<Vec<u8>, Miss>, took: Duration) {
        let mut recent = lock(&self.recent);
        if let Ok(bytes) = &outcome {
            if recent.len() == WINDOW {
                recent.pop_front();
            }
            recent.push_back((took, bytes.len()));
        }
        lock(&race.outcomes).push(outcome);
        drop(recent);
        self.wake.notify_all();
    }
}

/// The time a range of `len` bytes needs by the median of the recent ranges, `None` until there
/// are enough of them.
///
/// A recent range of `b` bytes that took `t` says `len` bytes take `t * len / b`, but no less
/// than `t`: a short range still pays a whole request's latency.
pub(crate) fn expected(recent: &VecDeque<(Duration, usize)>, len: usize) -> Option<Duration> {
    if recent.len() < MIN_SAMPLES {
        return None;
    }
    let mut needs: Vec<f64> =
        recent.iter().map(|(took, bytes)| took.as_secs_f64() * (len as f64 / (*bytes).max(1) as f64).max(1.0)).collect();
    let middle = needs.len() / 2;
    let (_, median, _) = needs.select_nth_unstable_by(middle, f64::total_cmp);
    Some(Duration::from_secs_f64(*median))
}

/// Whether a failed answer's status is worth trying again.
fn again(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

/// The failure of an answer whose status is not the one wanted.
fn refusal(action: &'static str, url: &str, response: Response<ureq::Body>) -> Miss {
    let status = response.status().as_u16();
    let error = Error::Status { action, url: scrub(url), status, body: snippet(response) };
    match status {
        403 => Miss::Refused(error),
        status if again(status) => Miss::Again(error),
        _ => Miss::Fatal(error),
    }
}

/// The failure of a request that got no answer.
fn unanswered(action: &'static str, url: &str, source: ureq::Error) -> Miss {
    let again = transient(&source);
    let error = Error::Transport { action, url: scrub(url), source };
    if again { Miss::Again(error) } else { Miss::Fatal(error) }
}

/// What a read of the blob says of it: its size, from a one-byte range's `Content-Range` or
/// the whole body's `Content-Length` when the server sends it all, and its content type and file
/// name. An empty blob refuses the range with `416`, which says nothing more, so it is then read
/// whole.
fn probe(agent: &Agent, url: &str, ranged: bool) -> Result<Head, Miss> {
    const ACTION: &str = "reading the size of";
    let request = agent.get(url);
    let request = if ranged { request.header("Range", "bytes=0-0") } else { request };
    let response = request.call().map_err(|e| unanswered(ACTION, url, e))?;
    let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let status = response.status().as_u16();
    let total = match status {
        206 | 416 => header("content-range").and_then(|range| range.rsplit('/').next()?.trim().parse().ok()),
        200 => header("content-length").and_then(|length| length.trim().parse().ok()),
        _ => return Err(refusal(ACTION, url, response)),
    };
    let (content_type, content_disposition) = (header("content-type"), header("content-disposition"));
    // The one byte, or the error's short body, is read so the connection is reused.
    let _ = io::copy(&mut response.into_body().into_reader().take(1 << 20), &mut io::sink());
    if ranged && status == 416 && total == Some(0) {
        return probe(agent, url, false);
    }
    let size =
        total.ok_or_else(|| Miss::Fatal(Error::Answer { action: ACTION, url: scrub(url), problem: "the answer states no size".into() }))?;
    Ok(Head { size, content_type, content_disposition })
}

/// One request of `race`; stops reading once the race is over.
fn fetch(race: &Race) -> Result<Vec<u8>, Miss> {
    const ACTION: &str = "reading a range of";
    let (agent, url, range, over) = (&race.agent, race.url.as_str(), race.range, &race.over);
    let wrong = |problem: String| Error::Answer { action: ACTION, url: scrub(url), problem };
    let last = range.offset + range.len as u64 - 1;
    let response =
        agent.get(url).header("Range", format!("bytes={}-{last}", range.offset)).call().map_err(|e| unanswered(ACTION, url, e))?;
    if response.status().as_u16() != 206 {
        return Err(refusal(ACTION, url, response));
    }
    let stated = response.headers().get("content-range").and_then(|v| v.to_str().ok()).unwrap_or_default();
    let wanted = format!("bytes {}-{last}/", range.offset);
    if !stated.starts_with(&wanted) {
        return Err(Miss::Fatal(wrong(format!("asked for {wanted}, got Content-Range '{stated}'"))));
    }
    let mut reader = response.into_body().into_reader();
    let mut bytes = vec![0; range.len];
    let mut filled = 0;
    while filled < range.len {
        if over.load(Ordering::SeqCst) {
            return Err(Miss::Fatal(wrong("the race was won by another request".into())));
        }
        let step = (filled + READ_STEP).min(range.len);
        match reader.read(&mut bytes[filled..step]) {
            Ok(0) => {
                return Err(Miss::Again(wrong(format!("the answer ended after {filled} of {} bytes", range.len))));
            }
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(source) => {
                return Err(Miss::Again(Error::Read { action: ACTION, url: scrub(url), source }));
            }
        }
    }
    // Reading to the end hands the connection back for reuse, and finds a body too long.
    match reader.read(&mut [0; 1]) {
        Ok(0) => Ok(bytes),
        Ok(_) => Err(Miss::Again(wrong(format!("the answer is longer than {} bytes", range.len)))),
        Err(source) => Err(Miss::Again(Error::Read { action: ACTION, url: scrub(url), source })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_time_scales_up_with_bytes_but_not_below_a_request() {
        let ms = Duration::from_millis;
        let mut recent = VecDeque::new();
        recent.push_back((ms(100), 1000));
        recent.push_back((ms(300), 1000));
        assert_eq!(expected(&recent, 1000), None);
        recent.push_back((ms(200), 1000));
        assert_eq!(expected(&recent, 1000), Some(ms(200)));
        assert_eq!(expected(&recent, 2000), Some(ms(400)));
        assert_eq!(expected(&recent, 10), Some(ms(200)));
    }
}
