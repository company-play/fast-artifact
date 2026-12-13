//! The records a reader needs: the end records, the central directory and a local header.
//!
//! A reader finds the end record in the zip's last bytes ([`end_record`]), the zip64 end record
//! where the locator says ([`End::widen`]), lists the entries from the central directory
//! ([`central_directory`]), and takes from each local header only its own length
//! ([`local_header_len`]): sizes and offsets come from the central directory.

use super::{CENTRAL, END, END64, LOCAL, LOCATOR64, MAX32, ZIP64_EXTRA};

/// Bytes of an end record without its comment.
pub const END_LEN: usize = 22;
/// Bytes of a zip64 end record's fixed part.
pub const END64_LEN: usize = 56;
/// Bytes of a local header's fixed part.
pub const LOCAL_LEN: usize = 30;
/// The last bytes of a zip that always hold its end record and the zip64 locator before it:
/// the record, the longest comment and the locator.
pub const TAIL_LEN: usize = END_LEN + 0xFFFF + LOCATOR_LEN;
const LOCATOR_LEN: usize = 20;
const CENTRAL_LEN: usize = 46;
const MAX16: u64 = 0xFFFF;

/// Why the bytes are not a zip this reader takes.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// No end record: the data is not a zip, or it is cut short.
    #[error("no end of central directory record: the data is not a zip, or it is cut short")]
    NoEnd,
    /// A record is shorter than its own fields say, or has the wrong signature.
    #[error("the {0} is malformed")]
    Malformed(&'static str),
    /// The central directory does not lie inside the zip.
    #[error("the central directory of {size} bytes at {offset} lies outside the {len} byte zip")]
    Outside {
        /// Where the end records put it.
        offset: u64,
        /// Its stated size.
        size: u64,
        /// The zip's size.
        len: u64,
    },
    /// The central directory holds a different number of entries than the end record says.
    #[error("the central directory holds {found} entries; the end record says {stated}")]
    Count {
        /// Entries found.
        found: u64,
        /// Entries stated.
        stated: u64,
    },
    /// A zip split over several disks.
    #[error("zips split over several disks are not read")]
    Disks,
}

/// Where the central directory is, from the end records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End {
    /// Offset of the central directory.
    pub offset: u64,
    /// Its size in bytes.
    pub size: u64,
    /// Entries in it.
    pub entries: u64,
    /// Offset of the end record.
    pub at: u64,
    /// Offset of the zip64 end record, when a zip64 locator precedes the end record; its
    /// values replace the ones above once read ([`End::widen`]).
    pub zip64: Option<u64>,
}

impl End {
    /// Takes the central directory's place from the zip64 end record that starts `record`.
    pub fn widen(&mut self, record: &[u8]) -> Result<(), ReadError> {
        if record.len() < END64_LEN || u32_at(record, 0) != END64 {
            return Err(ReadError::Malformed("zip64 end of central directory record"));
        }
        if u32_at(record, 16) != 0 || u32_at(record, 20) != 0 {
            return Err(ReadError::Disks);
        }
        self.entries = u64_at(record, 32);
        self.size = u64_at(record, 40);
        self.offset = u64_at(record, 48);
        self.zip64 = None;
        Ok(())
    }

    /// Checks that the central directory lies before the end records of a `len` byte zip.
    pub fn check(&self, len: u64) -> Result<(), ReadError> {
        let ends = self.offset.checked_add(self.size);
        if ends.is_none_or(|ends| ends > self.at || ends > len) {
            return Err(ReadError::Outside { offset: self.offset, size: self.size, len });
        }
        Ok(())
    }
}

/// Finds the end record in `tail`, the last bytes of a zip of `len` bytes.
///
/// The record nearest the end whose comment fits is taken, so bytes after the comment are
/// allowed, as streaming readers allow them.
pub fn end_record(tail: &[u8], len: u64) -> Result<End, ReadError> {
    let start = len.checked_sub(tail.len() as u64).ok_or(ReadError::Malformed("tail of the zip"))?;
    let last = tail.len().checked_sub(END_LEN).ok_or(ReadError::NoEnd)?;
    let pos = (0..=last)
        .rev()
        .find(|&pos| u32_at(tail, pos) == END && pos + END_LEN + usize::from(u16_at(tail, pos + 20)) <= tail.len())
        .ok_or(ReadError::NoEnd)?;
    let record = &tail[pos..];
    if u16_at(record, 4) != 0 || u16_at(record, 6) != 0 {
        return Err(ReadError::Disks);
    }
    let zip64 = (pos >= LOCATOR_LEN && u32_at(tail, pos - LOCATOR_LEN) == LOCATOR64).then(|| u64_at(tail, pos - LOCATOR_LEN + 8));
    Ok(End {
        entries: u64::from(u16_at(record, 10)),
        size: u64::from(u32_at(record, 12)),
        offset: u64::from(u32_at(record, 16)),
        at: start + pos as u64,
        zip64,
    })
}

