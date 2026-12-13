//! The zip records fast-artifact writes and reads.
//!
//! [`Writer`] writes a zip front to back, never seeking: each file is a local header, its
//! DEFLATE data and a data descriptor, as a streaming zip writer has to, and the central
//! directory follows the last entry. Entries and archives past the 32-bit limits take the
//! zip64 records. [`read`] has what a reader needs.

use std::io::{self, Write};

pub mod read;

const LOCAL: u32 = 0x0403_4b50;
const DESCRIPTOR: u32 = 0x0807_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const END64: u32 = 0x0606_4b50;
const LOCATOR64: u32 = 0x0706_4b50;
const ZIP64_EXTRA: u16 = 0x0001;
/// Made on Unix, by version 4.5 of the format.
const MADE_BY: u16 = (3 << 8) | 45;
const NEEDS_DEFLATE: u16 = 20;
const NEEDS_ZIP64: u16 = 45;
/// The sizes follow the data, and the name is UTF-8.
const FLAGS_FILE: u16 = (1 << 3) | (1 << 11);
const FLAGS_DIR: u16 = 1 << 11;
const DEFLATE: u16 = 8;
const STORED: u16 = 0;
const MAX32: u64 = 0xFFFF_FFFF;
const MAX16: usize = 0xFFFF;
/// A file this large or larger is written as a zip64 entry: its compressed form may pass 32 bits.
pub const ZIP64_FROM: u64 = 0xFFF0_0000;

/// What a caller got wrong, or the sink's failure.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The sink failed.
    #[error("writing the zip failed")]
    Io(#[from] io::Error),
    /// A name longer than the format holds.
    #[error("the name of {0} bytes is longer than a zip entry holds")]
    Name(usize),
    /// An entry declared small grew past 32 bits.
    #[error("{name} grew to {size} bytes while it was read; it was started as an entry under 4 GiB")]
    Grew {
        /// The entry.
        name: String,
        /// Its size at its end.
        size: u64,
    },
}

/// What an entry is called and carries besides its bytes.
#[derive(Clone, Debug)]
pub struct Meta {
    /// The path inside the zip, with `/` between parts; a directory's ends in `/`.
    pub name: String,
    /// The Unix permission bits.
    pub mode: u32,
    /// Seconds since 1970 of the last change.
    pub mtime: i64,
}

/// A file entry's sizes and checksum, known once its data is written.
#[derive(Clone, Copy, Debug)]
pub struct Sums {
    /// CRC-32 of the file's bytes.
    pub crc: u32,
    /// Bytes of DEFLATE data written.
    pub compressed: u64,
    /// The file's size.
    pub size: u64,
}

struct Record {
    meta: Meta,
    dos: (u16, u16),
    offset: u64,
    sums: Sums,
    method: u16,
    flags: u16,
    zip64: bool,
    dir: bool,
}

/// Writes one zip to `out`.
pub struct Writer<W> {
    out: W,
    at: u64,
    records: Vec<Record>,
    open: Option<Record>,
}

/// What a finished zip is.
#[derive(Clone, Copy, Debug)]
pub struct Finished {
    /// Bytes written in all.
    pub bytes: u64,
    /// Entries written.
    pub entries: u64,
}

impl<W: Write> Writer<W> {
    /// A zip that starts at `out`'s next byte.
    pub fn new(out: W) -> Self {
        Self { out, at: 0, records: Vec::new(), open: None }
    }

    /// Starts a file entry; `expected` is the size the file has now, which picks zip64.
    pub fn start(&mut self, meta: Meta, expected: u64) -> Result<(), Error> {
        assert!(self.open.is_none(), "an entry is still open");
        let zip64 = expected >= ZIP64_FROM;
        let record = Record {
            dos: dos_time(meta.mtime),
            meta,
            offset: self.at,
            sums: Sums { crc: 0, compressed: 0, size: 0 },
            method: DEFLATE,
            flags: FLAGS_FILE,
            zip64,
            dir: false,
        };
        self.local(&record)?;
        self.open = Some(record);
        Ok(())
    }

    /// Appends DEFLATE data to the open entry.
    pub fn data(&mut self, bytes: &[u8]) -> Result<(), Error> {
        assert!(self.open.is_some(), "no entry is open");
        self.put(bytes)
    }

