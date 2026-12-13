//! The names files get in the zip, and the checks on names and paths, as the stock upload's
//! `getUploadZipSpecification` and its zip writer make them.
//!
//! A file's name is its path with the root directory cut from the front, then cleaned as the
//! zip writer cleans it: runs of `/` and `\` become one `/`, and leading `/` and `../` go.
//! A path holding `"`, `:`, `<`, `>`, `|`, `*`, `?`, CR or LF fails the upload.

use std::fs;
use std::io;
use std::path::PathBuf;

use crate::Error;
use crate::js;
use crate::search::SearchResult;

/// Characters a file's path in the artifact may not hold, as the stock error describes them.
const PATH_CHARACTERS: [(char, &str); 9] = [
    ('"', " Double quote \""),
    (':', " Colon :"),
    ('<', " Less than <"),
    ('>', " Greater than >"),
    ('|', " Vertical bar |"),
    ('*', " Asterisk *"),
    ('?', " Question mark ?"),
    ('\r', " Carriage return \\r"),
    ('\n', " Line feed \\n"),
];

/// Characters an artifact name may not hold besides those of a path.
const NAME_CHARACTERS: [(char, &str); 2] = [('\\', " Backslash \\"), ('/', " Forward slash /")];

/// One entry of the zip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntry {
    /// The name in the zip, `/` between parts.
    pub zip_name: String,
    /// The file to read, its links resolved; `None` for a directory handed in, which the stock
    /// zip writes as an empty file of that name. A search never hands in a directory.
    pub source: Option<PathBuf>,
}

