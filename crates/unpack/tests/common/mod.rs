//! Shared test helpers: scratch directories, a zip writer for hand-made records, a tree
//! snapshot to compare unpacked directories, and the unpack call with small spans.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use pardeflate::{Compressor, Place, crc32};
use unpack::{Error, FileRanges, Options, Unpacked};

/// A fresh empty directory under the target's scratch space, named for the test.
pub fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unpack-tests").join(format!(
        "{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Small spans, so the tests cross span boundaries.
pub fn small(span_bytes: usize) -> Options {
    Options { connections: 3, span_bytes, inflate_threads: 2 }
}

/// Unpacks the zip file `zip` into `dest`.
pub fn unpack_file(zip: &Path, dest: &Path, options: Options) -> Result<Unpacked, Error> {
    unpack::unpack(&FileRanges::open(zip).unwrap(), dest, options)
}

/// Unpacks `zip` bytes, written to a file next to `dest`, into `dest`.
pub fn unpack_bytes(zip: &[u8], dest: &Path, options: Options) -> Result<Unpacked, Error> {
    let file = dest.with_extension("zip");
    fs::write(&file, zip).unwrap();
    unpack_file(&file, dest, options)
}

/// The SHA-256 of a file, by `shasum`.
pub fn shasum(path: &Path) -> String {
    let out = Command::new("shasum").args(["-a", "256"]).arg(path).output().unwrap();
    assert!(out.status.success(), "shasum failed");
    format!("sha256:{}", String::from_utf8(out.stdout).unwrap().split_whitespace().next().unwrap())
}

/// What a path under a directory is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Dir { mode: u32 },
    File { mode: u32, data: Vec<u8> },
    Link { target: PathBuf },
}

