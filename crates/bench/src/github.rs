//! One job of the `e2e` workflow made into the published numbers: the results file, the table of
//! `bench/README.md`, and the README's chart with its text.
//!
//! GitHub records a step's time to the second, so the job takes its own: before every measured
//! step and after the last, a step that only writes the clock to a file ([`mark`]). A step's time
//! is from its mark to the next one: the step whole, with the runner's work between steps, which
//! both sides pay alike. The mark called [`NOTHING`] has no step after it, so its time is what two
//! marks cost back to back.
//!
//! The report runs as the job's last step: times from the marks, artifact sizes as GitHub lists
//! them for the run, the inputs counted where the job built them. A mark that is missing fails it.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::inputs::{IMAGE_NAME, RUST_NAME, RUST_TAG};
use crate::results::Machine;
use crate::{Error, io, report, tree};

/// The line before the numbers in `bench/README.md`.
pub const START: &str = "<!-- github:start -->";

/// The line after them.
pub const END: &str = "<!-- github:end -->";

/// The mark that no step follows.
pub const NOTHING: &str = "nothing";

/// What the chart's image tag starts with in the README, up to its text.
const CHART: &str = "<img src=\"docs/bench-light.svg\" alt=\"";

/// The two sides, in the order every pair of numbers is kept.
const SIDES: [(&str, &str); 2] = [("stock", "actions/upload-artifact and actions/download-artifact"), ("ours", "fast-artifact")];

/// What to report and where.
#[derive(Clone, Debug)]
pub struct Options {
    /// The repository's checkout, whose files are rewritten.
    pub repo: PathBuf,
    /// The work directory the job built its inputs under.
    pub work: PathBuf,
    /// The inputs the job ran, in order.
    pub inputs: Vec<String>,
    /// The runner's label, which names the results file.
    pub machine: String,
    /// The runner in words, as in "one job on a 4-CPU runner".
    pub runner: String,
}

/// One input's numbers; pairs are stock, then fast-artifact.
#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    /// The input.
    pub input: String,
    /// Its files.
    pub files: u64,
    /// Their bytes.
    pub bytes: u64,
    /// Seconds of each side's upload.
    pub upload: [f64; 2],
    /// Seconds of each side's download of the artifact it uploaded.
    pub download: [f64; 2],
    /// Seconds of each side's download of the other side's artifact.
    pub cross: [f64; 2],
    /// Bytes of each side's artifact.
    pub size: [u64; 2],
}

#[derive(Deserialize)]
struct Artifacts {
    artifacts: Vec<Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    name: String,
    size_in_bytes: u64,
}

/// The run the job belongs to, from the environment a runner gives a step.
struct Run {
    api: String,
    repository: String,
    id: String,
    token: String,
}

impl Run {
    fn here() -> Result<Self, Error> {
        let var = |name: &str| {
            std::env::var(name).map_err(|_| Error::Run(format!("{name} is not set; the report runs as a step of the e2e job")))
        };
        Ok(Self { api: var("GITHUB_API_URL")?, repository: var("GITHUB_REPOSITORY")?, id: var("GITHUB_RUN_ID")?, token: var("GH_TOKEN")? })
    }

    fn get<T: for<'de> Deserialize<'de>>(&self, what: &str) -> Result<T, Error> {
        let url = format!("{}/repos/{}/actions/runs/{}/{what}?per_page=100", self.api, self.repository, self.id);
        let failed = |source: ureq::Error| Error::Github { url: url.clone(), source: Box::new(source) };
        let text = ureq::get(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "fast-artifact-bench")
            .call()
            .map_err(failed)?
            .body_mut()
            .read_to_string()
            .map_err(failed)?;
        serde_json::from_str(&text).map_err(|source| Error::Json { path: PathBuf::from(&url), source })
    }
}

/// The file under the work directory that holds the job's marks.
pub fn marks_file(work: &Path) -> PathBuf {
    work.join("marks")
}

