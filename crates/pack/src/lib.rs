//! Files into one zip, front to back, read and compressed on every core.
//!
//! A feeder cuts the files, in order, into numbered chunks by their sizes. Workers read each
//! chunk from its file and compress it on its own ([`pardeflate`]). The caller's thread writes
//! the results in order ([`zipfmt::Writer`]). Chunks in flight are bounded, so memory does not
//! grow with the input.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::FileExt as _;
use std::path::PathBuf;

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use pardeflate::{Compressor, Place, crc32, crc32_join};
use zipfmt::{Meta, Sums, Writer};

/// A sample this share of its size or larger after fast compression marks data that does not compress.
const DENSE_SHARE: (usize, usize) = (98, 100);
const SAMPLE: usize = 4 << 10;
/// Chunks smaller than this are compressed without sampling first.
const SAMPLED_FROM: usize = 64 << 10;

/// One thing to put in the zip.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Its name and attributes in the zip.
    pub meta: Meta,
    /// The file to read, or `None` for a directory.
    pub source: Option<PathBuf>,
    /// The file's size when it was listed.
    pub size: u64,
}

/// How to pack.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// libdeflate's level, 0 to 12.
    pub level: u8,
    /// Reading and compressing threads.
    pub threads: usize,
    /// Bytes of input a chunk holds.
    pub chunk: usize,
}

/// What was packed.
#[derive(Clone, Copy, Debug)]
pub struct Packed {
    /// The zip's size.
    pub bytes: u64,
    /// Entries in it.
    pub entries: u64,
    /// Bytes of file content read.
    pub raw: u64,
    /// Bytes of content stored because they do not compress.
    pub stored: u64,
}

