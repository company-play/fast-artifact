//! The inputs: each a directory under the work directory, built once and kept.
//!
//! | Name | What |
//! |---|---|
//! | `node-modules` | `npm install` of [`NPM_PACKAGES`], as published by [`NPM_BEFORE`] |
//! | `system-tree` | `/usr/lib` and `/usr/share` copied up to 1 GiB, links kept, dangling ones dropped; Linux only |
//! | `one-tar` | `system-tree` as one tar file |
//! | `build-outputs` | this repository's `target/release`, or a named directory |
//! | `playwright` | the HTML report of a generated Playwright suite, traces, videos and screenshots on |
//! | `diagnostics` | what a failed test run uploads: the `playwright` report and a 64 MiB test log |
//! | `packages` | what a release uploads: the [`NPM_PACKAGES`] as `npm pack` writes them, and this repository's binary as a `.tar.gz` |
//! | `build-output` | what a build uploads: the `dist` of `next` and the `lib` of `typescript` from `node-modules`, and this repository's binaries |
//! | `log` | 512 MiB of build-log-like text from a fixed seed |
//! | `random` | 512 MiB from a fixed-seed generator |
//! | `file-4k` to `file-512m` | the first 4 KiB, 1, 8, 64 and 512 MiB of the tar, one file each |
//!
//! With a cap (`--quick`) every input holds at most that many bytes of files and lives in a
//! directory of its own; ladder files larger than the cap are skipped. An input is built in a
//! `.partial` directory and renamed into place when whole.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Error, io};

/// Every input, in the order they are run.
pub const NAMES: [&str; 17] = [
    "diagnostics",
    "docker-image",
    "rust-target",
    "packages",
    "build-output",
    "node-modules",
    "system-tree",
    "one-tar",
    "build-outputs",
    "playwright",
    "log",
    "random",
    "file-4k",
    "file-1m",
    "file-8m",
    "file-64m",
    "file-512m",
];

/// The image of `docker-image`: Node's official one, pinned by its digest.
pub const IMAGE: &str = "node@sha256:2eff7bfe375e165896a9398f15ec98647a1882909c9fb31fca16dd3e1dfe3624";

/// The tag [`IMAGE`]'s digest was published under, which names the file `docker save` writes.
pub const IMAGE_TAG: &str = "node-24";

/// The project `rust-target` builds: bat.
pub const RUST_PROJECT: &str = "https://github.com/sharkdp/bat";

/// The release of [`RUST_PROJECT`] that is built.
pub const RUST_TAG: &str = "v0.27.0";

/// The commit [`RUST_TAG`] names.
pub const RUST_COMMIT: &str = "a1a7917e6bdceb8ba0563254b339935df914c9db";

/// The packages of `node-modules`, pinned.
pub const NPM_PACKAGES: [&str; 9] = [
    "typescript@7.0.2",
    "webpack@5.113.0",
    "react@19.3.1",
    "react-dom@19.3.1",
    "next@16.5.1",
    "eslint@10.17.0",
    "prettier@3.10.2",
    "@babel/core@8.1.7",
    "jest@30.5.2",
];

/// The Playwright release of `playwright`, pinned.
pub const PLAYWRIGHT: &str = "@playwright/test@1.66.0";

/// The suite's settings: every test keeps its trace, its video and its screenshots, as a
/// project that uploads its report for debugging sets them.
const PLAYWRIGHT_CONFIG: &str = r"module.exports = {
  testDir: './tests',
  outputDir: './test-results',
  workers: 2,
  reporter: [['html', { outputFolder: './playwright-report', open: 'never' }]],
  use: { trace: 'on', video: 'on', screenshot: 'on', viewport: { width: 1280, height: 720 } },
};
";

/// The suite: 24 tests, each on a generated page with a table and a moving drawing, typing,
/// clicking and scrolling through it. Nothing is fetched and the pages depend only on the test's
/// number.
const PLAYWRIGHT_SPEC: &str = r#"const { test, expect } = require('@playwright/test');

