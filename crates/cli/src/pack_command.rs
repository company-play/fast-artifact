//! `fast-artifact pack <dir> <out.zip|-> [level] [threads] [chunk KiB]`: the packer alone, for
//! `bench/bench.sh`. It prints one JSON line of what it did.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use pack::{Entry, Options, pack};
use zipfmt::Meta;

/// Runs `pack` with the command line `args`, the program name first.
pub fn run(args: &[String]) -> ExitCode {
    if args.len() < 4 || args[1] != "pack" {
        eprintln!("usage: fast-artifact pack <dir> <out.zip|-> [level] [threads] [chunk KiB]");
        return ExitCode::from(2);
    }
    let number = |at: usize, default: usize| args.get(at).map_or(default, |text| text.parse().expect("a number"));
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let options = Options { level: number(4, 6) as u8, threads: number(5, cores), chunk: number(6, 4096) << 10 };
    let root = Path::new(&args[2]);
    let mut entries = Vec::new();
    if let Err(error) = walk(root, "", &mut entries) {
        eprintln!("listing {} failed: {error}", root.display());
        return ExitCode::FAILURE;
    }
    let out: Box<dyn Write> = if args[3] == "-" {
        Box::new(io::sink())
    } else {
        Box::new(BufWriter::with_capacity(1 << 20, File::create(&args[3]).expect("the output file")))
    };
    let started = Instant::now();
    match pack(&entries, options, out) {
        Ok((packed, _)) => {
            let secs = started.elapsed().as_secs_f64();
            println!(
                "{{\"level\": {}, \"threads\": {}, \"chunk_kib\": {}, \"secs\": {secs:.3}, \"raw\": {}, \"zip\": {}, \"stored\": {}, \"entries\": {}, \"mb_s\": {:.1}}}",
                options.level,
                options.threads,
                options.chunk >> 10,
                packed.raw,
                packed.bytes,
                packed.stored,
                packed.entries,
                packed.raw as f64 / 1_048_576.0 / secs
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("packing failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Lists `dir` in name order: every file, and every directory that holds nothing.
fn walk(dir: &Path, prefix: &str, entries: &mut Vec<Entry>) -> io::Result<()> {
    let mut names: Vec<_> = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?.into_iter().map(|e| e.file_name()).collect();
    names.sort();
    if names.is_empty() && !prefix.is_empty() {
        let meta = fs::metadata(dir)?;
        entries.push(Entry { meta: Meta { name: prefix.to_owned(), mode: meta.mode(), mtime: meta.mtime() }, source: None, size: 0 });
    }
    for name in names {
        let path = dir.join(&name);
        let name = format!("{prefix}{}", name.to_string_lossy());
        let Ok(meta) = fs::metadata(&path) else { continue };
        if meta.is_dir() {
            walk(&path, &format!("{name}/"), entries)?;
        } else if meta.is_file() {
            entries.push(Entry { meta: Meta { name, mode: meta.mode(), mtime: meta.mtime() }, source: Some(path), size: meta.len() });
        }
    }
    Ok(())
}