/// What can fail.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file could not be read.
    #[error("reading {path} failed")]
    Read {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// The zip could not be written.
    #[error(transparent)]
    Zip(#[from] zipfmt::Error),
    /// The compressor could not start.
    #[error(transparent)]
    Deflate(#[from] pardeflate::Error),
}

/// One chunk of one file: bytes `at..at + len`, and for the last chunk whatever follows.
struct Job {
    seq: u64,
    entry: usize,
    at: u64,
    len: usize,
    first: bool,
    last: bool,
}

enum Done {
    Dir(usize),
    Chunk { data: Vec<u8>, crc: u32, raw: u64, stored: bool, entry: usize, first: bool, last: bool },
    Failed(Error),
}

struct Tools {
    level: Compressor,
    fast: Compressor,
    store: Compressor,
    open: Option<(usize, File)>,
}

/// Packs `entries` in order into a zip written to `out`.
pub fn pack<W: Write>(entries: &[Entry], options: Options, out: W) -> Result<(Packed, W), Error> {
    let threads = options.threads.max(1);
    let (job_tx, job_rx) = bounded::<Job>(threads);
    let (done_tx, done_rx) = unbounded::<(u64, Done)>();
    let (slot_tx, slot_rx) = bounded::<()>(threads * 3);
    // Compressors are made here so a failure to allocate is an error, not a dead worker.
    let mut tools = Vec::with_capacity(threads);
    for _ in 0..threads {
        tools.push(Tools { level: Compressor::new(options.level)?, fast: Compressor::new(1)?, store: Compressor::new(0)?, open: None });
    }
    std::thread::scope(|scope| {
        for tools in tools {
            let (job_rx, done_tx) = (job_rx.clone(), done_tx.clone());
            scope.spawn(move || work(entries, tools, &job_rx, &done_tx));
        }
        drop(job_rx);
        scope.spawn(move || feed(entries, options.chunk.max(1), &job_tx, &done_tx, &slot_tx));
        write(entries, &done_rx, &slot_rx, out)
    })
}

/// Cuts the entries in order into jobs; a slot is taken per item and given back by the writer.
fn feed(entries: &[Entry], chunk: usize, jobs: &Sender<Job>, done: &Sender<(u64, Done)>, slots: &Sender<()>) {
    let mut seq = 0u64;
    for (entry, listed) in entries.iter().enumerate() {
        if listed.source.is_none() {
            if slots.send(()).is_err() || done.send((seq, Done::Dir(entry))).is_err() {
                return;
            }
            seq += 1;
            continue;
        }
        let mut at = 0u64;
        loop {
            let left = listed.size - at;
            let last = left <= chunk as u64;
            let len = if last { left as usize } else { chunk };
            let job = Job { seq, entry, at, len, first: at == 0, last };
            if slots.send(()).is_err() || jobs.send(job).is_err() {
                return;
            }
            seq += 1;
            at += len as u64;
            if last {
                break;
            }
        }
    }
}

fn work(entries: &[Entry], mut tools: Tools, jobs: &Receiver<Job>, done: &Sender<(u64, Done)>) {
    for job in jobs {
        let item = match load(entries, &mut tools.open, &job) {
            Ok(raw) => {
                let stored = dense(&mut tools.fast, &raw);
                let mut data = Vec::new();
                let compressor = if stored { &mut tools.store } else { &mut tools.level };
                compressor.chunk(&raw, if job.last { Place::Last } else { Place::More }, &mut data);
                Done::Chunk { data, crc: crc32(0, &raw), raw: raw.len() as u64, stored, entry: job.entry, first: job.first, last: job.last }
            }
            Err(source) => {
                let path = entries[job.entry].source.clone().unwrap_or_default();
                Done::Failed(Error::Read { path, source })
            }
        };
        if job.last {
            tools.open = None;
        }
        if done.send((job.seq, item)).is_err() {
            return;
        }
    }
}

/// Reads a job's bytes. A file that shrank gives fewer; the last chunk also takes what a
/// file that grew has past its listed size, so the entry is the file as it is when read.
fn load(entries: &[Entry], open: &mut Option<(usize, File)>, job: &Job) -> io::Result<Vec<u8>> {
    if open.as_ref().is_none_or(|(entry, _)| *entry != job.entry) {
        let path = entries[job.entry].source.as_ref().expect("a job is of a file");
        *open = Some((job.entry, File::open(path)?));
    }
    let file = &open.as_ref().expect("opened above").1;
    let mut data = vec![0u8; job.len];
    let mut got = 0usize;
    while got < job.len {
        match file.read_at(&mut data[got..], job.at + got as u64) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    data.truncate(got);
    if job.last && got == job.len {
        let mut more = [0u8; 64 << 10];
        loop {
            match file.read_at(&mut more, job.at + data.len() as u64) {
                Ok(0) => break,
                Ok(n) => data.extend_from_slice(&more[..n]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(data)
}

/// Whether three samples of `data` do not compress.
fn dense(fast: &mut Compressor, data: &[u8]) -> bool {
    if data.len() < SAMPLED_FROM {
        return false;
    }
    let mut out = Vec::new();
    let mut packed = 0usize;
    for at in [0, data.len() / 2 - SAMPLE / 2, data.len() - SAMPLE] {
        out.clear();
        fast.chunk(&data[at..at + SAMPLE], Place::Last, &mut out);
        packed += out.len();
    }
    packed * DENSE_SHARE.1 >= 3 * SAMPLE * DENSE_SHARE.0
}

fn write<W: Write>(entries: &[Entry], done: &Receiver<(u64, Done)>, slots: &Receiver<()>, out: W) -> Result<(Packed, W), Error> {
    let mut zip = Writer::new(out);
    let mut waiting = BTreeMap::new();
    let mut next = 0u64;
    let (mut raw_total, mut stored_total) = (0u64, 0u64);
    let mut sums = Sums { crc: 0, compressed: 0, size: 0 };
    for (seq, item) in done {
        waiting.insert(seq, item);
        while let Some(item) = waiting.remove(&next) {
            next += 1;
            let _ = slots.try_recv();
            match item {
                Done::Failed(error) => return Err(error),
                Done::Dir(entry) => zip.dir(entries[entry].meta.clone())?,
                Done::Chunk { data, crc, raw, stored, entry, first, last } => {
                    if first {
                        zip.start(entries[entry].meta.clone(), entries[entry].size)?;
                        sums = Sums { crc: 0, compressed: 0, size: 0 };
                    }
                    zip.data(&data)?;
                    sums = Sums {
                        crc: crc32_join(sums.crc, crc, raw),
                        compressed: sums.compressed + data.len() as u64,
                        size: sums.size + raw,
                    };
                    raw_total += raw;
                    if stored {
                        stored_total += raw;
                    }
                    if last {
                        zip.end(sums)?;
                    }
                }
            }
        }
    }
    let (finished, out) = zip.finish()?;
    Ok((Packed { bytes: finished.bytes, entries: finished.entries, raw: raw_total, stored: stored_total }, out))
}
