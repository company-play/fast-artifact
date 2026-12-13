//! A job against the fake: its environment, a run of a command with its lines caught, the
//! outputs file, file trees to compare, zips to place, and the stock Node tools.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fake_github::Fake;
use fast_artifact::{Context, Lines, Tuning};
use ghartifact::{RestRetry, Retry, TwirpRetry};

/// The clock every test runs at: 2026-12-13T12:00:00.000Z.
pub const NOW_MS: i64 = 1_797_163_200_000;

fn now() -> i64 {
    NOW_MS
}

/// A fresh empty directory under the target's scratch space.
pub fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cli-tests").join(format!(
        "{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A runtime token whose scope names the fake's run and job.
pub fn runtime_token() -> String {
    let claims = format!(r#"{{"scp":"Actions.ExampleScope Actions.Results:{}:{}"}}"#, fake_github::RUN, fake_github::JOB);
    format!("e30.{}.signature", URL_SAFE_NO_PAD.encode(claims))
}

/// What a command printed and whether it failed the step.
#[derive(Debug)]
pub struct Ran {
    pub lines: Vec<String>,
    pub failed: bool,
}

impl Ran {
    /// The lines that are not `::debug::`.
    pub fn shown(&self) -> Vec<String> {
        self.lines.iter().filter(|line| !line.starts_with("::debug::")).cloned().collect()
    }

    /// Whether a line is exactly `line`.
    pub fn has(&self, line: &str) -> bool {
        self.lines.iter().any(|said| said == line)
    }
}

/// One job's workspace, outputs file and fake.
pub struct Job {
    pub fake: Fake,
    pub dir: PathBuf,
    pub workspace: PathBuf,
    pub output: PathBuf,
}

impl Job {
    pub fn new(name: &str) -> Self {
        let dir = scratch(name);
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(dir.join("home")).unwrap();
        let output = dir.join("output");
        fs::write(&output, "").unwrap();
        Self { fake: Fake::start(), dir, workspace, output }
    }

    /// The runner's variables, and `inputs` as `INPUT_<NAME>`.
    pub fn env(&self, inputs: &[(&str, &str)]) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        let mut set = |key: &str, value: String| {
            env.insert(key.to_owned(), value);
        };
        set("ACTIONS_RUNTIME_TOKEN", runtime_token());
        set("ACTIONS_RESULTS_URL", format!("{}/", self.fake.addr));
        set("GITHUB_SERVER_URL", "https://github.com".into());
        set("GITHUB_API_URL", self.fake.api());
        set("GITHUB_REPOSITORY", "o/r".into());
        set("GITHUB_RUN_ID", "7".into());
        set("GITHUB_RETENTION_DAYS", "90".into());
        set("GITHUB_OUTPUT", self.output.to_string_lossy().into_owned());
        set("GITHUB_WORKSPACE", self.workspace.to_string_lossy().into_owned());
        set("HOME", self.dir.join("home").to_string_lossy().into_owned());
        for (name, value) in inputs {
            env.insert(inputs::workflow::input_key(name), (*value).to_owned());
        }
        env
    }

    /// Runs `command` with `env` from the workspace, its lines caught. No line may hold a
    /// signed URL's signature.
    pub fn run(&self, command: fn(&Context), env: &BTreeMap<String, String>) -> Ran {
        let caught = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&caught);
        let lines = Arc::new(Lines::new(move |line| into.lock().unwrap().push(line.to_owned())));
        let tuning = Tuning {
            twirp: TwirpRetry { attempts: 2, base: Duration::from_millis(1), multiplier: 1.5, max_total: Duration::from_secs(1) },
            storage: Retry { tries: 2, delay: Duration::ZERO, max_delay: Duration::ZERO },
            rest: RestRetry { retries: 1, unit: Duration::ZERO },
            block_size: 1 << 20,
        };
        let cx = Context { env, cwd: self.workspace.to_string_lossy().into_owned(), lines: Arc::clone(&lines), now_ms: now, tuning };
        command(&cx);
        let lines = caught.lock().unwrap().clone();
        for line in &lines {
            assert!(!line.contains("sig="), "a signature was printed: {line}");
        }
        Ran { lines, failed: cx.lines.failed() }
    }

    /// The outputs set so far, by name.
    pub fn outputs(&self) -> BTreeMap<String, String> {
        let text = fs::read_to_string(&self.output).unwrap();
        let mut outputs = BTreeMap::new();
        let mut lines = text.lines();
        while let Some(head) = lines.next() {
            let (name, delimiter) = head.split_once("<<").expect("an output heredoc");
            let mut value = Vec::new();
            for line in lines.by_ref() {
                if line == delimiter {
                    break;
                }
                value.push(line);
            }
            outputs.insert(name.to_owned(), value.join("\n"));
        }
        outputs
    }

    /// Lines of a path under the workspace.
    pub fn path(&self, relative: &str) -> String {
        self.workspace.join(relative).to_string_lossy().into_owned()
    }
}

