//! A pinned action's tarball, fetched once and unpacked into the store.
//!
//! A tag's tarball from GitHub is `git archive` output: a pax global header whose `comment` is
//! the commit, then every file under one top directory. The commit must be the pinned one; the
//! top directory is dropped. The tree is unpacked beside its place and renamed into it, so a
//! fetch cut short leaves nothing that looks fetched.

use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};

use crate::{Action, Error, Pinned};

/// `pinned` from the tarball host `base`, kept in `store` under [`Pinned::dir_name`]; fetched
/// only when that directory holds no `action.yml` yet.
pub fn fetch(pinned: &Pinned, base: &str, store: &Path) -> Result<Action, Error> {
    let dir = store.join(pinned.dir_name());
    if !dir.join("action.yml").is_file() {
        download(pinned, base, store, &dir)?;
    }
    Action::load(&dir)
}

fn download(pinned: &Pinned, base: &str, store: &Path, dir: &Path) -> Result<(), Error> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let url = pinned.url(base);
    let response = ureq::get(&url).call().map_err(|source| Error::Fetch { url: url.clone(), source: Box::new(source) })?;
    let staging = store.join(format!(".{}-{}-{}", pinned.dir_name(), std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let unpacked = unpack(response.into_body().into_reader(), &staging);
    let commit = match unpacked {
        Ok(commit) => commit,
        Err(source) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(Error::Unpack { url, dir: staging, source });
        }
    };
    if commit.as_deref() != Some(pinned.commit) {
        let _ = fs::remove_dir_all(&staging);
        return Err(Error::Commit { url, want: pinned.commit, got: commit.unwrap_or_else(|| "none".to_owned()) });
    }
    if let Err(source) = fs::rename(&staging, dir) {
        let _ = fs::remove_dir_all(&staging);
        // Another fetch of the same tag got there first.
        if !dir.join("action.yml").is_file() {
            return Err(Error::Unpack { url, dir: dir.to_path_buf(), source });
        }
    }
    Ok(())
}

/// Unpacks the gzipped tar `body` into `into`, the top directory dropped; answers the commit
/// the global header names.
fn unpack(body: impl Read, into: &Path) -> io::Result<Option<String>> {
    fs::create_dir_all(into)?;
    let mut archive = Archive::new(GzDecoder::new(body));
    let mut commit = None;
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.header().entry_type() == EntryType::XGlobalHeader {
            if let Some(extensions) = entry.pax_extensions()? {
                for extension in extensions {
                    let extension = extension?;
                    if extension.key() == Ok("comment") {
                        commit = extension.value().ok().map(str::to_owned);
                    }
                }
            }
            continue;
        }
        let Some(relative) = inner_path(&entry.path()?) else { continue };
        let target = into.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        entry.unpack(&target)?;
    }
    Ok(commit)
}

/// `path` without its top directory; `None` for the top directory itself. A path that climbs
/// out or is absolute is refused.
fn inner_path(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    parts.next()?;
    let rest: PathBuf = parts.collect();
    if rest.as_os_str().is_empty() {
        return None;
    }
    rest.components().all(|part| matches!(part, Component::Normal(_))).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_directory_is_dropped_and_climbing_paths_are_refused() {
        assert_eq!(inner_path(Path::new("upload-artifact-7.0.2/dist/upload/index.js")), Some(PathBuf::from("dist/upload/index.js")));
        assert_eq!(inner_path(Path::new("upload-artifact-7.0.2/")), None);
        assert_eq!(inner_path(Path::new("top/../../etc/passwd")), None);
    }
}
