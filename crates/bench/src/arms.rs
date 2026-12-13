//! The arms, run on one input against one in-process fake.
//!
//! Each step is started as a runner starts a JavaScript action: `node <runs.main>` with the
//! inputs and runner variables ([`stock::Job`]). The stock arms run the pinned stock bundles;
//! the fast-artifact arms run `actions/upload/index.js` and `actions/download/index.js` of this
//! repository, which start the `fast-artifact` binary, so the wrapper is measured too. Every
//! upload names the input's directory with `include-hidden-files: true` and the other inputs at
//! their defaults.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use fake_github::{Fake, Network};
use stock::{Action, Job, Ran, Stock};

use crate::measure::{self, Measured};
use crate::results::{Arm, NetworkModel, Packing, Row, Setup};
use crate::{Error, io as io_error, tree};

/// What a lab needs besides the fake.
#[derive(Clone, Debug)]
pub struct Tools {
    /// The pinned stock actions.
    pub stock: Stock,
    /// This repository's upload action.
    pub fast_upload: Action,
    /// This repository's download action.
    pub fast_download: Action,
    /// The `fast-artifact` binary the actions start.
    pub fast_artifact: PathBuf,
    /// The benchmark's own executable, which measures each step.
    pub measurer: PathBuf,
}

/// One fake and the tools, run in a directory.
pub struct Lab {
    fake: Fake,
    tools: Tools,
    job: Job,
    root: PathBuf,
    setup: Setup,
}

/// The fake's pacing for a network model.
pub fn network(model: &NetworkModel) -> Network {
    const MIB: f64 = 1_048_576.0;
    Network { down: Some(model.down_mib_s * MIB), up: Some(model.up_mib_s * MIB), connect: Duration::from_millis(model.connect_ms) }
}

/// The packing settings tried on `input` with `all` threads: levels 6 to 9 on all threads, level
/// 7 on 1 and 2, and on the big tars 1 and 16 MiB chunks and levels 10 and 12.
pub fn packings(input: &str, all: usize) -> Vec<Packing> {
    let mut settings: Vec<Packing> = (6..=9).map(|level| Packing { level, threads: all, chunk_kib: 4096 }).collect();
    settings.extend([1, 2].into_iter().filter(|threads| *threads < all).map(|threads| Packing { level: 7, threads, chunk_kib: 4096 }));
    if matches!(input, "one-tar" | "file-512m") {
        settings.extend([1024, 16384].map(|chunk_kib| Packing { level: 7, threads: all, chunk_kib }));
        settings.extend([10, 12].map(|level| Packing { level, threads: all, chunk_kib: 4096 }));
    }
    settings
}

impl Lab {
    /// A lab in `root` with a fresh fake, paced when `setup` models the network.
    pub fn new(tools: Tools, root: &Path, setup: Setup) -> Result<Self, Error> {
        let fake = Fake::start();
        if let Some(model) = &setup.network {
            fake.set(|inner| inner.network = network(model));
        }
        let mut job = Job::on(&fake, root)?;
        job.extra.push(("FAST_ARTIFACT_BIN".to_owned(), tools.fast_artifact.to_string_lossy().into_owned()));
        Ok(Self { fake, tools, job, root: root.to_path_buf(), setup })
    }

    /// Runs `action` with `inputs`, measured; fails with all it wrote unless it succeeds.
    fn step(&self, action: &Action, inputs: &[(&str, &str)]) -> Result<(Ran, Measured), Error> {
        let output = self.job.output_file()?;
        let report = self.root.join("measured.json");
        let _ = fs::remove_file(&report);
        let mut command = Command::new(&self.tools.measurer);
        command
            .arg("measure")
            .arg(&report)
            .arg("--")
            .arg(&self.job.node)
            .arg(&action.entry)
            .current_dir(&self.job.workspace)
            .env_clear()
            .envs(self.job.env(action, inputs, &output)?);
        let out = command.output().map_err(|error| Error::Program(format!("{command:?} did not start: {error}")))?;
        let ran = Ran::read(&action.entry, &out, &output)?.ok()?;
        Ok((ran, measure::read(&report)?))
    }

    /// The stored size of artifact `name`.
    fn stored(&self, name: &str) -> Option<u64> {
        self.fake.inner().artifacts.iter().find(|artifact| artifact.name == name).map(|artifact| artifact.size)
    }

    /// A row of `input` for `arm`.
    fn row(&self, input: &Sized, arm: Arm, measured: Measured, artifact_bytes: Option<u64>) -> Row {
        Row {
            input: input.name.clone(),
            files: input.files,
            input_bytes: input.bytes,
            arm,
            packing: None,
            seconds: measured.seconds,
            artifact_bytes,
            peak_rss_bytes: measured.peak_rss_bytes,
            setup: self.setup.clone(),
        }
    }

