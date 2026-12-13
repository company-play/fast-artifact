//! An artifact zip behind range reads, unpacked into a directory as the stock
//! `actions/download-artifact` unpacks it, with fetching and inflating spread over threads.
//!
//! [`unpack`] reads the zip's end and central directory, cuts the whole zip into spans that
//! start on entry boundaries, fetches the spans on `connections` threads, and inflates and
//! writes the entries on `inflate_threads` threads as their spans arrive: an entry inside one
//! span in one call, a larger one as a stream. Spans in flight are capped, so memory stays
//! bounded and a slow disk holds the fetching back. The SHA-256 of the whole zip is taken in
//! offset order on the way. [`save`] stores a payload that is not unpacked, as the stock
//! download stores it.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use zipfmt::read::{self, ReadError};

mod names;
mod plan;
mod raw;
mod run;

pub use names::Refusal;
pub use raw::{is_zip, raw_name, save};

/// A zip's bytes, read by range.
pub trait Ranges: Sync {
    /// The size in bytes.
    fn len(&self) -> u64;
    /// Exactly `len` bytes from `offset`.
    fn read_range(&self, offset: u64, len: usize) -> io::Result<Vec<u8>>;
    /// Whether there are no bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A local file as [`Ranges`].
#[derive(Debug)]
pub struct FileRanges {
    file: File,
    len: u64,
}

impl FileRanges {
    /// Opens `path`.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file, len })
    }
}

impl Ranges for FileRanges {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_range(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let mut data = vec![0u8; len];
        self.file.read_exact_at(&mut data, offset)?;
        Ok(data)
    }
}

/// How to fetch and unpack.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Range reads at once.
    pub connections: usize,
    /// Bytes a span holds at most; a span of small entries ends at an entry boundary.
    pub span_bytes: usize,
    /// Threads that inflate and write entries.
    pub inflate_threads: usize,
}

impl Default for Options {
    /// 32 reads of up to 4 MiB at once, which is what fills a runner's link from blob storage,
    /// and one inflate thread per core.
    fn default() -> Self {
        Self {
            connections: 32,
            span_bytes: 4 << 20,
            inflate_threads: std::thread::available_parallelism().map_or(1, usize::from),
        }
    }
}

impl Options {
    fn sane(self) -> Self {
        Self { connections: self.connections.max(1), span_bytes: self.span_bytes.max(1), inflate_threads: self.inflate_threads.max(1) }
    }
}

/// A SHA-256 digest of a whole download.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Digest(pub [u8; 32]);