/// Appends a mark called `name` to `file`: the clock now, in nanoseconds since 1970, and the name.
pub fn mark(file: &Path, name: &str) -> Result<(), Error> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| Error::Run(format!("the clock is before 1970: {error}")))?;
    let mut marks = fs::OpenOptions::new().append(true).create(true).open(file).map_err(io("opening", file))?;
    writeln!(marks, "{} {name}", now.as_nanos()).map_err(io("writing", file))
}

/// The marks of `text`, in the order they were made.
fn marks(text: &str) -> Result<Vec<(u128, &str)>, Error> {
    fn one(line: &str) -> Option<(u128, &str)> {
        let (nanos, name) = line.split_once(' ')?;
        Some((nanos.parse().ok()?, name))
    }
    text.lines().map(|line| one(line).ok_or_else(|| Error::Run(format!("`{line}` is no mark")))).collect()
}

/// The seconds from the mark called `name` to the one after it.
fn seconds(marks: &[(u128, &str)], name: &str) -> Result<f64, Error> {
    let at = marks.iter().position(|(_, mark)| *mark == name).ok_or_else(|| Error::Run(format!("the job made no mark `{name}`")))?;
    let next = marks.get(at + 1).ok_or_else(|| Error::Run(format!("no mark follows `{name}`")))?;
    Ok((next.0 - marks[at].0) as f64 / 1e9)
}

/// Each input's numbers, from the marks, the run and the inputs on disk, and what two marks cost
/// back to back.
fn measure(options: &Options, run: &Run) -> Result<(Vec<Measured>, f64), Error> {
    let file = marks_file(&options.work);
    let text = fs::read_to_string(&file).map_err(io("reading", &file))?;
    let marks = marks(&text)?;
    let took = |step: String| seconds(&marks, &step);
    let artifacts: Artifacts = run.get("artifacts")?;
    let size = |name: String| {
        let found = artifacts.artifacts.iter().find(|artifact| artifact.name == name);
        found.map(|artifact| artifact.size_in_bytes).ok_or_else(|| Error::Run(format!("the run has no artifact `{name}`")))
    };
    let mut rows = Vec::new();
    for input in &options.inputs {
        let dir = options.work.join("inputs").join(input);
        let want = tree::expected(&dir)?;
        let mut bytes = 0;
        for file in want.values() {
            bytes += fs::metadata(file).map_err(io("reading", file))?.len();
        }
        rows.push(Measured {
            input: input.clone(),
            files: want.len() as u64,
            bytes,
            upload: [took(format!("stock upload {input}"))?, took(format!("ours upload {input}"))?],
            download: [took(format!("stock download of stock {input}"))?, took(format!("ours download of ours {input}"))?],
            cross: [took(format!("stock download of ours {input}"))?, took(format!("ours download of stock {input}"))?],
            size: [size(format!("stock-{input}"))?, size(format!("ours-{input}"))?],
        });
    }
    Ok((rows, seconds(&marks, NOTHING)?))
}

/// An input's name and what it is, as the chart and the tables say it.
pub fn label(input: &str) -> (String, String) {
    let (name, what) = match input {
        "diagnostics" => ("Playwright report and test log", "24 tests: traces, videos, screenshots".to_owned()),
        "docker-image" => ("Docker image", format!("docker save of {IMAGE_NAME}, one tar")),
        "rust-target" => ("Rust build", format!("target/release of {RUST_NAME} {}", RUST_TAG.trim_start_matches('v'))),
        "node-modules" => ("node_modules", "npm install of nine common packages".to_owned()),
        other => (other, String::new()),
    };
    (name.to_owned(), what)
}

/// A size in round words: MiB below 1000 of them, GiB above.
fn about(bytes: u64) -> String {
    let mib = bytes as f64 / 1_048_576.0;
    if mib >= 1000.0 { format!("{:.1} GiB", mib / 1024.0) } else { format!("{mib:.0} MiB") }
}

