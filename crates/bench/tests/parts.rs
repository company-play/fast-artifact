//! The benchmark's parts: inputs from fixed seeds, the download check, the measuring child,
//! the report and the README block.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use bench::inputs::{Built, Inputs, write_log, write_random};
use bench::results::{Arm, Machine, NetworkModel, Packing, Row, Setup};
use bench::tree::{Mismatch, compare, expected};
use bench::{arms, report};
use sha2::{Digest, Sha256};

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("bench-parts-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn the_generated_inputs_are_the_same_bytes_every_time() {
    let mut log = Vec::new();
    write_log(&mut log, (1 << 20) + 3, 7).unwrap();
    assert_eq!(log.len(), (1 << 20) + 3, "exactly the size asked, the last line cut");
    assert!(log.starts_with(b"2026-12-13T09:00:01."), "{}", String::from_utf8_lossy(&log[..40]));
    let mut random = Vec::new();
    write_random(&mut random, (1 << 20) + 5, 0x5eed).unwrap();
    assert_eq!(random.len(), (1 << 20) + 5);
    assert_eq!(sha(&log), "083414f23bfbcc909632f898cdceb43a757e6082b83ee480304a5cdd3e48fe6c");
    assert_eq!(sha(&random), "92696f0088c314a4c0eb7fa07f3e4bd2e7e0e0e55e03aca84313ff64c587d4d7");
}

/// A source tree: files, a file over 1 MiB, a hidden file, a link to a file outside, an empty
/// directory.
fn source(root: &Path) -> PathBuf {
    let src = root.join("src");
    fs::create_dir_all(src.join("d")).unwrap();
    fs::create_dir_all(src.join("empty")).unwrap();
    fs::write(src.join("a.txt"), "a").unwrap();
    fs::write(src.join(".hidden"), "h").unwrap();
    fs::write(src.join("d/b.bin"), vec![5u8; 2 << 20]).unwrap();
    fs::write(root.join("outside.txt"), "reached through a link").unwrap();
    symlink(root.join("outside.txt"), src.join("link.txt")).unwrap();
    src
}

/// What the stock download leaves of `source`: plain files only.
fn restored(root: &Path) -> PathBuf {
    let dest = root.join("dest");
    fs::create_dir_all(dest.join("d")).unwrap();
    fs::write(dest.join("a.txt"), "a").unwrap();
    fs::write(dest.join(".hidden"), "h").unwrap();
    fs::write(dest.join("d/b.bin"), vec![5u8; 2 << 20]).unwrap();
    fs::write(dest.join("link.txt"), "reached through a link").unwrap();
    dest
}

#[test]
fn a_download_equals_its_source_with_links_followed_and_empty_directories_left_out() {
    let root = scratch("equal");
    let want = expected(&source(&root)).unwrap();
    assert_eq!(want.keys().collect::<Vec<_>>(), [".hidden", "a.txt", "d/b.bin", "link.txt"]);
    assert_eq!(compare(&want, &restored(&root)).unwrap(), None);
}

#[test]
fn the_first_difference_is_named() {
    type Change = fn(&Path);
    let cases: [(&str, Change); 5] = [
        ("byte", |dest| {
            let mut data = vec![5u8; 2 << 20];
            data[1_500_000] = 6;
            fs::write(dest.join("d/b.bin"), data).unwrap();
        }),
        ("missing", |dest| fs::remove_file(dest.join("a.txt")).unwrap()),
        ("extra", |dest| fs::write(dest.join("d/extra"), "x").unwrap()),
        ("size", |dest| fs::write(dest.join("a.txt"), "ab").unwrap()),
        ("link", |dest| {
            fs::remove_file(dest.join("link.txt")).unwrap();
            symlink(dest.join("a.txt"), dest.join("link.txt")).unwrap();
        }),
    ];
    let mut found = BTreeMap::new();
    for (name, change) in cases {
        let root = scratch(&format!("differ-{name}"));
        let want = expected(&source(&root)).unwrap();
        let dest = restored(&root);
        change(&dest);
        found.insert(name, compare(&want, &dest).unwrap());
    }
    assert_eq!(found["byte"], Some(Mismatch::Bytes { path: "d/b.bin".to_owned(), at: 1 << 20 }));
    assert_eq!(found["missing"], Some(Mismatch::Missing("a.txt".to_owned())));
    assert_eq!(found["extra"], Some(Mismatch::Extra("d/extra".to_owned())));
    assert_eq!(found["size"], Some(Mismatch::Size { path: "a.txt".to_owned(), want: 1, got: 2 }));
    assert_eq!(found["link"], Some(Mismatch::NotAFile("link.txt".to_owned())));
    assert_eq!(found["byte"].as_ref().unwrap().to_string(), "d/b.bin differs from byte 1048576 on");
}