impl std::fmt::Display for Digest {
    /// `sha256:` and the hex digest, as the stock download logs and compares it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("sha256:")?;
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl std::fmt::Debug for Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// What was unpacked.
#[derive(Clone, Copy, Debug)]
pub struct Unpacked {
    /// The SHA-256 of the whole zip.
    pub digest: Digest,
    /// Files written.
    pub files: u64,
    /// Directories made or found, the destination not counted.
    pub dirs: u64,
    /// Bytes written to files.
    pub bytes: u64,
}

/// What can fail.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A range read failed.
    #[error("reading {len} bytes at {offset} failed")]
    Read {
        /// Where.
        offset: u64,
        /// How many.
        len: usize,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// A range read gave a different number of bytes than asked.
    #[error("reading {wanted} bytes at {offset} gave {got}")]
    Short {
        /// Where.
        offset: u64,
        /// Bytes asked.
        wanted: usize,
        /// Bytes given.
        got: usize,
    },
    /// The zip's end records or central directory are not readable.
    #[error(transparent)]
    Zip(#[from] ReadError),
    /// The first bytes are not a zip record, so the stock download would refuse it too.
    #[error("the data does not start with a zip record: it is not a zip")]
    NotZip,
    /// An entry's name is refused.
    #[error("{name}: refused because {why}")]
    Refused {
        /// The entry.
        name: String,
        /// Why.
        why: Refusal,
    },
    /// An entry is a file where another entry needs a directory.
    #[error("{name}: it is a file, and other entries need it to be a directory")]
    Conflict {
        /// The entry.
        name: String,
    },
    /// An entry's data runs into the next entry or the central directory.
    #[error("{name}: its data runs past the next entry")]
    Overlap {
        /// The entry.
        name: String,
    },
    /// An entry's local header is malformed.
    #[error("{name}: bad local header")]
    Header {
        /// The entry.
        name: String,
        /// Why.
        #[source]
        source: ReadError,
    },
    /// An entry is encrypted.
    #[error("{name}: encrypted entries are not supported")]
    Encrypted {
        /// The entry.
        name: String,
    },
    /// An entry is compressed with a method other than stored or DEFLATE.
    #[error("{name}: compression method {method} is not supported")]
    Method {
        /// The entry.
        name: String,
        /// The method.
        method: u16,
    },
    /// An entry's DEFLATE data is bad, or inflates to another size than stated.
    #[error("{name}: bad compressed data")]
    Inflate {
        /// The entry.
        name: String,
        /// Why.
        #[source]
        source: pardeflate::Error,
    },
    /// An entry's size is not the one the central directory states.
    #[error("{name}: {found} bytes where the central directory states {stated}")]
    Size {
        /// The entry.
        name: String,
        /// The stated size.
        stated: u64,
        /// The size found, or how far it got before passing the stated one.
        found: u64,
    },
    /// An entry's CRC-32 is not the one the central directory states.
    #[error("{name}: CRC-32 {found:08x} where the central directory states {stated:08x}")]
    Crc {
        /// The entry.
        name: String,
        /// The stated CRC-32.
        stated: u32,
        /// The CRC-32 of the bytes.
        found: u32,
    },
    /// A file or directory could not be written.
    #[error("writing {path} failed")]
    Write {
        /// The path.
        path: PathBuf,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// The inflater could not start.
    #[error(transparent)]
    Start(#[from] pardeflate::Error),
    /// A raw payload's file name from `Content-Disposition` is not usable.
    #[error("the file name {0:?} is not usable")]
    FileName(String),
    /// A thread stopped before the work was done.
    #[error("a fetch, inflate or hash thread stopped before the zip was done")]
    Stopped,
}

/// Unpacks the zip `source` into `dest`, which is made if missing, and returns its digest.
///
/// The tree is the one the stock download makes: the same paths and directories, files with
/// the default mode and the current time. Names that would leave `dest` are refused, and every
/// entry's size and CRC-32 are checked.
pub fn unpack<R: Ranges + ?Sized>(source: &R, dest: &Path, options: Options) -> Result<Unpacked, Error> {
    let options = options.sane();
    fs::create_dir_all(dest).map_err(|source| Error::Write { path: dest.to_owned(), source })?;
    let len = source.len();
    if len == 0 {
        // The stock download unpacks an empty body into nothing, without an error.
        return Ok(Unpacked { digest: run::digest_of(&[]), files: 0, dirs: 0, bytes: 0 });
    }
    let first = len.min(options.span_bytes.max(read::TAIL_LEN) as u64);
    let mut tail = Tail { start: len - first, bytes: fetch(source, len - first, first as usize)? };
    let mut end = read::end_record(&tail.bytes, len)?;
    if let Some(at) = end.zip64 {
        tail.reach(source, at, options)?;
        let from = (at - tail.start) as usize;
        end.widen(tail.bytes.get(from..).ok_or(ReadError::Malformed("zip64 end of central directory locator"))?)?;
    }
    end.check(len)?;
    tail.reach(source, end.offset, options)?;
    let from = (end.offset - tail.start) as usize;
    let entries = read::central_directory(&tail.bytes[from..from + end.size as usize], end.entries)?;
    let plan = plan::Plan::new(&entries, dest, end.offset, (tail.start, len), options)?;
    drop(entries);
    run::run(source, &plan, tail.bytes, options)
}

/// The zip's last bytes, read before the spans.
struct Tail {
    start: u64,
    bytes: Vec<u8>,
}

impl Tail {
    /// Extends the tail back to `offset`, reading the missing bytes in parallel.
    fn reach<R: Ranges + ?Sized>(&mut self, source: &R, offset: u64, options: Options) -> Result<(), Error> {
        if offset >= self.start {
            return Ok(());
        }
        let mut bytes = fetch_all(source, offset, self.start - offset, options)?;
        bytes.append(&mut self.bytes);
        *self = Self { start: offset, bytes };
        Ok(())
    }
}

/// One range read, checked for its length.
fn fetch<R: Ranges + ?Sized>(source: &R, offset: u64, len: usize) -> Result<Vec<u8>, Error> {
    let data = source.read_range(offset, len).map_err(|source| Error::Read { offset, len, source })?;
    if data.len() != len {
        return Err(Error::Short { offset, wanted: len, got: data.len() });
    }
    Ok(data)
}

/// `len` bytes from `offset`, read in spans on up to `connections` threads.
fn fetch_all<R: Ranges + ?Sized>(source: &R, offset: u64, len: u64, options: Options) -> Result<Vec<u8>, Error> {
    let span = options.span_bytes as u64;
    let count = len.div_ceil(span) as usize;
    let next = AtomicUsize::new(0);
    let pieces = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..options.connections.min(count))
            .map(|_| {
                scope.spawn(|| {
                    let mut got = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= count {
                            return Ok::<_, Error>(got);
                        }
                        let at = offset + index as u64 * span;
                        got.push((index, fetch(source, at, span.min(offset + len - at) as usize)?));
                    }
                })
            })
            .collect();
        let mut pieces = Vec::with_capacity(count);
        for worker in workers {
            pieces.extend(worker.join().map_err(|_| Error::Stopped)??);
        }
        Ok::<_, Error>(pieces)
    })?;
    let mut pieces = pieces;
    pieces.sort_unstable_by_key(|(index, _)| *index);
    let mut bytes = Vec::with_capacity(len as usize);
    for (_, data) in pieces {
        bytes.extend_from_slice(&data);
    }
    Ok(bytes)
}