/// `n` files, in words.
fn files(n: u64) -> String {
    format!("{} file{}", report::count(n), if n == 1 { "" } else { "s" })
}

/// `values` as `1, 2 and 3`.
/// The table of `bench/README.md` and the sentence under it.
pub fn table(rows: &[Measured]) -> String {
    let mut out = String::from(
        "| Artifact | Upload: stock | fast-artifact | Download: stock | fast-artifact | Size, MiB: stock | fast-artifact | Smaller |\n\
         |---|---:|---:|---:|---:|---:|---:|---:|\n",
    );
    for row in rows {
        let (name, what) = label(&row.input);
        let mib = |bytes: u64| bytes as f64 / 1_048_576.0;
        let _ = writeln!(
            out,
            "| {name} ({what}); {}, {} | {:.2} s | {:.2} s | {:.2} s | {:.2} s | {:.1} | {:.1} | {:.1}% |",
            files(row.files),
            about(row.bytes),
            row.upload[0],
            row.upload[1],
            row.download[0],
            row.download[1],
            mib(row.size[0]),
            mib(row.size[1]),
            report::smaller(row.size[0], row.size[1]),
        );
    }
    out.push_str(
        "\nEach side also downloaded the other's artifacts, and every download gave its source back byte\n\
         for byte. The results file lists every step's time, those downloads included.\n",
    );
    out
}

/// The results file: every measured step and every artifact's bytes.
pub fn results(rows: &[Measured], nothing: f64, options: &Options, machine: &Machine) -> String {
    let mut out = format!(
        "# Against GitHub, on `{}`\n\n\
         One job of `.github/workflows/e2e.yml` on {} ({}, {} CPUs): fast-artifact's released actions,\n\
         the stock actions at the releases the workflow names, defaults on both sides, one step at a time.\n\
         A step's time is from a mark before it to the mark after it, each mark a step that only writes\n\
         the clock; two marks with no step between them were {nothing:.2} s apart. Every download was\n\
         compared with its source and gave it back byte for byte.\n\n\
         | Step | Seconds |\n|---|---:|\n",
        options.machine, options.runner, machine.os, machine.cpus,
    );
    for row in rows {
        let name = label(&row.input).0;
        for (step, seconds) in [
            ("Stock upload", row.upload[0]),
            ("fast-artifact upload", row.upload[1]),
            ("Stock download of the stock artifact", row.download[0]),
            ("fast-artifact download of the fast-artifact artifact", row.download[1]),
            ("Stock download of the fast-artifact artifact", row.cross[0]),
            ("fast-artifact download of the stock artifact", row.cross[1]),
        ] {
            let _ = writeln!(out, "| {step}: {name} | {seconds:.2} |");
        }
    }
    out.push_str("\n| Artifact | Bytes |\n|---|---:|\n");
    for row in rows {
        let name = label(&row.input).0;
        let _ =
            writeln!(out, "| {name}: stock | {} |\n| {name}: fast-artifact | {} |", report::count(row.size[0]), report::count(row.size[1]));
    }
    out.push_str("\nThe inputs, built by `fast-artifact-bench inputs`:\n\n");
    for row in rows {
        let (name, what) = label(&row.input);
        let _ = writeln!(out, "- {name} (`{}`): {what}; {}, {}", row.input, files(row.files), about(row.bytes));
    }
    out
}

/// The text of the README's chart, for readers who do not see it.
pub fn chart_text(rows: &[Measured]) -> String {
    let mut out = String::from("Upload time and download time, the stock actions against fast-artifact.");
    for row in rows {
        let (name, what) = label(&row.input);
        let _ = write!(
            out,
            " {name} ({what}; {}): upload {:.2} s against {:.2}, download {:.2} s against {:.2}.",
            about(row.bytes),
            row.upload[0],
            row.upload[1],
            row.download[0],
            row.download[1],
        );
    }
    out
}

