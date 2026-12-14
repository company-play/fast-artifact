//! One job of the `e2e` workflow made into the published numbers: the results file, the table of
//! `bench/README.md`, and the README's charts with their text.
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

/// Both series always use the same inputs. Only self-downloads enter the comparison.
struct Pair {
    label: String,
    detail: String,
    times: [f64; 2],
}

struct Chart {
    stem: &'static str,
    headline: String,
    description: String,
    subtitle: Option<String>,
    pairs: Vec<Pair>,
}

fn speedup([stock, fast]: [f64; 2]) -> Option<f64> {
    (fast > 0.0).then(|| stock / fast)
}

fn transfers(rows: &[Measured], stem: &'static str, step: &str, times: fn(&Measured) -> [f64; 2]) -> Chart {
    let pairs: Vec<_> = rows
        .iter()
        .map(|row| Pair { label: label(&row.input).0, detail: format!("{} · {}", files(row.files), about(row.bytes)), times: times(row) })
        .collect();
    let best = pairs.iter().filter_map(|p| speedup(p.times)).fold(0.0, f64::max);
    let headline = if best > 1.0 { format!("Up to {best:.1}× faster {step}s.") } else { format!("Artifact {step}s") };
    Chart { stem, headline, subtitle: None, description: format!("Artifact {step} times"), pairs }
}

/// Each artifact has weight 1/n. Divide mean times for speedups, never average ratios.
fn averages(rows: &[Measured]) -> Chart {
    let mean = |times: fn(&Measured) -> [f64; 2]| [0, 1].map(|i| rows.iter().map(|r| times(r)[i]).sum::<f64>() / rows.len().max(1) as f64);
    let upload = mean(|r| r.upload);
    let download = mean(|r| r.download);
    let total = [0, 1].map(|i| upload[i] + download[i]);
    let saved = total[0] - total[1];
    let headline = if saved > 0.0 { format!("{saved:.2}s saved per round trip on average.") } else { "Average artifact times".into() };
    let inputs = rows.iter().map(|r| label(&r.input).0).collect::<Vec<_>>().join(", ");
    let pairs = [("Upload", upload), ("Download", download), ("Round trip", total)]
        .into_iter()
        .map(|(name, times)| Pair {
            label: name.into(),
            detail: if times[0] >= times[1] {
                format!("{:.2}s saved", times[0] - times[1])
            } else {
                format!("{:.2}s longer", times[1] - times[0])
            },
            times,
        })
        .collect();
    let description = format!("Mean times across {inputs}");
    Chart { stem: "bench", headline, subtitle: Some(description.clone()), description, pairs }
}

fn charts(rows: &[Measured]) -> [Chart; 3] {
    [averages(rows), transfers(rows, "bench-upload", "upload", |r| r.upload), transfers(rows, "bench-download", "download", |r| r.download)]
}

impl Chart {
    fn text(&self) -> String {
        let mut out = format!("{}. GitHub's artifact actions vs fast-artifact.", self.description);
        for Pair { label, times: [stock, fast], .. } in &self.pairs {
            let _ = write!(out, " {label}: {stock:.2} s vs {fast:.2} s.");
        }
        out
    }
}

/// Find exactly one image per chart so a benchmark refresh cannot update the wrong text.
fn chart_range(readme: &str, stem: &str) -> Result<std::ops::Range<usize>, Error> {
    let tag = format!("<img src=\"docs/{stem}-light.svg\" alt=\"");
    let missing = || Error::Readme(format!("expected exactly one {stem} chart with alt text"));
    let mut matches = readme.match_indices(&tag);
    let start = matches.next().ok_or_else(missing)?.0 + tag.len();
    if matches.next().is_some() {
        return Err(missing());
    }
    let end = start + readme[start..].find('"').ok_or_else(missing)?;
    Ok(start..end)
}

/// Read the corresponding chart's alt text when assembling an action release.
pub fn read_chart_text<'a>(readme: &'a str, stem: &str) -> Result<&'a str, Error> {
    Ok(&readme[chart_range(readme, stem)?])
}

/// Paint the page color, too. GitHub's selected theme can differ from the OS preference.
struct Theme {
    name: &'static str,
    surface: &'static str,
    ink: &'static str,
    muted: &'static str,
    line: &'static str,
    bar: &'static str,
    stripe: &'static str,
    pink: &'static str,
}

