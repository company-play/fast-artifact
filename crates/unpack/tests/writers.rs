//! Round trips through the zip writers in use, and the same zips through the stock download's
//! own reader (`unzip-stream` 0.3.4, as `actions/download-artifact` bundles it): the trees,
//! modes included, must match.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use common::{Node, Raw, build, default_file_mode, listing, mixed, scratch, shasum, small, tree, unpack_file};

/// The source tree every writer packs.
fn source() -> PathBuf {
    let root = scratch("source");
    let put = |path: &str, data: &[u8]| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    };
    put("bin/tool", &mixed(3_000, 1));
    fs::set_permissions(root.join("bin/tool"), fs::Permissions::from_mode(0o755)).unwrap();
    put("data.bin", &mixed(400_000, 2));
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    put(
        "random.bin",
        &(0..150_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect::<Vec<_>>(),
    );
    put("empty.txt", b"");
    put("nested/a/b/c.txt", b"deep");
    put("with space/\u{65e5}\u{672c}.txt", "utf-8 \u{65e5}\u{672c}".as_bytes());
    for at in 0..200 {
        put(&format!("small/{at:03}.txt"), format!("small file number {at}\n").repeat(at % 7).as_bytes());
    }
    fs::create_dir_all(root.join("empty-dir/inner-empty")).unwrap();
    root
}

fn source_once() -> &'static Path {
    static SOURCE: OnceLock<PathBuf> = OnceLock::new();
    SOURCE.get_or_init(source)
}

/// Unpacks `zip` into a fresh directory and checks it holds the source tree and the digest.
fn round_trip(zip: &Path, name: &str) -> PathBuf {
    round_trip_as(zip, name, listing(source_once()))
}

/// Unpacks `zip` into a fresh directory and checks it holds `want` and the digest.
fn round_trip_as(zip: &Path, name: &str, want: BTreeMap<String, Option<Vec<u8>>>) -> PathBuf {
    let dest = scratch(name);
    let unpacked = unpack_file(zip, &dest, small(64 << 10)).unwrap();
    let got = listing(&dest);
    let differ: Vec<_> = got.keys().chain(want.keys()).filter(|key| got.get(*key) != want.get(*key)).collect();
    assert!(differ.is_empty(), "{name}: the unpacked tree differs from the source at {differ:?}");
    assert_eq!(unpacked.digest.to_string(), shasum(zip), "{name}");
    dest
}

/// Whether any entry has its sizes in a data descriptor.
fn described(zip: &Path) -> bool {
    let bytes = fs::read(zip).unwrap();
    let end = zipfmt::read::end_record(&bytes, bytes.len() as u64).unwrap();
    let directory = &bytes[end.offset as usize..(end.offset + end.size) as usize];
    zipfmt::read::central_directory(directory, end.entries).unwrap().iter().any(|entry| entry.flags & 8 != 0)
}

fn write_zip(bytes: &[u8], name: &str) -> PathBuf {
    let path = scratch(name).join("archive.zip");
    fs::write(&path, bytes).unwrap();
    path
}

fn run(command: &mut Command) -> Vec<u8> {
    let out = command.stderr(Stdio::inherit()).output().unwrap_or_else(|error| panic!("{command:?} did not start: {error}"));
    assert!(out.status.success(), "{command:?} failed");
    out.stdout
}

/// The source as this repository's `pack` writes it: files and empty directories in name
/// order, chunks of 64 KiB so files are chunk-joined streams.
fn pack_zip() -> PathBuf {
    fn walk(dir: &Path, prefix: &str, entries: &mut Vec<pack::Entry>) {
        let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        let meta = fs::metadata(dir).unwrap();
        if names.is_empty() && !prefix.is_empty() {
            let meta = zipfmt::Meta { name: prefix.to_owned(), mode: meta.mode(), mtime: meta.mtime() };
            entries.push(pack::Entry { meta, source: None, size: 0 });
        }
        for name in names {
            let path = dir.join(&name);
            let name = format!("{prefix}{}", name.to_string_lossy());
            let meta = fs::metadata(&path).unwrap();
            if meta.is_dir() {
                walk(&path, &format!("{name}/"), entries);
            } else {
                let size = meta.len();
                entries.push(pack::Entry { meta: zipfmt::Meta { name, mode: meta.mode(), mtime: meta.mtime() }, source: Some(path), size });
            }
        }
    }
    let mut entries = Vec::new();
    walk(source_once(), "", &mut entries);
    let options = pack::Options { level: 6, threads: 2, chunk: 64 << 10 };
    let (packed, zip) = pack::pack(&entries, options, Vec::new()).unwrap();
    assert!(packed.stored > 0, "the random file is stored, so stored blocks are read too");
    write_zip(&zip, "pack")
}

