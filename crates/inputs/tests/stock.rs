//! The search, the zip names and the download `pattern` against the stock actions themselves.
//! Every `path` case is uploaded by every pinned `actions/upload-artifact` release and every
//! `pattern` case downloaded by every pinned `actions/download-artifact` release, each run by
//! Node against a fake, and what they did is compared with what this crate says that release
//! does: the files found, the root directory, the lines about them, the zip's entries (name,
//! size and CRC-32, which tells the file read) or the failure; and which artifacts land in which
//! directory. Fails without `node` or without GitHub to fetch the bundles from.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use fake_github::Fake;
use inputs::download::{Artifact, DownloadInputs, Query, select};
use inputs::{Log, SearchOptions, search, zip_entries};
use releases::Behaviour;
use serde_json::{Value, json};
use stock::{Job, Ran};

/// Steps run at once.
const PARALLEL: usize = 3;

/// Builds the tree every case searches: a workspace with files, hidden files, an empty
/// directory, links to a directory and a file, a broken link, a link cycle, names the zip
/// refuses or rewrites, and a home directory.
fn fixture(root: &Path) -> (PathBuf, PathBuf) {
    let ws = root.join("ws");
    let home = root.join("home");
    let files = [
        "a.txt",
        "Upper.txt",
        "lower.txt",
        ".hidden.txt",
        ".hdir/x.txt",
        "dir/one.txt",
        "dir/two.log",
        "dir/sub/three.txt",
        "dir/sub/.dot/four.txt",
        "other/five.txt",
        "other/deep/six.txt",
        "weird name [x].txt",
        "bad/q?mark.txt",
        "bs/back\\slash.txt",
        "cyc/c.txt",
    ];
    for file in files {
        let path = ws.join(file);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a fixture directory");
        fs::write(&path, file).expect("a fixture file");
    }
    fs::create_dir_all(ws.join("dir/empty")).expect("an empty directory");
    symlink("dir/sub", ws.join("link-dir")).expect("a directory link");
    symlink("a.txt", ws.join("link-file")).expect("a file link");
    symlink("missing", ws.join("broken")).expect("a broken link");
    symlink("..", ws.join("cyc/loop")).expect("a link cycle");
    for file in ["h.txt", "hd/g.txt"] {
        let path = home.join(file);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a home directory");
        fs::write(&path, file).expect("a home file");
    }
    (ws, home)
}

fn search_cases(ws: &str) -> Vec<(String, bool)> {
    let plain = [
        "a.txt",
        "dir",
        "dir/",
        "dir/**",
        "dir/*.txt",
        "dir/**/*.txt",
        "**/*.txt",
        "dir\nother",
        "dir/sub\nother/deep",
        "dir/**\n!dir/sub/**",
        "dir\n!**/*.log",
        "  # a comment\n\n   dir/one.txt  \n",
        "nothing/*",
        "nothing",
        "link-dir",
        "link-file",
        "broken",
        "~/h.txt",
        "~/hd\n~/h.txt",
        "~",
        "./dir/sub/three.txt",
        "dir/../other",
        "!",
        "!dir",
        "bad",
        "bs",
        "dir/[eo]*",
        "d?r/one.txt",
        "weird name [x].txt",
        "weird name \\[x\\].txt",
        "cyc",
        "Upper.txt\nlower.txt",
        "dir/one.txt\ndir/one.txt",
        "other/*/",
        "dir/sub/three.txt\n!dir/sub/three.txt",
        "*",
        "!!dir/one.txt",
        "dir/**/",
        "dir//sub///three.txt",
        "**/*.txt\n!bad/**",
        "other\n!other/deep",
        "dir/**/*.{txt,log}",
        "./dir/",
        "dir/sub/three.txt\nother/five.txt\n~/h.txt",
        "dir/sub/",
        "**",
        "other/**/six.txt",
        "link-dir/three.txt",
        "~/hd/*",
        "dir/*/",
        "link-file\na.txt",
        "dir/sub/three.txt\n!**/sub",
    ];
    let mut cases: Vec<(String, bool)> = plain.iter().map(|path| ((*path).to_owned(), false)).collect();
    cases.push((format!("{ws}/other"), false));
    cases.push((format!("{ws}/dir/one.txt\nother/five.txt"), false));
    cases.push((format!("{ws}/dir/sub\n{ws}/dir/sub/three.txt"), false));
    for hidden in [".hdir", ".hidden.txt", "dir/sub", "*", "**/four.txt", "*\n!bad"] {
        cases.push((hidden.to_owned(), false));
        cases.push((hidden.to_owned(), true));
    }
    cases
}

