//! Bytes written to a signed upload URL as Azure block blob blocks, on many connections.
//!
//! A block's request that runs long by the recent blocks' times is raced by another on a
//! connection of its own, and the first to succeed sends the block: one stalled connection does
//! not hold the upload. So is one whose answer is silent too long once its body is written
//! ([`UploadOptions::silence`] and the time the body took to write), which also frees a first
//! block, before there are recent times. A wait for an answer is never given up: when every
//! request of a block is silent the upload waits, and only a [`Stopper`] ends it. A request
//! that fails, or on which no byte is written or no connection made for the silence, is a
//! failed try, tried again by the retry rules.
//! Sending a block twice is safe: a block id names its bytes until the list is committed.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::mem;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossbeam_channel::{Receiver, Sender, bounded};
use sha2::{Digest, Sha256};
use ureq::Agent;

use crate::Error;
use crate::blob::{HEDGE_AFTER, RACERS, WINDOW, expected};
use crate::http::{self, Put, PutFailure, Retry, STORAGE_VERSION, lock, with_query};

/// How a [`BlockUpload`] cuts and sends.
#[derive(Clone, Debug)]
pub struct UploadOptions {
    /// Bytes a block holds; the last block holds what is left.
    pub block_size: usize,
    /// Blocks sent at once, each on its own connection.
    pub connections: usize,
    /// Full blocks waiting for a connection before `write` waits too.
    pub queue: usize,
    /// The blob's content type, set when the block list is committed.
    pub content_type: String,
    /// How a failed block or commit is tried again.
    pub retry: Retry,
    /// How long a block request may go without connecting or writing a byte before it is a
    /// failed try, and how long its answer may be silent, past the time its body took to
    /// write, before another request races it; as [`crate::STALL_TIMEOUT`].
    pub silence: Duration,
    /// The `User-Agent` header.
    pub user_agent: String,
    /// Told the bytes sent so far after every block sent.
    pub progress: Option<Progress>,
}

/// Called with the bytes of every block sent so far, each time one more block is sent, as the
/// Azure storage SDK's `onProgress` is. Calls never overlap, and the count only grows.
#[derive(Clone)]
pub struct Progress(pub Arc<dyn Fn(u64) + Send + Sync>);

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Progress")
    }
}

impl Default for UploadOptions {
    fn default() -> Self {
        Self {
            block_size: 8 << 20,
            connections: 8,
            queue: 8,
            content_type: "application/zip".to_owned(),
            retry: Retry::default(),
            silence: http::STALL_TIMEOUT,
            user_agent: crate::user_agent(None),
            progress: None,
        }
    }
}

/// What was uploaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uploaded {
    /// Bytes in the blob.
    pub size: u64,
    /// The SHA-256 of the blob's bytes.
    pub sha256: [u8; 32],
    /// Blocks it was sent in.
    pub blocks: u64,
    /// Times a block was sent again because a request for it ran long or its answer was silent.
    pub raced: u64,
}