fn described(list: &[(char, &'static str)]) -> String {
    list.iter()
        .map(|(_, what)| *what)
        .collect::<Vec<_>>()
        .join(",")
}

/// The first refused character in `text`, taken in the stock list's order.
fn refused(text: &str, list: &[(char, &'static str)]) -> Option<&'static str> {
    list.iter()
        .find(|(c, _)| text.contains(*c))
        .map(|(_, what)| *what)
}

/// `validateArtifactName`.
pub fn validate_artifact_name(name: &str) -> Result<(), Error> {
    if name.is_empty() {
        return Err(Error::EmptyArtifactName);
    }
    let list: Vec<(char, &'static str)> = PATH_CHARACTERS
        .iter()
        .chain(&NAME_CHARACTERS)
        .copied()
        .collect();
    match refused(name, &list) {
        Some(what) => Err(Error::ArtifactName {
            name: name.to_owned(),
            what,
            all: described(&list),
        }),
        None => Ok(()),
    }
}

/// `validateFilePath`, on a path as cut from the root directory.
pub fn validate_file_path(path: &str) -> Result<(), Error> {
    if path.is_empty() {
        return Err(Error::EmptyFilePath);
    }
    match refused(path, &PATH_CHARACTERS) {
        Some(what) => Err(Error::FilePath {
            path: path.to_owned(),
            what,
            all: described(&PATH_CHARACTERS),
        }),
        None => Ok(()),
    }
}

/// `validateRootDirectory`: it exists and is a directory, links followed.
pub fn validate_root_directory(root: &str) -> Result<(), Error> {
    match fs::metadata(root) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(Error::RootNotDirectory(root.to_owned())),
        Err(_) => Err(Error::RootMissing(root.to_owned())),
    }
}

/// archiver's `sanitizePath`: `/` and `\` runs made one `/`, a leading `word:` and leading
/// `/` and `../` removed.
pub fn sanitize(name: &str) -> String {
    if name == "\\" || name == "/" {
        return "/".to_owned();
    }
    if name.chars().count() <= 1 {
        return name.to_owned();
    }
    let mut joined = String::with_capacity(name.len());
    let mut in_run = false;
    for c in name.chars() {
        if c == '/' || c == '\\' {
            if !in_run {
                joined.push('/');
            }
            in_run = true;
        } else {
            joined.push(c);
            in_run = false;
        }
    }
    let word = joined
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    let mut out = if word > 0 && joined.as_bytes().get(word) == Some(&b':') {
        &joined[word + 1..]
    } else {
        &joined[..]
    };
    loop {
        if let Some(rest) = out.strip_prefix("../") {
            out = rest;
        } else if let Some(rest) = out.strip_prefix('/') {
            out = rest;
        } else {
            break;
        }
    }
    out.to_owned()
}

/// The zip entries for what a search found.
pub fn zip_entries(result: &SearchResult) -> Result<Vec<ZipEntry>, Error> {
    entries(&result.files_to_upload, &result.root_directory)
}

/// `getUploadZipSpecification` for `files` under `root`, with the names the zip writer gives them.
pub fn entries(files: &[String], root: &str) -> Result<Vec<ZipEntry>, Error> {
    let root = absolute(&js::normalize(root))?;
    let mut out = Vec::with_capacity(files.len());
    for file in files {
        let meta = match fs::symlink_metadata(file) {
            Ok(meta) => meta,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(Error::FileMissing(file.clone()));
            }
            Err(source) => {
                return Err(Error::Fs {
                    op: "lstat",
                    path: file.clone(),
                    source,
                });
            }
        };
        if meta.is_dir() {
            let directory = file.replacen(&root, "", 1);
            validate_file_path(&directory)?;
            out.push(ZipEntry {
                zip_name: sanitize(&directory),
                source: None,
            });
            continue;
        }
        let path = absolute(&js::normalize(file))?;
        if !path.starts_with(&root) {
            return Err(Error::NotUnderRoot { root, file: path });
        }
        let upload_path = &path[root.len()..];
        validate_file_path(upload_path)?;
        let source = if meta.file_type().is_symlink() {
            fs::canonicalize(&path).map_err(|source| Error::Fs {
                op: "realpath",
                path: path.clone(),
                source,
            })?
        } else {
            PathBuf::from(&path)
        };
        out.push(ZipEntry {
            zip_name: sanitize(upload_path),
            source: Some(source),
        });
    }
    Ok(out)
}

/// `path.resolve`, from the process's working directory.
fn absolute(path: &str) -> Result<String, Error> {
    if path.starts_with('/') {
        return Ok(js::resolve("/", path));
    }
    let cwd = std::env::current_dir().map_err(|source| Error::Fs {
        op: "uv_cwd",
        path: String::new(),
        source,
    })?;
    Ok(js::resolve(&cwd.to_string_lossy(), path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_leading_slashes_and_join_backslashes() {
        assert_eq!(sanitize("/dir/file3.txt"), "dir/file3.txt");
        assert_eq!(sanitize("//a\\\\b"), "a/b");
        assert_eq!(sanitize("/../../x"), "x");
        assert_eq!(sanitize("/x\\"), "x/");
        assert_eq!(sanitize("C_1:/x"), "x");
        assert_eq!(sanitize("a"), "a");
    }

    #[test]
    fn artifact_names_refuse_path_characters_and_slashes() {
        assert!(validate_artifact_name("my-artifact (linux) 1.0").is_ok());
        assert_eq!(
            validate_artifact_name("").unwrap_err().to_string(),
            "Provided artifact name input during validation is empty"
        );
        let error = validate_artifact_name("a/b:c").unwrap_err().to_string();
        assert!(error.starts_with("The artifact name is not valid: a/b:c. Contains the following character:  Colon :\n          \nInvalid characters include:  Double quote \", Colon :, Less than <, Greater than >, Vertical bar |, Asterisk *, Question mark ?, Carriage return \\r, Line feed \\n, Backslash \\, Forward slash /\n"));
        assert!(validate_artifact_name("a\\b").is_err());
    }

    #[test]
    fn file_paths_may_hold_slashes_but_not_colons() {
        assert!(validate_file_path("/a/b\\c").is_ok());
        let error = validate_file_path("/a/b?.txt").unwrap_err().to_string();
        assert!(error.starts_with("The path for one of the files in artifact is not valid: /a/b?.txt. Contains the following character:  Question mark ?\n"));
        assert!(error.ends_with("different file systems.\n          "));
    }

    #[test]
    fn a_directory_handed_in_becomes_a_name_without_a_slash() {
        let dir = std::env::temp_dir().join(format!("inputs-zip-{}", std::process::id()));
        fs::create_dir_all(dir.join("empty")).unwrap();
        fs::write(dir.join("f.txt"), "x").unwrap();
        let root = fs::canonicalize(&dir)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let files = [format!("{root}/empty"), format!("{root}/f.txt")];
        let entries = entries(&files, &root).unwrap();
        assert_eq!(
            entries[0],
            ZipEntry {
                zip_name: "empty".to_owned(),
                source: None
            }
        );
        assert_eq!(entries[1].zip_name, "f.txt");
        assert!(matches!(
            super::entries(&[format!("{root}/gone")], &root),
            Err(Error::FileMissing(_))
        ));
        assert!(matches!(
            super::entries(&["/elsewhere/x".to_owned()], &root),
            Err(Error::NotUnderRoot { .. } | Error::FileMissing(_))
        ));
        assert!(matches!(
            validate_root_directory(&files[1]),
            Err(Error::RootNotDirectory(_))
        ));
        fs::remove_dir_all(&dir).unwrap();
    }
}
