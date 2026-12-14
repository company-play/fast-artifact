//! Times one unpack of a local zip: `time <zip> <dest> [inflate threads] [connections] [span KiB]`.

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use unpack::{FileRanges, Options, unpack};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: time <zip> <dest> [inflate threads] [connections] [span KiB]");
        return ExitCode::from(2);
    }
    let number = |at: usize, default: usize| args.get(at).map_or(Some(default), |text| text.parse().ok());
    let defaults = Options::default();
    let (Some(inflate_threads), Some(connections), Some(span_kib)) =
        (number(3, defaults.inflate_threads), number(4, defaults.connections), number(5, defaults.span_bytes >> 10))
    else {
        eprintln!("the counts are numbers");
        return ExitCode::from(2);
    };
    let options = Options { connections, span_bytes: span_kib << 10, inflate_threads };
    let source = match FileRanges::open(Path::new(&args[1])) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("opening {} failed: {error}", args[1]);
            return ExitCode::FAILURE;
        }
    };
    let started = Instant::now();
    match unpack(&source, Path::new(&args[2]), options) {
        Ok(unpacked) => {
            let secs = started.elapsed().as_secs_f64();
            println!(
                "{{\"inflate_threads\": {inflate_threads}, \"connections\": {connections}, \"span_kib\": {span_kib}, \"secs\": {secs:.3}, \"files\": {}, \"bytes\": {}, \"zip_mb_s\": {:.0}, \"out_mb_s\": {:.0}, \"digest\": \"{}\"}}",
                unpacked.files,
                unpacked.bytes,
                source_len(&args[1]) as f64 / 1e6 / secs,
                unpacked.bytes as f64 / 1e6 / secs,
                unpacked.digest
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("unpacking failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn source_len(path: &str) -> u64 {
    std::fs::metadata(path).map_or(0, |meta| meta.len())
}
