//! The Markdown made from a run's rows: the full report, and the headline block the README
//! carries between [`START`] and [`END`], so no number in either is typed by hand.

use std::fmt::Write as _;

use crate::Error;
use crate::arms::inputs_of;
use crate::results::{Arm, Packing, Row, Setup};

/// The line before the README's benchmark block.
pub const START: &str = "<!-- bench:start -->";

/// The line after the README's benchmark block.
pub const END: &str = "<!-- bench:end -->";

/// `digits` with a comma between each group of three from the right.
fn grouped(digits: &str) -> String {
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// MiB with a thousands separator: one decimal from 100 up, two below.
fn mib(bytes: u64) -> String {
    let value = bytes as f64 / 1_048_576.0;
    let text = if value >= 100.0 { format!("{value:.1}") } else { format!("{value:.2}") };
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    format!("{}.{fraction}", grouped(whole))
}

/// A count with a thousands separator.
pub(crate) fn count(n: u64) -> String {
    grouped(&n.to_string())
}

/// A round size in words: `4 KiB`, `64 MiB`, `1 GiB`, else MiB.
fn size_words(bytes: u64) -> String {
    for (unit, shift) in [("GiB", 30), ("MiB", 20), ("KiB", 10)] {
        if bytes >= 1 << shift && bytes.is_multiple_of(1 << shift) {
            return format!("{} {unit}", bytes >> shift);
        }
    }
    format!("{} MiB", mib(bytes))
}

fn secs(seconds: f64) -> String {
    format!("{seconds:.2} s")
}

/// How many times faster `fast` is than `stock`.
fn faster(stock: f64, fast: f64) -> f64 {
    stock / fast.max(0.001)
}

/// How much smaller `fast` is than `stock`, in percent.
pub(crate) fn smaller(stock: u64, fast: u64) -> f64 {
    if stock == 0 { 0.0 } else { (stock as f64 - fast as f64) * 100.0 / stock as f64 }
}

/// The input's name in tables.
fn describe(row: &Row) -> String {
    match row.input.as_str() {
        "node-modules" => format!("`node_modules`, {} files", count(row.files)),
        "system-tree" => format!("System tree, {} files, links followed", count(row.files)),
        "one-tar" => format!("One {} tar", size_words(row.input_bytes)),
        "build-outputs" => format!("Rust build outputs, {} files", count(row.files)),
        "playwright" => format!("Playwright report, {} files", count(row.files)),
        "diagnostics" => format!("Playwright report and test log, {} files", count(row.files)),
        "docker-image" => format!("`docker save` of Node's image, one {} tar", size_words(row.input_bytes)),
        "rust-target" => format!("bat's `target/release`, {} files", count(row.files)),
        "log" => format!("One {} build log", size_words(row.input_bytes)),
        "random" => format!("{} of random bytes", size_words(row.input_bytes)),
        other if other.starts_with("file-") => format!("One {} file", size_words(row.input_bytes)),
        other => format!("`{other}`, {} files", count(row.files)),
    }
}

/// The row of `input` for `arm`, packing rows aside.
fn find<'a>(rows: &'a [Row], input: &str, arm: Arm) -> Option<&'a Row> {
    rows.iter().find(|row| row.input == input && row.arm == arm && row.packing.is_none())
}

/// The packing row of `input` at `packing`.
fn find_packing<'a>(rows: &'a [Row], input: &str, packing: Packing) -> Option<&'a Row> {
    rows.iter().find(|row| row.input == input && row.packing == Some(packing))
}

/// The smallest and largest of `values`, or `None` when there are none.
fn range(values: impl IntoIterator<Item = f64>) -> Option<(f64, f64)> {
    values
        .into_iter()
        .fold(None, |span, value| Some(span.map_or((value, value), |(low, high): (f64, f64)| (low.min(value), high.max(value)))))
}

/// The machine and tools in one sentence.
fn measured_on(setup: &Setup) -> String {
    let machine = &setup.machine;
    format!(
        "Measured on `{}`: {}, {} CPUs, {:.0} GiB, {}; Node {}; fast-artifact {} at `{}`; one run per cell.",
        machine.name,
        machine.cpu,
        machine.cpus,
        machine.memory_bytes as f64 / (1u64 << 30) as f64,
        machine.os,
        setup.node.trim_start_matches('v'),
        setup.fast_artifact.trim_start_matches("fast-artifact "),
        setup.revision
    )
}

/// What the network was, in one paragraph.
fn network_text(setup: &Setup) -> String {
    match &setup.network {
        None => "The stand-in serves on loopback, so the network is free: the times are reading, \
                 compressing, hashing, zip handling, unpacking and writing, with the actions' own \
                 start-up."
            .to_owned(),
        Some(model) => format!(
            "**Modelled network.** The stand-in paces every connection as one from a 4-CPU runner to \
             GitHub's artifact store measured: {} MiB/s down and {} MiB/s up a connection, {} ms to \
             open one. The rows are modelled, not taken against GitHub.",
            model.down_mib_s, model.up_mib_s, model.connect_ms
        ),
    }
}