impl Uploaded {
    /// The SHA-256 in lower-case hex, as the service takes it.
    pub fn sha256_hex(&self) -> String {
        self.sha256.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// What the writer and the sending threads share.
#[derive(Default)]
struct Shared {
    /// Set once a block failed or the upload was dropped: later blocks are not sent.
    stop: AtomicBool,
    /// The first block's failure.
    failure: Mutex<Option<Error>>,
    /// Bytes of the blocks sent so far.
    sent: Mutex<u64>,
    /// The time and bytes of each recent block request that succeeded.
    recent: Mutex<VecDeque<(Duration, usize)>>,
    /// Signalled when a block request ends.
    wake: Condvar,
    /// Times a block was sent again because a request for it ran long or its answer was silent.
    raced: AtomicU64,
}

/// The requests racing in one try to send a block.
struct Race {
    /// The block's URL.
    url: Arc<str>,
    block: Arc<Vec<u8>>,
    /// Set once the race is won or given up: a request still writing its body stops.
    over: AtomicBool,
    /// Each request started, in the order started.
    racers: Mutex<Vec<Racer>>,
}

/// One request of a [`Race`].
struct Racer {
    /// When its answer counts as silent: set once its body is written.
    silent_at: Option<Instant>,
    /// How it ended, once it did: a failure comes with whether it is worth another try.
    outcome: Option<Result<(), PutFailure>>,
    /// The agent it runs on, shut down when it loses the race while still running.
    agent: Agent,
}

impl Shared {
    /// Stops the upload with `error`, unless an earlier failure stopped it, and wakes every
    /// sender waiting on a race.
    fn fail(&self, error: Error) {
        lock(&self.failure).get_or_insert(error);
        self.stop.store(true, Ordering::SeqCst);
        let _recent = lock(&self.recent);
        self.wake.notify_all();
    }

    /// Records the outcome of request `index` of `race` and wakes every waiting sender.
    fn finished(&self, (race, index): (&Race, usize), outcome: Result<(), PutFailure>, took: Duration) {
        let mut recent = lock(&self.recent);
        if outcome.is_ok() {
            if recent.len() == WINDOW {
                recent.pop_front();
            }
            recent.push_back((took, race.block.len()));
        }
        if let Some(racer) = lock(&race.racers).get_mut(index) {
            racer.outcome = Some(outcome);
        }
        drop(recent);
        self.wake.notify_all();
    }

    /// Records when the answer of request `index` of `race` counts as silent and wakes every
    /// waiting sender.
    fn written(&self, (race, index): (&Race, usize), silent_at: Instant) {
        let recent = lock(&self.recent);
        if let Some(racer) = lock(&race.racers).get_mut(index) {
            racer.silent_at = Some(silent_at);
        }
        drop(recent);
        self.wake.notify_all();
    }

    /// Counts a block of `len` bytes sent and tells `progress`, under the count's lock so the
    /// calls come one at a time and in order.
    fn sent(&self, len: usize, progress: Option<&Progress>) {
        let mut sent = lock(&self.sent);
        *sent += len as u64;
        if let Some(progress) = progress {
            (progress.0)(*sent);
        }
    }
}

/// A blob written through [`Write`], sent as Azure block blob blocks while the caller writes.
///
/// Bytes are cut into blocks of [`UploadOptions::block_size`]; each full block is sent on one of
/// [`UploadOptions::connections`] threads, as the Azure storage SDK's `uploadStream` sends it
/// (`PUT <url>&comp=block&blockid=<id>`). At most `connections + queue + 1` blocks are held:
/// `write` waits while every sending thread is busy and the queue is full. [`BlockUpload::finish`]
/// commits the block list. The SHA-256 is taken on the writer's thread as bytes arrive.
/// [`UploadOptions::progress`] hears the bytes sent after each block.
pub struct BlockUpload {
    url: String,
    agent: Agent,
    options: UploadOptions,
    /// The block being filled.
    block: Vec<u8>,
    /// Blocks handed to the sending threads.
    blocks: u64,
    size: u64,
    hash: Sha256,
    /// Starts every block id of this upload.
    prefix: String,
    sender: Option<Sender<(u64, Vec<u8>)>>,
    threads: Vec<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl BlockUpload {
    /// An upload to the signed blob URL `url`.
    pub fn new(url: &str, options: UploadOptions) -> Result<Self, Error> {
        let connections = options.connections.max(1);
        let agent = http::agent(&options.user_agent, 1, options.silence);
        let (sender, receiver) = bounded(options.queue);
        let shared = Arc::new(Shared::default());
        let prefix = block_prefix();
        let mut threads = Vec::with_capacity(connections);
        for index in 0..connections {
            let sending = Sending {
                own: http::sending_agent(&options.user_agent, options.silence),
                url: url.to_owned(),
                prefix: prefix.clone(),
                retry: options.retry,
                silence: options.silence,
                progress: options.progress.clone(),
                shared: Arc::clone(&shared),
            };
            let receiver = receiver.clone();
            let spawned = thread::Builder::new().name(format!("block-upload-{index}")).spawn(move || sending.run(&receiver));
            match spawned {
                Ok(handle) => threads.push(handle),
                Err(_) => {
                    shared.stop.store(true, Ordering::SeqCst);
                    drop(sender);
                    threads.into_iter().for_each(|t: JoinHandle<()>| drop(t.join()));
                    return Err(Error::Thread("could not start"));
                }
            }
        }
        Ok(Self {
            url: url.to_owned(),
            agent,
            block: Vec::with_capacity(options.block_size),
            options,
            blocks: 0,
            size: 0,
            hash: Sha256::new(),
            prefix,
            sender: Some(sender),
            threads,
            shared,
        })
    }

    /// A handle that stops this upload from another thread.
    pub fn stopper(&self) -> Stopper {
        Stopper(Arc::clone(&self.shared))
    }

    /// Full blocks waiting for a sending thread, not yet being sent.
    pub fn waiting(&self) -> usize {
        self.sender.as_ref().map_or(0, Sender::len)
    }

    /// Stops sending and commits nothing; the block failure that stopped the upload, if one did.
    pub fn abort(mut self) -> Option<Error> {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.close().err()
    }

    /// Sends what is left, waits for every block and commits the block list.
    pub fn finish(mut self) -> Result<Uploaded, Error> {
        if !self.block.is_empty() {
            self.send().map_err(|_| self.failure())?;
        }
        self.close()?;
        let mut list = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><BlockList>"#);
        for index in 0..self.blocks {
            list.push_str("<Latest>");
            list.push_str(&block_id(&self.prefix, index));
            list.push_str("</Latest>");
        }
        list.push_str("</BlockList>");
        let url = with_query(&self.url, "comp=blocklist");
        let headers = [
            ("Content-Type", "application/xml"),
            ("x-ms-version", STORAGE_VERSION),
            ("x-ms-blob-content-type", self.options.content_type.as_str()),
        ];
        let commit = Put { action: "committing the block list to", url: &url, body: list.as_bytes(), headers: &headers };
        http::put(&self.agent, &commit, &self.options.retry)?;
        let hash = mem::take(&mut self.hash);
        Ok(Uploaded {
            size: self.size,
            sha256: hash.finalize().into(),
            blocks: self.blocks,
            raced: self.shared.raced.load(Ordering::SeqCst),
        })
    }

    /// Hands the filled block to the sending threads, waiting while they are all busy.
    fn send(&mut self) -> io::Result<()> {
        let block = mem::replace(&mut self.block, Vec::with_capacity(self.options.block_size));
        let sender = self.sender.as_ref().ok_or_else(|| io::Error::other("the upload is closed"))?;
        sender.send((self.blocks, block)).map_err(|_| io::Error::other("every upload thread ended"))?;
        self.blocks += 1;
        Ok(())
    }

    /// Ends the sending threads after the blocks queued; the first block failure, if any.
    fn close(&mut self) -> Result<(), Error> {
        drop(self.sender.take());
        let mut panicked = false;
        for handle in self.threads.drain(..) {
            panicked |= handle.join().is_err();
        }
        if panicked {
            return Err(Error::Thread("panicked"));
        }
        lock(&self.shared.failure).take().map_or(Ok(()), Err)
    }

    /// The first block failure, or what stopped the threads.
    fn failure(&mut self) -> Error {
        match self.close() {
            Err(error) => error,
            Ok(()) => Error::Thread("ended before the upload did"),
        }
    }

    /// The failure that stops writing, as an I/O error.
    fn check(&self) -> io::Result<()> {
        if !self.shared.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        let reason = lock(&self.shared.failure).as_ref().map(ToString::to_string);
        Err(io::Error::other(reason.unwrap_or_else(|| "the upload stopped".to_owned())))
    }
}

impl Write for BlockUpload {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        let take = (self.options.block_size - self.block.len()).min(buf.len());
        self.block.extend_from_slice(&buf[..take]);
        self.hash.update(&buf[..take]);
        self.size += take as u64;
        if self.block.len() == self.options.block_size {
            self.send()?;
        }
        Ok(take)
    }

    /// Does nothing: a block is sent once full, the last one by [`BlockUpload::finish`].
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for BlockUpload {
    /// An upload dropped before [`BlockUpload::finish`] sends nothing more and commits nothing.
    fn drop(&mut self) {
        if self.sender.is_some() {
            self.shared.stop.store(true, Ordering::SeqCst);
            // A dropped upload has no caller left to tell.
            let _ = self.close();
        }
    }
}

/// Stops a [`BlockUpload`] from another thread: no block is sent after, the senders stop
/// waiting on their requests, and writing, [`BlockUpload::finish`] and [`BlockUpload::abort`]
/// answer the error given.
#[derive(Clone)]
pub struct Stopper(Arc<Shared>);

impl std::fmt::Debug for Stopper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Stopper")
    }
}

impl Stopper {
    /// Stops the upload with `error`, unless a failure stopped it first.
    pub fn stop(&self, error: Error) {
        self.0.fail(error);
    }
}

/// One sending thread's part.
struct Sending {
    /// The connection its first request for a block runs on; a new one once a request on it
    /// lost a race still running.
    own: Agent,
    url: String,
    prefix: String,
    retry: Retry,
    silence: Duration,
    progress: Option<Progress>,
    shared: Arc<Shared>,
}

impl Sending {
    /// Sends queued blocks until the writer closes the queue; after a failure, only drains it so
    /// the writer never waits on a full queue.
    fn run(mut self, receiver: &Receiver<(u64, Vec<u8>)>) {
        for (index, block) in receiver {
            if self.shared.stop.load(Ordering::SeqCst) {
                continue;
            }
            let id = block_id(&self.prefix, index);
            let url = with_query(&self.url, &format!("comp=block&blockid={}", percent(&id)));
            let len = block.len();
            match self.send(&Arc::from(url), &Arc::new(block)) {
                Ok(()) => self.shared.sent(len, self.progress.as_ref()),
                Err(error) => self.shared.fail(error),
            }
        }
    }