    /// Ends the open entry with its sums.
    pub fn end(&mut self, sums: Sums) -> Result<(), Error> {
        let mut record = self.open.take().expect("no entry is open");
        if !record.zip64 && (sums.size > MAX32 || sums.compressed > MAX32) {
            return Err(Error::Grew { name: record.meta.name, size: sums.size });
        }
        record.sums = sums;
        let mut b = Vec::with_capacity(24);
        b.extend_from_slice(&DESCRIPTOR.to_le_bytes());
        b.extend_from_slice(&sums.crc.to_le_bytes());
        if record.zip64 {
            b.extend_from_slice(&sums.compressed.to_le_bytes());
            b.extend_from_slice(&sums.size.to_le_bytes());
        } else {
            b.extend_from_slice(&(sums.compressed as u32).to_le_bytes());
            b.extend_from_slice(&(sums.size as u32).to_le_bytes());
        }
        self.put(&b)?;
        self.records.push(record);
        Ok(())
    }

    /// Writes a directory entry; its name ends in `/`.
    pub fn dir(&mut self, meta: Meta) -> Result<(), Error> {
        assert!(self.open.is_none(), "an entry is still open");
        assert!(meta.name.ends_with('/'), "a directory's name ends in a slash");
        let record = Record {
            dos: dos_time(meta.mtime),
            meta,
            offset: self.at,
            sums: Sums { crc: 0, compressed: 0, size: 0 },
            method: STORED,
            flags: FLAGS_DIR,
            zip64: false,
            dir: true,
        };
        self.local(&record)?;
        self.records.push(record);
        Ok(())
    }

