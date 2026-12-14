//! `fast-artifact <command> --as <release>` against the stock releases themselves: each pinned
//! release is fetched and run by Node as its step, and the binary is run as the same step with
//! `--as` that release, each against a fake of its own, on the same inputs. A third run, of the
//! binary without `--as`, shows what each case would give if `--as` were ignored. What a user can
//! see is compared: the exit, the log's lines, the outputs, the files, the blobs and the service
//! and REST calls, but for the stock download's listing by id. The steps `--as` does not cover
//! end with one error line and nothing else, and an action directory a release holds runs the
//! binary as its release. Fails without `node` or without GitHub to fetch the releases from.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use common::{scratch, sha256_hex, tree, write_files, zip_of};
use fake_github::Fake;
use releases::{Behaviour, Release, UNCOVERED};
use stock::{Fetched, Ran};

/// The binary under test.
const BINARY: &str = env!("CARGO_BIN_EXE_fast-artifact");

/// The `Retry-After` the fake answers a failed call with, in seconds, in the retry case.
const RETRY_AFTER_SECONDS: u64 = 1;

/// Milliseconds in a second.
const MS_PER_SECOND: u64 = 1000;

/// Artifacts the REST listing case lists: one past a page of 100, so a client that skips the
/// last page lists fewer.
const PAST_ONE_PAGE: u64 = 101;

/// A file tree: each path with its bytes, or `None` for a directory.
type Tree = BTreeMap<String, Option<Vec<u8>>>;

/// A blob's contents: a zip's entries as `(name, size, CRC-32)`, or a raw blob's digest and size.
type Contents = Vec<(String, u64, u32)>;

/// What a step gave, in the terms two runs of it on separate fakes and directories can be
/// compared in.
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    /// Whether it exited 0.
    success: bool,
    /// The lines the log shows with a zip's digest and size, an upload's progress and a retry's
    /// jittered wait masked, and the lines of artifacts downloaded together sorted.
    lines: Vec<String>,
    /// The outputs, `artifact-digest` masked: two zips of the same files differ in their bytes.
    outputs: BTreeMap<String, String>,
    /// The results service calls sorted by method and body; a `FinalizeArtifact`'s body, which
    /// holds the zip's size and digest, left out.
    calls: Vec<(String, serde_json::Value)>,
    /// The REST calls' paths and queries, sorted.
    rest: Vec<String>,
    /// The service calls' `User-Agent`s, fast-artifact's own part left out: the artifact client
    /// and the orchestration id.
    clients: BTreeSet<String>,
    /// Each blob's content type and contents.
    blobs: BTreeMap<String, (String, Contents)>,
    /// The workspace after the step.
    tree: Tree,
    /// The waits the retry lines name, in milliseconds.
    waits: Vec<u64>,
}

/// The wait a `Retrying request in <ms> ms...` line names.
fn wait_of(line: &str) -> Option<u64> {
    let (_, after) = line.split_once("Retrying request in ")?;
    after.split_once(" ms")?.0.parse().ok()
}

/// `line` with what differs between two runs of the same step masked, or `None` for a line left
/// out: the progress of an upload.
fn masked(line: &str) -> Option<String> {
    for digest in ["SHA256 digest of uploaded artifact zip is ", "SHA256 digest of uploaded artifact is "] {
        if line.starts_with(digest) {
            return Some(format!("{digest}<digest>"));
        }
    }
    if line.starts_with("Uploaded bytes ") {
        return None;
    }
    if let Some((before, after)) = line.split_once("Final size is ")
        && let Some((_, rest)) = after.split_once(" bytes")
    {
        return Some(format!("{before}Final size is <size> bytes{rest}"));
    }
    if let Some((before, after)) = line.split_once("Retrying request in ")
        && let Some((_, rest)) = after.split_once(" ms")
    {
        return Some(format!("{before}Retrying request in <ms> ms{rest}"));
    }
    Some(line.to_owned())
}

/// `lines` with the lines of the artifacts' downloads sorted: artifacts fetched together write
/// theirs as their steps happen, in the stock action as here.
fn downloads_sorted(mut lines: Vec<String>) -> Vec<String> {
    if let Some(listed) = lines.iter().position(|line| line == "Preparing to download the following artifacts:") {
        let first = listed + 1 + lines[listed + 1..].iter().take_while(|line| line.starts_with("- ")).count();
        lines[first..].sort();
    }
    lines
}

/// The contents of the blob `data`.
fn contents(data: &[u8]) -> Contents {
    let read = zipfmt::read::end_record(data, data.len() as u64).and_then(|end| {
        let range = usize::try_from(end.offset).unwrap()..usize::try_from(end.offset + end.size).unwrap();
        let directory = data.get(range).ok_or(zipfmt::read::ReadError::NoEnd)?;
        zipfmt::read::central_directory(directory, end.entries)
    });
    let Ok(entries) = read else {
        return vec![(sha256_hex(data), data.len() as u64, 0)];
    };
    let mut entries: Contents =
        entries.iter().map(|entry| (String::from_utf8_lossy(&entry.name).into_owned(), entry.size, entry.crc)).collect();
    entries.sort();
    entries
}

