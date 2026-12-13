//! `@actions/glob` 0.6.1 with the options the upload action gives it: symbolic links followed,
//! broken ones left out, directories matching their descendants, and hidden files left out on
//! request.
//!
//! Each line is a pattern; `!` before it excludes. A pattern is made absolute (`./` and a plain
//! relative path start at the working directory, `~/` at the home directory) and matched with
//! minimatch. The walk starts at each pattern's literal leading directories and goes depth
//! first, each directory's entries in byte order, a directory before what it holds.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;

use crate::Error;
use crate::js;
use crate::minimatch::{Minimatch, slash_split};
use crate::workflow::Log;

const DIRECTORY: u8 = 1;
const FILE: u8 = 2;
const ALL: u8 = DIRECTORY | FILE;

/// `path` with runs of `/` made one.
pub(crate) fn normalize_separators(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if !(c == '/' && out.ends_with('/')) {
            out.push(c);
        }
    }
    out
}

/// `path` without its trailing `/`, unless it is `/`.
pub(crate) fn safe_trim_trailing_separator(path: &str) -> String {
    let path = normalize_separators(path);
    if path.len() > 1 && path.ends_with('/') {
        path[..path.len() - 1].to_owned()
    } else {
        path
    }
}

/// `path.dirname` after trimming a trailing `/`.
fn dirname(path: &str) -> String {
    js::dirname(&safe_trim_trailing_separator(path))
}

/// A path's parts, the root `/` first when it has one.
fn path_segments(path: &str) -> Vec<String> {
    let path = safe_trim_trailing_separator(path);
    match path.strip_prefix('/') {
        Some("") => vec!["/".to_owned()],
        Some(rest) => std::iter::once("/")
            .chain(rest.split('/'))
            .map(str::to_owned)
            .collect(),
        None => path.split('/').map(str::to_owned).collect(),
    }
}

/// Parts joined with `/`, none added after a root that ends in one.
fn segments_to_string(segments: &[String]) -> String {
    let mut out = segments.first().cloned().unwrap_or_default();
    let mut skip = out.ends_with('/');
    for segment in segments.iter().skip(1) {
        if !skip {
            out.push('/');
        }
        skip = false;
        out.push_str(segment);
    }
    out
}

/// `Pattern.globEscape`: a literal path made safe inside a pattern.
fn glob_escape(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (at, &c) in chars.iter().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '?' => out.push_str("[?]"),
            '*' => out.push_str("[*]"),
            // A `[` is escaped only when a `]` follows it, after at least one character, in the same part.
            '[' if chars[at + 1..]
                .iter()
                .take_while(|&&c| c != '/')
                .skip(1)
                .any(|&c| c == ']') =>
            {
                out.push_str("[[]")
            }
            c => out.push(c),
        }
    }
    out
}

/// `Pattern.getLiteral`: the part as a literal name, or empty when it holds a wildcard.
fn literal(segment: &str) -> String {
    let chars: Vec<char> = segment.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c == '\\' && at + 1 < chars.len() {
            out.push(chars[at + 1]);
            at += 2;
            continue;
        }
        if c == '*' || c == '?' {
            return String::new();
        }
        if c == '[' && at + 1 < chars.len() {
            let mut set = String::new();
            let mut closed = None;
            let mut inner = at + 1;
            while inner < chars.len() {
                let c2 = chars[inner];
                if c2 == '\\' && inner + 1 < chars.len() {
                    set.push(chars[inner + 1]);
                    inner += 2;
                    continue;
                }
                if c2 == ']' {
                    closed = Some(inner);
                    break;
                }
                set.push(c2);
                inner += 1;
            }
            if let Some(closed) = closed {
                if set.encode_utf16().count() > 1 {
                    return String::new();
                }
                if !set.is_empty() {
                    out.push_str(&set);
                    at = closed + 1;
                    continue;
                }
            }
        }
        out.push(c);
        at += 1;
    }
    out
}