#[test]
fn a_copied_input_stops_at_its_cap_drops_dangling_links_and_is_built_once() {
    let root = scratch("copy");
    let from = root.join("from");
    fs::create_dir_all(from.join("d")).unwrap();
    for (name, text) in [("a", "aaaa"), ("b", "bbbb"), ("c", "cccc"), ("d/e", "eeee")] {
        fs::write(from.join(name), text).unwrap();
    }
    symlink("nowhere", from.join("aa-dead")).unwrap();
    symlink("a", from.join("alive")).unwrap();
    let inputs = Inputs { work: root.join("work"), cap: Some(10), build_outputs: from.clone() };
    let Built::Ready(dir) = inputs.get("build-outputs").unwrap() else { panic!("build-outputs is made from a directory") };
    assert_eq!(dir, root.join("work/inputs-quick/build-outputs"));
    let mut names: Vec<String> =
        fs::read_dir(dir.join("release")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["a", "alive", "b"], "c would pass 10 bytes; the dangling link is dropped");
    assert!(fs::symlink_metadata(dir.join("release/alive")).unwrap().is_symlink());
    fs::write(from.join("a"), "changed").unwrap();
    assert_eq!(inputs.get("build-outputs").unwrap(), Built::Ready(dir.clone()));
    assert_eq!(fs::read_to_string(dir.join("release/a")).unwrap(), "aaaa", "an input there is not built again");
    assert!(!root.join("work/inputs-quick/build-outputs.partial").exists());

    let missing = Inputs { build_outputs: root.join("nothing"), work: root.join("work2"), cap: None };
    assert!(matches!(missing.get("build-outputs").unwrap(), Built::Skipped(_)));
    assert!(missing.get("no-such-input").unwrap_err().to_string().starts_with("no input is called no-such-input"));
    if !cfg!(target_os = "linux") {
        assert!(matches!(missing.get("file-4k").unwrap(), Built::Skipped(why) if why.contains("Linux only")));
    }
}

#[test]
fn packing_settings_cover_levels_threads_and_chunks() {
    let short = |settings: Vec<Packing>| settings.iter().map(|p| (p.level, p.threads, p.chunk_kib)).collect::<Vec<_>>();
    assert_eq!(short(arms::packings("log", 2)), [(6, 2, 4096), (7, 2, 4096), (8, 2, 4096), (9, 2, 4096), (7, 1, 4096)]);
    assert_eq!(
        short(arms::packings("one-tar", 4)),
        [
            (6, 4, 4096),
            (7, 4, 4096),
            (8, 4, 4096),
            (9, 4, 4096),
            (7, 1, 4096),
            (7, 2, 4096),
            (7, 4, 1024),
            (7, 4, 16384),
            (10, 4, 4096),
            (12, 4, 4096)
        ]
    );
}

#[test]
fn the_measuring_child_reports_time_and_exits_as_its_program() {
    let root = scratch("measure");
    for (program, code) in [("true", Some(0)), ("false", Some(1)), ("no-such-program-here", Some(127))] {
        let report = root.join(format!("{program}.json"));
        let status =
            Command::new(env!("CARGO_BIN_EXE_fast-artifact-bench")).arg("measure").arg(&report).arg("--").arg(program).status().unwrap();
        assert_eq!(status.code(), code, "{program}");
        if code == Some(127) {
            assert!(!report.exists());
            continue;
        }
        let measured = bench::measure::read(&report).unwrap();
        assert!(measured.seconds > 0.0 && measured.seconds < 10.0);
        assert!(measured.peak_rss_bytes.is_some_and(|bytes| bytes > 100_000), "{measured:?}");
    }
}

fn setup(network: Option<NetworkModel>) -> Setup {
    Setup {
        machine: Machine {
            name: "c3-standard-4".to_owned(),
            cpu: "Intel(R) Xeon(R) Platinum 8481C CPU @ 2.70GHz".to_owned(),
            cpus: 4,
            memory_bytes: 16 << 30,
            os: "Ubuntu 24.04.1 LTS, Linux 6.8.0".to_owned(),
        },
        node: "v24.11.0".to_owned(),
        stock: vec![
            "actions/upload-artifact@v7.0.2 cf430e030ddbb5b0abf93d22962f4752f3646cd9".to_owned(),
            "actions/download-artifact@v8.0.2 9000827ccba6bdab643e8b6fd33ac0654aef8333".to_owned(),
        ],
        fast_artifact: "fast-artifact 0.1.0".to_owned(),
        revision: "abc123".to_owned(),
        flags: vec![],
        modelled_network: network.is_some(),
        network,
    }
}

/// Two inputs, every upload and download arm.
fn rows(network: Option<NetworkModel>) -> Vec<Row> {
    let mut rows = Vec::new();
    let inputs = [
        ("node-modules", 19_907, 584_000_000, [27.35, 3.62, 20.0, 4.0, 19.5, 2.5], (182_550_528, 181_000_000)),
        ("log", 1, 512 << 20, [12.72, 2.49, 6.0, 1.5, 5.9, 1.2], (100 << 20, 90 << 20)),
    ];
    let arms = [
        Arm::UploadStock,
        Arm::UploadFast,
        Arm::DownloadStockOfStock,
        Arm::DownloadFastOfStock,
        Arm::DownloadStockOfFast,
        Arm::DownloadFastOfFast,
    ];
    for (input, files, input_bytes, seconds, (stock, fast)) in inputs {
        for (arm, seconds) in arms.into_iter().zip(seconds) {
            let of_fast = matches!(arm, Arm::UploadFast | Arm::DownloadStockOfFast | Arm::DownloadFastOfFast);
            rows.push(Row {
                input: input.to_owned(),
                files,
                input_bytes,
                arm,
                packing: None,
                seconds,
                artifact_bytes: Some(if of_fast { fast } else { stock }),
                peak_rss_bytes: Some(100 << 20),
                setup: setup(network),
            });
        }
    }
    rows
}