/// A `User-Agent` without fast-artifact's own `fast-artifact/<version>` part.
fn client_of(user_agent: &str) -> Option<String> {
    Some(user_agent.split(' ').filter(|part| !part.starts_with("fast-artifact/")).collect::<Vec<_>>().join(" "))
}

/// The `ACTIONS_ORCHESTRATION_ID` the comparisons set, with a character the clients clean.
const ORCHESTRATION_ID: &str = "orch.7-a b";

/// One side of a comparison: a fake of its own and a job on it.
struct Side {
    fake: Fake,
    job: stock::Job,
    root: PathBuf,
}

impl Side {
    fn new(root: PathBuf) -> Self {
        let fake = Fake::start();
        let job = stock::Job::on(&fake, &root).unwrap();
        Self { fake, job, root }
    }

    /// `ran`'s lines with this side's directories and fake address made the same on every side.
    fn lines(&self, ran: &Ran) -> Vec<String> {
        let root = self.root.to_string_lossy();
        ran.lines.iter().map(|line| line.replace(&*root, "<root>").replace(&self.fake.addr, "<fake>")).collect()
    }

    /// What the step `ran` gave on this side. Its service calls leave out the stock download's
    /// listing by id before it signs a URL, which fast-artifact does not make: it signs the
    /// artifact as it listed it (docs/compatibility.md). Every other call is kept, so which
    /// artifacts were created, listed, signed and finalized is still compared.
    fn outcome(&self, ran: &Ran) -> Outcome {
        let root = self.root.to_string_lossy();
        let lines = self.lines(ran);
        let outputs = ran
            .outputs
            .iter()
            .map(|(name, value)| {
                let value = if name == "artifact-digest" { "<digest>".to_owned() } else { value.replace(&*root, "<root>") };
                (name.clone(), value)
            })
            .collect();
        let inner = self.fake.inner();
        let mut calls: Vec<(String, serde_json::Value)> = inner
            .calls
            .iter()
            .filter(|call| call.method != "ListArtifacts" || call.body.get("id_filter").is_none())
            .map(|call| {
                let body = if call.method == "FinalizeArtifact" { serde_json::Value::Null } else { call.body.clone() };
                (call.method.clone(), body)
            })
            .collect();
        calls.sort_by_key(|(method, body)| (method.clone(), body.to_string()));
        let mut rest: Vec<String> = inner
            .rest_calls
            .iter()
            .map(|call| {
                let query: BTreeMap<&String, &String> = call.query.iter().collect();
                format!("{} {query:?}", call.path)
            })
            .collect();
        rest.sort();
        let clients = inner.calls.iter().filter_map(|call| call.headers.get("user-agent").and_then(|agent| client_of(agent))).collect();
        let blobs = inner.blobs.iter().map(|(name, blob)| (name.clone(), (blob.content_type.clone(), contents(&blob.data)))).collect();
        let waits = lines.iter().filter_map(|line| wait_of(line)).collect();
        // Debug lines and `add-mask` commands differ (docs/compatibility.md); the log shows neither.
        let shown = lines.iter().filter(|line| !line.starts_with("::debug::") && !line.starts_with("::add-mask::"));
        let lines = downloads_sorted(shown.filter_map(|line| masked(line)).collect());
        Outcome { success: ran.success, lines, outputs, calls, rest, clients, blobs, tree: tree(&self.job.workspace), waits }
    }
}

/// The three runs of a case.
struct Runs {
    stock: Ran,
    ours: Ran,
    newest: Ran,
}

/// The three outcomes of a case.
struct Outcomes {
    /// The stock release's.
    stock: Outcome,
    /// The binary's with `--as` the release.
    ours: Outcome,
    /// The binary's without `--as`.
    newest: Outcome,
}

impl Outcomes {
    /// Asserts `aspect` of the outcome with `--as` is the stock release's, and, where `differs`
    /// says the release differs from the newest in it, that it is not without `--as`: the case
    /// fails if `--as` is ignored.
    fn shows<T: PartialEq + Debug>(&self, release: &Release, differs: bool, aspect: impl Fn(&Outcome) -> T) {
        let (stock, ours, newest) = (aspect(&self.stock), aspect(&self.ours), aspect(&self.newest));
        assert_eq!(ours, stock, "{release}: --as gives the stock release's");
        if differs {
            assert_ne!(newest, stock, "{release}: without --as the binary gives the newest release's, which differs");
        } else {
            assert_eq!(newest, stock, "{release}: as the newest release");
        }
    }
}

/// A stock release and three sides to run a case on: the stock action, the binary with `--as`
/// the release, and the binary without `--as`.
struct Trio {
    fetched: &'static Fetched,
    stock: Side,
    ours: Side,
    newest: Side,
}

