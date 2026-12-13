//! The threads: fetchers read spans, the caller's thread hands entries out as their spans
//! arrive, inflaters write them, and a hasher takes the spans in offset order.
//!
//! A fetcher takes a slot before it takes the next span, and the slot comes back only when
//! every holder of the span has dropped it, so spans in memory are capped at the slot count.
//! Spans are taken in offset order, so the lowest span not yet done always holds a slot: the
//! hasher and the streamed entries, which need their spans in order, never wait on a span that
//! cannot be fetched.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use pardeflate::{Decompressor, Inflater, crc32};
use sha2::{Digest as _, Sha256};
use zipfmt::read::{LOCAL_LEN, local_header_len, starts_with_record};

use crate::names::{self, Refusal};
use crate::plan::{Item, Plan};
use crate::{Digest, Error, Options, Ranges, Unpacked, fetch};

/// Span slots per connection: one being fetched, one waiting to be inflated or hashed.
const SLOTS_PER_CONNECTION: usize = 2;
/// Output buffer of a streaming inflate.
const STREAM_OUT: usize = 256 << 10;
const DEFLATE: u16 = 8;

/// Fetched bytes of the zip.
struct Span {
    offset: u64,
    data: Vec<u8>,
    _slot: Option<Slot>,
}

/// A span slot, given back when dropped.
struct Slot(Sender<()>);

impl Drop for Slot {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

enum Event {
    Fetched(usize, Arc<Span>),
    Failed(Error),
    /// A job ended; a streamed entry comes back to wait for its next span.
    Done(Result<Option<Box<Stream>>, Error>),
}

enum Job {
    Whole(usize, Arc<Span>),
    Stream(Box<Stream>, Vec<Arc<Span>>),
}

/// The SHA-256 of `bytes`.
pub(crate) fn digest_of(bytes: &[u8]) -> Digest {
    Digest(Sha256::digest(bytes).into())
}

/// Unpacks by `plan`; `tail` is the zip's bytes from the first span not fetched.
pub(crate) fn run<R: Ranges + ?Sized>(source: &R, plan: &Plan, tail: Vec<u8>, options: Options) -> Result<Unpacked, Error> {
    let slots = options.connections * SLOTS_PER_CONNECTION;
    let (slot_tx, slot_rx) = bounded::<()>(slots);
    for _ in 0..slots {
        let _ = slot_tx.send(());
    }
    let (event_tx, event_rx) = unbounded::<Event>();
    let (job_tx, job_rx) = unbounded::<Job>();
    let (hash_tx, hash_rx) = unbounded::<Arc<Span>>();
    let inflaters = (0..options.inflate_threads).map(|_| Decompressor::new()).collect::<Result<Vec<_>, _>>()?;
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let hasher = scope.spawn(move || {
            let mut sha = Sha256::new();
            let mut bytes = 0u64;
            for span in hash_rx {
                sha.update(&span.data);
                bytes += span.data.len() as u64;
            }
            (Digest(sha.finalize().into()), bytes)
        });
        for _ in 0..options.connections.min(plan.fetched) {
            let (slot_tx, slot_rx, event_tx) = (slot_tx.clone(), slot_rx.clone(), event_tx.clone());
            let (next, stop) = (&next, &stop);
            scope.spawn(move || fetch_spans(source, plan, (next, stop), (&slot_tx, &slot_rx), &event_tx));
        }
        for decompressor in inflaters {
            let (job_rx, event_tx, stop) = (job_rx.clone(), event_tx.clone(), &stop);
            scope.spawn(move || work(plan, decompressor, (&job_rx, stop), &event_tx));
        }
        drop((slot_tx, slot_rx, event_tx, job_rx));
        let mut coordinator = Coordinator::new(plan, job_tx, hash_tx);
        let outcome = coordinator.run(tail, &event_rx);
        if outcome.is_err() {
            stop.store(true, Ordering::Relaxed);
        }
        // Dropping the coordinator ends the inflaters and the hasher; dropping the events ends
        // the fetchers.
        drop(coordinator);
        drop(event_rx);
        let hashed = hasher.join().map_err(|_| Error::Stopped);
        outcome?;
        let (digest, bytes) = hashed?;
        if bytes != plan.spans.iter().map(|span| span.1).sum::<u64>() {
            return Err(Error::Stopped);
        }
        Ok(Unpacked {
            digest,
            files: plan.items.len() as u64,
            dirs: plan.dirs.len() as u64,
            bytes: plan.items.iter().map(|item| item.size).sum(),
        })
    })
}