/// Info-ZIP's `zip`: to a file it writes sizes up front; to a pipe, data descriptors.
fn info_zip(flags: &[&str], piped: bool, name: &str) -> PathBuf {
    let zip = scratch(name).join("archive.zip");
    let mut command = Command::new("zip");
    command.current_dir(source_once()).args(["-r", "-q"]).args(flags);
    if piped {
        let mut child = command.arg("-").arg(".").stdout(Stdio::piped()).spawn().unwrap();
        let mut bytes = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut bytes).unwrap();
        assert!(child.wait().unwrap().success(), "zip to a pipe failed");
        fs::write(&zip, bytes).unwrap();
    } else {
        run(command.arg(&zip).arg("."));
    }
    zip
}

/// Python's `zipfile`: to a file it seeks back to write sizes; to a pipe it writes data descriptors.
fn python_zip(method: &str, piped: bool, name: &str) -> PathBuf {
    const SCRIPT: &str = r#"
import os, sys, zipfile
root, method, out = sys.argv[1], getattr(zipfile, sys.argv[2]), sys.argv[3]
sink = sys.stdout.buffer if out == "-" else open(out, "wb")
with zipfile.ZipFile(sink, "w", compression=method) as zf:
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames.sort()
        for name in sorted(dirnames + filenames):
            path = os.path.join(dirpath, name)
            zf.write(path, os.path.relpath(path, root))
"#;
    let zip = scratch(name).join("archive.zip");
    let target = if piped { "-".to_owned() } else { zip.to_string_lossy().into_owned() };
    let out = run(Command::new("python3").args(["-I", "-c", SCRIPT]).arg(source_once()).arg(method).arg(&target));
    if piped {
        fs::write(&zip, out).unwrap();
    }
    zip
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `node_modules` with `archiver` 7 and `unzip-stream` 0.3.4, or `None` without Node.
fn node_modules() -> Option<&'static Path> {
    static MODULES: OnceLock<Option<PathBuf>> = OnceLock::new();
    MODULES
        .get_or_init(|| {
            if Command::new("node").arg("--version").output().is_err() {
                eprintln!("SKIPPED: `node` is not installed, so the stock action's writer and reader are not run");
                return None;
            }
            let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stock-npm");
            if !dir.join("node_modules/unzip-stream/package.json").exists() || !dir.join("node_modules/archiver").exists() {
                fs::create_dir_all(&dir).unwrap();
                run(Command::new("npm").current_dir(&dir).args([
                    "install",
                    "--silent",
                    "--no-audit",
                    "--no-fund",
                    "archiver@7",
                    "unzip-stream@0.3.4",
                ]));
            }
            Some(dir.join("node_modules"))
        })
        .as_deref()
}

/// The stock upload action's zip, by `bench/stock-zip.js`.
fn stock_zip(modules: &Path, name: &str) -> PathBuf {
    let zip = scratch(name).join("archive.zip");
    run(Command::new("node").env("NODE_PATH", modules).arg(repo().join("bench/stock-zip.js")).arg(source_once()).arg(&zip).arg("6"));
    zip
}

/// The stock download's unpacking of `zip`, by `bench/stock-unzip.js`.
fn stock_unzip(modules: &Path, zip: &Path, name: &str) -> PathBuf {
    let dest = scratch(name);
    run(Command::new("node").env("NODE_PATH", modules).arg(repo().join("bench/stock-unzip.js")).arg(zip).arg(&dest));
    dest
}

/// Unpacks `zip` both ways and checks the trees match, modes included.
fn same_as_stock(modules: &Path, zip: &Path, name: &str) -> BTreeMap<String, Node> {
    let stock = tree(&stock_unzip(modules, zip, &format!("{name}-stock")));
    let dest = scratch(&format!("{name}-ours"));
    unpack_file(zip, &dest, small(16 << 10)).unwrap();
    let ours = tree(&dest);
    assert!(ours == stock, "{name}: ours and stock differ\nours:  {ours:?}\nstock: {stock:?}");
    ours
}

#[test]
fn zips_from_this_repositorys_pack() {
    let zip = pack_zip();
    round_trip(&zip, "pack-out");
    if let Some(modules) = node_modules() {
        same_as_stock(modules, &zip, "pack");
    }
}