/// The opening paragraph: what is measured.
fn what_text(setup: &Setup, rows: &[Row]) -> String {
    let stock =
        setup.stock.iter().map(|action| format!("`{}`", action.split(' ').next().unwrap_or(action))).collect::<Vec<_>>().join(" and ");
    let mut text = format!(
        "Whole steps as a runner runs them: the stock actions themselves ({stock}, unmodified) \
         against fast-artifact's two actions, each started by Node with the step's inputs and \
         pointed at a local stand-in for GitHub's artifact service. Both sides upload with their \
         defaults (`compression-level` 6), hidden files included."
    );
    if rows.iter().any(|row| row.arm == Arm::PackFast) {
        text.push_str(
            " Packing rows time fast-artifact's packer alone, writing to nowhere; the stock action's zip \
             code cannot be run alone, so its side is its whole upload to the stand-in on loopback.",
        );
    }
    text
}

/// The upload table.
fn upload_table(rows: &[Row]) -> String {
    let mut out = String::from(
        "| Input | Size, MiB | Stock | fast-artifact | Faster | Artifact: stock, MiB | Artifact: fast-artifact, MiB | Smaller |\n\
         |---|---:|---:|---:|---:|---:|---:|---:|\n",
    );
    for input in inputs_of(rows) {
        let (Some(stock), Some(fast)) = (find(rows, &input, Arm::UploadStock), find(rows, &input, Arm::UploadFast)) else { continue };
        let (stock_size, fast_size) = (stock.artifact_bytes.unwrap_or(0), fast.artifact_bytes.unwrap_or(0));
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | **{:.1}x** | {} | {} | {:.1}% |",
            describe(stock),
            mib(stock.input_bytes),
            secs(stock.seconds),
            secs(fast.seconds),
            faster(stock.seconds, fast.seconds),
            mib(stock_size),
            mib(fast_size),
            smaller(stock_size, fast_size)
        );
    }
    out
}

/// The download table: all four pairings, and fast-artifact on its own artifact against stock on
/// its own.
fn download_table(rows: &[Row]) -> String {
    let mut out = String::from(
        "| Input | Stock of stock | fast-artifact of stock | Stock of fast-artifact | fast-artifact of fast-artifact | Faster |\n\
         |---|---:|---:|---:|---:|---:|\n",
    );
    for input in inputs_of(rows) {
        let found: Vec<&Row> = Arm::DOWNLOADS.iter().filter_map(|arm| find(rows, &input, *arm)).collect();
        let [stock, fast_of_stock, stock_of_fast, fast] = found[..] else { continue };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | **{:.1}x** |",
            describe(stock),
            secs(stock.seconds),
            secs(fast_of_stock.seconds),
            secs(stock_of_fast.seconds),
            secs(fast.seconds),
            faster(stock.seconds, fast.seconds)
        );
    }
    out
}

/// Peak memory of every step.
fn memory_table(rows: &[Row]) -> String {
    let arms = [Arm::UploadStock, Arm::UploadFast, Arm::DownloadStockOfStock, Arm::DownloadFastOfFast];
    let mut out = String::from(
        "| Input | Stock upload | fast-artifact upload | Stock download | fast-artifact download |\n|---|---:|---:|---:|---:|\n",
    );
    for input in inputs_of(rows) {
        let cells: Vec<String> = arms
            .iter()
            .map(|arm| find(rows, &input, *arm).and_then(|row| row.peak_rss_bytes).map_or_else(|| "n/a".to_owned(), mib))
            .collect();
        if cells.iter().all(|cell| cell == "n/a") {
            continue;
        }
        let Some(any) = rows.iter().find(|row| row.input == input) else { continue };
        let _ = writeln!(out, "| {} | {} |", describe(any), cells.join(" | "));
    }
    out
}

/// A packing setting.
fn at(level: u8, threads: usize, chunk_kib: usize) -> Packing {
    Packing { level, threads, chunk_kib }
}

/// The most threads packing rows used, and the inputs packed at the default setting on them.
fn packed(rows: &[Row]) -> (usize, Vec<String>) {
    let all = rows.iter().filter_map(|row| row.packing).map(|p| p.threads).max().unwrap_or(1);
    let packed = inputs_of(rows).into_iter().filter(|input| find_packing(rows, input, at(7, all, 4096)).is_some()).collect();
    (all, packed)
}