function page_of(n) {
  let seed = 1000 + n;
  const next = () => (seed = (seed * 1103515245 + 12345) % 2147483648);
  const word = () => Array.from({ length: 3 + (next() % 8) }, () => String.fromCharCode(97 + (next() % 26))).join('');
  const rows = Array.from({ length: 400 }, (_, row) =>
    `<tr><td>row ${row}</td><td>${word()} ${word()}</td><td>${next() % 100000}</td><td>${word()}@${word()}.test</td></tr>`).join('');
  return `<!doctype html><title>suite ${n}</title>
    <style>body{font:14px sans-serif;margin:16px} td{padding:4px 12px;border-bottom:1px solid #ddd}
    button{margin-right:8px;padding:6px 14px} canvas{display:block;margin:12px 0;border:1px solid #ccc}</style>
    <input id="search" placeholder="search"><span id="status">tab 0</span>
    <div>${[0, 1, 2, 3].map(tab => `<button id="tab-${tab}">tab ${tab}</button>`).join('')}</div>
    <canvas id="drawing" width="1200" height="260"></canvas>
    <table>${rows}</table>
    <script>
      for (const tab of [0, 1, 2, 3]) document.getElementById('tab-' + tab).onclick = () => {
        document.getElementById('status').textContent = 'tab ' + tab;
        document.body.style.background = ['#fff', '#f4f8ff', '#fff8f0', '#f3fff4'][tab];
      };
      const drawing = document.getElementById('drawing').getContext('2d');
      let frame = 0;
      (function draw() {
        frame += 1;
        drawing.fillStyle = 'rgba(255,255,255,0.2)'; drawing.fillRect(0, 0, 1200, 260);
        for (let shape = 0; shape < 40; shape++) {
          drawing.fillStyle = 'hsl(' + ((shape * 9 + frame * 3 + ${n} * 15) % 360) + ',70%,55%)';
          drawing.beginPath();
          drawing.arc((shape * 31 + frame * (2 + shape % 5)) % 1200, 130 + 100 * Math.sin((frame + shape * 20) / 25), 8 + shape % 14, 0, 7);
          drawing.fill();
        }
        requestAnimationFrame(draw);
      })();
    </script>`;
}

for (let n = 0; n < 24; n++) {
  test(`suite ${n}`, async ({ page }, info) => {
    await page.setContent(page_of(n));
    for (let step = 0; step < 10; step++) {
      await page.fill('#search', `row ${step * 7 + n}`);
      await page.click(`#tab-${step % 4}`);
      await expect(page.locator('#status')).toHaveText(`tab ${step % 4}`);
      await page.mouse.wheel(0, 500);
      await page.waitForTimeout(150);
      if (step % 3 === 0) await info.attach(`step ${step}`, { body: await page.screenshot(), contentType: 'image/png' });
    }
  });
}
"#;

/// Dependencies of [`NPM_PACKAGES`] resolve to what was published before this date, so the
/// tree is the same every time.
pub const NPM_BEFORE: &str = "2026-12-13";

/// The size of the test log in `diagnostics`.
pub const TEST_LOG: u64 = 64 << 20;

/// The seed of the test log in `diagnostics`.
pub const TEST_LOG_SEED: u64 = 11;

/// The built directories `build-output` takes from `node-modules`, each with its name there.
const BUILT: [(&str, &str); 2] = [("next/dist", "next"), ("typescript/lib", "typescript")];

/// The binaries `build-output` and `packages` take from the build outputs' directory.
const BINARIES: [&str; 2] = ["fast-artifact", "fast-artifact-bench"];

/// The size of `log` and `random` without a cap.
pub const BIG: u64 = 512 << 20;

/// The most the system tree copies without a cap.
pub const SYSTEM_TREE: u64 = 1 << 30;

/// The cap `--quick` sets.
pub const QUICK: u64 = 16 << 20;