#[test]
fn zips_from_info_zip() {
    // Info-ZIP 3.0 stores UTF-8 names without flag 11 or a Unicode path field, so the stock
    // download reads them as CP437, and so does this.
    let mut want = listing(source_once());
    let utf8 = want.remove("with space/\u{65e5}\u{672c}.txt").unwrap();
    want.insert("with space/\u{b5}\u{f9}\u{d1}\u{b5}\u{a3}\u{bc}.txt".to_owned(), utf8);
    for (flags, piped, name) in [(&[][..], false, "info-zip"), (&["-0"][..], false, "info-zip-stored"), (&[][..], true, "info-zip-piped")] {
        let zip = info_zip(flags, piped, name);
        assert_eq!(described(&zip), piped, "{name}: data descriptors only when piped");
        round_trip_as(&zip, &format!("{name}-out"), want.clone());
        if let Some(modules) = node_modules() {
            same_as_stock(modules, &zip, name);
        }
    }
}

#[test]
fn zips_from_python() {
    for (method, piped, name) in
        [("ZIP_STORED", false, "python-stored"), ("ZIP_DEFLATED", false, "python-deflated"), ("ZIP_DEFLATED", true, "python-piped")]
    {
        let zip = python_zip(method, piped, name);
        assert_eq!(described(&zip), piped, "{name}: data descriptors only when piped");
        round_trip(&zip, &format!("{name}-out"));
        if let Some(modules) = node_modules() {
            same_as_stock(modules, &zip, name);
        }
    }
}

#[test]
fn zips_from_the_stock_upload_action() {
    let Some(modules) = node_modules() else { return };
    let zip = stock_zip(modules, "stock");
    assert!(described(&zip), "archiver streams files with data descriptors");
    let ours = round_trip(&zip, "stock-out");
    let stock = same_as_stock(modules, &zip, "stock");
    // The stock download drops modes: the executable comes out with the default file mode.
    assert_eq!(stock.get("bin/tool"), Some(&Node::File { mode: default_file_mode(&ours), data: mixed(3_000, 1) }));
}

#[test]
fn odd_names_modes_and_layouts_match_the_stock_download() {
    let Some(modules) = node_modules() else { return };
    let mut cp437 = Raw::file("x", b"dos name");
    cp437.name = b"caf\x82 men\xa4.txt".to_vec();
    cp437.utf8 = false;
    let link = Raw { mode: Some(0o120_777), ..Raw::file("a/up-one", b"../b").stored() };
    let exec = Raw { mode: Some(0o100_755), ..Raw::file("exec", b"#!/bin/sh\n") };
    let setuid = Raw { mode: Some(0o104_777), ..Raw::file("setuid", b"x") };
    let dos = Raw { mode: None, ..Raw::file("dos-entry", b"made on DOS") };
    let entries = [
        Raw::file("\u{65e5}\u{672c}/\u{1f600} emoji.txt", b"utf8"),
        Raw::file("with space/a file.txt", b"space"),
        cp437,
        Raw::file("./dot//slashes/./x", b"joined"),
        Raw::file("dots/.../three", b"three dots are one"),
        Raw::file("back\\slash", b"literal backslash"),
        Raw::dir("backslash-dir\\"),
        Raw::dir("lonely/"),
        Raw::dir("deep/er/est/"),
        Raw::file("empty", b""),
        Raw { descriptor: true, ..Raw::file("described", &mixed(70_000, 5)) },
        Raw { descriptor: true, ..Raw::file("described-stored", &mixed(30_000, 6)).stored() },
        Raw { zip64: true, ..Raw::file("zip64-entry", &mixed(40_000, 7)) },
        Raw::file("b", b"b"),
        link,
        exec,
        setuid,
        dos,
    ];
    let zip = write_zip(&build(&entries, b"comment", false), "odd");
    let ours = same_as_stock(modules, &zip, "odd");
    assert!(matches!(ours.get("a/up-one"), Some(Node::File { data, .. }) if data == b"../b"));
    assert!(matches!(ours.get("backslash-dir\\"), Some(Node::Dir { .. })));
    // Neither sets times from the zip: the entries' DOS times are 1980, the files' times are now.
    let dest = scratch("odd-times");
    unpack_file(&zip, &dest, small(16 << 10)).unwrap();
    let age = SystemTime::now().duration_since(fs::metadata(dest.join("exec")).unwrap().modified().unwrap()).unwrap_or_default();
    assert!(age < Duration::from_secs(600), "the file's time is the time it was written");
}