    /// Sends `block` to `url`, trying again by the retry rules on what the Azure storage SDK
    /// retries: connection failures, 500 and 503. Each retry opens a connection of its own.
    fn send(&mut self, url: &Arc<str>, block: &Arc<Vec<u8>>) -> Result<(), Error> {
        let mut failed = 0;
        loop {
            let race = Arc::new(Race {
                url: Arc::clone(url),
                block: Arc::clone(block),
                over: AtomicBool::new(false),
                racers: Mutex::new(Vec::new()),
            });
            let own = failed == 0;
            let agent = if own { self.own.clone() } else { http::fresh(&self.own) };
            let tried = self.race(&race, agent);
            if self.end(&race) && own {
                self.own = http::fresh(&self.own);
            }
            let Err(failure) = tried else { return Ok(()) };
            let (again, error) = *failure;
            failed += 1;
            if !again || failed >= self.retry.tries || self.shared.stop.load(Ordering::SeqCst) {
                return Err(error);
            }
            thread::sleep(self.retry.wait(failed));
        }
    }

    /// One try: a request on `agent`, and another on a connection of its own each time the
    /// newest one runs long by the recent blocks' times, or every one still running has written
    /// its body and its answer is silent past its time. The first request to succeed sends the
    /// block; the try fails when every request it started did, with the first one's failure.
    /// With [`RACERS`] started and all silent it waits for one to end, or for a stop.
    fn race(&self, race: &Arc<Race>, agent: Agent) -> Result<(), PutFailure> {
        self.launch(race, agent);
        let mut last = Instant::now();
        let mut held = lock(&self.shared.recent);
        loop {
            let (launched, silent) = {
                let mut racers = lock(&race.racers);
                if racers.iter().any(|racer| matches!(racer.outcome, Some(Ok(())))) {
                    return Ok(());
                }
                if racers.iter().all(|racer| racer.outcome.is_some()) {
                    let first = racers.iter_mut().find_map(|racer| racer.outcome.take());
                    return first.unwrap_or_else(|| Err(Box::new((false, Error::Thread("started no request")))));
                }
                let running = racers.iter().filter(|racer| racer.outcome.is_none());
                let silent = running.map(|racer| racer.silent_at).collect::<Option<Vec<Instant>>>().and_then(|at| at.into_iter().max());
                (racers.len(), silent)
            };
            if self.shared.stop.load(Ordering::SeqCst) {
                return Err(Box::new((false, Error::Thread("stopped"))));
            }
            let long = expected(&held, race.block.len()).map(|e| last + e * HEDGE_AFTER);
            let due = if launched < RACERS { long.into_iter().chain(silent).min() } else { None };
            match due {
                Some(due) if Instant::now() >= due => {
                    drop(held);
                    self.launch(race, http::fresh(&self.own));
                    self.shared.raced.fetch_add(1, Ordering::SeqCst);
                    last = Instant::now();
                    held = lock(&self.shared.recent);
                }
                Some(due) => {
                    let wait = due.saturating_duration_since(Instant::now());
                    held = self.shared.wake.wait_timeout(held, wait).unwrap_or_else(|e| e.into_inner()).0;
                }
                None => held = self.shared.wake.wait(held).unwrap_or_else(|e| e.into_inner()),
            }
        }
    }

