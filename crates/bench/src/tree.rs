//! What a download of an input must leave, and the check that it left exactly that.
//!
//! The stock upload of a directory with `include-hidden-files: true` takes every file under it,
//! links followed, each named by its path in the zip; empty directories are left out; the stock
//! download writes each entry as a plain file. So the source as the stock action restores it is
//! the zip's names, each holding its source file's bytes, which is what `inputs::search` and
//! `zip_entries` give (they are checked against the stock upload itself).

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::{Error, io};

/// The first way a downloaded tree differs from what it should be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mismatch {
    /// A file that should be there is not.
    Missing(String),
    /// A file is there that should not be.
    Extra(String),
    /// Something other than a plain file is where a file should be.
    NotAFile(String),
    /// A file has another size.
    Size {
        /// The file.
        path: String,
        /// Its source's size.
        want: u64,
        /// Its size.
        got: u64,
    },
    /// A file's bytes differ from this offset.
    Bytes {
        /// The file.
        path: String,
        /// The first differing byte's offset, to a 1 MiB step.
        at: u64,
    },
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => write!(f, "{path} is missing"),
            Self::Extra(path) => write!(f, "{path} should not be there"),
            Self::NotAFile(path) => write!(f, "{path} is not a plain file"),
            Self::Size { path, want, got } => write!(f, "{path} holds {got} bytes, not {want}"),
            Self::Bytes { path, at } => write!(f, "{path} differs from byte {at} on"),
        }
    }
}

/// The files a stock round trip of `dir` leaves: each name with the file its bytes come from.
///
/// A directory with no file in it is an error: nothing could have been uploaded from it.
pub fn expected(dir: &Path) -> Result<BTreeMap<String, PathBuf>, Error> {
    // The search takes whole paths only; a relative `dir` would find nothing.
    let dir = dir.canonicalize().map_err(io("finding", dir))?;
    let cwd = dir.to_string_lossy().into_owned();
    let options = inputs::SearchOptions { include_hidden_files: true, cwd: cwd.clone(), home: cwd.clone() };
    let found = inputs::search(&cwd, &options)?;
    if found.files_to_upload.is_empty() {
        return Err(Error::Program(format!("{} holds no file to compare with", dir.display())));
    }
    Ok(inputs::zip_entries(&found)?.into_iter().filter_map(|entry| Some((entry.zip_name, entry.source?))).collect())
}

/// Checks that `dest` holds exactly the files of `want`, each with its source's bytes. The
/// first difference in name order is the answer.
pub fn compare(want: &BTreeMap<String, PathBuf>, dest: &Path) -> Result<Option<Mismatch>, Error> {
    let mut got = BTreeMap::new();
    list(dest, "", &mut got)?;
    let names: std::collections::BTreeSet<&String> = want.keys().chain(got.keys()).collect();
    for name in names {
        let (source, file) = match (want.get(name), got.get(name)) {
            (Some(source), Some(Some(file))) => (source, file),
            (Some(_), Some(None)) => return Ok(Some(Mismatch::NotAFile(name.clone()))),
            (Some(_), None) => return Ok(Some(Mismatch::Missing(name.clone()))),
            (None, _) => return Ok(Some(Mismatch::Extra(name.clone()))),
        };
        if let Some(mismatch) = same_file(name, source, file)? {
            return Ok(Some(mismatch));
        }
    }
    Ok(None)
}

/// Every non-directory under `dir`, by its `/`-joined path: `Some` for a plain file, `None` for
/// anything else, links included.
fn list(dir: &Path, prefix: &str, into: &mut BTreeMap<String, Option<PathBuf>>) -> Result<(), Error> {
    for item in fs::read_dir(dir).map_err(io("listing", dir))? {
        let item = item.map_err(io("listing", dir))?;
        let path = item.path();
        let name = format!("{prefix}{}", item.file_name().to_string_lossy());
        let meta = fs::symlink_metadata(&path).map_err(io("reading", &path))?;
        if meta.is_dir() {
            list(&path, &format!("{name}/"), into)?;
        } else {
            into.insert(name, meta.is_file().then_some(path));
        }
    }
    Ok(())
}

/// Whether `file` holds the bytes of `source`, read through links.
fn same_file(name: &str, source: &Path, file: &Path) -> Result<Option<Mismatch>, Error> {
    let want = fs::metadata(source).map_err(io("reading", source))?.len();
    let got = fs::metadata(file).map_err(io("reading", file))?.len();
    if want != got {
        return Ok(Some(Mismatch::Size { path: name.to_owned(), want, got }));
    }
    let mut a = File::open(source).map_err(io("reading", source))?;
    let mut b = File::open(file).map_err(io("reading", file))?;
    let (mut left, mut right) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    let mut at = 0u64;
    loop {
        let n = read_full(&mut a, &mut left).map_err(io("reading", source))?;
        let m = read_full(&mut b, &mut right).map_err(io("reading", file))?;
        if n != m || left[..n] != right[..m] {
            return Ok(Some(Mismatch::Bytes { path: name.to_owned(), at }));
        }
        if n == 0 {
            return Ok(None);
        }
        at += n as u64;
    }
}

/// Fills `buffer` from `reader` as far as it goes; answers how much.
fn read_full(reader: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// Reads every file of `want` once, so no arm pays for the first read from disk.
pub fn warm(want: &BTreeMap<String, PathBuf>) -> Result<u64, Error> {
    let mut bytes = 0;
    for source in want.values() {
        let mut file = File::open(source).map_err(io("reading", source))?;
        bytes += std::io::copy(&mut file, &mut std::io::sink()).map_err(io("reading", source))?;
    }
    Ok(bytes)
}