/// The chart's text in `readme`.
pub fn read_chart_text(readme: &str) -> Result<&str, Error> {
    let missing = || Error::Readme(format!("the README has no one `{CHART}...\"` to read"));
    if readme.matches(CHART).count() != 1 {
        return Err(missing());
    }
    let start = readme.find(CHART).ok_or_else(missing)? + CHART.len();
    let end = start + readme[start..].find('"').ok_or_else(missing)?;
    Ok(&readme[start..end])
}

/// `readme` with its chart's text replaced by `text`.
pub fn rewrite_chart_text(readme: &str, text: &str) -> Result<String, Error> {
    let missing = || Error::Readme(format!("the README has no one `{CHART}...\"` to rewrite"));
    if readme.matches(CHART).count() != 1 {
        return Err(missing());
    }
    let start = readme.find(CHART).ok_or_else(missing)? + CHART.len();
    let end = start + readme[start..].find('"').ok_or_else(missing)?;
    Ok(format!("{}{}{}", &readme[..start], text.replace('"', "'"), &readme[end..]))
}

/// The colors of one of the chart's two renderings.
struct Theme {
    name: &'static str,
    /// The page color the theme is drawn for, painted behind the chart: a picture's source
    /// follows the system's setting, so a reader whose GitHub theme is the other one still
    /// reads this theme's ink on this theme's surface.
    surface: &'static str,
    ink: &'static str,
    ink2: &'static str,
    grid: &'static str,
    axis: &'static str,
    fills: [&'static str; 2],
}

const THEMES: [Theme; 2] = [
    Theme {
        name: "light",
        surface: "#ffffff",
        ink: "#191919",
        ink2: "#666666",
        grid: "#e7e7e7",
        axis: "#c2c2c2",
        fills: ["#f47230", "#257de0"],
    },
    Theme {
        name: "dark",
        surface: "#0d1117",
        ink: "#efefef",
        ink2: "#9c9c9c",
        grid: "#303030",
        axis: "#474747",
        fills: ["#e76624", "#338ced"],
    },
];

/// The chart's measures: its width, the labels' column, a panel's column and plot, a row's
/// height, a bar's height and the distance from one bar to the next.
const WIDTH: f64 = 900.0;
const LABELS: f64 = 236.0;
const COLUMN: f64 = 332.0;
const PLOT: f64 = 250.0;
const ROW: f64 = 78.0;
const BAR: f64 = 14.0;
const PITCH: f64 = 18.0;

/// Text safe inside SVG.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The distance between axis ticks that gives at most four of them up to `peak`.
fn tick(peak: f64) -> f64 {
    let mut scale = 1.0;
    loop {
        for step in [1.0, 2.0, 2.5, 5.0] {
            if peak / (step * scale) <= 4.0 {
                return step * scale;
            }
        }
        scale *= 10.0;
    }
}

/// A bar from `x` of `width`, its far end rounded.
fn bar(x: f64, y: f64, width: f64, color: &str) -> String {
    let width = width.max(1.5);
    let r = if width < 8.0 { width / 2.0 } else { 4.0 };
    format!(
        "<path d=\"M{x} {y:.1}h{:.1}a{r} {r} 0 0 1 {r} {r}v{:.1}a{r} {r} 0 0 1 -{r} {r}h-{:.1}z\" fill=\"{color}\"/>",
        width - r,
        BAR - 2.0 * r,
        width - r,
    )
}

/// What a chart panel shows of a row: each side's seconds.
type Pick = fn(&Measured) -> [f64; 2];

/// The weight of fast-artifact's name in the legend.
const NAME_WEIGHT: u16 = 700;
/// The weight of fast-artifact's times.
const VALUE_WEIGHT: u16 = 600;

/// The weight attribute of a side's text: fast-artifact's is `heavy`, the stock side's the default.
fn weight(side: usize, heavy: u16) -> String {
    if side == 1 { format!(" font-weight=\"{heavy}\"") } else { String::new() }
}

/// The chart in one theme: a row an input, a panel for uploads and one for downloads, a bar a side.
fn chart(rows: &[Measured], theme: &Theme, runner: &str) -> String {
    let mut o = Vec::new();
    let mut x = LABELS;
    for (side, (_, name)) in SIDES.iter().enumerate() {
        o.push(format!(
            "<rect x=\"{x}\" y=\"8\" width=\"12\" height=\"12\" rx=\"2\" fill=\"{}\"/><text x=\"{}\" y=\"18.5\" font-size=\"12.5\"{} fill=\"{}\">{name}</text>",
            theme.fills[side],
            x + 18.0,
            weight(side, NAME_WEIGHT),
            theme.ink,
        ));
        x += 18.0 + 6.6 * name.len() as f64 + 28.0;
    }
    let top = 66.0;
    let bottom = top + ROW * rows.len() as f64;
    let right = LABELS - 14.0;
    for (at, row) in rows.iter().enumerate() {
        let y = top + ROW * at as f64;
        let (name, what) = label(&row.input);
        let lines = [
            (26.0, "13\" font-weight=\"600", theme.ink, name),
            (42.0, "11.5", theme.ink2, what),
            (57.0, "11.5", theme.ink2, format!("{}, {}", files(row.files), about(row.bytes))),
        ];
        for (down, size, ink, text) in lines {
            o.push(format!(
                "<text x=\"{right}\" y=\"{}\" font-size=\"{size}\" text-anchor=\"end\" fill=\"{ink}\">{}</text>",
                y + down,
                xml(&text)
            ));
        }
        if at > 0 {
            o.push(format!("<line x1=\"0\" y1=\"{y}\" x2=\"{WIDTH}\" y2=\"{y}\" stroke=\"{}\" stroke-width=\"1\"/>", theme.grid));
        }
    }
    let panels: [(&str, Pick); 2] = [("Upload, seconds", |row| row.upload), ("Download, seconds", |row| row.download)];
    for (at, (title, pick)) in panels.into_iter().enumerate() {
        let x0 = LABELS + COLUMN * at as f64;
        let peak = rows.iter().flat_map(pick).fold(0.0, f64::max);
        let step = tick(peak);
        let last = step * (peak / step).ceil().max(1.0);
        let place = |value: f64| PLOT * value / last;
        o.push(format!("<text x=\"{x0}\" y=\"52\" font-size=\"16\" font-weight=\"600\" fill=\"{}\">{title}</text>", theme.ink));
        let mut mark = 0.0;
        while mark <= last {
            let x = x0 + place(mark);
            if mark > 0.0 {
                o.push(format!(
                    "<line x1=\"{x:.1}\" y1=\"{top}\" x2=\"{x:.1}\" y2=\"{bottom}\" stroke=\"{}\" stroke-width=\"1\"/>",
                    theme.grid
                ));
            }
            o.push(format!(
                "<text x=\"{x:.1}\" y=\"{}\" font-size=\"11\" text-anchor=\"middle\" fill=\"{}\">{mark}</text>",
                bottom + 16.0,
                theme.ink2
            ));
            mark += step;
        }
        for (at, row) in rows.iter().enumerate() {
            let y = top + ROW * at as f64 + (ROW - PITCH * 2.0 + (PITCH - BAR)) / 2.0;
            for (side, value) in pick(row).into_iter().enumerate() {
                let by = y + PITCH * side as f64;
                o.push(bar(x0, by, place(value), theme.fills[side]));
                o.push(format!(
                    "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"12\"{} fill=\"{}\">{value:.2} s</text>",
                    x0 + place(value).max(1.5) + 5.0,
                    by + 11.0,
                    weight(side, VALUE_WEIGHT),
                    theme.ink
                ));
            }
        }
        o.push(format!("<line x1=\"{x0}\" y1=\"{top}\" x2=\"{x0}\" y2=\"{bottom}\" stroke=\"{}\" stroke-width=\"1\"/>", theme.axis));
    }
    let notes = [
        format!("Whole steps of one job on {runner}, against GitHub's artifact service, defaults on both sides."),
        "Lower is better. Each side downloads the artifact it uploaded.".to_owned(),
    ];
    let y = bottom + 40.0;
    for (at, note) in notes.iter().enumerate() {
        o.push(format!(
            "<text x=\"{LABELS}\" y=\"{}\" font-size=\"11.5\" fill=\"{}\">{}</text>",
            y + 16.0 * at as f64,
            theme.ink2,
            xml(note)
        ));
    }
    let height = y + 16.0 * notes.len() as f64;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {WIDTH} {height}\" width=\"{WIDTH}\" height=\"{height}\" role=\"img\" \
         font-family=\"system-ui,-apple-system,Segoe UI,Helvetica,Arial,sans-serif\">\n\
         <title>fast-artifact against the stock artifact actions</title>\n<desc>{}</desc>\n\
         <rect width=\"{WIDTH}\" height=\"{height}\" rx=\"6\" fill=\"{}\"/>\n{}\n</svg>\n",
        xml(&chart_text(rows)),
        theme.surface,
        o.join("\n"),
    )
}