    /// Ends `race`: a request still writing stops, and one still waiting for its answer has its
    /// connection shut. Whether the first request was still running.
    fn end(&self, race: &Race) -> bool {
        race.over.store(true, Ordering::SeqCst);
        let racers = lock(&race.racers);
        for racer in racers.iter().filter(|racer| racer.outcome.is_none()) {
            racer.agent.clone().shutdown();
        }
        racers.first().is_some_and(|racer| racer.outcome.is_none())
    }

    /// Starts one request of `race` on its own thread, on `agent`'s connections; its outcome
    /// joins the race's.
    fn launch(&self, race: &Arc<Race>, agent: Agent) {
        let index = {
            let mut racers = lock(&race.racers);
            racers.push(Racer { silent_at: None, outcome: None, agent: agent.clone() });
            racers.len() - 1
        };
        let mut body =
            Body { shared: Arc::clone(&self.shared), race: Arc::clone(race), index, silence: self.silence, sent: 0, began: None };
        let spawned = thread::Builder::new().name("block-put".into()).spawn(move || {
            let start = Instant::now();
            let headers = [("Content-Type", "application/octet-stream"), ("x-ms-version", STORAGE_VERSION)];
            let race = Arc::clone(&body.race);
            let put = Put { action: "uploading a block to", url: &race.url, body: &race.block, headers: &headers };
            let outcome = http::put_once_from(&agent, &put, &mut body);
            body.shared.finished((&race, index), outcome, start.elapsed());
        });
        if spawned.is_err() {
            self.shared.finished((race, index), Err(Box::new((false, Error::Thread("could not start")))), Duration::ZERO);
        }
    }
}

/// A block request's body as it is written: it hands its last byte on its own, once every other
/// byte was written, and then sets when the request's answer counts as silent: the silence and
/// the time the body took to write, from then. It ends the request once its race is over.
struct Body {
    shared: Arc<Shared>,
    race: Arc<Race>,
    /// The request's place in its race.
    index: usize,
    silence: Duration,
    /// Bytes handed on so far.
    sent: usize,
    /// When the first bytes were asked for.
    began: Option<Instant>,
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.race.over.load(Ordering::SeqCst) || self.shared.stop.load(Ordering::SeqCst) {
            return Err(io::Error::other("the block's race is over"));
        }
        let block = &self.race.block;
        let now = Instant::now();
        let began = *self.began.get_or_insert(now);
        let last = block.len().saturating_sub(1);
        let end = if self.sent < last { last } else { block.len() };
        let take = (end - self.sent).min(buf.len());
        if take > 0 && self.sent >= last {
            let took = now.duration_since(began);
            self.shared.written((&self.race, self.index), now + self.silence + took);
        }
        buf[..take].copy_from_slice(&block[self.sent..self.sent + take]);
        self.sent += take;
        Ok(take)
    }
}