#[test]
fn the_headline_tables_are_made_from_the_rows() {
    let headline = report::headline(&rows(None), "bench/results/c3-standard-4.md").unwrap();
    for line in [
        "| `node_modules`, 19,907 files | 556.9 | 27.35 s | 3.62 s | **7.6x** | 174.1 | 172.6 | 0.8% |",
        "| One 512 MiB build log | 512.0 | 12.72 s | 2.49 s | **5.1x** | 100.0 | 90.00 | 10.0% |",
        "| `node_modules`, 19,907 files | 20.00 s | 4.00 s | 19.50 s | 2.50 s | **8.0x** |",
        "| One 512 MiB build log | 6.00 s | 1.50 s | 5.90 s | 1.20 s | **5.0x** |",
        "Measured on `c3-standard-4`: Intel(R) Xeon(R) Platinum 8481C CPU @ 2.70GHz, 4 CPUs, 16 GiB, Ubuntu 24.04.1 LTS, Linux 6.8.0; Node 24.11.0; fast-artifact 0.1.0 at `abc123`; one run per cell.",
        "- **Upload** is 5.1 to 7.6 times faster, and its artifacts are 0.8 to 10.0% smaller.",
        "- Peak memory, packing settings where run, and the rows are in [bench/results/c3-standard-4.md](bench/results/c3-standard-4.md).",
    ] {
        assert!(headline.lines().any(|said| said == line), "missing line:\n{line}\nin:\n{headline}");
    }
    assert!(headline.contains("- **Download** is 5.0 to 8.0 times faster."));
    assert!(headline.contains("the network is free"));
    let full = report::report(&rows(None), "c3-standard-4.json").unwrap();
    assert!(full.starts_with("# fast-artifact against the stock actions\n"));
    assert!(full.contains("## Peak memory") && full.contains("| `node_modules`, 19,907 files | 100.0 | 100.0 | 100.0 | 100.0 |"));
}

#[test]
fn modelled_rows_say_so() {
    let model = NetworkModel { down_mib_s: 17.0, up_mib_s: 33.0, connect_ms: 100 };
    let headline = report::headline(&rows(Some(model)), "r.md").unwrap();
    assert!(headline.contains("**Modelled network.**") && headline.contains("17 MiB/s down and 33 MiB/s up a connection, 100 ms"));
    assert!(
        report::report(&rows(Some(model)), "r.json").unwrap().starts_with("# fast-artifact against the stock actions (modelled network)\n")
    );
}

#[test]
fn a_packing_run_heads_with_its_default_against_the_stock_upload() {
    let mut rows: Vec<Row> = rows(None).into_iter().filter(|row| row.arm == Arm::UploadStock).collect();
    let template = rows[1].clone();
    rows.push(Row {
        arm: Arm::PackFast,
        packing: Some(Packing { level: 7, threads: 4, chunk_kib: 4096 }),
        seconds: 2.49,
        artifact_bytes: Some(90 << 20),
        peak_rss_bytes: None,
        ..template
    });
    let headline = report::headline(&rows, "r.md").unwrap();
    assert!(headline.contains("| One 512 MiB build log | 512.0 | 12.72 s | 100.0 | 2.49 s | 90.00 | 5.1x | 10.00% |"), "{headline}");
    assert!(!headline.contains("### Upload"));
}

const README: &str = "# Title\n\nIntro.\n\n## Benchmarks\n\n<!-- bench:start -->\nOld numbers.\n<!-- bench:end -->\n\n## Usage\n\nRest.\n";

#[test]
fn the_readme_block_is_replaced_and_nothing_else() {
    let once = report::rewrite_readme(README, "New numbers.\n").unwrap();
    assert_eq!(
        once,
        "# Title\n\nIntro.\n\n## Benchmarks\n\n<!-- bench:start -->\n\nNew numbers.\n\n<!-- bench:end -->\n\n## Usage\n\nRest.\n"
    );
    assert_eq!(report::rewrite_readme(&once, "New numbers.\n").unwrap(), once, "rewriting again changes nothing");
}

#[test]
fn a_readme_without_one_ordered_block_is_refused() {
    for broken in [
        README.replace("<!-- bench:end -->", ""),
        README.replace("<!-- bench:start -->", ""),
        format!("{README}<!-- bench:start -->\n"),
        "<!-- bench:end -->\nx\n<!-- bench:start -->\n".to_owned(),
    ] {
        let error = report::rewrite_readme(&broken, "x").unwrap_err().to_string();
        assert!(error.starts_with("the README"), "{error}");
    }
}