/// Writes `text` to `path`.
fn put(path: &Path, text: &str) -> Result<(), Error> {
    fs::write(path, text).map_err(io("writing", path))
}

/// Reads the run, rewrites the repository's results, table, chart and chart text, and gives the
/// table back for the job's summary.
pub fn report(options: &Options) -> Result<String, Error> {
    let (rows, nothing) = measure(options, &Run::here()?)?;
    let machine = Machine::this(Some(options.machine.clone()), std::thread::available_parallelism().map_or(1, usize::from));
    let table = table(&rows);
    put(&options.repo.join(format!("bench/results/github-{}.md", options.machine)), &results(&rows, nothing, options, &machine))?;
    for theme in &THEMES {
        put(&options.repo.join(format!("docs/bench-{}.svg", theme.name)), &chart(&rows, theme, &options.runner))?;
    }
    let bench = options.repo.join("bench/README.md");
    let text = fs::read_to_string(&bench).map_err(io("reading", &bench))?;
    put(&bench, &report::rewrite_block(&text, (START, END), &table)?)?;
    let readme = options.repo.join("README.md");
    let text = fs::read_to_string(&readme).map_err(io("reading", &readme))?;
    put(&readme, &rewrite_chart_text(&text, &chart_text(&rows))?)?;
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Measured> {
        vec![
            Measured {
                input: "docker-image".to_owned(),
                files: 1,
                bytes: 1_162_575_872,
                upload: [41.42, 7.42],
                download: [93.0, 9.0],
                cross: [63.0, 11.0],
                size: [410_139_740, 397_285_554],
            },
            Measured {
                input: "rust-target".to_owned(),
                files: 2447,
                bytes: 525_370_222,
                upload: [22.0, 5.0],
                download: [40.0, 5.0],
                cross: [30.0, 8.0],
                size: [190_694_960, 184_863_583],
            },
        ]
    }

    #[test]
    fn a_step_takes_from_its_mark_to_the_next_one() {
        let marks =
            marks("1000000000 nothing\n1090000000 stock upload docker-image\n42510000000 ours upload docker-image\n49930000000 end\n")
                .unwrap();
        assert_eq!(seconds(&marks, NOTHING).unwrap(), 0.09);
        assert_eq!(seconds(&marks, "stock upload docker-image").unwrap(), 41.42);
        assert_eq!(seconds(&marks, "ours upload docker-image").unwrap(), 7.42);
        assert!(matches!(seconds(&marks, "end"), Err(Error::Run(_))));
        assert!(matches!(seconds(&marks, "stock upload rust-target"), Err(Error::Run(_))));
        assert!(matches!(super::marks("soon nothing\n"), Err(Error::Run(_))));
    }

    #[test]
    fn a_mark_is_appended_with_the_clock() {
        let file = std::env::temp_dir().join(format!("fast-artifact-bench-marks-{}", std::process::id()));
        let _ = fs::remove_file(&file);
        mark(&file, NOTHING).unwrap();
        mark(&file, "stock upload docker-image").unwrap();
        let text = fs::read_to_string(&file).unwrap();
        fs::remove_file(&file).unwrap();
        let marks = marks(&text).unwrap();
        assert_eq!(marks.iter().map(|(_, name)| *name).collect::<Vec<_>>(), [NOTHING, "stock upload docker-image"]);
        assert!(marks[0].0 <= marks[1].0 && seconds(&marks, NOTHING).unwrap() < 5.0);
    }

    #[test]
    fn the_table_has_a_row_an_input_and_says_each_side_read_the_other() {
        let table = table(&rows());
        assert!(
            table.contains(
                "| Docker image (docker save of node:24, one tar); 1 file, 1.1 GiB | 41.42 s | 7.42 s | 93.00 s | 9.00 s | 391.1 | 378.9 | 3.1% |"
            ),
            "{table}"
        );
        assert!(table.contains("; 2,447 files, 501 MiB | 22.00 s | 5.00 s | 40.00 s | 5.00 s | 181.9 | 176.3 | 3.1% |"), "{table}");
        assert!(table.contains("\nEach side also downloaded the other's artifacts, and every download gave its source back"), "{table}");
        assert!(!table.contains("63.00") && !table.contains("11.00"), "{table}");
    }

    #[test]
    fn the_chart_text_replaces_the_one_in_the_readme_and_nothing_else() {
        let readme = "before\n  <img src=\"docs/bench-light.svg\" alt=\"old\" width=\"900\">\nafter\n";
        let text = chart_text(&rows());
        let new = rewrite_chart_text(readme, &text).unwrap();
        assert_eq!(new, format!("before\n  <img src=\"docs/bench-light.svg\" alt=\"{text}\" width=\"900\">\nafter\n"));
        assert!(
            text.contains(
                "Docker image (docker save of node:24, one tar; 1.1 GiB): upload 41.42 s against 7.42, download 93.00 s against 9.00."
            ),
            "{text}"
        );
        assert!(matches!(rewrite_chart_text("no chart", &text), Err(Error::Readme(_))));
    }

    #[test]
    fn the_chart_draws_every_bar_with_its_seconds_and_scales_each_panel_to_its_longest() {
        let svg = chart(&rows(), &THEMES[0], "a 4-CPU runner");
        for seconds in ["41.42 s", "7.42 s", "93.00 s", "9.00 s", "22.00 s", "5.00 s", "40.00 s"] {
            assert!(svg.contains(&format!(">{seconds}</text>")), "{seconds} is missing");
        }
        assert_eq!(svg.matches("<path ").count(), 8);
        // 41.42 s on an axis to 60 and 93 s on an axis to 100, on a 250-wide plot.
        assert!(svg.contains(&format!("h{:.1}a4", 250.0 * 41.42 / 60.0 - 4.0)), "{svg}");
        assert!(svg.contains(&format!("h{:.1}a4", 250.0 * 93.0 / 100.0 - 4.0)), "{svg}");
        assert!(svg.contains("Whole steps of one job on a 4-CPU runner, against GitHub's artifact service"), "{svg}");
    }

    #[test]
    fn ticks_are_round_and_at_most_four() {
        assert_eq!([tick(7.0), tick(41.0), tick(93.0), tick(240.0), tick(0.4)], [2.0, 20.0, 25.0, 100.0, 1.0]);
    }
}