fn fetch_spans<R: Ranges + ?Sized>(
    source: &R,
    plan: &Plan,
    (next, stop): (&AtomicUsize, &AtomicBool),
    (slot_tx, slot_rx): (&Sender<()>, &Receiver<()>),
    events: &Sender<Event>,
) {
    while !stop.load(Ordering::Relaxed) {
        if slot_rx.recv().is_err() {
            return;
        }
        let slot = Slot(slot_tx.clone());
        let index = next.fetch_add(1, Ordering::Relaxed);
        if index >= plan.fetched || stop.load(Ordering::Relaxed) {
            return;
        }
        let (offset, len) = plan.spans[index];
        let event = match fetch(source, offset, len as usize) {
            Ok(data) => Event::Fetched(index, Arc::new(Span { offset, data, _slot: Some(slot) })),
            Err(error) => Event::Failed(error),
        };
        if events.send(event).is_err() {
            return;
        }
    }
}

fn work(plan: &Plan, mut decompressor: Decompressor, (jobs, stop): (&Receiver<Job>, &AtomicBool), events: &Sender<Event>) {
    let mut out = vec![0u8; STREAM_OUT];
    for job in jobs {
        if stop.load(Ordering::Relaxed) {
            continue;
        }
        let done = match job {
            Job::Whole(item, span) => whole(&plan.items[item], &span, &mut decompressor).map(|()| None),
            Job::Stream(mut stream, spans) => {
                spans.iter().try_for_each(|span| stream.feed(&plan.items[stream.item], span, &mut out)).map(|()| Some(stream))
            }
        };
        if events.send(Event::Done(done)).is_err() {
            return;
        }
    }
}

/// The caller's thread: hands entries to the inflaters as their spans arrive and spans to the
/// hasher in order.
struct Coordinator<'a> {
    plan: &'a Plan,
    jobs: Sender<Job>,
    hash: Sender<Arc<Span>>,
    /// Spans that arrived ahead of the next one to hash.
    ahead: BTreeMap<usize, Arc<Span>>,
    hashed: usize,
    /// Streamed entries by item.
    streams: HashMap<usize, Waiting>,
    /// Jobs handed out and not yet done.
    busy: usize,
}

/// A streamed entry between its spans.
struct Waiting {
    stream: Holder,
    /// The next span it needs.
    next: usize,
    /// Its spans that arrived ahead.
    ahead: BTreeMap<usize, Arc<Span>>,
}

/// Who holds a streamed entry's stream.
enum Holder {
    /// No span has come yet; the stream is made with the first.
    Fresh,
    /// It waits for its next span.
    Idle(Box<Stream>),
    /// An inflater holds it.
    Busy,
}