/// A random UUID, the block id prefix the Azure storage SDK uses.
fn block_prefix() -> String {
    let high = http::random();
    let low = http::random();
    let high = (high & !0xf000) | 0x4000;
    let low = (low & !(0b11 << 62)) | (0b10 << 62);
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", high >> 32, (high >> 16) & 0xffff, high & 0xffff, low >> 48, low & 0xffff_ffff_ffff)
}

/// Block `index`'s id: the prefix and the index padded to 48 characters, in base64, as the Azure
/// storage SDK's `generateBlockID` makes it.
pub(crate) fn block_id(prefix: &str, index: u64) -> String {
    let width = 48usize.saturating_sub(prefix.len());
    STANDARD.encode(format!("{prefix}{index:0width$}"))
}

/// `text` with the characters base64 uses that a query may not hold escaped.
fn percent(text: &str) -> String {
    text.replace('+', "%2B").replace('/', "%2F").replace('=', "%3D")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_ids_match_the_azure_sdk_shape() {
        let prefix = block_prefix();
        assert_eq!(prefix.len(), 36);
        assert_eq!(&prefix[14..15], "4");
        let id = block_id(&prefix, 7);
        assert_eq!(id.len(), 64);
        let raw = STANDARD.decode(&id).unwrap();
        assert_eq!(&raw[36..], b"000000000007");
        assert_ne!(block_prefix(), prefix);
    }
}
