//! A payload the stock download does not unpack: it saves it as one file, named from the
//! response's `Content-Disposition`, in the destination.
//!
//! The stock download (`@actions/artifact` 6, `streamExtractExternal`) unpacks the body only
//! when its `Content-Type` is a zip type or the URL path ends in `.zip`, and the caller did
//! not ask to skip unpacking; otherwise it writes the body to `path.join(dir, name)`, where
//! `name` is the base name of `filename*=UTF-8''...` or else `filename=...`, URI-decoded, or
//! `artifact` when neither is there.

use std::collections::BTreeMap;
use std::fs::File;
use std::os::unix::fs::FileExt as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use crossbeam_channel::{bounded, unbounded};
use sha2::{Digest as _, Sha256};

use crate::{Digest, Error, Options, Ranges, fetch};

/// Whether the stock download unpacks a body of `content_type` fetched from `url_path`.
#[must_use]
pub fn is_zip(content_type: &str, url_path: &str) -> bool {
    let mime = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    matches!(mime.as_str(), "application/zip" | "application/x-zip-compressed" | "application/zip-compressed")
        || url_path.to_ascii_lowercase().ends_with(".zip")
}

/// The file name the stock download gives a body it does not unpack. A name that would not be
/// a file inside the destination (empty, `.` or `..`) is refused, as writing it fails there too.
pub fn raw_name(content_disposition: &str) -> Result<String, Error> {
    let raw = star_name(content_disposition).filter(|name| !name.is_empty()).or_else(|| plain_name(content_disposition));
    let Some(raw) = raw.filter(|name| !name.is_empty()) else { return Ok("artifact".to_owned()) };
    let decoded = uri_decode(raw.trim()).ok_or_else(|| Error::FileName(raw.to_owned()))?;
    let base = decoded.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned();
    if base.is_empty() || base == "." || base == ".." || base.contains('\0') {
        return Err(Error::FileName(decoded));
    }
    Ok(base)
}

/// `filename\*\s*=\s*UTF-8''([^;\r\n]*)`, case-insensitive, first match.
fn star_name(header: &str) -> Option<&str> {
    (0..header.len()).find_map(|at| {
        let rest = after_ci(header.get(at..)?, "filename*")?;
        let rest = after_ci(rest.trim_start().strip_prefix('=')?.trim_start(), "utf-8''")?;
        Some(&rest[..rest.find([';', '\r', '\n']).unwrap_or(rest.len())])
    })
}

/// `(?<!\*)filename\s*=\s*['"]?([^;\r\n"']*)`, case-insensitive, first match.
fn plain_name(header: &str) -> Option<&str> {
    (0..header.len()).find_map(|at| {
        if at > 0 && header.as_bytes()[at - 1] == b'*' {
            return None;
        }
        let rest = after_ci(header.get(at..)?, "filename")?.trim_start().strip_prefix('=')?.trim_start();
        let rest = rest.strip_prefix(['\'', '"']).unwrap_or(rest);
        Some(&rest[..rest.find([';', '\r', '\n', '"', '\'']).unwrap_or(rest.len())])
    })
}

/// What follows `prefix` at the start of `text`, matched without case.
fn after_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

/// JavaScript's `decodeURIComponent`: `None` where it throws.
fn uri_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Saves the whole of `source` to the file `path`, fetching spans in parallel and writing each
/// at its offset, and returns the SHA-256 of the bytes.
pub fn save<R: Ranges + ?Sized>(source: &R, path: &Path, options: Options) -> Result<Digest, Error> {
    let options = options.sane();
    let write_error = |source| Error::Write { path: path.to_owned(), source };
    let file = File::create(path).map_err(write_error)?;
    let len = source.len();
    let span = options.span_bytes as u64;
    let count = len.div_ceil(span) as usize;
    let slots = options.connections * 2;
    let (slot_tx, slot_rx) = bounded::<()>(slots);
    for _ in 0..slots {
        let _ = slot_tx.send(());
    }
    let (done_tx, done_rx) = unbounded::<Result<(usize, Vec<u8>), Error>>();
    let next = AtomicUsize::new(0);
    let mut sha = Sha256::new();
    std::thread::scope(|scope| {
        for _ in 0..options.connections.min(count) {
            let (slot_rx, done_tx, next, file) = (slot_rx.clone(), done_tx.clone(), &next, &file);
            scope.spawn(move || {
                while slot_rx.recv().is_ok() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        return;
                    }
                    let at = index as u64 * span;
                    let piece = fetch(source, at, span.min(len - at) as usize)
                        .and_then(|data| file.write_all_at(&data, at).map(|()| (index, data)).map_err(write_error));
                    if done_tx.send(piece).is_err() {
                        return;
                    }
                }
            });
        }
        drop((done_tx, slot_rx));
        let mut ahead = BTreeMap::new();
        let mut hashed = 0usize;
        let outcome = (|| -> Result<(), Error> {
            while hashed < count {
                let (index, data) = done_rx.recv().map_err(|_| Error::Stopped)??;
                ahead.insert(index, data);
                while let Some(data) = ahead.remove(&hashed) {
                    sha.update(&data);
                    hashed += 1;
                    let _ = slot_tx.send(());
                }
            }
            Ok(())
        })();
        // The fetchers end once the slots left are taken: none comes back after this.
        next.store(count, Ordering::Relaxed);
        drop(slot_tx);
        drop(done_rx);
        outcome
    })?;
    Ok(Digest(sha.finalize().into()))
}