/// One entry of the central directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Central {
    /// Version made by: the high byte is the system (3 is Unix).
    pub made_by: u16,
    /// General purpose flags.
    pub flags: u16,
    /// Compression method: 0 stored, 8 DEFLATE.
    pub method: u16,
    /// CRC-32 of the entry's bytes.
    pub crc: u32,
    /// Bytes of compressed data.
    pub compressed: u64,
    /// The entry's size.
    pub size: u64,
    /// Offset of the local header.
    pub offset: u64,
    /// External attributes: on Unix the mode is the high 16 bits.
    pub external: u32,
    /// The name as stored.
    pub name: Vec<u8>,
    /// The extra fields as stored.
    pub extra: Vec<u8>,
}

impl Central {
    /// The Unix mode, when the entry was made on Unix.
    #[must_use]
    pub fn unix_mode(&self) -> Option<u32> {
        (self.made_by >> 8 == 3).then_some(self.external >> 16)
    }

    /// The data of the first extra field with `id`.
    #[must_use]
    pub fn extra_field(&self, id: u16) -> Option<&[u8]> {
        extra_field(&self.extra, id)
    }
}

/// The data of the first field with `id` in the extra fields `extra`.
#[must_use]
pub fn extra_field(extra: &[u8], id: u16) -> Option<&[u8]> {
    let mut at = 0usize;
    while at + 4 <= extra.len() {
        let size = usize::from(u16_at(extra, at + 2));
        let data = extra.get(at + 4..at + 4 + size)?;
        if u16_at(extra, at) == id {
            return Some(data);
        }
        at += 4 + size;
    }
    None
}

/// Lists the entries of the central directory `bytes`, which the end record says holds `stated`.
///
/// A count past 16 bits without zip64 records is allowed to have wrapped, as some writers wrap it.
pub fn central_directory(bytes: &[u8], stated: u64) -> Result<Vec<Central>, ReadError> {
    let mut entries = Vec::with_capacity(usize::try_from(stated).unwrap_or(0).min(bytes.len() / CENTRAL_LEN));
    let mut at = 0usize;
    while at < bytes.len() {
        let fixed = bytes.get(at..at + CENTRAL_LEN).ok_or(ReadError::Malformed("central directory"))?;
        if u32_at(fixed, 0) != CENTRAL {
            return Err(ReadError::Malformed("central directory"));
        }
        let (name_len, extra_len, comment_len) =
            (usize::from(u16_at(fixed, 28)), usize::from(u16_at(fixed, 30)), usize::from(u16_at(fixed, 32)));
        let name_at = at + CENTRAL_LEN;
        let extra_at = name_at + name_len;
        let next = extra_at + extra_len + comment_len;
        if next > bytes.len() {
            return Err(ReadError::Malformed("central directory"));
        }
        let mut entry = Central {
            made_by: u16_at(fixed, 4),
            flags: u16_at(fixed, 8),
            method: u16_at(fixed, 10),
            crc: u32_at(fixed, 16),
            compressed: u64::from(u32_at(fixed, 20)),
            size: u64::from(u32_at(fixed, 24)),
            offset: u64::from(u32_at(fixed, 42)),
            external: u32_at(fixed, 38),
            name: bytes[name_at..extra_at].to_vec(),
            extra: bytes[extra_at..extra_at + extra_len].to_vec(),
        };
        if u16_at(fixed, 34) != 0 && u16_at(fixed, 34) != 0xFFFF {
            return Err(ReadError::Disks);
        }
        widen(&mut entry)?;
        entries.push(entry);
        at = next;
    }
    let found = entries.len() as u64;
    if found != stated && !(stated < MAX16 && found > MAX16 && found % (MAX16 + 1) == stated) {
        return Err(ReadError::Count { found, stated });
    }
    Ok(entries)
}

/// Replaces the 32-bit fields an entry marks as wide with its zip64 extra field's values.
fn widen(entry: &mut Central) -> Result<(), ReadError> {
    let wide = [entry.size, entry.compressed, entry.offset].map(|value| value == MAX32);
    if !wide.contains(&true) {
        return Ok(());
    }
    let field = extra_field(&entry.extra, ZIP64_EXTRA).ok_or(ReadError::Malformed("zip64 extra field"))?;
    let mut values = field.as_chunks::<8>().0.iter().map(|word| u64::from_le_bytes(*word));
    let mut next = |is_wide: bool, value: &mut u64| -> Result<(), ReadError> {
        if is_wide {
            *value = values.next().ok_or(ReadError::Malformed("zip64 extra field"))?;
        }
        Ok(())
    };
    next(wide[0], &mut entry.size)?;
    next(wide[1], &mut entry.compressed)?;
    next(wide[2], &mut entry.offset)
}

/// The length of the local header that starts `bytes`, its name and extra field included;
/// `bytes` holds at least [`LOCAL_LEN`] bytes.
pub fn local_header_len(bytes: &[u8]) -> Result<u64, ReadError> {
    if bytes.len() < LOCAL_LEN || u32_at(bytes, 0) != LOCAL {
        return Err(ReadError::Malformed("local file header"));
    }
    Ok((LOCAL_LEN + usize::from(u16_at(bytes, 26)) + usize::from(u16_at(bytes, 28))) as u64)
}