impl Trio {
    /// `fetched` with its sides under a fresh directory for `case`.
    fn new(fetched: &'static Fetched, case: &str) -> Self {
        let root = scratch(&format!("as-release-{case}-{}", fetched.release.version));
        Self { fetched, stock: Side::new(root.join("stock")), ours: Side::new(root.join("ours")), newest: Side::new(root.join("newest")) }
    }

    fn release(&self) -> &'static Release {
        self.fetched.release
    }

    fn sides(&self) -> [&Side; 3] {
        [&self.stock, &self.ours, &self.newest]
    }

    /// Writes `files` into every workspace.
    fn files(&self, files: &[(&str, &[u8])]) {
        for side in self.sides() {
            write_files(&side.job.workspace, files);
        }
    }

    /// Adds the same artifact to every fake.
    fn artifact(&self, name: &str, data: &[u8], content_type: &str) {
        for side in self.sides() {
            side.fake.add_artifact(name, data.to_vec(), content_type);
        }
    }

    /// Sets the variable `key` for every side's steps.
    fn var(&mut self, key: &str, value: &str) {
        for side in [&mut self.stock, &mut self.ours, &mut self.newest] {
            side.job.extra.push((key.to_owned(), value.to_owned()));
        }
    }

    /// Changes every fake alike.
    fn set(&self, change: impl Fn(&mut fake_github::Inner)) {
        for side in self.sides() {
            side.fake.set(&change);
        }
    }

    /// Runs the stock release, the binary with `--as` it and the binary without `--as` on
    /// `inputs`, each as the stock release's step.
    fn run(&self, inputs: &[(&str, &str)]) -> Runs {
        let release = self.release();
        let (command, version) = (release.action.command(), release.version.to_string());
        let action = &self.fetched.action;
        Runs {
            stock: self.stock.job.run(action, inputs).unwrap(),
            ours: self.ours.job.run_program(action, (Path::new(BINARY), &[command, "--as", &version]), inputs).unwrap(),
            newest: self.newest.job.run_program(action, (Path::new(BINARY), &[command]), inputs).unwrap(),
        }
    }

    /// The outcomes of `runs`.
    fn outcomes(&self, runs: &Runs) -> Outcomes {
        Outcomes { stock: self.stock.outcome(&runs.stock), ours: self.ours.outcome(&runs.ours), newest: self.newest.outcome(&runs.newest) }
    }

    /// Runs `inputs` and asserts `--as` gives the stock release's outcome.
    fn case(&self, inputs: &[(&str, &str)]) -> Outcomes {
        let runs = self.run(inputs);
        let outcomes = self.outcomes(&runs);
        same(self.release(), inputs, (&outcomes.stock, &outcomes.ours), (&runs.stock, &runs.ours));
        outcomes
    }
}

/// Asserts `ours` is the stock outcome `stock` of `release` on `inputs`, `ran` the two runs
/// for messages. When the stock step fails, the lines are compared up to our error line, as
/// failure wording differs (docs/compatibility.md).
fn same(release: &Release, inputs: &[(&str, &str)], (stock, ours): (&Outcome, &Outcome), ran: (&Ran, &Ran)) {
    if stock.success {
        assert_eq!(ours, stock, "{release} {inputs:?}\nstock: {:#?}\nours: {:#?}", ran.0, ran.1);
        return;
    }
    let error = ours.lines.iter().position(|line| line.starts_with("::error::"));
    let error = error.unwrap_or_else(|| panic!("{release} {inputs:?}: ours failed with no error line: {:#?}", ran.1));
    let before = stock.lines.iter().take_while(|line| !line.starts_with("::error::")).cloned().collect::<Vec<_>>();
    assert_eq!(ours.lines[..error], before, "{release} {inputs:?}: {:#?}", ran.0);
    assert_eq!(beside_lines(ours), beside_lines(stock), "{release} {inputs:?}\nstock: {:#?}\nours: {:#?}", ran.0, ran.1);
}

/// What `outcome` holds but its lines.
#[expect(clippy::type_complexity, reason = "a tuple to compare, read only here")]
fn beside_lines(
    outcome: &Outcome,
) -> (bool, &BTreeMap<String, String>, &[(String, serde_json::Value)], &[String], &BTreeMap<String, (String, Contents)>, &Tree) {
    (outcome.success, &outcome.outputs, &outcome.calls, &outcome.rest, &outcome.blobs, &outcome.tree)
}

/// The bodies of `outcome`'s calls of `method`.
fn bodies(outcome: &Outcome, method: &str) -> Vec<serde_json::Value> {
    outcome.calls.iter().filter(|(called, _)| called == method).map(|(_, body)| body.clone()).collect()
}

