//! The entries to write, the directories to make, and the spans that tile the zip.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};

use zipfmt::read::{Central, LOCAL_LEN};

use crate::names::{self, Refusal};
use crate::{Error, Options};

/// Flags 0 and 6: traditional and strong encryption.
const ENCRYPTED: u16 = 1 | (1 << 6);
const STORED: u16 = 0;
const DEFLATE: u16 = 8;
/// An entry inside one span is inflated in one call when it is at most this many spans large;
/// a larger one is streamed, so its output does not sit in memory whole.
const WHOLE_SPANS: u64 = 4;

/// One file to write.
#[derive(Debug)]
pub(crate) struct Item {
    /// The name as decoded, for errors.
    pub name: String,
    /// The parts of its path under the destination.
    pub parts: Vec<String>,
    /// Where it is written.
    pub path: PathBuf,
    pub method: u16,
    pub crc: u32,
    pub compressed: u64,
    pub size: u64,
    /// Offset of the local header.
    pub offset: u64,
    /// Where its region ends: the next entry's local header, or the central directory.
    pub end: u64,
    /// A Unix symbolic link, written as a file that holds its target.
    pub link: bool,
    /// The spans its region touches.
    pub spans: Range<usize>,
    /// Inflated in one call from one span, rather than streamed.
    pub whole: bool,
}

/// What to do.
#[derive(Debug)]
pub(crate) struct Plan {
    /// Files to write, in offset order.
    pub items: Vec<Item>,
    /// Directories to make, each after its parent.
    pub dirs: Vec<PathBuf>,
    /// Spans as offset and length, in order, tiling the whole zip; those from `fetched` on are
    /// the tail already read.
    pub spans: Vec<(u64, u64)>,
    /// Spans to fetch.
    pub fetched: usize,
    /// For each span, the items with bytes in it.
    pub parts: Vec<Vec<usize>>,
}

impl Plan {
    /// Plans the unpacking of `entries` into `dest`, for a zip whose central directory starts
    /// at `directory` and whose bytes `tail` (start and end) are already read.
    pub fn new(entries: &[Central], dest: &Path, directory: u64, tail: (u64, u64), options: Options) -> Result<Self, Error> {
        let mut order: Vec<&Central> = entries.iter().collect();
        order.sort_by_key(|entry| entry.offset);
        let ends: Vec<u64> = order.iter().skip(1).map(|entry| entry.offset).chain([directory]).collect();
        let mut files: HashMap<Vec<String>, usize> = HashMap::new();
        let mut dirs: BTreeSet<Vec<String>> = BTreeSet::new();
        let mut items = Vec::new();
        for (entry, &end) in order.iter().zip(&ends) {
            let name = names::decode(entry);
            if end < entry.offset + LOCAL_LEN as u64 {
                return Err(Error::Overlap { name });
            }
            let parts = names::parts(&name).map_err(|why| Error::Refused { name: name.clone(), why })?;
            if names::is_dir(entry, &name) {
                for depth in 1..=parts.len() {
                    dirs.insert(parts[..depth].to_vec());
                }
                continue;
            }
            if name.ends_with('/') {
                return Err(Error::Refused { name, why: Refusal::SlashFile });
            }
            if parts.is_empty() {
                return Err(Error::Refused { name, why: Refusal::Empty });
            }
            if entry.flags & ENCRYPTED != 0 {
                return Err(Error::Encrypted { name });
            }
            if entry.method != STORED && entry.method != DEFLATE {
                return Err(Error::Method { name, method: entry.method });
            }
            if entry.method == STORED && entry.compressed != entry.size {
                return Err(Error::Size { name, stated: entry.size, found: entry.compressed });
            }
            for depth in 1..parts.len() {
                dirs.insert(parts[..depth].to_vec());
            }
            // A later entry of the same name replaces an earlier one.
            files.insert(parts.clone(), items.len());
            items.push(Item {
                path: parts.iter().fold(dest.to_owned(), |path, part| path.join(part)),
                link: names::is_link(entry),
                method: entry.method,
                crc: entry.crc,
                compressed: entry.compressed,
                size: entry.size,
                offset: entry.offset,
                end,
                spans: 0..0,
                whole: false,
                name,
                parts,
            });
        }
        if let Some(item) = items.iter().find(|item| dirs.contains(&item.parts)) {
            return Err(Error::Conflict { name: item.name.clone() });
        }
        let mut at = 0usize;
        items.retain(|item| {
            at += 1;
            files.get(&item.parts) == Some(&(at - 1))
        });

        let regions: Vec<(u64, u64)> = order.iter().zip(&ends).map(|(entry, &end)| (entry.offset, end)).collect();
        let mut spans = tile(&regions, tail.0, options.span_bytes as u64);
        let fetched = spans.len();
        if tail.1 > tail.0 {
            spans.push((tail.0, tail.1 - tail.0));
        }
        let mut parts = vec![Vec::new(); spans.len()];
        let whole_max = options.span_bytes as u64 * WHOLE_SPANS;
        for (index, item) in items.iter_mut().enumerate() {
            let first = spans.partition_point(|span| span.0 <= item.offset) - 1;
            let last = spans.partition_point(|span| span.0 < item.end) - 1;
            item.spans = first..last + 1;
            item.whole = first == last && item.size <= whole_max;
            for list in &mut parts[first..=last] {
                list.push(index);
            }
        }
        let dirs = dirs.into_iter().map(|parts| parts.iter().fold(dest.to_owned(), |path, part| path.join(part))).collect();
        Ok(Self { items, dirs, spans, fetched, parts })
    }
}

/// Cuts `[0, until)` into spans of at most `most` bytes. Consecutive entry regions share a span
/// while they fit; a region larger than a span gets spans of its own, cut evenly.
fn tile(regions: &[(u64, u64)], until: u64, most: u64) -> Vec<(u64, u64)> {
    let mut spans = Vec::new();
    let mut start = 0u64;
    let cut = |spans: &mut Vec<(u64, u64)>, from: u64, to: u64| {
        let count = (to - from).div_ceil(most);
        for piece in 0..count {
            let (a, b) = (from + (to - from) * piece / count, from + (to - from) * (piece + 1) / count);
            spans.push((a, b - a));
        }
    };
    for &(from, to) in regions {
        let (from, to) = (from.min(until), to.min(until));
        if to - start <= most {
            continue;
        }
        if from > start {
            spans.push((start, from - start));
            start = from;
        }
        if to - start > most {
            cut(&mut spans, start, to);
            start = to;
        }
    }
    cut(&mut spans, start, until);
    spans
}

#[cfg(test)]
mod tests {
    use super::tile;

    #[test]
    fn spans_tile_the_zip_on_entry_boundaries() {
        // Small entries share, a large one is cut evenly, the rest runs to the tail.
        let regions = [(0, 10), (10, 30), (30, 40), (40, 100), (100, 105), (105, 120)];
        let spans = tile(&regions, 112, 25);
        assert_eq!(spans, [(0, 10), (10, 20), (30, 10), (40, 20), (60, 20), (80, 20), (100, 12)]);
        let mut at = 0;
        for (offset, len) in tile(&regions, 120, 7) {
            assert_eq!(offset, at);
            assert!(len > 0 && len <= 7);
            at += len;
        }
        assert_eq!(at, 120);
        assert!(tile(&[], 0, 10).is_empty());
        assert_eq!(tile(&[], 25, 10), [(0, 8), (8, 8), (16, 9)]);
    }
}