impl<'a> Coordinator<'a> {
    fn new(plan: &'a Plan, jobs: Sender<Job>, hash: Sender<Arc<Span>>) -> Self {
        let streams = plan
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.whole)
            .map(|(index, item)| (index, Waiting { stream: Holder::Fresh, next: item.spans.start, ahead: BTreeMap::new() }))
            .collect();
        Self { plan, jobs, hash, ahead: BTreeMap::new(), hashed: 0, streams, busy: 0 }
    }

    fn run(&mut self, tail: Vec<u8>, events: &Receiver<Event>) -> Result<(), Error> {
        make_dirs(self.plan)?;
        if self.plan.fetched < self.plan.spans.len() {
            let offset = self.plan.spans[self.plan.fetched].0;
            self.arrived(self.plan.fetched, Arc::new(Span { offset, data: tail, _slot: None }))?;
        }
        let mut waiting = self.plan.fetched;
        while waiting > 0 || self.busy > 0 {
            let Ok(event) = events.recv() else { return Err(Error::Stopped) };
            match event {
                Event::Fetched(index, span) => {
                    waiting -= 1;
                    self.arrived(index, span)?;
                }
                Event::Failed(error) | Event::Done(Err(error)) => return Err(error),
                Event::Done(Ok(None)) => self.busy -= 1,
                Event::Done(Ok(Some(stream))) => {
                    self.busy -= 1;
                    let item = stream.item;
                    if stream.finished {
                        self.streams.remove(&item);
                    } else if let Some(waiting) = self.streams.get_mut(&item) {
                        waiting.stream = Holder::Idle(stream);
                        self.hand_out(item)?;
                    }
                }
            }
        }
        if self.streams.is_empty() && self.hashed == self.plan.spans.len() { Ok(()) } else { Err(Error::Stopped) }
    }

    fn arrived(&mut self, index: usize, span: Arc<Span>) -> Result<(), Error> {
        if index == 0 && !starts_with_record(&span.data) {
            return Err(Error::NotZip);
        }
        for &item in &self.plan.parts[index] {
            if self.plan.items[item].whole {
                self.send(Job::Whole(item, Arc::clone(&span)))?;
            } else if let Some(waiting) = self.streams.get_mut(&item) {
                waiting.ahead.insert(index, Arc::clone(&span));
                self.hand_out(item)?;
            }
        }
        self.ahead.insert(index, span);
        while let Some(span) = self.ahead.remove(&self.hashed) {
            self.hash.send(span).map_err(|_| Error::Stopped)?;
            self.hashed += 1;
        }
        Ok(())
    }

    /// Hands a streamed entry's spans that arrived in order to an inflater, unless one holds it.
    fn hand_out(&mut self, item: usize) -> Result<(), Error> {
        let Some(waiting) = self.streams.get_mut(&item) else { return Ok(()) };
        if matches!(waiting.stream, Holder::Busy) || !waiting.ahead.contains_key(&waiting.next) {
            return Ok(());
        }
        let mut spans = Vec::new();
        while let Some(span) = waiting.ahead.remove(&waiting.next) {
            spans.push(span);
            waiting.next += 1;
        }
        let stream = match std::mem::replace(&mut waiting.stream, Holder::Busy) {
            Holder::Idle(stream) => stream,
            Holder::Fresh | Holder::Busy => Box::new(Stream::new(item, &self.plan.items[item])),
        };
        self.send(Job::Stream(stream, spans))
    }

    fn send(&mut self, job: Job) -> Result<(), Error> {
        self.busy += 1;
        self.jobs.send(job).map_err(|_| Error::Stopped)
    }
}

/// Makes the plan's directories, each after its parent. One that exists is kept, as `mkdir -p` keeps it.
fn make_dirs(plan: &Plan) -> Result<(), Error> {
    for dir in &plan.dirs {
        match fs::create_dir(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            Err(source) => return Err(Error::Write { path: dir.clone(), source }),
        }
    }
    Ok(())
}

/// Writes an entry that lies inside one span, inflated in one call.
fn whole(item: &Item, span: &Span, decompressor: &mut Decompressor) -> Result<(), Error> {
    let region = &span.data[(item.offset - span.offset) as usize..(item.end - span.offset) as usize];
    let header = local_header_len(region).map_err(|source| Error::Header { name: item.name.clone(), source })? as usize;
    let data = region.get(header..header + item.compressed as usize).ok_or_else(|| Error::Overlap { name: item.name.clone() })?;
    let inflated;
    let bytes = if item.method == DEFLATE {
        let mut out = vec![0u8; item.size as usize];
        decompressor.inflate(data, &mut out).map_err(|source| Error::Inflate { name: item.name.clone(), source })?;
        inflated = out;
        &inflated[..]
    } else {
        data
    };
    check_crc(item, crc32(0, bytes))?;
    if item.link && !names::link_stays_in(&item.parts, bytes) {
        return Err(Error::Refused { name: item.name.clone(), why: Refusal::LinkOut });
    }
    fs::write(&item.path, bytes).map_err(|source| Error::Write { path: item.path.clone(), source })
}

fn check_crc(item: &Item, found: u32) -> Result<(), Error> {
    if found == item.crc { Ok(()) } else { Err(Error::Crc { name: item.name.clone(), stated: item.crc, found }) }
}

/// An entry inflated span by span, in order.
pub(crate) struct Stream {
    item: usize,
    /// The next byte of the entry's region it takes.
    at: u64,
    /// The local header while it is read.
    header: Vec<u8>,
    /// Compressed bytes taken.
    taken: u64,
    /// Where the compressed data starts, once the local header is read.
    data: Option<u64>,
    inflater: Inflater,
    out: Out,
    crc: u32,
    written: u64,
    finished: bool,
}

/// Where a streamed entry's bytes go: its file, or for a link, memory until it is checked.
enum Out {
    Unopened,
    File(File),
    Link(Vec<u8>),
}

