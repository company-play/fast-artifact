//! The files a `path` input uploads, and the directory their zip names start from, as the
//! stock upload action's `findFilesToUpload` finds them.
//!
//! - Every line of `path` is a glob pattern; `!` excludes, `#` starts a comment.
//! - A matched directory brings everything under it; directories themselves are dropped, so an
//!   empty directory never reaches the zip.
//! - Symbolic links are followed, broken ones skipped; hidden files (a name starting with `.`,
//!   and everything under such a directory) are skipped unless asked for.
//! - Files come in walk order: each search path in turn, depth first, entries in byte order.
//!   A file reached twice (through a link) is listed twice.
//! - The root directory is the least common ancestor of the search paths when there are
//!   several; else the one search path, or the parent of the single file it names.

use std::collections::HashSet;
use std::fs;

use crate::Error;
use crate::glob::{self, Roots};
use crate::js;
use crate::workflow::{Env, Log};

/// Where and how to search.
#[derive(Clone, Debug)]
pub struct SearchOptions {
    /// Whether files and directories whose names start with `.` are included.
    pub include_hidden_files: bool,
    /// The directory relative patterns start from.
    pub cwd: String,
    /// The directory `~` stands for; empty when unknown.
    pub home: String,
}

impl SearchOptions {
    /// The process's working directory and `HOME`.
    pub fn from_process(
        env: &(impl Env + ?Sized),
        include_hidden_files: bool,
    ) -> Result<Self, Error> {
        let cwd = std::env::current_dir().map_err(|source| Error::Fs {
            op: "uv_cwd",
            path: String::new(),
            source,
        })?;
        Ok(Self {
            include_hidden_files,
            cwd: cwd.to_string_lossy().into_owned(),
            home: env.var("HOME").unwrap_or_default(),
        })
    }
}

/// What a search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    /// Absolute paths of the files, in upload order.
    pub files_to_upload: Vec<String>,
    /// The directory the files' zip names are taken from; empty when the input has no pattern
    /// that includes anything.
    pub root_directory: String,
    /// The lines the stock search writes, in order.
    pub log: Vec<Log>,
}

/// Searches as the stock upload action does for its `path` input.
pub fn search(path: &str, options: &SearchOptions) -> Result<SearchResult, Error> {
    let roots = Roots {
        cwd: &options.cwd,
        home: &options.home,
    };
    let patterns = glob::patterns(path, roots)?;
    let search_paths = glob::search_paths(&patterns);
    let mut log = Vec::new();
    let raw = glob::walk(&patterns, !options.include_hidden_files, roots, &mut log)?;
    let mut files = Vec::with_capacity(raw.len());
    let mut seen = HashSet::new();
    for found in raw {
        let meta = fs::metadata(&found).map_err(|source| Error::Fs {
            op: "stat",
            path: found.clone(),
            source,
        })?;
        if meta.is_dir() {
            log.push(Log::Debug(format!(
                "Removing {found} from rawSearchResults because it is a directory"
            )));
            continue;
        }
        log.push(Log::Debug(format!(
            "File:{found} was found using the provided searchPath"
        )));
        if !seen.insert(found.to_lowercase()) {
            log.push(Log::Info(format!(
                "Uploads are case insensitive: {found} was detected that it will be overwritten by another file with the same path"
            )));
        }
        files.push(found);
    }
    let root_directory = if search_paths.len() > 1 {
        log.push(Log::Info(
            "Multiple search paths detected. Calculating the least common ancestor of all paths"
                .to_owned(),
        ));
        let root = least_common_ancestor(&search_paths, &mut log);
        log.push(Log::Info(format!(
            "The least common ancestor is {root}. This will be the root directory of the artifact"
        )));
        root
    } else if files.len() == 1 && search_paths.first() == files.first() {
        js::dirname(&files[0])
    } else {
        search_paths.into_iter().next().unwrap_or_default()
    };
    Ok(SearchResult {
        files_to_upload: files,
        root_directory,
        log,
    })
}

/// `getMultiPathLCA`: the parts the paths share from the start, compared whole.
fn least_common_ancestor(paths: &[String], log: &mut Vec<Log>) -> String {
    let split: Vec<Vec<String>> = paths
        .iter()
        .map(|path| {
            log.push(Log::Debug(format!("Using search path {path}")));
            js::normalize(path).split('/').map(str::to_owned).collect()
        })
        .collect();
    let shortest = split.iter().map(Vec::len).min().unwrap_or(0);
    let mut common = Vec::new();
    if paths[0].starts_with('/') {
        common.push("/".to_owned());
    }
    for at in 0..shortest {
        if split.iter().any(|parts| parts[at] != split[0][at]) {
            break;
        }
        common.push(split[0][at].clone());
    }
    let joined: Vec<&str> = common
        .iter()
        .map(String::as_str)
        .filter(|part| !part.is_empty())
        .collect();
    if joined.is_empty() {
        ".".to_owned()
    } else {
        js::normalize(&joined.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_common_ancestor_compares_whole_parts() {
        let mut log = Vec::new();
        let paths = ["/w/ab".to_owned(), "/w/a".to_owned()];
        assert_eq!(least_common_ancestor(&paths, &mut log), "/w");
        let paths = ["/x/a".to_owned(), "/y/b".to_owned()];
        assert_eq!(least_common_ancestor(&paths, &mut log), "/");
        assert_eq!(log[0], Log::Debug("Using search path /w/ab".to_owned()));
    }
}