/// Whether `bytes` start with the signature of a record a zip can start with: a local
/// header, a central directory entry or an end record.
#[must_use]
pub fn starts_with_record(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && [LOCAL, CENTRAL, END64, LOCATOR64, END].contains(&u32_at(bytes, 0))
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(word)
}

#[cfg(test)]
mod tests {
    use super::{End, ReadError, central_directory, end_record, local_header_len};
    use crate::{Meta, Sums, Writer, ZIP64_FROM};

    fn written() -> Vec<u8> {
        let mut zip = Writer::new(Vec::new());
        zip.dir(Meta { name: "d/".into(), mode: 0o755, mtime: 0 }).unwrap();
        zip.start(Meta { name: "d/big".into(), mode: 0o644, mtime: 0 }, ZIP64_FROM).unwrap();
        zip.data(&[3, 0]).unwrap();
        zip.end(Sums { crc: 0, compressed: 2, size: 0 }).unwrap();
        zip.start(Meta { name: "small".into(), mode: 0o755, mtime: 0 }, 0).unwrap();
        zip.data(&[3, 0]).unwrap();
        zip.end(Sums { crc: 0, compressed: 2, size: 0 }).unwrap();
        zip.finish().unwrap().1
    }

    #[test]
    fn the_writers_zip_reads_back() {
        let zip = written();
        let end = end_record(&zip, zip.len() as u64).unwrap();
        assert_eq!(end.zip64, None);
        end.check(zip.len() as u64).unwrap();
        let entries = central_directory(&zip[end.offset as usize..(end.offset + end.size) as usize], end.entries).unwrap();
        let names: Vec<_> = entries.iter().map(|e| String::from_utf8_lossy(&e.name).into_owned()).collect();
        assert_eq!(names, ["d/", "d/big", "small"]);
        assert_eq!(entries[1].compressed, 2);
        assert_eq!(entries[1].unix_mode(), Some(0o100_644));
        assert_eq!(entries[0].unix_mode(), Some(0o040_755));
        for entry in &entries {
            let at = entry.offset as usize;
            let len = local_header_len(&zip[at..]).unwrap() as usize;
            assert_eq!(len, 30 + entry.name.len() + if entry.name == b"d/big" { 20 } else { 0 });
        }
    }

    #[test]
    fn a_comment_and_trailing_bytes_are_passed_over() {
        let mut zip = written();
        let comment = b"a comment with PK\x05\x06 inside";
        let at = zip.len() - 2;
        zip[at..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
        zip.extend_from_slice(comment);
        let plain = end_record(&written(), written().len() as u64).unwrap();
        let end = end_record(&zip, zip.len() as u64).unwrap();
        assert_eq!((end.offset, end.entries), (plain.offset, plain.entries));
        // Only the zip's last bytes, as a tail read gives them.
        let tail = &zip[zip.len() - 22 - comment.len() - 20..];
        assert_eq!(end_record(tail, zip.len() as u64).unwrap(), end);
    }

    #[test]
    fn zip64_end_records_take_over() {
        let mut end = End { offset: 0xFFFF_FFFF, size: 0xFFFF_FFFF, entries: 0xFFFF, at: 1 << 40, zip64: Some(5) };
        let mut record = vec![0u8; 56];
        record[..4].copy_from_slice(&0x0606_4b50u32.to_le_bytes());
        record[32..40].copy_from_slice(&70_000u64.to_le_bytes());
        record[40..48].copy_from_slice(&(5u64 << 20).to_le_bytes());
        record[48..56].copy_from_slice(&(6u64 << 32).to_le_bytes());
        end.widen(&record).unwrap();
        assert_eq!((end.entries, end.size, end.offset, end.zip64), (70_000, 5 << 20, 6 << 32, None));
        record[0] = 0;
        assert!(matches!(end.widen(&record), Err(ReadError::Malformed(_))));
    }

    #[test]
    fn bytes_without_an_end_record_are_refused() {
        assert!(matches!(end_record(b"just some text that is long enough", 34), Err(ReadError::NoEnd)));
        assert!(matches!(end_record(b"short", 5), Err(ReadError::NoEnd)));
        let zip = written();
        assert!(matches!(end_record(&zip[..zip.len() - 1], zip.len() as u64 - 1), Err(ReadError::NoEnd)));
    }

    #[test]
    fn a_central_directory_cut_short_is_refused() {
        let zip = written();
        let end = end_record(&zip, zip.len() as u64).unwrap();
        let cd = &zip[end.offset as usize..(end.offset + end.size) as usize];
        assert!(matches!(central_directory(&cd[..cd.len() - 1], end.entries), Err(ReadError::Malformed(_))));
        assert!(matches!(central_directory(cd, end.entries + 1), Err(ReadError::Count { found: 3, stated: 4 })));
    }
}