const NAMES: [&str; 20] = [
    "build-linux",
    "build-mac",
    "test-linux",
    ".hidden",
    "a*b",
    "a*bx",
    "a.bx",
    "v1",
    "v10",
    "logs (1)",
    "x",
    "-",
    "]",
    "foo",
    "a{b}c",
    "abd",
    "ab",
    "a",
    ".x",
    "[:x:]",
];

const PATTERNS: [&str; 36] = [
    "build-*",
    "*-linux",
    "*",
    "**",
    "!build-*",
    "!!build-*",
    "#x",
    "!",
    "{build,test}-linux",
    "v{1..3}",
    "v{01..10}",
    "v[0-9]",
    "v[!0-9]*",
    "a\\*b",
    "a\\*b{x,y}",
    "a{,b}",
    "[a-]",
    "[z-a]",
    "[]]",
    ".*",
    "?",
    "x/../foo",
    "**/x",
    "logs (?)",
    "a{b}c",
    "{a,b}{d,}",
    "build-[lm]*",
    "[^b]*",
    "a/",
    "{x,foo,a*b}",
    "[.]*",
    "[.]x",
    "[x]",
    "a[",
    "[[:x:]]",
    "{.x,y}",
];

/// `run` on every case, `PARALLEL` at a time; the answers in the cases' order.
fn each<T: Sync, R: Send>(cases: &[T], run: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(BTreeMap::new());
    thread::scope(|scope| {
        for _ in 0..PARALLEL {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(at) else { return };
                    let answer = run(at, case);
                    done.lock().unwrap().insert(at, answer);
                }
            });
        }
    });
    done.into_inner().unwrap().into_values().collect()
}

/// A zip's entries as `[name, size, CRC-32]`, in name order: the stock zip's order is the order
/// its file reads happen to finish in, which differs from run to run.
fn entries_of(zip: &[u8]) -> Value {
    let end = zipfmt::read::end_record(zip, zip.len() as u64).expect("a zip's end record");
    let directory = &zip[end.offset as usize..(end.offset + end.size) as usize];
    let entries = zipfmt::read::central_directory(directory, end.entries).expect("a zip's central directory");
    let mut entries: Vec<(String, u64, u32)> =
        entries.iter().map(|entry| (String::from_utf8_lossy(&entry.name).into_owned(), entry.size, entry.crc)).collect();
    entries.sort();
    json!(entries)
}

/// Whether a line is one of the search's own info lines.
fn search_line(line: &str) -> bool {
    ["Uploads are case insensitive", "Multiple search paths detected", "The least common ancestor is"]
        .iter()
        .any(|start| line.starts_with(start))
}

/// What this crate says the stock upload does with `input`.
fn ours_search(input: &str, hidden: bool, ws: &str, home: &str) -> Value {
    let options = SearchOptions { include_hidden_files: hidden, cwd: ws.to_owned(), home: home.to_owned() };
    let result = match search(input, &options) {
        Ok(result) => result,
        Err(error) => return json!({ "error": error.to_string() }),
    };
    let info: Vec<&String> = result
        .log
        .iter()
        .filter_map(|line| if let Log::Info(text) = line { Some(text) } else { None })
        .filter(|t| search_line(t))
        .collect();
    let (root, zip) = if result.files_to_upload.is_empty() {
        (Value::Null, Value::Null)
    } else {
        let zip = match inputs::zip::validate_root_directory(&result.root_directory).and_then(|()| zip_entries(&result)) {
            Ok(entries) => {
                let mut entries: Vec<(String, u64, u32)> = entries
                    .iter()
                    .map(|entry| {
                        let data = fs::read(entry.source.as_ref().expect("a search lists files only")).expect("a listed file");
                        (entry.zip_name.clone(), data.len() as u64, pardeflate::crc32(0, &data))
                    })
                    .collect();
                entries.sort();
                json!(entries)
            }
            Err(error) => json!({ "error": error.to_string() }),
        };
        (json!(result.root_directory), zip)
    };
    json!({ "files": result.files_to_upload, "root": root, "info": info, "zip": zip })
}