/// The packer at the default setting against the stock upload.
fn packing_default(rows: &[Row]) -> String {
    let (all, packed) = packed(rows);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "### Packing: default against default\n\n\
         fast-artifact at level 7 (what the stock default, zlib's 6, runs as) on {all} threads, to nowhere; \
         stock is its whole upload to the stand-in on loopback.\n\n\
         | Input | Size, MiB | Stock upload | Stock zip, MiB | Packing | Zip, MiB | Faster | Smaller |\n\
         |---|---:|---:|---:|---:|---:|---:|---:|"
    );
    for input in &packed {
        let (Some(stock), Some(ours)) = (find(rows, input, Arm::UploadStock), find_packing(rows, input, at(7, all, 4096))) else {
            continue;
        };
        let (stock_size, our_size) = (stock.artifact_bytes.unwrap_or(0), ours.artifact_bytes.unwrap_or(0));
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {:.1}x | {:.2}% |",
            describe(stock),
            mib(stock.input_bytes),
            secs(stock.seconds),
            mib(stock_size),
            secs(ours.seconds),
            mib(our_size),
            faster(stock.seconds, ours.seconds),
            smaller(stock_size, our_size)
        );
    }
    out
}

/// The packer's levels, threads and chunk sizes.
fn packing_details(rows: &[Row]) -> String {
    let (all, packed) = packed(rows);
    let mut out = String::new();
    let levels = [6u8, 7, 8, 9, 10, 12];
    let _ = writeln!(
        out,
        "### Levels\n\nOn {all} threads: how many times faster than the stock upload, and how much smaller.\n\n\
         | Input | {} |\n|---|{}",
        levels.iter().map(|level| format!("Level {level}")).collect::<Vec<_>>().join(" | "),
        "---|".repeat(levels.len())
    );
    for input in &packed {
        let Some(stock) = find(rows, input, Arm::UploadStock) else { continue };
        let cells: Vec<String> = levels
            .iter()
            .map(|level| {
                find_packing(rows, input, at(*level, all, 4096)).map_or_else(
                    || "not run".to_owned(),
                    |row| {
                        let size = smaller(stock.artifact_bytes.unwrap_or(0), row.artifact_bytes.unwrap_or(0));
                        format!("{:.1}x, {:.2}%", faster(stock.seconds, row.seconds), -size)
                    },
                )
            })
            .collect();
        let _ = writeln!(out, "| {} | {} |", describe(stock), cells.join(" | "));
    }
    let threads: Vec<usize> =
        [1, 2, all].into_iter().filter(|t| *t <= all).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let _ = writeln!(
        out,
        "\n### Threads\n\nLevel 7; seconds.\n\n| Input | Stock upload | {} |\n|---|---:|{}",
        threads.iter().map(|t| format!("{t} thread{}", if *t == 1 { "" } else { "s" })).collect::<Vec<_>>().join(" | "),
        "---:|".repeat(threads.len())
    );
    for input in &packed {
        let Some(stock) = find(rows, input, Arm::UploadStock) else { continue };
        let cells: Vec<String> = threads
            .iter()
            .map(|t| find_packing(rows, input, at(7, *t, 4096)).map_or_else(|| "n/a".to_owned(), |row| format!("{:.2}", row.seconds)))
            .collect();
        let _ = writeln!(out, "| {} | {:.2} | {} |", describe(stock), stock.seconds, cells.join(" | "));
    }
    let chunked: Vec<&String> = packed.iter().filter(|input| find_packing(rows, input, at(7, all, 1024)).is_some()).collect();
    if !chunked.is_empty() {
        let chunks = [1024usize, 4096, 16384];
        let _ = writeln!(
            out,
            "\n### Chunk size\n\nLevel 7 on {all} threads; seconds and MiB.\n\n| Input | 1 MiB | 4 MiB | 16 MiB |\n|---|---:|---:|---:|"
        );
        for input in chunked {
            let cells: Vec<String> = chunks
                .iter()
                .map(|chunk| {
                    find_packing(rows, input, at(7, all, *chunk))
                        .map_or_else(|| "n/a".to_owned(), |row| format!("{:.2} s, {}", row.seconds, mib(row.artifact_bytes.unwrap_or(0))))
                })
                .collect();
            let Some(any) = rows.iter().find(|row| &row.input == input) else { continue };
            let _ = writeln!(out, "| {} | {} |", describe(any), cells.join(" | "));
        }
    }
    out
}