/// Where relative patterns start.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Roots<'a> {
    /// The working directory.
    pub cwd: &'a str,
    /// The home directory; empty when unknown.
    pub home: &'a str,
}

/// One pattern line.
#[derive(Clone, Debug)]
pub(crate) struct Pattern {
    /// Starts with an odd number of `!`: matches are taken out.
    pub negate: bool,
    /// The absolute pattern's parts, `/` first.
    pub segments: Vec<String>,
    /// Ends in `/`: matches only directories.
    pub trailing_separator: bool,
    /// The literal directories before the first wildcard part, where the walk starts.
    pub search_path: String,
    /// The first literal part, `/`.
    root: String,
    /// Added for a directory's descendants rather than written by the user.
    implicit: bool,
    minimatch: Minimatch,
}

impl Pattern {
    /// The pattern on one line.
    pub(crate) fn new(line: &str, roots: Roots<'_>) -> Result<Self, Error> {
        Self::build(line, false, roots)
    }

    /// The pattern with `/**` added, made for directories that match to take their descendants.
    fn descendants(&self, roots: Roots<'_>) -> Result<Self, Error> {
        let mut segments = self.segments.clone();
        segments.push("**".to_owned());
        let text = js::trim(&segments_to_string(&segments)).to_owned();
        Self::build(
            &if self.negate {
                format!("!{text}")
            } else {
                text
            },
            true,
            roots,
        )
    }

    fn build(text: &str, implicit: bool, roots: Roots<'_>) -> Result<Self, Error> {
        let mut pattern = js::trim(text).to_owned();
        let mut negate = false;
        while let Some(rest) = pattern.strip_prefix('!') {
            negate = !negate;
            pattern = js::trim(rest).to_owned();
        }
        let pattern = fixup(&pattern, roots)?;
        let segments = path_segments(&pattern);
        let trailing_separator = normalize_separators(&pattern).ends_with('/');
        let pattern = safe_trim_trailing_separator(&pattern);
        let search: Vec<String> = segments
            .iter()
            .map(|segment| literal(segment))
            .take_while(|literal| !literal.is_empty())
            .collect();
        Ok(Self {
            negate,
            root: search.first().cloned().unwrap_or_default(),
            search_path: segments_to_string(&search),
            segments,
            trailing_separator,
            implicit,
            minimatch: Minimatch::new(&pattern)?,
        })
    }

    fn matches(&self, item: &str) -> u8 {
        let item = if self.segments.last().is_some_and(|last| last == "**") {
            let mut item = normalize_separators(item);
            if !item.ends_with('/') && !self.implicit {
                item.push('/');
            }
            item
        } else {
            safe_trim_trailing_separator(item)
        };
        match (self.minimatch.matches(&item), self.trailing_separator) {
            (false, _) => 0,
            (true, true) => DIRECTORY,
            (true, false) => ALL,
        }
    }

    fn partial_match(&self, item: &str) -> bool {
        let item = safe_trim_trailing_separator(item);
        if dirname(&item) == item {
            return item.contains(&self.root);
        }
        self.minimatch.match_one(&slash_split(&item), true)
    }
}

/// `Pattern.fixupPattern`: checked and made absolute.
fn fixup(pattern: &str, roots: Roots<'_>) -> Result<String, Error> {
    if pattern.is_empty() {
        return Err(Error::EmptyPattern);
    }
    let literals = path_segments(pattern)
        .iter()
        .map(|segment| literal(segment))
        .collect::<Vec<_>>();
    if literals
        .iter()
        .enumerate()
        .any(|(at, literal)| (literal == "." && at != 0) || literal == "..")
    {
        return Err(Error::RelativePattern(pattern.to_owned()));
    }
    let pattern = normalize_separators(pattern);
    let fixed = if pattern == "." || pattern.starts_with("./") {
        glob_escape(roots.cwd) + &pattern[1..]
    } else if pattern == "~" || pattern.starts_with("~/") {
        if roots.home.is_empty() {
            return Err(Error::NoHome);
        }
        if !roots.home.starts_with('/') {
            return Err(Error::HomeNotRooted(roots.home.to_owned()));
        }
        glob_escape(roots.home) + &pattern[1..]
    } else if pattern.starts_with('/') {
        pattern
    } else {
        let root = glob_escape(roots.cwd);
        if root.ends_with('/') {
            root + &pattern
        } else {
            format!("{root}/{pattern}")
        }
    };
    Ok(normalize_separators(&fixed))
}