/// What the stock upload did with one case, uploaded as artifact `name` to `fake`.
fn stock_search(ran: &Ran, fake: &Fake, name: &str) -> Value {
    let debug = ran.commands("debug");
    let files: Vec<&str> =
        debug.iter().filter_map(|line| line.strip_prefix("File:")?.strip_suffix(" was found using the provided searchPath")).collect();
    let root = debug.iter().find_map(|line| line.strip_prefix("Root artifact directory is "));
    let info: Vec<&str> = ran.info().into_iter().filter(|line| search_line(line)).collect();
    let found = ran.info().iter().any(|line| line.starts_with("With the provided path, there will be"));
    let zip = if ran.success {
        fake.inner().blobs.get(name).map_or(Value::Null, |blob| entries_of(&blob.data))
    } else {
        let error = ran.commands("error").into_iter().next().unwrap_or_else(|| panic!("a failed step wrote no error: {ran:?}"));
        if !found {
            // The search itself failed: nothing more to compare.
            return json!({ "error": error });
        }
        json!({ "error": error })
    };
    json!({ "files": files, "root": root, "info": info, "zip": zip })
}

/// A zip holding `who.txt`, which says `name`.
fn who_zip(name: &str, dir: &Path) -> Vec<u8> {
    let file = dir.join(format!("who-{}", fake_github::encode(name)));
    fs::write(&file, name).expect("a who file");
    let meta = zipfmt::Meta { name: "who.txt".to_owned(), mode: 0o100_644, mtime: 1_700_000_000 };
    let entry = pack::Entry { meta, source: Some(file), size: name.len() as u64 };
    pack::pack(&[entry], pack::Options { level: 6, threads: 1, chunk: 1 << 20 }, Vec::new()).expect("a zip").1
}

/// Where each artifact landed under `out`: its name, read from its `who.txt`, to the directory
/// it is in, relative to `out`.
fn landed(out: &Path) -> BTreeMap<String, String> {
    fn walk(out: &Path, dir: &Path, into: &mut BTreeMap<String, String>) {
        let Ok(items) = fs::read_dir(dir) else { return };
        for item in items {
            let path = item.expect("a directory entry").path();
            if path.is_dir() {
                walk(out, &path, into);
            } else if path.file_name().is_some_and(|name| name == "who.txt") {
                let relative = dir.strip_prefix(out).expect("under out").to_string_lossy().into_owned();
                into.insert(fs::read_to_string(&path).expect("a who file"), relative);
            }
        }
    }
    let mut into = BTreeMap::new();
    walk(out, out, &mut into);
    into
}

/// Where this crate says the stock download `behaviour` puts each artifact `pattern` picks.
fn ours_pattern(pattern: &str, out: &Path, behaviour: Behaviour) -> BTreeMap<String, String> {
    let out_text = out.to_string_lossy();
    let env = [("INPUT_PATTERN", pattern), ("INPUT_PATH", &out_text[..])];
    let inputs = DownloadInputs::read(&env[..], "/cwd", behaviour).expect("download inputs");
    let listed: Vec<Artifact> = NAMES
        .iter()
        .enumerate()
        .map(|(id, name)| Artifact { name: (*name).to_owned(), id: id as i64 + 1, size: 0, digest: None })
        .collect();
    let kept = select(&inputs, &Query::All, listed, &mut Vec::new()).expect("a pattern fast-artifact supports");
    kept.into_iter()
        .map(|planned| {
            let relative = Path::new(&planned.path).strip_prefix(out).expect("under out").to_string_lossy().into_owned();
            (planned.artifact.name, relative)
        })
        .collect()
}