/// The seed of `log`.
pub const LOG_SEED: u64 = 7;

/// The seed of `random`.
pub const RANDOM_SEED: u64 = 0x5eed;

/// The ladder: input name and size.
const LADDER: [(&str, u64); 5] =
    [("file-4k", 4 << 10), ("file-1m", 1 << 20), ("file-8m", 8 << 20), ("file-64m", 64 << 20), ("file-512m", 512 << 20)];

/// splitmix64: a small generator whose output depends only on its seed.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    /// A generator from `seed`.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next 64 bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `bound`.
    pub fn below(&mut self, bound: u64) -> u64 {
        self.next_u64() % bound
    }
}

/// Writes `size` bytes from a generator seeded with `seed`.
pub fn write_random(out: &mut impl Write, size: u64, seed: u64) -> io::Result<()> {
    let mut rng = Rng::new(seed);
    let mut buffer = vec![0u8; 1 << 20];
    let mut left = size;
    while left > 0 {
        for word in buffer.chunks_mut(8) {
            word.copy_from_slice(&rng.next_u64().to_le_bytes()[..word.len()]);
        }
        let take = left.min(buffer.len() as u64) as usize;
        out.write_all(&buffer[..take])?;
        left -= take as u64;
    }
    Ok(())
}

/// Writes exactly `size` bytes of build-log-like lines from a generator seeded with `seed`;
/// the last line is cut where the size ends.
pub fn write_log(out: &mut impl Write, size: u64, seed: u64) -> io::Result<()> {
    const LEVELS: [&str; 4] = ["INFO", "DEBUG", "WARN", "ERROR"];
    let mut rng = Rng::new(seed);
    let mut written = 0u64;
    let mut line = String::new();
    let mut n = 0u64;
    while written < size {
        n += 1;
        line.clear();
        use std::fmt::Write as _;
        let _ = writeln!(
            line,
            "2026-12-13T09:{:02}:{:02}.{:03}Z {} step {}: compiled module_{} in {} ms ({} of 4000000)",
            n / 60 % 60,
            n % 60,
            rng.below(1000),
            LEVELS[rng.below(4) as usize],
            n % 97,
            rng.below(5000),
            rng.below(9000),
            n
        );
        let take = (line.len() as u64).min(size - written) as usize;
        out.write_all(&line.as_bytes()[..take])?;
        written += take as u64;
    }
    Ok(())
}

/// How an input came out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Built {
    /// The directory to upload.
    Ready(PathBuf),
    /// Not made on this machine, and why.
    Skipped(String),
}

/// Where inputs are built and from what.
#[derive(Clone, Debug)]
pub struct Inputs {
    /// The work directory; inputs go in `inputs/`, or `inputs-quick/` with a cap.
    pub work: PathBuf,
    /// The most bytes of files an input holds, or `None` for the full sizes.
    pub cap: Option<u64>,
    /// The directory `build-outputs` copies.
    pub build_outputs: PathBuf,
}

impl Inputs {
    fn dir(&self, name: &str) -> PathBuf {
        self.work.join(if self.cap.is_some() { "inputs-quick" } else { "inputs" }).join(name)
    }

