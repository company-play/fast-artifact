//! The search, the zip names and the download `pattern` against the stock packages themselves,
//! run by Node from `tests/stock/stock.mjs`. Skipped, saying so, when `node` is not on `PATH`.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use inputs::download::{Artifact, DownloadInputs, Query, select};
use inputs::{Log, SearchOptions, search, zip_entries};
use serde_json::{Value, json};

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
    ];
    let mut cases: Vec<(String, bool)> = plain
        .iter()
        .map(|path| ((*path).to_owned(), false))
        .collect();
    cases.push((format!("{ws}/other"), false));
    cases.push((format!("{ws}/dir/one.txt\nother/five.txt"), false));
    cases.push((format!("{ws}/dir/sub\n{ws}/dir/sub/three.txt"), false));
    for hidden in [
        ".hdir",
        ".hidden.txt",
        "dir/sub",
        "*",
        "**/four.txt",
        "*\n!bad",
    ] {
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

fn ensure_packages(dir: &Path) {
    if dir.join("node_modules/@actions/glob").exists() {
        return;
    }
    let status = Command::new("npm")
        .args(["ci", "--no-audit", "--no-fund"])
        .current_dir(dir)
        .status()
        .expect("npm to run");
    assert!(status.success(), "npm ci in {} failed", dir.display());
}

fn rust_search(input: &str, hidden: bool, ws: &str, home: &str) -> Value {
    let options = SearchOptions {
        include_hidden_files: hidden,
        cwd: ws.to_owned(),
        home: home.to_owned(),
    };
    let result = match search(input, &options) {
        Ok(result) => result,
        Err(error) => return json!({ "error": error.to_string() }),
    };
    let info: Vec<&String> = result
        .log
        .iter()
        .filter_map(|line| {
            if let Log::Info(text) = line {
                Some(text)
            } else {
                None
            }
        })
        .collect();
    let zip = if result.files_to_upload.is_empty() {
        Value::Null
    } else {
        match inputs::zip::validate_root_directory(&result.root_directory)
            .and_then(|()| zip_entries(&result))
        {
            Ok(entries) => json!({
                "entries": entries
                    .iter()
                    .map(|entry| json!([entry.zip_name, entry.source.as_ref().map(|source| source.to_string_lossy().into_owned())]))
                    .collect::<Vec<_>>()
            }),
            Err(error) => json!({ "error": error.to_string() }),
        }
    };
    let root = if result.root_directory.is_empty() {
        Value::Null
    } else {
        json!(result.root_directory)
    };
    json!({ "files": result.files_to_upload, "root": root, "info": info, "zip": zip })
}

fn rust_pattern(pattern: &str) -> Value {
    let env = [("INPUT_PATTERN", pattern)];
    let inputs = DownloadInputs::read(&env[..], "/cwd").expect("download inputs");
    let listed: Vec<Artifact> = NAMES
        .iter()
        .enumerate()
        .map(|(id, name)| Artifact {
            name: (*name).to_owned(),
            id: id as i64,
            size: 0,
            digest: None,
        })
        .collect();
    let kept = select(&inputs, &Query::All, listed, &mut Vec::new())
        .expect("a pattern fast-artifact supports");
    let kept: Vec<&str> = kept
        .iter()
        .map(|planned| planned.artifact.name.as_str())
        .collect();
    json!(
        NAMES
            .iter()
            .map(|name| kept.contains(name))
            .collect::<Vec<_>>()
    )
}

#[test]
fn search_zip_names_and_patterns_match_the_stock_packages() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: `node` is not on PATH, so the stock packages cannot run");
        return;
    }
    let stock = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stock");
    ensure_packages(&stock);
    let scratch = std::env::temp_dir().join(format!("inputs-stock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).expect("a scratch directory");
    let scratch = fs::canonicalize(&scratch).expect("the scratch directory's real path");
    let (ws, home) = fixture(&scratch.join("tree"));
    let (ws, home) = (
        ws.to_string_lossy().into_owned(),
        home.to_string_lossy().into_owned(),
    );
    let searches = search_cases(&ws);
    let cases = json!({
        "searches": searches.iter().map(|(path, hidden)| json!({ "path": path, "hidden": hidden })).collect::<Vec<_>>(),
        "names": &NAMES[..],
        "patterns": &PATTERNS[..],
    });
    let (cases_file, out_file) = (scratch.join("cases.json"), scratch.join("out.json"));
    fs::write(&cases_file, cases.to_string()).expect("the cases file");
    let output = Command::new("node")
        .arg(stock.join("stock.mjs"))
        .args([&cases_file, &out_file])
        .current_dir(&ws)
        .env("HOME", &home)
        .output()
        .expect("node to run");
    assert!(
        output.status.success(),
        "the stock script failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stock_out: Value =
        serde_json::from_str(&fs::read_to_string(&out_file).expect("the stock output"))
            .expect("JSON from the stock script");

    let mut differences = Vec::new();
    for (at, (path, hidden)) in searches.iter().enumerate() {
        let ours = rust_search(path, *hidden, &ws, &home);
        if ours != stock_out["searches"][at] {
            differences.push(format!(
                "path {path:?} hidden {hidden}:\n  stock {}\n  ours  {ours}",
                stock_out["searches"][at]
            ));
        }
    }
    for (at, pattern) in PATTERNS.iter().enumerate() {
        let ours = rust_pattern(pattern);
        if ours != stock_out["patterns"][at] {
            differences.push(format!(
                "pattern {pattern:?}:\n  stock {}\n  ours  {ours}",
                stock_out["patterns"][at]
            ));
        }
    }
    fs::remove_dir_all(&scratch).expect("the scratch directory removed");
    assert!(
        differences.is_empty(),
        "{} of {} cases differ from the stock code:\n{}",
        differences.len(),
        searches.len() + PATTERNS.len(),
        differences.join("\n")
    );
    assert!(searches.len() >= 25);
}