fn scratch() -> PathBuf {
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("inputs-stock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).expect("a scratch directory");
    fs::canonicalize(&scratch).expect("the scratch directory's real path")
}

#[test]
fn the_search_and_zip_names_match_every_stock_upload() {
    let stock = stock::ready();
    let scratch = scratch().join("search");
    let (ws, home) = fixture(&scratch.join("tree"));
    let fake = Fake::start();
    let mut job = Job::on(&fake, &scratch.join("job")).expect("a job");
    job.workspace.clone_from(&ws);
    job.home.clone_from(&home);
    job.debug = true;
    let (ws, home) = (ws.to_string_lossy().into_owned(), home.to_string_lossy().into_owned());
    let cases = search_cases(&ws);
    let ours: Vec<Value> = cases.iter().map(|(path, hidden)| ours_search(path, *hidden, &ws, &home)).collect();
    let mut differences = Vec::new();
    for fetched in &stock.uploads {
        let stock_out = each(&cases, |at, (path, hidden)| {
            let name = format!("{}-case-{at}", fetched.release.version);
            let hidden = if *hidden { "true" } else { "false" };
            let inputs = [("name", name.as_str()), ("path", path.as_str()), ("include-hidden-files", hidden)];
            let ran = job.run(&fetched.action, &inputs).expect("the stock upload to run");
            stock_search(&ran, &fake, &name)
        });
        for (((path, hidden), stock), ours) in cases.iter().zip(&stock_out).zip(&ours) {
            if ours != stock {
                differences.push(format!("{} path {path:?} hidden {hidden}:\n  stock {stock}\n  ours  {ours}", fetched.release));
            }
        }
        let zipped = stock_out.iter().filter(|out| out["zip"].is_array()).count();
        assert!(zipped >= 30, "most cases upload something under {}: {zipped}", fetched.release);
    }
    assert!(
        differences.is_empty(),
        "{} cases of {} on {} releases differ from the stock upload:\n{}",
        differences.len(),
        cases.len(),
        stock.uploads.len(),
        differences.join("\n")
    );
    assert!(cases.len() >= 65);
    assert_eq!(stock.uploads.len(), 4);
}

#[test]
fn the_download_pattern_matches_every_stock_download() {
    let stock = stock::ready();
    let scratch = scratch().join("pattern");
    let fake = Fake::start();
    fs::create_dir_all(scratch.join("zips")).expect("a zips directory");
    for name in NAMES {
        fake.add_artifact(name, who_zip(name, &scratch.join("zips")), "application/zip");
    }
    let job = Job::on(&fake, &scratch.join("job")).expect("a job");
    let mut differences = Vec::new();
    let mut by_release = Vec::new();
    for fetched in &stock.downloads {
        let stock_out = each(&PATTERNS, |at, pattern| {
            let out = scratch.join(format!("out-{}-{at}", fetched.release.version));
            let inputs = [("pattern", *pattern), ("path", &out.to_string_lossy())];
            let ran = job.run(&fetched.action, &inputs).expect("the stock download to run");
            ran.ok().expect("the stock download to succeed");
            let landed = landed(&out);
            (out, landed)
        });
        for (pattern, (out, stock)) in PATTERNS.iter().zip(&stock_out) {
            let ours = ours_pattern(pattern, out, Behaviour::of(fetched.release));
            if &ours != stock {
                differences.push(format!("{} pattern {pattern:?}:\n  stock {stock:?}\n  ours  {ours:?}", fetched.release));
            }
        }
        assert!(stock_out.iter().any(|(_, landed)| landed.len() == 1) && stock_out.iter().any(|(_, landed)| landed.len() > 1));
        by_release.push(stock_out.into_iter().map(|(_, landed)| landed).collect::<Vec<_>>());
    }
    assert!(
        differences.is_empty(),
        "{} patterns of {} on {} releases differ from the stock download:\n{}",
        differences.len(),
        PATTERNS.len(),
        stock.downloads.len(),
        differences.join("\n")
    );
    assert_eq!(stock.downloads.len(), 5);
    // The releases differ where this file says they do: v4 puts a lone artifact in a directory
    // of its name, and v8 reads an escape in a braced pattern as a `.`.
    let lone = PATTERNS.iter().position(|pattern| *pattern == "a{b}c").expect("a pattern picking one artifact");
    assert_eq!(by_release[0][lone]["a{b}c"], "a{b}c");
    assert_eq!(by_release[1][lone]["a{b}c"], "");
    let escaped = PATTERNS.iter().position(|pattern| *pattern == "a\\*b{x,y}").expect("an escape in a braced pattern");
    assert_eq!(by_release[3][escaped].keys().collect::<Vec<_>>(), ["a*bx"]);
    assert_eq!(by_release[4][escaped].keys().collect::<Vec<_>>(), ["a.bx"]);
}