    /// The input `name`, built unless already there.
    pub fn get(&self, name: &str) -> Result<Built, Error> {
        let dir = self.dir(name);
        if dir.is_dir() {
            return Ok(Built::Ready(dir));
        }
        let partial = dir.with_extension("partial");
        if partial.exists() {
            fs::remove_dir_all(&partial).map_err(io("removing", &partial))?;
        }
        fs::create_dir_all(&partial).map_err(io("creating", &partial))?;
        let made = match name {
            "node-modules" => self.node_modules(&partial),
            "system-tree" => self.system_tree(&partial),
            "one-tar" => self.one_tar(&partial),
            "build-outputs" => self.copy(&self.build_outputs, &partial.join("release")),
            "playwright" => self.playwright(&partial),
            "diagnostics" => self.diagnostics(&partial),
            "packages" => self.packages(&partial),
            "docker-image" => self.docker_image(&partial),
            "rust-target" => self.rust_target(&partial),
            "build-output" => self.build_output(&partial),
            "log" => generate(&partial.join("build.log"), |out| write_log(out, self.cap.unwrap_or(BIG), LOG_SEED)),
            "random" => generate(&partial.join("random.bin"), |out| write_random(out, self.cap.unwrap_or(BIG), RANDOM_SEED)),
            _ => match LADDER.iter().find(|(rung, _)| *rung == name) {
                Some((_, size)) => self.rung(*size, &partial),
                None => Err(Error::Usage(format!("no input is called {name}; the inputs are {}", NAMES.join(", ")))),
            },
        };
        match made {
            Ok(Built::Ready(_)) => {
                fs::rename(&partial, &dir).map_err(io("renaming", &partial))?;
                Ok(Built::Ready(dir))
            }
            other => {
                fs::remove_dir_all(&partial).map_err(io("removing", &partial))?;
                other
            }
        }
    }