impl Stream {
    fn new(index: usize, item: &Item) -> Self {
        Self {
            item: index,
            at: item.offset,
            header: Vec::with_capacity(LOCAL_LEN),
            taken: 0,
            data: None,
            inflater: Inflater::new(),
            out: Out::Unopened,
            crc: 0,
            written: 0,
            finished: false,
        }
    }

    /// Takes the entry's bytes in `span`, the span after the last one fed.
    fn feed(&mut self, item: &Item, span: &Span, out: &mut [u8]) -> Result<(), Error> {
        let end = item.end.min(span.offset + span.data.len() as u64);
        let mut bytes = &span.data[(self.at - span.offset) as usize..(end - span.offset) as usize];
        self.at = end;
        if self.finished {
            return Ok(());
        }
        while self.data.is_none() && !bytes.is_empty() {
            let need = if self.header.len() < LOCAL_LEN { LOCAL_LEN } else { self.header_len(item)? };
            let take = (need - self.header.len()).min(bytes.len());
            self.header.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.header.len() >= LOCAL_LEN && self.header.len() == self.header_len(item)? {
                self.open(item)?;
            }
        }
        if self.data.is_none() {
            return if self.at == item.end { Err(Error::Overlap { name: item.name.clone() }) } else { Ok(()) };
        }
        let take = (item.compressed - self.taken).min(bytes.len() as u64) as usize;
        self.taken += take as u64;
        let mut input = &bytes[..take];
        if item.method == DEFLATE {
            while !input.is_empty() || !self.inflater.ended() {
                let step = self.inflater.inflate(input, out).map_err(|source| Error::Inflate { name: item.name.clone(), source })?;
                input = &input[step.read..];
                self.put(item, &out[..step.wrote])?;
                if step.ended || (input.is_empty() && step.wrote < out.len()) {
                    break;
                }
                if step.read == 0 && step.wrote == 0 {
                    return Err(Error::Inflate { name: item.name.clone(), source: pardeflate::Error::Corrupt });
                }
            }
        } else {
            self.put(item, input)?;
        }
        if self.taken == item.compressed {
            self.finish(item)?;
        } else if self.at == item.end {
            return Err(Error::Overlap { name: item.name.clone() });
        }
        Ok(())
    }

    fn header_len(&self, item: &Item) -> Result<usize, Error> {
        local_header_len(&self.header).map(|len| len as usize).map_err(|source| Error::Header { name: item.name.clone(), source })
    }

    /// The local header is read: the data starts here.
    fn open(&mut self, item: &Item) -> Result<(), Error> {
        let start = item.offset + self.header.len() as u64;
        if start + item.compressed > item.end {
            return Err(Error::Overlap { name: item.name.clone() });
        }
        self.data = Some(start);
        self.header = Vec::new();
        self.out = if item.link {
            Out::Link(Vec::new())
        } else {
            Out::File(File::create(&item.path).map_err(|source| Error::Write { path: item.path.clone(), source })?)
        };
        Ok(())
    }

    fn put(&mut self, item: &Item, bytes: &[u8]) -> Result<(), Error> {
        self.written += bytes.len() as u64;
        if self.written > item.size {
            return Err(Error::Size { name: item.name.clone(), stated: item.size, found: self.written });
        }
        self.crc = crc32(self.crc, bytes);
        match &mut self.out {
            Out::File(file) => file.write_all(bytes).map_err(|source| Error::Write { path: item.path.clone(), source }),
            Out::Link(target) => {
                target.extend_from_slice(bytes);
                Ok(())
            }
            Out::Unopened => Ok(()),
        }
    }

    fn finish(&mut self, item: &Item) -> Result<(), Error> {
        if item.method == DEFLATE && !self.inflater.ended() {
            return Err(Error::Inflate { name: item.name.clone(), source: pardeflate::Error::Corrupt });
        }
        if self.written != item.size {
            return Err(Error::Size { name: item.name.clone(), stated: item.size, found: self.written });
        }
        check_crc(item, self.crc)?;
        if let Out::Link(target) = std::mem::replace(&mut self.out, Out::Unopened) {
            if !names::link_stays_in(&item.parts, &target) {
                return Err(Error::Refused { name: item.name.clone(), why: Refusal::LinkOut });
            }
            fs::write(&item.path, target).map_err(|source| Error::Write { path: item.path.clone(), source })?;
        }
        self.out = Out::Unopened;
        self.finished = true;
        Ok(())
    }
}
