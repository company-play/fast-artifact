//! Fetching a pinned action from a local tarball host: unpacked once, its commit checked, its
//! entry file found; failures said as what they are.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use flate2::Compression;
use flate2::write::GzEncoder;
use stock::{Error, Pinned, fetch};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const PINNED: Pinned = Pinned { repo: "upload-artifact", tag: "v9.9.9", commit: COMMIT };

/// A tag tarball as GitHub makes it: a pax global header naming `commit`, then the files under
/// one top directory.
fn tarball(commit: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let record = format!("comment={commit}\n");
    let record = format!("{} {record}", record.len() + 3);
    let mut header = tar::Header::new_ustar();
    header.set_entry_type(tar::EntryType::XGlobalHeader);
    header.set_path("pax_global_header").unwrap();
    header.set_size(record.len() as u64);
    header.set_cksum();
    builder.append(&header, record.as_bytes()).unwrap();
    let mut top = tar::Header::new_ustar();
    top.set_entry_type(tar::EntryType::Directory);
    top.set_path("upload-artifact-9.9.9/").unwrap();
    top.set_mode(0o755);
    top.set_size(0);
    top.set_cksum();
    builder.append(&top, &[][..]).unwrap();
    for (path, text) in files {
        let mut header = tar::Header::new_ustar();
        header.set_path(format!("upload-artifact-9.9.9/{path}")).unwrap();
        header.set_mode(0o644);
        header.set_size(text.len() as u64);
        header.set_cksum();
        builder.append(&header, text.as_bytes()).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// A host answering every GET of `path` with `body`, anything else with 404; counts requests.
fn host(path: String, body: Vec<u8>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&count);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            while reader.read_line(&mut String::new()).unwrap() > 2 {}
            counted.fetch_add(1, Ordering::SeqCst);
            let asked = line.split_whitespace().nth(1).unwrap_or_default();
            let (status, body) = if asked == path { ("200 OK", &body[..]) } else { ("404 Not Found", &b"no"[..]) };
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
        }
    });
    (base, count)
}

fn store(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("stock-fetch-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

const ACTION: &str = "inputs:\n  name:\n    default: artifact\nruns:\n  using: node24\n  main: dist/upload/index.js\n";

#[test]
fn a_pinned_tag_is_unpacked_once_and_its_entry_file_found() {
    let body = tarball(COMMIT, &[("action.yml", ACTION), ("dist/upload/index.js", "bundle"), ("README.md", "readme")]);
    let (base, count) = host("/actions/upload-artifact/tar.gz/refs/tags/v9.9.9".to_owned(), body);
    let store = store("once");
    let action = fetch(&PINNED, &base, &store).unwrap();
    let dir = store.join("upload-artifact-v9.9.9");
    assert_eq!(action.dir, dir);
    assert_eq!(action.entry, dir.join("dist/upload/index.js"));
    assert_eq!(fs::read_to_string(&action.entry).unwrap(), "bundle");
    assert_eq!(action.inputs[0].default.as_deref(), Some("artifact"));
    assert_eq!(fetch(&PINNED, &base, &store).unwrap(), action);
    assert_eq!(count.load(Ordering::SeqCst), 1, "the second fetch finds the action already there");
    let names: Vec<_> = fs::read_dir(&store).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, ["upload-artifact-v9.9.9"], "no staging directory is left");
}

#[test]
fn a_tarball_of_another_commit_is_refused_and_leaves_nothing() {
    let body = tarball("ffffffffffffffffffffffffffffffffffffffff", &[("action.yml", ACTION), ("dist/upload/index.js", "x")]);
    let (base, _) = host("/actions/upload-artifact/tar.gz/refs/tags/v9.9.9".to_owned(), body);
    let store = store("commit");
    let error = fetch(&PINNED, &base, &store).unwrap_err();
    assert!(matches!(&error, Error::Commit { got, .. } if got == "ffffffffffffffffffffffffffffffffffffffff"), "{error:?}");
    assert!(!error.offline());
    assert_eq!(fs::read_dir(&store).unwrap().count(), 0);
}

#[test]
fn a_tarball_without_its_entry_file_is_refused() {
    let body = tarball(COMMIT, &[("action.yml", ACTION)]);
    let (base, _) = host("/actions/upload-artifact/tar.gz/refs/tags/v9.9.9".to_owned(), body);
    let error = fetch(&PINNED, &base, &store("entry")).unwrap_err();
    assert!(error.to_string().contains("dist/upload/index.js is not a file"), "{error}");
}

#[test]
fn a_missing_tag_fails_and_an_unreachable_host_is_offline() {
    let (base, _) = host("/elsewhere".to_owned(), Vec::new());
    let error = fetch(&PINNED, &base, &store("missing")).unwrap_err();
    assert!(matches!(error, Error::Fetch { .. }) && !error.offline(), "{error:?}");
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let error = fetch(&PINNED, &format!("http://{closed}"), &store("offline")).unwrap_err();
    assert!(error.offline(), "{error:?}");
}