/// Every path under `root`, relative, with what it is.
pub fn tree(root: &Path) -> BTreeMap<String, Node> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Node>) {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            let meta = fs::symlink_metadata(&path).unwrap();
            let mode = meta.permissions().mode() & 0o7777;
            if meta.file_type().is_symlink() {
                out.insert(name, Node::Link { target: fs::read_link(&path).unwrap() });
            } else if meta.is_dir() {
                out.insert(name, Node::Dir { mode });
                walk(root, &path, out);
            } else {
                out.insert(name, Node::File { mode, data: fs::read(&path).unwrap() });
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// The files under `root` with their bytes, directories with `None`.
pub fn listing(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    tree(root)
        .into_iter()
        .map(|(name, node)| {
            (
                name,
                match node {
                    Node::File { data, .. } => Some(data),
                    _ => None,
                },
            )
        })
        .collect()
}

/// The mode a new file gets under the current umask.
pub fn default_file_mode(scratch_dir: &Path) -> u32 {
    let probe = scratch_dir.join(".mode-probe");
    fs::write(&probe, b"").unwrap();
    let mode = fs::metadata(&probe).unwrap().mode() & 0o7777;
    fs::remove_file(&probe).unwrap();
    mode
}

/// Bytes that compress somewhat, like build output.
pub fn mixed(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        match state % 4 {
            0 => out.extend_from_slice(&state.to_le_bytes()),
            1 => out.extend(std::iter::repeat_n((state >> 8) as u8, (state % 40) as usize)),
            _ => out.extend_from_slice(&b"fn main() { println!(\"hello\"); } // build output line\n"[..(state % 50) as usize]),
        }
    }
    out.truncate(len);
    out
}

/// One entry of a hand-made zip.
#[derive(Clone, Debug)]
pub struct Raw {
    pub name: Vec<u8>,
    pub data: Vec<u8>,
    /// 0 stored, 8 DEFLATE.
    pub method: u16,
    /// Sizes and CRC in a data descriptor after the data (flag 3).
    pub descriptor: bool,
    /// Flag 11.
    pub utf8: bool,
    /// The Unix mode with its type bits; `None` writes a DOS entry.
    pub mode: Option<u32>,
    /// Extra fields of the central record.
    pub extra: Vec<u8>,
    /// Sizes and offset through a zip64 extra field in the central record.
    pub zip64: bool,
    /// A CRC-32 or size in the central record other than the true one.
    pub stated_crc: Option<u32>,
    pub stated_size: Option<u64>,
}

impl Raw {
    pub fn file(name: &str, data: &[u8]) -> Self {
        Self {
            name: name.as_bytes().to_vec(),
            data: data.to_vec(),
            method: 8,
            descriptor: false,
            utf8: true,
            mode: Some(0o100_644),
            extra: Vec::new(),
            zip64: false,
            stated_crc: None,
            stated_size: None,
        }
    }

    pub fn dir(name: &str) -> Self {
        Self { method: 0, mode: Some(0o040_755), ..Self::file(name, b"") }
    }

    pub fn stored(self) -> Self {
        Self { method: 0, ..self }
    }
}

/// A zip of `entries` with `comment`; `zip64_end` writes the zip64 end records too.
pub fn build(entries: &[Raw], comment: &[u8], zip64_end: bool) -> Vec<u8> {
    let mut zip = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        let offset = zip.len() as u64;
        let compressed = if entry.method == 8 {
            let mut out = Vec::new();
            Compressor::new(6).unwrap().chunk(&entry.data, Place::Last, &mut out);
            out
        } else {
            entry.data.clone()
        };
        let crc = crc32(0, &entry.data);
        let flags = if entry.descriptor { 1 << 3 } else { 0 } | if entry.utf8 { 1 << 11 } else { 0 };
        let put16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
        let put32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
        // Local header.
        put32(&mut zip, 0x0403_4b50);
        put16(&mut zip, 20);
        put16(&mut zip, flags);
        put16(&mut zip, entry.method);
        put32(&mut zip, 0);
        if entry.descriptor {
            zip.extend_from_slice(&[0; 12]);
        } else {
            put32(&mut zip, crc);
            put32(&mut zip, compressed.len() as u32);
            put32(&mut zip, entry.data.len() as u32);
        }
        put16(&mut zip, entry.name.len() as u16);
        put16(&mut zip, 4);
        zip.extend_from_slice(&entry.name);
        // A local extra field of another length than the central one.
        zip.extend_from_slice(&[0xFE, 0xCA, 0, 0]);
        zip.extend_from_slice(&compressed);
        if entry.descriptor {
            put32(&mut zip, 0x0807_4b50);
            put32(&mut zip, crc);
            put32(&mut zip, compressed.len() as u32);
            put32(&mut zip, entry.data.len() as u32);
        }
        // Central record.
        let size = entry.stated_size.unwrap_or(entry.data.len() as u64);
        let mut extra = entry.extra.clone();
        let (size32, compressed32, offset32) = if entry.zip64 {
            put16(&mut extra, 1);
            put16(&mut extra, 24);
            extra.extend_from_slice(&size.to_le_bytes());
            extra.extend_from_slice(&(compressed.len() as u64).to_le_bytes());
            extra.extend_from_slice(&offset.to_le_bytes());
            (u32::MAX, u32::MAX, u32::MAX)
        } else {
            (size as u32, compressed.len() as u32, offset as u32)
        };
        put32(&mut central, 0x0201_4b50);
        put16(&mut central, if entry.mode.is_some() { (3 << 8) | 45 } else { 45 });
        put16(&mut central, if entry.zip64 { 45 } else { 20 });
        put16(&mut central, flags);
        put16(&mut central, entry.method);
        put32(&mut central, 0);
        put32(&mut central, entry.stated_crc.unwrap_or(crc));
        put32(&mut central, compressed32);
        put32(&mut central, size32);
        put16(&mut central, entry.name.len() as u16);
        put16(&mut central, extra.len() as u16);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, entry.mode.map_or(0, |mode| mode << 16));
        put32(&mut central, offset32);
        central.extend_from_slice(&entry.name);
        central.extend_from_slice(&extra);
    }
    let start = zip.len() as u64;
    zip.extend_from_slice(&central);
    let count = entries.len() as u64;
    if zip64_end {
        let end64 = zip.len() as u64;
        zip.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
        zip.extend_from_slice(&44u64.to_le_bytes());
        zip.extend_from_slice(&[45, 3, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        zip.extend_from_slice(&count.to_le_bytes());
        zip.extend_from_slice(&count.to_le_bytes());
        zip.extend_from_slice(&(central.len() as u64).to_le_bytes());
        zip.extend_from_slice(&start.to_le_bytes());
        zip.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&end64.to_le_bytes());
        zip.extend_from_slice(&1u32.to_le_bytes());
    }
    zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    zip.extend_from_slice(&[0; 4]);
    let (count16, size32, start32) =
        if zip64_end { (u16::MAX, u32::MAX, u32::MAX) } else { (count as u16, central.len() as u32, start as u32) };
    zip.extend_from_slice(&count16.to_le_bytes());
    zip.extend_from_slice(&count16.to_le_bytes());
    zip.extend_from_slice(&size32.to_le_bytes());
    zip.extend_from_slice(&start32.to_le_bytes());
    zip.extend_from_slice(&(comment.len() as u16).to_le_bytes());
    zip.extend_from_slice(comment);
    zip
}