/// A tree an upload takes: nested files, an empty one, a hidden one it leaves out.
const SOURCE: [(&str, &[u8]); 4] =
    [("src/a.txt", b"hello\n"), ("src/deep/b.txt", b"nested file\n"), ("src/empty.txt", b""), ("src/.hidden", b"left out")];

/// The files of [`SOURCE`] an upload zips.
const ZIPPED: usize = 3;

/// A file an upload sends unzipped.
const REPORT: [(&str, &[u8]); 1] = [("out/report.html", b"<p>report</p>\n")];

#[test]
fn an_upload_as_each_release_gives_what_the_stock_release_gives() {
    for fetched in &stock::ready().uploads {
        let mut trio = Trio::new(fetched, "upload");
        trio.files(&SOURCE);
        trio.var("ACTIONS_ORCHESTRATION_ID", ORCHESTRATION_ID);
        let outcomes = trio.case(&[("name", "build"), ("path", "src/")]);
        let release = trio.release();
        let behaviour = Behaviour::of(release);
        assert!(outcomes.stock.success, "{release}");
        assert_eq!(outcomes.stock.blobs["build"].1.len(), ZIPPED, "{release}");
        let typed = behaviour.typed_upload();
        outcomes.shows(release, !typed, |outcome| (bodies(outcome, "CreateArtifact"), outcome.blobs["build"].0.clone()));
        outcomes.shows(release, !typed, |outcome| outcome.lines.clone());
        outcomes.shows(release, behaviour.client() != Behaviour::NEWEST.client(), |outcome| outcome.clients.clone());
        let named = |outcome: &Outcome| outcome.clients.iter().any(|agent| agent.contains("actions_orchestration_id/orch.7-a_b"));
        outcomes.shows(release, !behaviour.sends_orchestration_id(), named);
    }
}

#[test]
fn an_upload_s_digest_output_is_its_blob_s() {
    for fetched in &stock::ready().uploads {
        let trio = Trio::new(fetched, "digest");
        trio.files(&SOURCE);
        let runs = trio.run(&[("name", "build"), ("path", "src/")]);
        for (side, ran) in [(&trio.stock, &runs.stock), (&trio.ours, &runs.ours)] {
            let data = side.fake.inner().blobs["build"].data.clone();
            assert_eq!(ran.outputs["artifact-digest"], sha256_hex(&data), "{}", trio.release());
        }
    }
}

#[test]
fn the_archive_input_is_read_only_as_v7() {
    for fetched in &stock::ready().uploads {
        let mut trio = Trio::new(fetched, "archive");
        trio.files(&REPORT);
        trio.var("INPUT_ARCHIVE", "false");
        let outcomes = trio.case(&[("name", "report"), ("path", "out/report.html")]);
        let release = trio.release();
        assert!(outcomes.stock.success, "{release}");
        outcomes.shows(release, !Behaviour::of(release).reads_archive(), |outcome| outcome.blobs.clone());
    }
}

#[test]
fn full_storage_says_usage_is_recalculated_as_clients_before_6() {
    for fetched in &stock::ready().uploads {
        let trio = Trio::new(fetched, "quota");
        trio.files(&SOURCE);
        trio.set(|inner| inner.storage_full = true);
        let outcomes = trio.case(&[("name", "build"), ("path", "src/")]);
        let release = trio.release();
        assert!(!outcomes.stock.success, "{release}");
        let error = |outcome: &Outcome| outcome.lines.iter().filter(|line| line.starts_with("::error::")).cloned().collect::<Vec<_>>();
        outcomes.shows(release, Behaviour::of(release).quota_says_recalculated(), error);
    }
}

#[test]
fn a_retry_waits_by_retry_after_only_as_clients_from_6_3() {
    for fetched in &stock::ready().uploads {
        let trio = Trio::new(fetched, "retry");
        trio.files(&SOURCE);
        trio.set(|inner| {
            inner.fail_calls = 1;
            inner.retry_after = Some(RETRY_AFTER_SECONDS);
        });
        let outcomes = trio.case(&[("name", "build"), ("path", "src/")]);
        let release = trio.release();
        assert!(outcomes.stock.success, "{release}");
        let by_retry_after = |outcome: &Outcome| {
            assert_eq!(outcome.waits.len(), 1, "{release}: one retry");
            outcome.waits == [RETRY_AFTER_SECONDS * MS_PER_SECOND]
        };
        outcomes.shows(release, !Behaviour::of(release).waits_by_retry_after(), by_retry_after);
    }
}

#[test]
fn an_invalid_artifact_count_limit_is_read_only_as_clients_from_4() {
    for fetched in &stock::ready().uploads {
        let mut trio = Trio::new(fetched, "count-upload");
        trio.files(&SOURCE);
        trio.var("ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT", "0");
        let outcomes = trio.case(&[("name", "build"), ("path", "src/")]);
        let release = trio.release();
        outcomes.shows(release, !Behaviour::of(release).reads_max_artifact_count(), |outcome| outcome.success);
    }
    for fetched in &stock::ready().downloads {
        let mut trio = Trio::new(fetched, "count-download");
        trio.artifact("logs", &zip_of(&[("a.txt", b"a")]), "application/zip");
        trio.var("ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT", "0");
        let outcomes = trio.case(&[("name", "logs"), ("path", "out")]);
        let release = trio.release();
        outcomes.shows(release, !Behaviour::of(release).reads_max_artifact_count(), |outcome| outcome.success);
    }
}