    /// Every arm on the input `name` in `dir`: both uploads and the four downloads, each
    /// download checked against the source; or the stock upload and the packer's settings.
    pub fn run(&self, name: &str, dir: &Path, pack_only: bool, threads: usize) -> Result<Vec<Row>, Error> {
        let want = tree::expected(dir)?;
        let bytes = tree::warm(&want)?;
        let input = Sized { name: name.to_owned(), files: want.len() as u64, bytes };
        let path = dir.to_string_lossy().into_owned();
        let mut rows = Vec::new();
        let upload = |action: &Action, artifact: &str, arm: Arm, rows: &mut Vec<Row>| {
            let inputs = [("name", artifact), ("path", path.as_str()), ("include-hidden-files", "true")];
            let (_, measured) = self.step(action, &inputs)?;
            let row = self.row(&input, arm, measured, self.stored(artifact));
            say(&row);
            rows.push(row);
            Ok::<_, Error>(())
        };
        let (stock_name, fast_name) = (format!("stock-{name}"), format!("fast-{name}"));
        upload(&self.tools.stock.upload, &stock_name, Arm::UploadStock, &mut rows)?;
        if pack_only {
            rows.extend(self.pack(&input, dir, threads)?);
        } else {
            upload(&self.tools.fast_upload, &fast_name, Arm::UploadFast, &mut rows)?;
            for arm in Arm::DOWNLOADS {
                let (action, artifact) = match arm {
                    Arm::DownloadStockOfStock => (&self.tools.stock.download, &stock_name),
                    Arm::DownloadFastOfStock => (&self.tools.fast_download, &stock_name),
                    Arm::DownloadStockOfFast => (&self.tools.stock.download, &fast_name),
                    _ => (&self.tools.fast_download, &fast_name),
                };
                let dest = self.root.join("out").join(name);
                remove(&dest)?;
                let (_, measured) = self.step(action, &[("name", artifact), ("path", &dest.to_string_lossy())])?;
                if let Some(mismatch) = tree::compare(&want, &dest)? {
                    return Err(Error::Mismatch { arm: arm.title().to_owned(), input: name.to_owned(), mismatch });
                }
                remove(&dest)?;
                let row = self.row(&input, arm, measured, self.stored(artifact));
                say(&row);
                rows.push(row);
            }
        }
        self.fake.clear();
        Ok(rows)
    }

    /// fast-artifact's packer alone at each of [`packings`], to nowhere.
    fn pack(&self, input: &Sized, dir: &Path, threads: usize) -> Result<Vec<Row>, Error> {
        let cwd = dir.to_string_lossy().into_owned();
        let options = inputs::SearchOptions { include_hidden_files: true, cwd: cwd.clone(), home: cwd.clone() };
        let entries = fast_artifact::upload::pack_entries(&inputs::search(&cwd, &options)?)?;
        let mut rows = Vec::new();
        for packing in packings(&input.name, threads) {
            let options = pack::Options { level: packing.level, threads: packing.threads, chunk: packing.chunk_kib << 10 };
            let started = Instant::now();
            let (packed, _) = pack::pack(&entries, options, io::sink())?;
            let measured = Measured { seconds: started.elapsed().as_secs_f64(), peak_rss_bytes: None };
            let row = Row { packing: Some(packing), ..self.row(input, Arm::PackFast, measured, Some(packed.bytes)) };
            say(&row);
            rows.push(row);
        }
        Ok(rows)
    }
}

/// An input with its counts.
struct Sized {
    name: String,
    files: u64,
    bytes: u64,
}

/// Removes `dir` if it is there.
fn remove(dir: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(io_error("removing", dir)(error)),
        _ => Ok(()),
    }
}

/// Says a row on standard error as it is taken.
fn say(row: &Row) {
    let packing =
        row.packing.map(|p| format!(" (level {}, threads {}, {} KiB chunks)", p.level, p.threads, p.chunk_kib)).unwrap_or_default();
    let size = row.artifact_bytes.map(|bytes| format!(", {:.2} MiB", bytes as f64 / 1_048_576.0)).unwrap_or_default();
    eprintln!("{}: {}{packing}: {:.2} s{size}", row.input, row.arm.title(), row.seconds);
}

/// Every input name in `rows`, in their first order.
pub fn inputs_of(rows: &[Row]) -> Vec<String> {
    let mut seen = BTreeMap::new();
    for row in rows {
        let next = seen.len();
        seen.entry(row.input.clone()).or_insert(next);
    }
    let mut names: Vec<(usize, String)> = seen.into_iter().map(|(name, at)| (at, name)).collect();
    names.sort();
    names.into_iter().map(|(_, name)| name).collect()
}