/// The paths to walk: each non-excluding pattern's search path, less those under another.
pub(crate) fn search_paths(patterns: &[Pattern]) -> Vec<String> {
    let including: Vec<&Pattern> = patterns.iter().filter(|pattern| !pattern.negate).collect();
    let candidates: HashSet<&str> = including
        .iter()
        .map(|pattern| pattern.search_path.as_str())
        .collect();
    let mut included = HashSet::new();
    let mut out = Vec::new();
    for pattern in including {
        let key = pattern.search_path.as_str();
        if included.contains(key) {
            continue;
        }
        let mut at = key.to_owned();
        let mut parent = dirname(&at);
        let mut ancestor = false;
        while parent != at {
            if candidates.contains(parent.as_str()) {
                ancestor = true;
                break;
            }
            at = parent;
            parent = dirname(&at);
        }
        if !ancestor {
            out.push(key.to_owned());
            included.insert(key);
        }
    }
    out
}

/// The patterns of a multi-line input: blank lines and lines starting with `#` are skipped.
pub(crate) fn patterns(input: &str, roots: Roots<'_>) -> Result<Vec<Pattern>, Error> {
    input
        .split('\n')
        .map(js::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| Pattern::new(line, roots))
        .collect()
}

fn fs_error(op: &'static str, path: &str) -> impl FnOnce(io::Error) -> Error {
    let path = path.to_owned();
    move |source| Error::Fs { op, path, source }
}