/// Artifacts the download cases pick from.
fn logs() -> [(&'static str, Vec<u8>); 3] {
    [
        ("logs-a", zip_of(&[("a.txt", b"a")])),
        ("logs-b", zip_of(&[("b.txt", b"b"), ("d/c.txt", b"c")])),
        ("other", zip_of(&[("o.txt", b"o")])),
    ]
}

#[test]
fn a_download_as_each_release_gives_what_the_stock_release_gives() {
    let cases: [&[(&str, &str)]; 5] = [
        &[("name", "logs-b"), ("path", "by-name")],
        &[("pattern", "logs-*"), ("path", "several")],
        &[("pattern", "oth*"), ("path", "lone")],
        &[("path", "all"), ("merge-multiple", "true")],
        &[("artifact-ids", "1,3"), ("path", "ids")],
    ];
    for fetched in &stock::ready().downloads {
        let release = fetched.release;
        let behaviour = Behaviour::of(release);
        for (index, inputs) in cases.iter().enumerate() {
            let mut trio = Trio::new(fetched, &format!("download-{index}"));
            trio.var("ACTIONS_ORCHESTRATION_ID", ORCHESTRATION_ID);
            for (name, zip) in logs() {
                trio.artifact(name, &zip, "application/zip");
            }
            let outcomes = trio.case(inputs);
            assert!(outcomes.stock.success, "{release} {inputs:?}");
            outcomes.shows(release, behaviour.client() != Behaviour::NEWEST.client(), |outcome| outcome.clients.clone());
            let named = |outcome: &Outcome| outcome.clients.iter().any(|agent| agent.contains("actions_orchestration_id/orch.7-a_b"));
            outcomes.shows(release, !behaviour.sends_orchestration_id(), named);
            if inputs.contains(&("path", "lone")) {
                outcomes.shows(release, !behaviour.lone_artifact_into_path(), |outcome| outcome.tree.clone());
            }
        }
    }
}

/// The digest the download cases list for an artifact whose bytes have another.
const WRONG_DIGEST: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

#[test]
fn a_digest_mismatch_fails_only_as_v8() {
    for fetched in &stock::ready().downloads {
        let trio = Trio::new(fetched, "mismatch");
        trio.artifact("logs", &zip_of(&[("a.txt", b"a")]), "application/zip");
        trio.set(|inner| inner.artifacts[0].digest = WRONG_DIGEST.to_owned());
        let outcomes = trio.case(&[("name", "logs"), ("path", "out")]);
        let release = trio.release();
        outcomes.shows(release, !Behaviour::of(release).reads_digest_mismatch(), |outcome| outcome.success);
    }
}

#[test]
fn the_digest_mismatch_input_is_read_only_as_v8() {
    for fetched in &stock::ready().downloads {
        let mut trio = Trio::new(fetched, "mismatch-input");
        trio.artifact("logs", &zip_of(&[("a.txt", b"a")]), "application/zip");
        trio.set(|inner| inner.artifacts[0].digest = WRONG_DIGEST.to_owned());
        trio.var("INPUT_DIGEST-MISMATCH", "ignore");
        let outcomes = trio.case(&[("name", "logs"), ("path", "out")]);
        let release = trio.release();
        assert!(outcomes.stock.success, "{release}");
        let warned = |outcome: &Outcome| outcome.lines.iter().any(|line| line.starts_with("::warning::"));
        outcomes.shows(release, !Behaviour::of(release).reads_digest_mismatch(), warned);
    }
}

#[test]
fn the_skip_decompress_input_is_read_only_as_v8() {
    for fetched in &stock::ready().downloads {
        let mut trio = Trio::new(fetched, "skip");
        trio.artifact("logs", &zip_of(&[("a.txt", b"a")]), "application/zip");
        trio.var("INPUT_SKIP-DECOMPRESS", "true");
        let outcomes = trio.case(&[("name", "logs"), ("path", "out")]);
        let release = trio.release();
        assert!(outcomes.stock.success, "{release}");
        outcomes.shows(release, !Behaviour::of(release).reads_skip_decompress(), |outcome| outcome.tree.clone());
    }
}

#[test]
fn a_raw_artifact_is_saved_only_as_clients_from_6_1() {
    for fetched in &stock::ready().downloads {
        let trio = Trio::new(fetched, "raw");
        trio.artifact("report.html", b"<p>report</p>\n", "text/html");
        let outcomes = trio.case(&[("name", "report.html"), ("path", "out")]);
        let release = trio.release();
        outcomes.shows(release, !Behaviour::of(release).saves_raw_payloads(), |outcome| (outcome.success, outcome.tree.clone()));
    }
}

#[test]
fn an_escape_in_a_braced_pattern_is_any_character_only_as_v8() {
    for fetched in &stock::ready().downloads {
        let trio = Trio::new(fetched, "escape");
        for name in ["a*bx", "a.bx"] {
            trio.artifact(name, &zip_of(&[(&format!("{name}.txt"), b"x")]), "application/zip");
        }
        let outcomes = trio.case(&[("pattern", "a\\*b{x,y}"), ("path", "out"), ("merge-multiple", "true")]);
        let release = trio.release();
        assert!(outcomes.stock.success, "{release}");
        outcomes.shows(release, !Behaviour::of(release).braces_escape_any_character(), |outcome| outcome.tree.clone());
    }
}

#[test]
fn a_listing_past_one_page_skips_the_last_page_as_clients_before_4() {
    for fetched in &stock::ready().downloads {
        let trio = Trio::new(fetched, "listing");
        let zip = zip_of(&[("a.txt", b"a")]);
        for index in 0..PAST_ONE_PAGE {
            trio.artifact(&format!("logs-{index}"), &zip, "application/zip");
        }
        let token = trio.stock.job.token.clone();
        let outcomes = trio.case(&[("pattern", "none-*"), ("path", "out"), ("github-token", &token), ("run-id", "7")]);
        let release = trio.release();
        assert!(outcomes.stock.success, "{release}");
        let found = |outcome: &Outcome| outcome.lines.iter().find(|line| line.starts_with("Found ")).cloned();
        outcomes.shows(release, !Behaviour::of(release).lists_every_page(), found);
    }
}

/// A block the fake takes this long to answer, so a short upload timeout passes first.
const SLOW_BLOCK: Duration = Duration::from_secs(1);

#[test]
fn the_upload_timeout_is_read_and_kept_as_each_stock_upload_keeps_it() {
    for (value, error) in [
        ("soon", "::error::Invalid value set for ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS env variable"),
        ("50", "::error::Upload progress stalled."),
    ] {
        for fetched in &stock::ready().uploads {
            let mut trio = Trio::new(fetched, "upload-timeout");
            trio.files(&SOURCE);
            trio.set(|inner| inner.block_delay = SLOW_BLOCK);
            trio.var("ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS", value);
            let outcomes = trio.case(&[("name", "build"), ("path", "src/")]);
            let release = trio.release();
            assert!(!outcomes.stock.success, "{release} {value}");
            let errors = |outcome: &Outcome| outcome.lines.iter().filter(|line| line.starts_with("::error::")).cloned().collect::<Vec<_>>();
            assert_eq!(errors(&outcomes.stock), [error], "{release} {value}");
            outcomes.shows(release, false, errors);
            outcomes.shows(release, false, |outcome| bodies(outcome, "FinalizeArtifact").len());
        }
    }
}

#[test]
fn a_failed_download_leaves_the_others_downloading_as_stock_does() {
    for fetched in &stock::ready().downloads {
        let trio = Trio::new(fetched, "one-fails");
        let names: Vec<String> = (0..7).map(|index| format!("logs-{index}")).collect();
        for name in &names {
            trio.artifact(name, &zip_of(&[(&format!("{name}.txt"), name.as_bytes())]), "application/zip");
        }
        // The newest is listed first, so it is in the first five.
        let failing = names.last().unwrap().clone();
        trio.set(|inner| {
            inner.unsigned.insert(failing.clone());
        });
        let runs = trio.run(&[("pattern", "logs-*"), ("path", "out")]);
        let outcomes = trio.outcomes(&runs);
        let release = trio.release();
        let (stock, ours) = (&outcomes.stock, &outcomes.ours);
        assert!(!stock.success && !ours.success, "{release}");
        let landed = |outcome: &Outcome| outcome.tree.keys().filter(|path| path.ends_with(".txt")).count();
        assert_eq!(landed(stock), names.len() - 1, "{release}: stock downloads all the others");
        let sorted = |outcome: &Outcome| {
            let mut lines = outcome.lines.clone();
            lines.sort();
            lines
        };
        assert_eq!(sorted(ours), sorted(stock), "{release}\nstock: {:#?}\nours: {:#?}", runs.stock, runs.ours);
        assert_eq!((&ours.tree, &ours.calls), (&stock.tree, &stock.calls), "{release}");
    }
}

/// A case `--as` does not cover: whether it uploads, its inputs, what it does to the step's
/// environment, whether the working directory is gone, and what the error line says is not
/// covered.
struct Uncovered {
    upload: bool,
    inputs: &'static [(&'static str, &'static str)],
    change: fn(&mut BTreeMap<String, String>),
    gone: bool,
    what: &'static str,
}

/// Every case a command with `--as` a pinned release does not cover.
const UNCOVERED_CASES: [Uncovered; 11] = [
    Uncovered {
        upload: true,
        inputs: &[("name", "b"), ("path", "src/")],
        change: |env| {
            env.insert("GITHUB_REPOSITORY".to_owned(), String::new());
        },
        gone: false,
        what: "no GITHUB_REPOSITORY set",
    },
    Uncovered {
        upload: true,
        inputs: &[("name", "b"), ("path", "src/"), ("retention-days", "-200000000")],
        change: |_| {},
        gone: false,
        what: "a retention-days past what a date holds (retention-days -200000000 puts the expiry past the dates a timestamp holds)",
    },
    Uncovered {
        upload: true,
        inputs: &[("name", "b"), ("path", "src/"), ("compression-level", "12")],
        change: |_| {},
        gone: false,
        what: "a compression-level zlib refuses (The value of \"options.level\" is out of range. It must be >= -1 and <= 9. Received 12)",
    },
    Uncovered {
        upload: true,
        inputs: &[("name", "b"), ("path", "~/src")],
        change: |env| {
            env.remove("HOME");
        },
        gone: false,
        what: "a `~` in the path input with no HOME set",
    },
    Uncovered {
        upload: false,
        inputs: &[("name", "b"), ("path", "~/out")],
        change: |env| {
            env.remove("HOME");
        },
        gone: false,
        what: "a `~` in the path input with no HOME set",
    },
    Uncovered {
        upload: false,
        inputs: &[("pattern", "logs-{1..5..0}"), ("path", "out")],
        change: |_| {},
        gone: false,
        what: "a brace sequence with a step of 0 in the pattern input 'logs-{1..5..0}'",
    },
    Uncovered {
        upload: false,
        inputs: &[("pattern", "logs-[[:digit:]]"), ("path", "out")],
        change: |_| {},
        gone: false,
        what: "POSIX character classes in the pattern input 'logs-[[:digit:]]'",
    },
    Uncovered {
        upload: false,
        inputs: &[("pattern", "@(logs-a|other)"), ("path", "out")],
        change: |_| {},
        gone: false,
        what: "extglob groups in the pattern input '@(logs-a|other)'",
    },
    Uncovered {
        upload: false,
        inputs: &[("pattern", "{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}"), ("path", "out")],
        change: |_| {},
        gone: false,
        what: "braces in the pattern input '{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}' that expand past \
               100000 patterns",
    },
    Uncovered {
        upload: true,
        inputs: &[("name", "b"), ("path", "src/")],
        change: |_| {},
        gone: true,
        what: "the working directory is gone",
    },
    Uncovered {
        upload: false,
        inputs: &[("name", "b"), ("path", "out")],
        change: |_| {},
        gone: true,
        what: "the working directory is gone",
    },
];

/// Runs `fast-artifact <args>` as a step on `side` with `env`, from a directory of its
/// workspace, which is removed first when `gone`.
fn from_step_dir(side: &Side, args: &[&str], (env, gone): (BTreeMap<String, String>, bool)) -> std::process::Output {
    let dir = side.job.workspace.join("step");
    fs::create_dir_all(&dir).unwrap();
    let script = if gone { "cd \"$1\" && rmdir \"$1\" && shift && exec \"$@\"" } else { "cd \"$1\" && shift && exec \"$@\"" };
    let out = Command::new("/bin/sh").args(["-c", script, "sh"]).arg(&dir).arg(BINARY).args(args).env_clear().envs(env).output().unwrap();
    if !gone {
        fs::remove_dir(&dir).unwrap();
    }
    out
}

/// `text` as a workflow command's message: `%`, CR and LF escaped.
fn escaped(text: &str) -> String {
    text.replace('%', "%25").replace('\r', "%0D").replace('\n', "%0A")
}

/// Asserts `out` is an uncovered step's end on `side`: status [`UNCOVERED`], one line, `line`,
/// nothing on standard error, no request and no file changed from `before`.
fn ended_uncovered(side: &Side, out: &std::process::Output, (line, before): (&str, &Tree)) {
    assert_eq!(out.status.code(), Some(i32::from(UNCOVERED)), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("::error::{}\n", escaped(line)), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    assert!(side.fake.inner().calls.is_empty() && side.fake.inner().rest_calls.is_empty(), "no request: {out:?}");
    assert_eq!(&tree(&side.root), before, "no file changed: {out:?}");
}

#[test]
fn each_uncovered_case_writes_one_line_naming_it_and_exits_78_having_done_nothing_else() {
    let ready = stock::ready();
    for Uncovered { upload, inputs, change, gone, what } in UNCOVERED_CASES {
        for fetched in if upload { &ready.uploads } else { &ready.downloads } {
            let release = fetched.release;
            let side = Side::new(scratch("uncovered-case"));
            write_files(&side.job.workspace, &SOURCE);
            side.fake.add_artifact("logs-a", zip_of(&[("a.txt", b"a")]), "application/zip");
            let output = side.job.output_file().unwrap();
            let mut env = side.job.env(&fetched.action, inputs, &output).unwrap();
            change(&mut env);
            let before = tree(&side.root);
            let version = release.version.to_string();
            let out = from_step_dir(&side, &[release.action.command(), "--as", &version], (env, gone));
            ended_uncovered(&side, &out, (&release.uncovered(what), &before));
        }
    }
}

#[test]
fn a_release_not_pinned_for_the_command_is_not_covered() {
    let ready = stock::ready();
    for (action, command, version) in [(&ready.upload, "upload", "3.0.0"), (&ready.download, "download", "4.6.2")] {
        let side = Side::new(scratch("unknown-release"));
        write_files(&side.job.workspace, &SOURCE);
        let output = side.job.output_file().unwrap();
        let before = tree(&side.root);
        let inputs: &[(&str, &str)] = if command == "upload" { &[("name", "build"), ("path", "src/")] } else { &[("path", "out")] };
        let env = side.job.env(action, inputs, &output).unwrap();
        let out =
            Command::new(BINARY).args([command, "--as", version]).current_dir(&side.job.workspace).env_clear().envs(env).output().unwrap();
        let releases_action = if command == "upload" { releases::Action::Upload } else { releases::Action::Download };
        ended_uncovered(&side, &out, (&releases::unknown(releases_action, version), &before));
    }
}

/// Every release's action directory, as a release holds it, under a fresh directory.
fn assembled() -> PathBuf {
    let out = scratch("assembled");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    bench::launcher::release(&repo, &out, &[("linux-x64".to_owned(), repo.join("LICENSE"))]).unwrap();
    out
}

#[test]
fn a_release_s_action_runs_the_binary_as_its_release() {
    let out = assembled();
    for fetched in stock::ready().uploads.iter().chain(&stock::ready().downloads) {
        let release = fetched.release;
        let action = stock::Action::load(&bench::launcher::release_dir(&out, release)).unwrap();
        let mut trio = Trio::new(fetched, "assembled");
        trio.ours.job.extra.push(("FAST_ARTIFACT_BIN".to_owned(), BINARY.to_owned()));
        let inputs: &[(&str, &str)] = match release.action {
            releases::Action::Upload => {
                trio.files(&SOURCE);
                &[("name", "build"), ("path", "src/")]
            }
            releases::Action::Download => {
                for (name, zip) in logs() {
                    trio.artifact(name, &zip, "application/zip");
                }
                &[("pattern", "logs-*"), ("path", "out")]
            }
        };
        trio.var("ACTIONS_ORCHESTRATION_ID", ORCHESTRATION_ID);
        let stock = trio.stock.job.run(&fetched.action, inputs).unwrap();
        let ours = trio.ours.job.run(&action, inputs).unwrap();
        assert!(stock.success, "{release}: {stock:#?}");
        same(release, inputs, (&trio.stock.outcome(&stock), &trio.ours.outcome(&ours)), (&stock, &ours));
    }
}

/// A step a release's action does not cover: the stock release, the inputs and what is not
/// covered.
type UncoveredStep<'a> = (&'a Fetched, &'a [(&'a str, &'a str)], &'a str);

#[test]
fn a_release_s_action_fails_an_uncovered_step_with_the_binary_s_one_line() {
    let out = assembled();
    let ready = stock::ready();
    let cases: [UncoveredStep; 2] = [
        (
            &ready.uploads[0],
            &[("name", "b"), ("path", "src/"), ("compression-level", "12")],
            "a compression-level zlib refuses (The value of \"options.level\" is out of range. It must be >= -1 and <= 9. Received 12)",
        ),
        (&ready.downloads[0], &[("pattern", "@(logs-a|other)"), ("path", "out")], "extglob groups in the pattern input '@(logs-a|other)'"),
    ];
    for (fetched, inputs, what) in cases {
        let release = fetched.release;
        let action = stock::Action::load(&bench::launcher::release_dir(&out, release)).unwrap();
        let mut side = Side::new(scratch("assembled-uncovered"));
        side.job.extra.push(("FAST_ARTIFACT_BIN".to_owned(), BINARY.to_owned()));
        write_files(&side.job.workspace, &SOURCE);
        let before = tree(&side.job.workspace);
        let ran = side.job.run(&action, inputs).unwrap();
        assert_eq!(ran.status, format!("exit status: {UNCOVERED}"), "{release}: {ran:#?}");
        assert_eq!(ran.lines, [format!("::error::{}", escaped(&release.uncovered(what)))], "{release}");
        assert!(ran.stderr.is_empty(), "{release}: {ran:#?}");
        assert!(side.fake.inner().calls.is_empty() && side.fake.inner().rest_calls.is_empty(), "{release}");
        assert_eq!(tree(&side.job.workspace), before, "{release}");
    }
}
