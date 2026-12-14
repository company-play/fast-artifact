//! The rows a run writes, each whole on its own: what was measured, and the machine, tools and
//! settings it was measured with.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::{Error, io};

/// What a row measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Arm {
    /// The stock upload action.
    UploadStock,
    /// fast-artifact's upload action.
    UploadFast,
    /// The stock download of the stock upload's artifact.
    DownloadStockOfStock,
    /// fast-artifact's download of the stock upload's artifact.
    DownloadFastOfStock,
    /// The stock download of fast-artifact's artifact.
    DownloadStockOfFast,
    /// fast-artifact's download of its own artifact.
    DownloadFastOfFast,
    /// fast-artifact's packer alone, to nowhere.
    PackFast,
}

impl Arm {
    /// The four download pairings.
    pub const DOWNLOADS: [Self; 4] =
        [Self::DownloadStockOfStock, Self::DownloadFastOfStock, Self::DownloadStockOfFast, Self::DownloadFastOfFast];

    /// Its name in reports.
    pub fn title(self) -> &'static str {
        match self {
            Self::UploadStock => "stock upload",
            Self::UploadFast => "fast-artifact upload",
            Self::DownloadStockOfStock => "stock download of the stock artifact",
            Self::DownloadFastOfStock => "fast-artifact download of the stock artifact",
            Self::DownloadStockOfFast => "stock download of the fast-artifact artifact",
            Self::DownloadFastOfFast => "fast-artifact download of the fast-artifact artifact",
            Self::PackFast => "fast-artifact packing",
        }
    }
}

/// A packing setting of a [`Arm::PackFast`] row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Packing {
    /// libdeflate's level; fast-artifact runs the stock default, zlib's 6, as 7.
    pub level: u8,
    /// Threads.
    pub threads: usize,
    /// Chunk size in KiB.
    pub chunk_kib: usize,
}

/// The machine a run was on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// The name its results are filed under.
    pub name: String,
    /// The CPU model.
    pub cpu: String,
    /// CPUs the benchmark could use.
    pub cpus: usize,
    /// Memory in bytes.
    pub memory_bytes: u64,
    /// The operating system and its version.
    pub os: String,
}

/// What every row of a run shares.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    /// The machine.
    pub machine: Machine,
    /// `node --version`.
    pub node: String,
    /// Each stock action as `actions/<repo>@<tag> <commit>`.
    pub stock: Vec<String>,
    /// `fast-artifact --version`.
    pub fast_artifact: String,
    /// The repository's commit, with `-dirty` when it had changes.
    pub revision: String,
    /// The command line's flags.
    pub flags: Vec<String>,
    /// Whether the fake paced its connections to model a network.
    pub modelled_network: bool,
    /// The modelled rates and connection time, when modelled.
    pub network: Option<NetworkModel>,
}

/// The network model's settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetworkModel {
    /// MiB a second each download connection gets.
    pub down_mib_s: f64,
    /// MiB a second each upload connection gets.
    pub up_mib_s: f64,
    /// Milliseconds to open a connection.
    pub connect_ms: u64,
}

/// One measurement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// The input's name.
    pub input: String,
    /// Files in the artifact.
    pub files: u64,
    /// Bytes of those files, links read through.
    pub input_bytes: u64,
    /// What was measured.
    pub arm: Arm,
    /// For packing rows, the setting.
    pub packing: Option<Packing>,
    /// Wall time.
    pub seconds: f64,
    /// The artifact's size as stored, or the zip's for packing rows.
    pub artifact_bytes: Option<u64>,
    /// The step's peak resident memory, when measured.
    pub peak_rss_bytes: Option<u64>,
    /// The run's setup.
    #[serde(flatten)]
    pub setup: Setup,
}

/// Reads the rows of a results file.
pub fn read(path: &Path) -> Result<Vec<Row>, Error> {
    let text = fs::read_to_string(path).map_err(io("reading", path))?;
    serde_json::from_str(&text).map_err(|source| Error::Json { path: path.to_path_buf(), source })
}

/// Writes `rows` as a results file.
pub fn write(path: &Path, rows: &[Row]) -> Result<(), Error> {
    let text = serde_json::to_string_pretty(rows).map_err(|source| Error::Json { path: path.to_path_buf(), source })?;
    fs::write(path, text + "\n").map_err(io("writing", path))
}

/// The first line a program prints, or `None` when it does not run.
fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok().filter(|out| out.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or_default().trim().to_owned())
}

/// A field of a `key: value` or `KEY=value` file.
fn field(text: &str, key: &str, separator: char) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(separator)?;
        (name.trim() == key).then(|| value.trim().trim_matches('"').to_owned())
    })
}

impl Machine {
    /// This machine, filed under `name`, or its host name when `name` is `None`.
    pub fn this(name: Option<String>, cpus: usize) -> Self {
        let name = name.unwrap_or_else(|| {
            nix::unistd::gethostname().ok().and_then(|host| host.into_string().ok()).unwrap_or_else(|| "this-machine".to_owned())
        });
        let (cpu, memory_bytes, os) = if cfg!(target_os = "linux") {
            let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
            let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
            let kib: u64 = field(&meminfo, "MemTotal", ':').and_then(|v| v.split_whitespace().next()?.parse().ok()).unwrap_or(0);
            let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
            let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
            let os = format!("{}, Linux {}", field(&release, "PRETTY_NAME", '=').unwrap_or_else(|| "Linux".to_owned()), kernel.trim());
            (field(&cpuinfo, "model name", ':').unwrap_or_default(), kib * 1024, os)
        } else {
            let cpu = output("sysctl", &["-n", "machdep.cpu.brand_string"]).unwrap_or_default();
            let memory = output("sysctl", &["-n", "hw.memsize"]).and_then(|v| v.parse().ok()).unwrap_or(0);
            let os = format!("macOS {}", output("sw_vers", &["-productVersion"]).unwrap_or_default());
            (cpu, memory, os)
        };
        Self { name, cpu, cpus, memory_bytes, os }
    }
}

/// The repository's commit, short, with `-dirty` when its tree has changes; `unknown` outside git.
pub fn revision(repo: &Path) -> String {
    let dir = repo.to_string_lossy();
    let Some(commit) = output("git", &["-C", &dir, "rev-parse", "--short=12", "HEAD"]) else { return "unknown".to_owned() };
    let dirty = Command::new("git").args(["-C", &dir, "status", "--porcelain"]).output().is_ok_and(|out| !out.stdout.is_empty());
    if dirty { format!("{commit}-dirty") } else { commit }
}

/// `program --version`'s first line.
pub fn version(program: &Path) -> Result<String, Error> {
    output(&program.to_string_lossy(), &["--version"]).ok_or_else(|| Error::Program(format!("{} --version failed", program.display())))
}
