//! `fast-artifact-bench`: the stock artifact actions against fast-artifact. See `bench/README.md`.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use bench::arms::{Lab, Tools};
use bench::inputs::{Built, Inputs, NAMES, QUICK};
use bench::results::{Machine, NetworkModel, Row, Setup};
use bench::{Error, github, launcher, measure, report, results, tree};
use stock::{Action, Stock};

const USAGE: &str = "usage:
  fast-artifact-bench [--quick] [--only <input,...>] [--pack-only] [--model-network
      [--down-mib-s <n>] [--up-mib-s <n>] [--connect-ms <n>]] [--threads <n>] [--work <dir>]
      [--results <dir>] [--machine <name>] [--fast-artifact <binary>] [--build-outputs <dir>]
  fast-artifact-bench --readme <results.json> [--readme-file <bench/README.md>]
  fast-artifact-bench inputs [--quick] [--only <input,...>] [--work <dir>] [--build-outputs <dir>]
  fast-artifact-bench compare <source dir> <downloaded dir>...
  fast-artifact-bench launchers
  fast-artifact-bench release <out dir> <platform>=<binary>...
  fast-artifact-bench mark <file> <name>
  fast-artifact-bench github --only <input,...> --work <dir> --machine <label> --runner <words>";

/// The repository the benchmark belongs to, as a whole path: the stock upload refuses a `path`
/// with `..` in it.
fn repo() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    dir.canonicalize().unwrap_or_else(|error| panic!("the repository {} is not there: {error}", dir.display()))
}

/// The target directory: `CARGO_TARGET_DIR`, else the repository's `target`.
fn target() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| repo().join("target"), PathBuf::from)
}

/// The command line.
#[derive(Debug, Default)]
struct Options {
    quick: bool,
    only: Option<Vec<String>>,
    pack_only: bool,
    network: Option<NetworkModel>,
    threads: Option<usize>,
    work: Option<PathBuf>,
    results: Option<PathBuf>,
    machine: Option<String>,
    runner: Option<String>,
    fast_artifact: Option<PathBuf>,
    build_outputs: Option<PathBuf>,
    readme: Option<PathBuf>,
    readme_file: Option<PathBuf>,
    flags: Vec<String>,
}

fn parse(args: &[String]) -> Result<Options, Error> {
    let mut options = Options { flags: args.to_vec(), ..Options::default() };
    let mut model = NetworkModel { down_mib_s: 17.0, up_mib_s: 33.0, connect_ms: 100 };
    let mut modelled = false;
    let mut at = 0;
    while at < args.len() {
        let flag = args[at].as_str();
        let mut value = || {
            at += 1;
            args.get(at).cloned().ok_or_else(|| Error::Usage(format!("{flag} needs a value\n{USAGE}")))
        };
        let number = |text: String| text.parse::<f64>().map_err(|_| Error::Usage(format!("{flag} takes a number, not {text}")));
        match flag {
            "--quick" => options.quick = true,
            "--pack-only" => options.pack_only = true,
            "--model-network" => modelled = true,
            "--only" => options.only = Some(value()?.split(',').map(str::to_owned).collect()),
            "--down-mib-s" => model.down_mib_s = number(value()?)?,
            "--up-mib-s" => model.up_mib_s = number(value()?)?,
            "--connect-ms" => model.connect_ms = number(value()?)? as u64,
            "--threads" => options.threads = Some(number(value()?)? as usize),
            "--work" => options.work = Some(value()?.into()),
            "--results" => options.results = Some(value()?.into()),
            "--machine" => options.machine = Some(value()?),
            "--runner" => options.runner = Some(value()?),
            "--fast-artifact" => options.fast_artifact = Some(value()?.into()),
            "--build-outputs" => options.build_outputs = Some(value()?.into()),
            "--readme" => options.readme = Some(value()?.into()),
            "--readme-file" => options.readme_file = Some(value()?.into()),
            _ => return Err(Error::Usage(format!("unknown argument {flag}\n{USAGE}"))),
        }
        at += 1;
    }
    if let Some(unknown) = options.only.iter().flatten().find(|name| !NAMES.contains(&name.as_str())) {
        return Err(Error::Usage(format!("no input is called {unknown}; the inputs are {}", NAMES.join(", "))));
    }
    options.network = modelled.then_some(model);
    if options.network.is_some() && options.pack_only {
        return Err(Error::Usage("--pack-only measures packing alone, with no network to model".to_owned()));
    }
    Ok(options)
}