    /// Writes the central directory and the end records.
    pub fn finish(mut self) -> Result<(Finished, W), Error> {
        assert!(self.open.is_none(), "an entry is still open");
        let start = self.at;
        let records = std::mem::take(&mut self.records);
        for record in &records {
            let central = central(record);
            self.put(&central)?;
        }
        let size = self.at - start;
        let count = records.len();
        let mut b = Vec::with_capacity(98);
        if count >= MAX16 || start >= MAX32 || size >= MAX32 {
            let end64 = self.at;
            b.extend_from_slice(&END64.to_le_bytes());
            b.extend_from_slice(&44u64.to_le_bytes());
            b.extend_from_slice(&MADE_BY.to_le_bytes());
            b.extend_from_slice(&NEEDS_ZIP64.to_le_bytes());
            b.extend_from_slice(&0u32.to_le_bytes());
            b.extend_from_slice(&0u32.to_le_bytes());
            b.extend_from_slice(&(count as u64).to_le_bytes());
            b.extend_from_slice(&(count as u64).to_le_bytes());
            b.extend_from_slice(&size.to_le_bytes());
            b.extend_from_slice(&start.to_le_bytes());
            b.extend_from_slice(&LOCATOR64.to_le_bytes());
            b.extend_from_slice(&0u32.to_le_bytes());
            b.extend_from_slice(&end64.to_le_bytes());
            b.extend_from_slice(&1u32.to_le_bytes());
        }
        b.extend_from_slice(&END.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&(count.min(MAX16) as u16).to_le_bytes());
        b.extend_from_slice(&(count.min(MAX16) as u16).to_le_bytes());
        b.extend_from_slice(&(size.min(MAX32) as u32).to_le_bytes());
        b.extend_from_slice(&(start.min(MAX32) as u32).to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        self.put(&b)?;
        self.out.flush()?;
        Ok((Finished { bytes: self.at, entries: count as u64 }, self.out))
    }

    fn local(&mut self, record: &Record) -> Result<(), Error> {
        let name = record.meta.name.as_bytes();
        if name.len() > MAX16 {
            return Err(Error::Name(name.len()));
        }
        let mut b = Vec::with_capacity(30 + name.len() + 20);
        b.extend_from_slice(&LOCAL.to_le_bytes());
        b.extend_from_slice(&(if record.zip64 { NEEDS_ZIP64 } else { NEEDS_DEFLATE }).to_le_bytes());
        b.extend_from_slice(&record.flags.to_le_bytes());
        b.extend_from_slice(&record.method.to_le_bytes());
        b.extend_from_slice(&record.dos.1.to_le_bytes());
        b.extend_from_slice(&record.dos.0.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        let sizes: u32 = if record.zip64 { MAX32 as u32 } else { 0 };
        b.extend_from_slice(&sizes.to_le_bytes());
        b.extend_from_slice(&sizes.to_le_bytes());
        b.extend_from_slice(&(name.len() as u16).to_le_bytes());
        b.extend_from_slice(&(if record.zip64 { 20u16 } else { 0 }).to_le_bytes());
        b.extend_from_slice(name);
        if record.zip64 {
            b.extend_from_slice(&ZIP64_EXTRA.to_le_bytes());
            b.extend_from_slice(&16u16.to_le_bytes());
            b.extend_from_slice(&0u64.to_le_bytes());
            b.extend_from_slice(&0u64.to_le_bytes());
        }
        self.put(&b)
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.out.write_all(bytes)?;
        self.at += bytes.len() as u64;
        Ok(())
    }
}

fn central(record: &Record) -> Vec<u8> {
    let name = record.meta.name.as_bytes();
    let mut extra = Vec::new();
    let wide_sizes = record.zip64 || record.sums.size >= MAX32 || record.sums.compressed >= MAX32;
    let wide_offset = record.offset >= MAX32;
    if wide_sizes || wide_offset {
        let mut body = Vec::new();
        if wide_sizes {
            body.extend_from_slice(&record.sums.size.to_le_bytes());
            body.extend_from_slice(&record.sums.compressed.to_le_bytes());
        }
        if wide_offset {
            body.extend_from_slice(&record.offset.to_le_bytes());
        }
        extra.extend_from_slice(&ZIP64_EXTRA.to_le_bytes());
        extra.extend_from_slice(&(body.len() as u16).to_le_bytes());
        extra.extend_from_slice(&body);
    }
    let kind: u32 = if record.dir { 0o040_000 } else { 0o100_000 };
    let attributes = ((kind | (record.meta.mode & 0o7777)) << 16) | if record.dir { 0x10 } else { 0 };
    let mut b = Vec::with_capacity(46 + name.len() + extra.len());
    b.extend_from_slice(&CENTRAL.to_le_bytes());
    b.extend_from_slice(&MADE_BY.to_le_bytes());
    b.extend_from_slice(&(if extra.is_empty() { NEEDS_DEFLATE } else { NEEDS_ZIP64 }).to_le_bytes());
    b.extend_from_slice(&record.flags.to_le_bytes());
    b.extend_from_slice(&record.method.to_le_bytes());
    b.extend_from_slice(&record.dos.1.to_le_bytes());
    b.extend_from_slice(&record.dos.0.to_le_bytes());
    b.extend_from_slice(&record.sums.crc.to_le_bytes());
    b.extend_from_slice(&(if wide_sizes { MAX32 as u32 } else { record.sums.compressed as u32 }).to_le_bytes());
    b.extend_from_slice(&(if wide_sizes { MAX32 as u32 } else { record.sums.size as u32 }).to_le_bytes());
    b.extend_from_slice(&(name.len() as u16).to_le_bytes());
    b.extend_from_slice(&(extra.len() as u16).to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&attributes.to_le_bytes());
    b.extend_from_slice(&(if wide_offset { MAX32 as u32 } else { record.offset as u32 }).to_le_bytes());
    b.extend_from_slice(name);
    b.extend_from_slice(&extra);
    b
}

/// The DOS date and time of `unix` seconds, in UTC, clamped to the years the format holds.
fn dos_time(unix: i64) -> (u16, u16) {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    if year < 1980 {
        return ((1 << 5) | 1, 0);
    }
    if year > 2107 {
        return (((127 << 9) | (12 << 5) | 31) as u16, ((23 << 11) | (59 << 5) | 29) as u16);
    }
    let date = (((year - 1980) << 9) | (month << 5) | day) as u16;
    let time = (((secs / 3_600) << 11) | ((secs % 3_600 / 60) << 5) | (secs % 60 / 2)) as u16;
    (date, time)
}

#[cfg(test)]
mod tests {
    use super::dos_time;

    #[test]
    fn dos_time_is_the_utc_civil_time() {
        // 2026-12-13 09:20:18 UTC
        let (date, time) = dos_time(1_797_153_618);
        assert_eq!((date >> 9) + 1980, 2026);
        assert_eq!((date >> 5) & 15, 12);
        assert_eq!(date & 31, 13);
        assert_eq!((time >> 11, (time >> 5) & 63, (time & 31) * 2), (9, 20, 18));
        // 2024-02-29 23:59:58 UTC, a leap day
        let (date, time) = dos_time(1_709_251_198);
        assert_eq!(((date >> 9) + 1980, (date >> 5) & 15, date & 31), (2024, 2, 29));
        assert_eq!((time >> 11, (time >> 5) & 63, (time & 31) * 2), (23, 59, 58));
        assert_eq!(dos_time(0), ((1 << 5) | 1, 0));
    }
}