/// Files and directories the patterns match, in walk order.
pub(crate) fn walk(
    user: &[Pattern],
    exclude_hidden: bool,
    roots: Roots<'_>,
    log: &mut Vec<Log>,
) -> Result<Vec<String>, Error> {
    let mut patterns = Vec::with_capacity(user.len() * 2);
    for pattern in user {
        patterns.push(pattern.clone());
        if pattern.trailing_separator || pattern.segments.last().is_none_or(|last| last != "**") {
            patterns.push(pattern.descendants(roots)?);
        }
    }
    let mut stack: Vec<(String, usize)> = Vec::new();
    for path in search_paths(&patterns) {
        log.push(Log::Debug(format!("Search path '{path}'")));
        match fs::symlink_metadata(&path) {
            Ok(_) => stack.insert(0, (path, 1)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(fs_error("lstat", &path)(error)),
        }
    }
    let mut chain: Vec<String> = Vec::new();
    let mut found = Vec::new();
    while let Some((path, level)) = stack.pop() {
        let mut kind = 0u8;
        for pattern in &patterns {
            if pattern.negate {
                kind &= !pattern.matches(&path);
            } else {
                kind |= pattern.matches(&path);
            }
        }
        let partial = kind != 0
            || patterns
                .iter()
                .any(|pattern| !pattern.negate && pattern.partial_match(&path));
        if kind == 0 && !partial {
            continue;
        }
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                log.push(Log::Debug(format!("Broken symlink '{path}'")));
                continue;
            }
            Err(error) => return Err(fs_error("stat", &path)(error)),
        };
        if meta.is_dir() {
            let real = fs::canonicalize(&path)
                .map_err(fs_error("realpath", &path))?
                .to_string_lossy()
                .into_owned();
            chain.truncate(level - 1);
            if chain.contains(&real) {
                log.push(Log::Debug(format!(
                    "Symlink cycle detected for path '{path}' and realpath '{real}'"
                )));
                continue;
            }
            chain.push(real);
        }
        if exclude_hidden && js::basename(&path).starts_with('.') {
            continue;
        }
        if !meta.is_dir() {
            if kind & FILE != 0 {
                found.push(path);
            }
            continue;
        }
        if kind & DIRECTORY != 0 {
            found.push(path.clone());
        } else if !partial {
            continue;
        }
        let mut names: Vec<_> = fs::read_dir(&path)
            .and_then(|entries| {
                entries
                    .map(|entry| entry.map(|entry| entry.file_name()))
                    .collect::<io::Result<Vec<_>>>()
            })
            .map_err(fs_error("scandir", &path))?;
        names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        stack.extend(
            names
                .iter()
                .rev()
                .map(|name| (js::join(&path, &name.to_string_lossy()), level + 1)),
        );
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOTS: Roots<'static> = Roots {
        cwd: "/w",
        home: "/h",
    };

    fn pattern(line: &str) -> Pattern {
        Pattern::new(line, ROOTS).unwrap()
    }

    #[test]
    fn patterns_are_made_absolute() {
        assert_eq!(pattern("dist").search_path, "/w/dist");
        assert_eq!(pattern("./a/*.txt").search_path, "/w/a");
        assert_eq!(pattern("~/x/**").search_path, "/h/x");
        assert_eq!(pattern("/abs//p/").search_path, "/abs/p");
        assert_eq!(pattern("a\\*b/c").search_path, "/w/a*b/c");
        assert_eq!(pattern("[a]/[bc]").search_path, "/w/a");
        assert!(pattern("dir/").trailing_separator);
    }

    #[test]
    fn negation_toggles_per_bang() {
        assert!(pattern("!x").negate);
        assert!(!pattern("! ! x").negate);
    }

    #[test]
    fn relative_parts_and_empty_patterns_fail() {
        let error = Pattern::new("a/../b", ROOTS).unwrap_err().to_string();
        assert_eq!(
            error,
            "Invalid pattern 'a/../b'. Relative pathing '.' and '..' is not allowed."
        );
        assert!(Pattern::new("a/./b", ROOTS).is_err());
        assert!(Pattern::new("./a", ROOTS).is_ok());
        assert_eq!(
            Pattern::new("!", ROOTS).unwrap_err().to_string(),
            "pattern cannot be empty"
        );
        let roots = Roots {
            cwd: "/w",
            home: "",
        };
        assert_eq!(
            Pattern::new("~/a", roots).unwrap_err().to_string(),
            "Unable to determine HOME directory"
        );
    }

    #[test]
    fn the_working_directory_is_escaped_in_patterns() {
        assert_eq!(
            glob_escape("/a*b/c?d/[x]/[y/z]"),
            "/a[*]b/c[?]d/[[]x]/[y/z]"
        );
        let roots = Roots {
            cwd: "/w/[v]*",
            home: "/h",
        };
        let pattern = Pattern::new("f", roots).unwrap();
        assert_eq!(pattern.search_path, "/w/[v]*/f");
        assert_eq!(pattern.matches("/w/[v]*/f"), ALL);
        assert_eq!(pattern.matches("/w/v*/f"), 0);
    }

    #[test]
    fn search_paths_drop_descendants_and_excludes() {
        let patterns = [
            pattern("a/*"),
            pattern("a/b/c"),
            pattern("!z"),
            pattern("y"),
            pattern("y"),
        ];
        assert_eq!(search_paths(&patterns), ["/w/a", "/w/y"]);
    }

    #[test]
    fn a_trailing_slash_matches_only_directories() {
        assert_eq!(pattern("d/").matches("/w/d"), DIRECTORY);
        assert_eq!(pattern("d/**").matches("/w/d"), ALL);
        assert_eq!(pattern("d").descendants(ROOTS).unwrap().matches("/w/d"), 0);
        assert_eq!(
            pattern("d").descendants(ROOTS).unwrap().matches("/w/d/x"),
            ALL
        );
    }
}