/// The short notes under the headline tables, from the numbers.
fn notes(rows: &[Row], report_link: &str) -> String {
    let mut out = String::new();
    let uploads: Vec<(f64, f64)> = inputs_of(rows)
        .iter()
        .filter_map(|input| {
            let (stock, fast) = (find(rows, input, Arm::UploadStock)?, find(rows, input, Arm::UploadFast)?);
            Some((faster(stock.seconds, fast.seconds), smaller(stock.artifact_bytes?, fast.artifact_bytes?)))
        })
        .collect();
    if let (Some((low, high)), Some((small, large))) = (range(uploads.iter().map(|u| u.0)), range(uploads.iter().map(|u| u.1))) {
        let _ =
            writeln!(out, "- **Upload** is {low:.1} to {high:.1} times faster, and its artifacts are {small:.1} to {large:.1}% smaller.");
    }
    let downloads = range(inputs_of(rows).iter().filter_map(|input| {
        Some(faster(find(rows, input, Arm::DownloadStockOfStock)?.seconds, find(rows, input, Arm::DownloadFastOfFast)?.seconds))
    }));
    if let Some((low, high)) = downloads {
        let _ = writeln!(
            out,
            "- **Download** is {low:.1} to {high:.1} times faster. Either download reads either artifact; every \
             pairing gave back files identical to the source."
        );
    }
    let _ = writeln!(out, "- Peak memory, packing settings where run, and the rows are in [{report_link}]({report_link}).");
    out
}

/// The README's benchmark block: what is measured, the machine, the upload and download tables
/// (or the packing table for a packing run) and short notes. `report_link` is the full report's
/// path from the repository root.
pub fn headline(rows: &[Row], report_link: &str) -> Result<String, Error> {
    let setup = &rows.first().ok_or_else(|| Error::Readme("the results file holds no rows".to_owned()))?.setup;
    let mut out = String::new();
    let _ = writeln!(out, "{}\n\n{}\n", what_text(setup, rows), network_text(setup));
    if rows.iter().any(|row| row.arm == Arm::UploadFast) {
        let _ = writeln!(out, "### Upload\n\n{}", upload_table(rows));
        let _ = writeln!(
            out,
            "### Download\n\nEach artifact downloaded by each action. \"Faster\" is fast-artifact's download of its own artifact against the stock download of the stock artifact.\n\n{}",
            download_table(rows)
        );
    } else {
        let _ = writeln!(out, "{}", packing_default(rows));
    }
    let _ = writeln!(out, "{}\n\n{}", measured_on(setup), notes(rows, report_link).trim_end());
    Ok(out)
}

/// The full report of a run.
pub fn report(rows: &[Row], json_name: &str) -> Result<String, Error> {
    let setup = &rows.first().ok_or_else(|| Error::Readme("the run has no rows".to_owned()))?.setup;
    let mut out = String::new();
    let title = if setup.network.is_some() { " (modelled network)" } else { "" };
    let _ = writeln!(out, "# fast-artifact against the stock actions{title}\n");
    let _ = writeln!(out, "{}\n\n{}\n\n{}\n", what_text(setup, rows), network_text(setup), measured_on(setup));
    let _ = writeln!(
        out,
        "Stock actions: {}.\nFlags: `{}`. Sizes are MiB. The raw rows are in `{json_name}`.\n",
        setup.stock.join(", "),
        setup.flags.join(" ")
    );
    if rows.iter().any(|row| row.arm == Arm::UploadFast) {
        let _ = writeln!(out, "## Upload\n\n{}", upload_table(rows));
        let _ = writeln!(out, "## Download\n\n{}", download_table(rows));
        let _ = writeln!(
            out,
            "## Peak memory\n\nThe largest resident memory of the step's processes (Node and, for fast-artifact, the binary it starts), MiB.\n\n{}",
            memory_table(rows)
        );
    }
    if rows.iter().any(|row| row.arm == Arm::PackFast) {
        let _ = writeln!(out, "## Packing\n\n{}\n{}", packing_default(rows), packing_details(rows));
    }
    Ok(out.trim_end().to_owned() + "\n")
}

/// `readme` with the text between [`START`] and [`END`] replaced by `block`; everything else is
/// left as it is. Fails when the markers are missing, doubled or out of order.
pub fn rewrite_readme(readme: &str, block: &str) -> Result<String, Error> {
    rewrite_block(readme, (START, END), block)
}

/// `text` with what lies between the two `marks` replaced by `block`; everything else is left as
/// it is. Fails when a mark is missing, doubled or out of order.
pub fn rewrite_block(text: &str, marks: (&str, &str), block: &str) -> Result<String, Error> {
    let (first, last) = marks;
    let (Some(start), Some(end)) = (text.find(first), text.find(last)) else {
        return Err(Error::Readme(format!("the file has no `{first}` ... `{last}` block")));
    };
    if text.matches(first).count() != 1 || text.matches(last).count() != 1 || end < start {
        return Err(Error::Readme(format!("the file must hold one `{first}` and then one `{last}`")));
    }
    let before = &text[..start + first.len()];
    let after = &text[end..];
    Ok(format!("{before}\n\n{}\n\n{after}", block.trim()))
}