    fn node_modules(&self, into: &Path) -> Result<Built, Error> {
        if let Some(cap) = self.cap {
            return match (Self { cap: None, ..self.clone() }).get("node-modules")? {
                Built::Ready(source) => copy_capped(&source, into, cap),
                skipped @ Built::Skipped(_) => Ok(skipped),
            };
        }
        fs::write(into.join("package.json"), "{\"name\": \"bench-input\", \"private\": true}\n").map_err(io("writing", into))?;
        let mut npm = Command::new("npm");
        npm.current_dir(into).args(["install", "--no-audit", "--no-fund", "--silent", "--before", NPM_BEFORE]).args(NPM_PACKAGES);
        run(&mut npm)?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    /// Runs the generated suite in a project beside the inputs and keeps its HTML report, the
    /// directory a workflow uploads as `playwright-report`.
    fn playwright(&self, into: &Path) -> Result<Built, Error> {
        if let Some(cap) = self.cap {
            return match (Self { cap: None, ..self.clone() }).get("playwright")? {
                Built::Ready(source) => copy_capped(&source, into, cap),
                skipped @ Built::Skipped(_) => Ok(skipped),
            };
        }
        let project = self.work.join("playwright-project");
        if project.exists() {
            fs::remove_dir_all(&project).map_err(io("removing", &project))?;
        }
        let tests = project.join("tests");
        fs::create_dir_all(&tests).map_err(io("creating", &tests))?;
        for (file, text) in [
            (project.join("package.json"), "{\"name\": \"bench-input\", \"private\": true}\n"),
            (project.join("playwright.config.js"), PLAYWRIGHT_CONFIG),
            (tests.join("suite.spec.js"), PLAYWRIGHT_SPEC),
        ] {
            fs::write(&file, text).map_err(io("writing", &file))?;
        }
        let mut install = Command::new("npm");
        install.current_dir(&project).args(["install", "--no-audit", "--no-fund", "--silent", PLAYWRIGHT]);
        run(&mut install)?;
        let mut browser = Command::new("npx");
        browser.current_dir(&project).args(["playwright", "install", "chromium"]);
        if cfg!(target_os = "linux") {
            browser.arg("--with-deps");
        }
        run(&mut browser)?;
        let mut suite = Command::new("npx");
        suite.current_dir(&project).args(["playwright", "test"]);
        run(&mut suite)?;
        let report = project.join("playwright-report");
        let target = into.join("playwright-report");
        fs::rename(&report, &target).map_err(io("moving", &report))?;
        fs::remove_dir_all(&project).map_err(io("removing", &project))?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    /// The full-size input `name`, for a capped copy of it or for another input made of it.
    fn full(&self, name: &str) -> Result<Built, Error> {
        (Self { cap: None, ..self.clone() }).get(name)
    }

    /// The binaries of [`BINARIES`] that the build outputs' directory holds.
    fn binaries(&self) -> Vec<PathBuf> {
        BINARIES.iter().map(|name| self.build_outputs.join(name)).filter(|path| path.is_file()).collect()
    }

    fn diagnostics(&self, into: &Path) -> Result<Built, Error> {
        if let Some(cap) = self.cap {
            return match self.full("diagnostics")? {
                Built::Ready(source) => copy_capped(&source, into, cap),
                skipped @ Built::Skipped(_) => Ok(skipped),
            };
        }
        let report = match self.full("playwright")? {
            Built::Ready(report) => report,
            Built::Skipped(why) => return Ok(Built::Skipped(format!("it holds the Playwright report: {why}"))),
        };
        let mut all = u64::MAX;
        copy_tree(&report, into, &mut all)?;
        let logs = into.join("logs");
        fs::create_dir_all(&logs).map_err(io("creating", &logs))?;
        generate(&logs.join("test.log"), |out| write_log(out, TEST_LOG, TEST_LOG_SEED))?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    fn packages(&self, into: &Path) -> Result<Built, Error> {
        if let Some(cap) = self.cap {
            return match self.full("packages")? {
                Built::Ready(source) => copy_capped(&source, into, cap),
                skipped @ Built::Skipped(_) => Ok(skipped),
            };
        }
        let binaries = self.binaries();
        if binaries.is_empty() {
            return Ok(Built::Skipped(format!("{} holds no built binary; build it first or name one", self.build_outputs.display())));
        }
        let mut pack = Command::new("npm");
        pack.current_dir(into).args(["pack", "--silent", "--pack-destination", "."]).args(NPM_PACKAGES);
        run(&mut pack)?;
        let archive = into.join(format!("fast-artifact-{}.tar.gz", env!("CARGO_PKG_VERSION")));
        let file = File::create(&archive).map_err(io("creating", &archive))?;
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::default()));
        for binary in &binaries {
            let name = binary.file_name().unwrap_or_default();
            tar.append_path_with_name(binary, name).map_err(io("writing", &archive))?;
        }
        tar.into_inner().and_then(flate2::write::GzEncoder::finish).map_err(io("writing", &archive))?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    /// [`IMAGE`] as `docker save` writes it: one tar.
    fn docker_image(&self, into: &Path) -> Result<Built, Error> {
        if let Some(cap) = self.cap {
            return match self.full("docker-image")? {
                Built::Ready(source) => copy_capped(&source, into, cap),
                skipped @ Built::Skipped(_) => Ok(skipped),
            };
        }
        let mut pull = Command::new("docker");
        pull.args(["pull", "--quiet", IMAGE]);
        run(&mut pull)?;
        let mut save = Command::new("docker");
        save.arg("save").arg("--output").arg(into.join(format!("{IMAGE_TAG}.tar"))).arg(IMAGE);
        run(&mut save)?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    /// The `target/release` that `cargo build --release` leaves of [`RUST_PROJECT`] at
    /// [`RUST_TAG`]. It is built in the system's temporary directory: under the work directory it
    /// could sit inside another Cargo workspace, which Cargo refuses.
    fn rust_target(&self, into: &Path) -> Result<Built, Error> {
        if let Some(cap) = self.cap {
            return match self.full("rust-target")? {
                Built::Ready(source) => copy_capped(&source, into, cap),
                skipped @ Built::Skipped(_) => Ok(skipped),
            };
        }
        let project = std::env::temp_dir().join(format!("fast-artifact-bench-rust-{}", std::process::id()));
        if project.exists() {
            fs::remove_dir_all(&project).map_err(io("removing", &project))?;
        }
        let mut clone = Command::new("git");
        clone
            .args(["-c", "advice.detachedHead=false", "clone", "--quiet", "--depth", "1", "--branch", RUST_TAG, RUST_PROJECT])
            .arg(&project);
        run(&mut clone)?;
        let mut head = Command::new("git");
        head.current_dir(&project).args(["rev-parse", "HEAD"]);
        let out = head.output().map_err(|error| Error::Program(format!("{head:?} did not start: {error}")))?;
        let commit = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if commit != RUST_COMMIT {
            return Err(Error::Program(format!("{RUST_PROJECT} at {RUST_TAG} is commit {commit}, not the pinned {RUST_COMMIT}")));
        }
        let mut build = Command::new("cargo");
        build.current_dir(&project).args(["build", "--release", "--locked", "--quiet"]).env("CARGO_TARGET_DIR", project.join("target"));
        run(&mut build)?;
        let release = project.join("target/release");
        let mut all = u64::MAX;
        copy_tree(&release, &into.join("release"), &mut all)?;
        fs::remove_dir_all(&project).map_err(io("removing", &project))?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    fn build_output(&self, into: &Path) -> Result<Built, Error> {
        if let Some(cap) = self.cap {
            return match self.full("build-output")? {
                Built::Ready(source) => copy_capped(&source, into, cap),
                skipped @ Built::Skipped(_) => Ok(skipped),
            };
        }
        let binaries = self.binaries();
        if binaries.is_empty() {
            return Ok(Built::Skipped(format!("{} holds no built binary; build it first or name one", self.build_outputs.display())));
        }
        let modules = match self.full("node-modules")? {
            Built::Ready(modules) => modules.join("node_modules"),
            Built::Skipped(why) => return Ok(Built::Skipped(format!("it takes built packages from node-modules: {why}"))),
        };
        let mut all = u64::MAX;
        for (from, name) in BUILT {
            copy_tree(&modules.join(from), &into.join("dist").join(name), &mut all)?;
        }
        let bin = into.join("bin");
        fs::create_dir_all(&bin).map_err(io("creating", &bin))?;
        for binary in &binaries {
            let target = bin.join(binary.file_name().unwrap_or_default());
            fs::copy(binary, &target).map_err(io("copying", &target))?;
        }
        drop_dangling(into)?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    fn system_tree(&self, into: &Path) -> Result<Built, Error> {
        if !cfg!(target_os = "linux") {
            return Ok(Built::Skipped("the system tree is Linux's /usr, so it is made on Linux only".to_owned()));
        }
        let mut budget = self.cap.unwrap_or(SYSTEM_TREE);
        for top in ["/usr/lib", "/usr/share"] {
            let target = into.join(top.trim_start_matches('/'));
            if copy_tree(Path::new(top), &target, &mut budget)? {
                break;
            }
        }
        drop_dangling(into)?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    fn one_tar(&self, into: &Path) -> Result<Built, Error> {
        let tree = match self.get("system-tree")? {
            Built::Ready(tree) => tree,
            Built::Skipped(why) => return Ok(Built::Skipped(format!("it is made of the system tree: {why}"))),
        };
        let path = into.join("usr.tar");
        let file = File::create(&path).map_err(io("creating", &path))?;
        let mut builder = tar::Builder::new(BufWriter::new(file));
        builder.follow_symlinks(false);
        builder.append_dir_all(".", &tree).map_err(io("writing", &path))?;
        builder.into_inner().and_then(|mut out| out.flush()).map_err(io("writing", &path))?;
        Ok(Built::Ready(into.to_path_buf()))
    }

    fn rung(&self, size: u64, into: &Path) -> Result<Built, Error> {
        if self.cap.is_some_and(|cap| size > cap) {
            return Ok(Built::Skipped(format!("{size} bytes is over the cap")));
        }
        let tar = match self.get("one-tar")? {
            Built::Ready(dir) => dir.join("usr.tar"),
            Built::Skipped(why) => return Ok(Built::Skipped(format!("it is cut from the tar: {why}"))),
        };
        let have = fs::metadata(&tar).map_err(io("reading", &tar))?.len();
        if have < size {
            return Ok(Built::Skipped(format!("the tar holds {have} bytes, fewer than {size}")));
        }
        let source = File::open(&tar).map_err(io("reading", &tar))?;
        generate(&into.join("part.tar"), |out| io::copy(&mut source.take(size), out).map(drop))
    }

    fn copy(&self, from: &Path, into: &Path) -> Result<Built, Error> {
        if !from.is_dir() {
            return Ok(Built::Skipped(format!("{} is not a directory; build it first or name one", from.display())));
        }
        let mut budget = self.cap.unwrap_or(u64::MAX);
        copy_tree(from, into, &mut budget)?;
        drop_dangling(into)?;
        Ok(Built::Ready(into.parent().unwrap_or(into).to_path_buf()))
    }
}

/// Writes one file at `path` with `fill`; the input is the file's directory.
fn generate(path: &Path, fill: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>) -> Result<Built, Error> {
    let file = File::create(path).map_err(io("creating", path))?;
    let mut out = BufWriter::with_capacity(1 << 20, file);
    fill(&mut out).and_then(|()| out.flush()).map_err(io("writing", path))?;
    Ok(Built::Ready(path.parent().unwrap_or(path).to_path_buf()))
}

/// A whole copy of `from` in `into`, cut to `cap` bytes of files.
fn copy_capped(from: &Path, into: &Path, cap: u64) -> Result<Built, Error> {
    let mut budget = cap;
    copy_tree(from, into, &mut budget)?;
    drop_dangling(into)?;
    Ok(Built::Ready(into.to_path_buf()))
}

/// Copies `from` into `into` in name order, links as links, until the next file would pass
/// `budget` bytes; what cannot be read is left out. Answers whether the budget ran out.
fn copy_tree(from: &Path, into: &Path, budget: &mut u64) -> Result<bool, Error> {
    fs::create_dir_all(into).map_err(io("creating", into))?;
    let Ok(listing) = fs::read_dir(from) else { return Ok(false) };
    let mut names: Vec<_> = listing.filter_map(Result::ok).map(|item| item.file_name()).collect();
    names.sort();
    for name in names {
        let (source, target) = (from.join(&name), into.join(&name));
        let Ok(meta) = fs::symlink_metadata(&source) else { continue };
        if meta.is_symlink() {
            if let Ok(link) = fs::read_link(&source) {
                std::os::unix::fs::symlink(link, &target).map_err(io("linking", &target))?;
            }
        } else if meta.is_dir() {
            if copy_tree(&source, &target, budget)? {
                return Ok(true);
            }
        } else if meta.is_file() {
            if meta.len() > *budget {
                return Ok(true);
            }
            if fs::copy(&source, &target).is_ok() {
                *budget -= meta.len();
            } else {
                let _ = fs::remove_file(&target);
            }
        }
    }
    Ok(false)
}

/// Removes every link under `root` that leads nowhere, until none is left.
fn drop_dangling(root: &Path) -> Result<(), Error> {
    fn walk(dir: &Path, dropped: &mut usize) -> Result<(), Error> {
        for item in fs::read_dir(dir).map_err(io("listing", dir))? {
            let path = item.map_err(io("listing", dir))?.path();
            let meta = fs::symlink_metadata(&path).map_err(io("reading", &path))?;
            if meta.is_symlink() {
                if fs::metadata(&path).is_err() {
                    fs::remove_file(&path).map_err(io("removing", &path))?;
                    *dropped += 1;
                }
            } else if meta.is_dir() {
                walk(&path, dropped)?;
            }
        }
        Ok(())
    }
    loop {
        let mut dropped = 0;
        walk(root, &mut dropped)?;
        if dropped == 0 {
            return Ok(());
        }
    }
}

/// Runs `command` to its end; fails unless it succeeds.
pub(crate) fn run(command: &mut Command) -> Result<(), Error> {
    let status = command.status().map_err(|error| Error::Program(format!("{command:?} did not start: {error}")))?;
    if !status.success() {
        return Err(Error::Program(format!("{command:?} failed: {status}")));
    }
    Ok(())
}