/// Every file under `root` with its bytes, and every directory with `None`, links followed.
pub fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if fs::metadata(&path).unwrap().is_dir() {
                out.insert(name, None);
                walk(root, &path, out);
            } else {
                out.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// A tree from `(path, bytes)` files, with the directories they need.
pub fn expected(files: &[(&str, &[u8])]) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    for (path, data) in files {
        let mut parent = Path::new(path).parent();
        while let Some(dir) = parent.filter(|dir| !dir.as_os_str().is_empty()) {
            out.insert(dir.to_string_lossy().into_owned(), None);
            parent = dir.parent();
        }
        out.insert((*path).to_owned(), Some(data.to_vec()));
    }
    out
}

/// Bytes that compress somewhat, like build output.
pub fn mixed(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        match state % 4 {
            0 => out.extend_from_slice(&state.to_le_bytes()),
            1 => out.extend(std::iter::repeat_n((state >> 8) as u8, (state % 40) as usize)),
            _ => out.extend_from_slice(&b"fn main() { println!(\"hello\"); } // build output line\n"[..(state % 50) as usize]),
        }
    }
    out.truncate(len);
    out
}

/// Writes `files` under `root`.
pub fn write_files(root: &Path, files: &[(&str, &[u8])]) {
    for (path, data) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
}

/// A zip of `files`, made by the packer.
pub fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let dir = scratch("zip-source");
    write_files(&dir, files);
    let entries: Vec<pack::Entry> = files
        .iter()
        .map(|(name, data)| pack::Entry {
            meta: zipfmt::Meta { name: (*name).to_owned(), mode: 0o100644, mtime: 1_700_000_000 },
            source: Some(dir.join(name)),
            size: data.len() as u64,
        })
        .collect();
    let options = pack::Options { level: 7, threads: 2, chunk: 64 << 10 };
    pack::pack(&entries, options, Vec::new()).unwrap().1
}

/// The SHA-256 of `data` in hex.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run_ok(command: &mut Command) -> Vec<u8> {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{command:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// `node_modules` with `archiver` 7 and `unzip-stream` 0.3.4, or `None` without Node.
pub fn node_modules() -> Option<&'static Path> {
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
                run_ok(Command::new("npm").current_dir(&dir).args([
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

/// The stock upload action's zip of `dir`, by `bench/stock-zip.js`.
pub fn stock_zip(modules: &Path, dir: &Path) -> Vec<u8> {
    let zip = scratch("stock-zip").join("stock.zip");
    run_ok(Command::new("node").env("NODE_PATH", modules).arg(repo().join("bench/stock-zip.js")).arg(dir).arg(&zip).arg("6"));
    fs::read(zip).unwrap()
}

/// The stock download's unpacking of `zip` bytes, by `bench/stock-unzip.js`.
pub fn stock_unzip(modules: &Path, zip: &[u8]) -> PathBuf {
    let file = scratch("stock-unzip").join("in.zip");
    fs::write(&file, zip).unwrap();
    let dest = scratch("stock-unzipped");
    run_ok(Command::new("node").env("NODE_PATH", modules).arg(repo().join("bench/stock-unzip.js")).arg(&file).arg(&dest));
    dest
}
