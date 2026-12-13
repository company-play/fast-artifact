//! Memory stays bounded whatever the zip's size: the whole heap, range reads included.

mod common;

use std::fs;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{mixed, scratch, shasum};
use unpack::{FileRanges, Options, Ranges};

#[global_allocator]
static HEAP: dhat::Alloc = dhat::Alloc;

/// A local file that counts the bytes it hands out.
struct Counting {
    file: FileRanges,
    handed: AtomicU64,
}

impl Ranges for Counting {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_range(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        self.handed.fetch_add(len as u64, Ordering::Relaxed);
        self.file.read_range(offset, len)
    }
}

#[test]
fn the_heap_stays_under_a_few_spans_per_connection_and_every_byte_is_read_once() {
    let source = scratch("memory-source");
    fs::write(source.join("big.bin"), mixed(16 << 20, 1)).unwrap();
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let random: Vec<u8> = (0..24 << 20)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    fs::write(source.join("random.bin"), random).unwrap();
    for at in 0..300 {
        fs::write(source.join(format!("small-{at:03}")), mixed(10_000 + at * 37, u64::from(at as u32))).unwrap();
    }
    let mut names: Vec<_> = fs::read_dir(&source).unwrap().map(|e| e.unwrap().path()).collect();
    names.sort();
    let entries: Vec<pack::Entry> = names
        .iter()
        .map(|path| pack::Entry {
            meta: zipfmt::Meta { name: path.file_name().unwrap().to_string_lossy().into_owned(), mode: 0o644, mtime: 0 },
            source: Some(path.clone()),
            size: fs::metadata(path).unwrap().len(),
        })
        .collect();
    let zip = scratch("memory-zip").join("archive.zip");
    pack::pack(&entries, pack::Options { level: 1, threads: 2, chunk: 1 << 20 }, fs::File::create(&zip).unwrap()).unwrap();
    let ranges = Counting { file: FileRanges::open(&zip).unwrap(), handed: AtomicU64::new(0) };
    let options = Options { connections: 4, span_bytes: 128 << 10, inflate_threads: 2 };
    let dest = scratch("memory-out");

    let profiler = dhat::Profiler::builder().testing().build();
    let unpacked = unpack::unpack(&ranges, &dest, options).unwrap();
    let peak = dhat::HeapStats::get().max_bytes;
    drop(profiler);

    let bound = 8 * options.connections * options.span_bytes;
    eprintln!("zip {} bytes, peak heap {peak} bytes, bound {bound}", ranges.len());
    assert!(ranges.len() > 5 * bound as u64, "the zip is far larger than the bound");
    assert!(peak < bound, "the heap peaked at {peak} bytes, over {bound}");
    assert_eq!(ranges.handed.load(Ordering::Relaxed), ranges.len(), "every byte is read once");
    assert_eq!(unpacked.digest.to_string(), shasum(&zip));
    assert!(fs::read(dest.join("big.bin")).unwrap() == mixed(16 << 20, 1));
}