/// The inputs' places, the work directory made and whole: the stock upload refuses a `path`
/// with `.` or `..` in it.
fn inputs_of(options: &Options) -> Result<Inputs, Error> {
    let work = options.work.clone().unwrap_or_else(|| target().join("bench"));
    std::fs::create_dir_all(&work).map_err(|source| Error::Io { what: "creating", path: work.clone(), source })?;
    let work = work.canonicalize().map_err(|source| Error::Io { what: "finding", path: work.clone(), source })?;
    Ok(Inputs {
        work,
        cap: options.quick.then_some(QUICK),
        build_outputs: options.build_outputs.clone().unwrap_or_else(|| target().join("release")),
    })
}

/// The inputs asked for, in run order.
fn chosen(options: &Options) -> Vec<&'static str> {
    NAMES.into_iter().filter(|name| options.only.as_ref().is_none_or(|only| only.iter().any(|o| o == name))).collect()
}

/// `fast-artifact` built in release, unless one is named.
fn fast_artifact(options: &Options) -> Result<PathBuf, Error> {
    if let Some(binary) = &options.fast_artifact {
        return binary.canonicalize().map_err(|source| Error::Io { what: "finding", path: binary.clone(), source });
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let status = Command::new(cargo)
        .current_dir(repo())
        .args(["build", "--release", "-p", "fast-artifact", "--bin", "fast-artifact"])
        .status()
        .map_err(|error| Error::Program(format!("cargo did not start: {error}")))?;
    if !status.success() {
        return Err(Error::Program(format!("building fast-artifact failed: {status}")));
    }
    Ok(target().join("release/fast-artifact"))
}

fn run(options: &Options) -> Result<(), Error> {
    let inputs = inputs_of(options)?;
    let node = stock::node_version().ok_or_else(|| Error::Program("`node` is not installed; the actions need it".to_owned()))?;
    let stock = Stock::fetch(&stock::store())?;
    let binary = fast_artifact(options)?;
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    let threads = options.threads.unwrap_or(cpus);
    let setup = Setup {
        machine: Machine::this(options.machine.clone(), cpus),
        node,
        stock: stock::PINNED.iter().map(|p| format!("actions/{}@{} {}", p.repo, p.tag, p.commit)).collect(),
        fast_artifact: results::version(&binary)?,
        revision: results::revision(&repo()),
        flags: options.flags.clone(),
        modelled_network: options.network.is_some(),
        network: options.network,
    };
    launcher::write(&repo())?;
    let tools = Tools {
        stock,
        fast_upload: Action::load(&repo().join("upload"))?,
        fast_download: Action::load(&repo().join("download"))?,
        fast_artifact: binary,
        measurer: std::env::current_exe().map_err(|error| Error::Program(format!("finding this program failed: {error}")))?,
    };
    let run_dir = inputs.work.join("run");
    let _ = std::fs::remove_dir_all(&run_dir);
    let lab = Lab::new(tools, &run_dir, setup.clone())?;
    let results_dir = options.results.clone().unwrap_or_else(|| repo().join("bench/results"));
    std::fs::create_dir_all(&results_dir).map_err(|source| Error::Io { what: "creating", path: results_dir.clone(), source })?;
    let stem = results_dir.join(&setup.machine.name);
    let (json, markdown) = (stem.with_extension("json"), stem.with_extension("md"));
    let mut rows: Vec<Row> = Vec::new();
    for name in chosen(options) {
        let dir = match inputs.get(name)? {
            Built::Ready(dir) => dir,
            Built::Skipped(why) => {
                eprintln!("{name}: skipped: {why}");
                continue;
            }
        };
        rows.extend(lab.run(name, &dir, options.pack_only, threads)?);
        results::write(&json, &rows)?;
        let json_name = json.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        std::fs::write(&markdown, report::report(&rows, &json_name)?).map_err(|source| Error::Io {
            what: "writing",
            path: markdown.clone(),
            source,
        })?;
    }
    if rows.is_empty() {
        return Err(Error::Usage("no input was run".to_owned()));
    }
    eprintln!("wrote {} and {}", json.display(), markdown.display());
    Ok(())
}

/// `--readme`: the README's benchmark block made from a results file.
fn readme(options: &Options, results_file: &Path) -> Result<(), Error> {
    let rows = results::read(results_file)?;
    let readme = options.readme_file.clone().unwrap_or_else(|| repo().join("bench/README.md"));
    let report = results_file.with_extension("md");
    let link = report.canonicalize().ok().and_then(|p| p.strip_prefix(repo().canonicalize().ok()?).ok().map(Path::to_path_buf));
    let link = link.unwrap_or(report).to_string_lossy().into_owned();
    let text = std::fs::read_to_string(&readme).map_err(|source| Error::Io { what: "reading", path: readme.clone(), source })?;
    let rewritten = report::rewrite_readme(&text, &report::headline(&rows, &link)?)?;
    std::fs::write(&readme, rewritten).map_err(|source| Error::Io { what: "writing", path: readme.clone(), source })?;
    eprintln!("rewrote the benchmark block of {}", readme.display());
    Ok(())
}

/// `compare`: checks downloaded directories against their source as the stock actions restore it.
fn compare(source: &Path, dests: &[String]) -> Result<(), Error> {
    let want = tree::expected(source)?;
    for dest in dests {
        if let Some(mismatch) = tree::compare(&want, Path::new(dest))? {
            return Err(Error::Mismatch { arm: dest.clone(), input: source.display().to_string(), mismatch });
        }
        println!("same as {}: {dest}, {} files", source.display(), want.len());
    }
    Ok(())
}

/// The numbers of the e2e job this runs in, written into the repository and onto the job's page.
fn published(options: &Options) -> Result<(), Error> {
    let (Some(only), Some(machine), Some(runner)) = (&options.only, &options.machine, &options.runner) else {
        return Err(Error::Usage(format!("github needs --only, --machine and --runner\n{USAGE}")));
    };
    let asked = github::Options {
        repo: repo(),
        work: inputs_of(options)?.work,
        inputs: only.clone(),
        machine: machine.clone(),
        runner: runner.clone(),
    };
    let table = github::report(&asked)?;
    println!("{table}");
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let path = PathBuf::from(summary);
        let mut page = std::fs::OpenOptions::new().append(true).create(true).open(&path).map_err(|source| Error::Io {
            what: "opening",
            path: path.clone(),
            source,
        })?;
        std::io::Write::write_all(&mut page, table.as_bytes()).map_err(|source| Error::Io { what: "writing", path, source })?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.first().map(String::as_str) {
        Some("measure") => return measure::main(&args[1..]),
        Some("launchers") => launcher::write(&repo()),
        Some("release") => match &args[1..] {
            [out, binaries @ ..] => binaries
                .iter()
                .map(|pair| pair.split_once('=').map(|(platform, file)| (platform.to_owned(), PathBuf::from(file))))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| Error::Usage(USAGE.to_owned()))
                .and_then(|binaries| launcher::release(&repo(), Path::new(out), &binaries)),
            [] => Err(Error::Usage(USAGE.to_owned())),
        },
        Some("mark") => match &args[1..] {
            [file, name] => github::mark(Path::new(file), name),
            _ => Err(Error::Usage(USAGE.to_owned())),
        },
        Some("github") => parse(&args[1..]).and_then(|options| published(&options)),
        Some("compare") => match &args[1..] {
            [source, dests @ ..] if !dests.is_empty() => compare(Path::new(source), dests),
            _ => Err(Error::Usage(USAGE.to_owned())),
        },
        Some("inputs") => parse(&args[1..]).and_then(|options| {
            let inputs = inputs_of(&options)?;
            for name in chosen(&options) {
                match inputs.get(name)? {
                    Built::Ready(dir) => println!("{name} {}", dir.display()),
                    Built::Skipped(why) => eprintln!("{name}: skipped: {why}"),
                }
            }
            Ok(())
        }),
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => parse(&args).and_then(|options| match &options.readme {
            Some(file) => readme(&options, file),
            None => run(&options),
        }),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mut text = error.to_string();
            let mut cause = std::error::Error::source(&error);
            while let Some(inner) = cause {
                text.push_str(&format!(": {inner}"));
                cause = inner.source();
            }
            eprintln!("fast-artifact-bench: {text}");
            ExitCode::FAILURE
        }
    }
}