const THEMES: [Theme; 2] = [
    Theme {
        name: "light",
        surface: "#ffffff",
        ink: "#1f2328",
        muted: "#59636e",
        line: "#d1d9e0",
        bar: "#d1d9e0",
        stripe: "#afb8c1",
        pink: "#a3127f",
    },
    Theme {
        name: "dark",
        surface: "#0d1117",
        ink: "#f0f6fc",
        muted: "#9198a1",
        line: "#3d444d",
        bar: "#262c36",
        stripe: "#3d444d",
        pink: "#ff40cc",
    },
];

/// Text safe inside SVG.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// All pairs share a zero baseline and a single seconds scale.
fn chart(view: &Chart, theme: &Theme, runner: &str) -> String {
    let Theme { surface, ink, muted, line, bar, stripe, pink, .. } = *theme;
    let peak = view.pairs.iter().flat_map(|p| p.times).fold(0.0, f64::max);
    let headline = &view.headline;
    let (subtitle, offset) = match &view.subtitle {
        Some(text) => (format!(r#"<text x="450" y="82" font-size="17" fill="{muted}">{}</text>"#, xml(text)), 30),
        None => (String::new(), 0),
    };
    let height = 466 + offset;
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="900" height="{height}" viewBox="0 0 900 {height}" role="img" text-anchor="middle"
     font-family="-apple-system,BlinkMacSystemFont,Segoe UI,Helvetica,Arial,sans-serif" fill="{ink}">
<title>{headline}</title>
<desc>{} Whole steps on {} with default settings. Each side downloads its own artifact.</desc>
<defs>
  <pattern id="stock" width="6" height="6" patternUnits="userSpaceOnUse">
    <rect width="6" height="6" fill="{bar}"/>
    <path d="M3 0v6" stroke="{stripe}"/>
  </pattern>
</defs>
<rect width="900" height="{height}" rx="6" fill="{surface}"/>
<text x="450" y="51" font-size="38" font-weight="600" letter-spacing="-1.3">{headline}</text>
{subtitle}<g transform="translate(0 {offset})">
<g font-size="16" font-weight="500" text-anchor="start">
  <rect x="270" y="82" width="12" height="12" rx="2" fill="{muted}"/>
  <text x="292" y="94">GitHub’s artifact actions</text>
  <rect x="512" y="82" width="12" height="12" rx="2" fill="#ff40cc"/>
  <text x="534" y="94" fill="{pink}" font-weight="600">fast-artifact</text>
</g>
"##,
        xml(&view.text()),
        xml(runner),
    );
    let column = 900.0 / view.pairs.len().max(1) as f64;
    let width = (column * 0.36).min(106.0);
    for (i, pair) in view.pairs.iter().enumerate() {
        let x = (i as f64 + 0.5) * column;
        let times = pair.times;
        let _ = writeln!(svg, r#"<g transform="translate({x:.1} 332)">"#);
        for (side, seconds) in times.into_iter().enumerate() {
            let (left, fill, color) = if side == 0 { (-width - 6.0, "url(#stock)", ink) } else { (6.0, "#ff40cc", pink) };
            let height = if peak > 0.0 { seconds / peak * 176.0 } else { 0.0 };
            let _ = writeln!(
                svg,
                r#"  <rect x="{left}" y="-{height:.2}" width="{width}" height="{height:.2}" fill="{fill}"/>
  <text x="{}" y="-{:.2}" font-family="ui-monospace,Menlo,Consolas,monospace" font-size="17" font-weight="600" fill="{color}">{seconds:.2}s</text>"#,
                left + width / 2.0,
                height + 11.0
            );
        }
        let _ = writeln!(
            svg,
            r#"  <path d="M-{} 0H{}" stroke="{line}"/>
  <text y="31" font-size="17" font-weight="600">{}</text>
  <text y="57" font-size="14" fill="{muted}">{}</text>"#,
            column * 0.45,
            column * 0.45,
            xml(&pair.label),
            xml(&pair.detail)
        );
        if let Some(ratio) = speedup(times) {
            let comparison = if ratio > 1.0 { format!("{ratio:.1}× faster") } else { format!("{ratio:.1}× speedup") };
            let _ = writeln!(
                svg,
                r#"  <text y="103" font-size="29" font-weight="600" letter-spacing="-0.8" fill="{pink}">{comparison}</text>"#
            );
        }
        svg.push_str("</g>\n");
    }
    svg.push_str("</g>\n</svg>\n");
    svg
}

/// Writes `text` to `path`.
fn put(path: &Path, text: &str) -> Result<(), Error> {
    fs::write(path, text).map_err(io("writing", path))
}

/// Refresh all chart variants and their alternative text from the same measurements.
fn write_charts(repo: &Path, rows: &[Measured], runner: &str) -> Result<(), Error> {
    let readme = repo.join("README.md");
    let mut text = fs::read_to_string(&readme).map_err(io("reading", &readme))?;
    let charts = charts(rows);
    for view in &charts {
        let range = chart_range(&text, view.stem)?;
        text.replace_range(range, &view.text().replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;"));
    }
    for view in &charts {
        for theme in &THEMES {
            put(&repo.join(format!("docs/{}-{}.svg", view.stem, theme.name)), &chart(view, theme, runner))?;
        }
    }
    put(&readme, &text)
}

/// Reads the run, rewrites the repository's results, table, charts and chart text, and gives the
/// table back for the job's summary.
pub fn report(options: &Options) -> Result<String, Error> {
    let (rows, nothing) = measure(options, &Run::here()?)?;
    let machine = Machine::this(Some(options.machine.clone()), std::thread::available_parallelism().map_or(1, usize::from));
    let table = table(&rows);
    put(&options.repo.join(format!("bench/results/github-{}.md", options.machine)), &results(&rows, nothing, options, &machine))?;
    write_charts(&options.repo, &rows, &options.runner)?;
    let bench = options.repo.join("bench/README.md");
    let text = fs::read_to_string(&bench).map_err(io("reading", &bench))?;
    put(&bench, &report::rewrite_block(&text, (START, END), &table)?)?;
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
    fn each_chart_has_its_own_alt_text() {
        let readme = r#"<img src="docs/bench-light.svg" alt="average">
<img src="docs/bench-upload-light.svg" alt="upload">
<img src="docs/bench-download-light.svg" alt="download">"#;
        for (view, name) in charts(&rows()).iter().zip(["average", "upload", "download"]) {
            assert_eq!(read_chart_text(readme, view.stem).unwrap(), name);
            assert!(chart_range("no chart", view.stem).is_err());
            assert!(chart_range(&readme.repeat(2), view.stem).is_err());
        }
    }

    #[test]
    fn the_average_weights_each_artifact_once_and_excludes_cross_downloads() {
        let [avg, up, down] = charts(&rows());
        assert_eq!(avg.headline, "85.00s saved per round trip on average.");
        assert!(avg.text().contains("Upload: 31.71 s vs 6.21 s. Download: 66.50 s vs 7.00 s. Round trip: 98.21 s vs 13.21 s."));
        assert!(avg.text().contains("Docker image, Rust build"));
        assert_eq!(up.headline, "Up to 5.6× faster uploads.");
        assert_eq!(down.headline, "Up to 10.3× faster downloads.");
        assert_eq!(up.pairs[0].times, [41.42, 7.42]);
        assert_eq!(down.pairs[0].times, [93.0, 9.0]);
        for theme in &THEMES {
            let svg = chart(&avg, theme, "a 4-CPU runner");
            assert!(svg.contains("7.4× faster"));
            for seconds in [31.71, 6.21, 66.5, 7.0, 98.21, 13.21] {
                assert!(svg.contains(&format!(">{seconds:.2}s</text>")));
                assert!(svg.contains(&format!("height=\"{:.2}\"", seconds / 98.21 * 176.0)));
            }
        }
    }

    #[test]
    fn zero_times_do_not_give_a_speedup() {
        let mut row = rows().remove(0);
        row.upload = [0.0; 2];
        row.download = [0.0; 2];
        for view in charts(&[row]) {
            let svg = chart(&view, &THEMES[0], "a runner");
            assert!(!svg.contains("faster") && !svg.contains("NaN") && !svg.contains("inf"));
        }
    }
}
