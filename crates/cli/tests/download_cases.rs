//! Download's selection, the REST path, digests, raw payloads, `skip-decompress`, and failures
//! that must not print a signature.

mod common;

use std::fs;
use std::path::Path;

use common::{Job, expected, sha256_hex, tree, zip_of};
use fast_artifact::download;

/// Adds an artifact `name` zipping one file `<name>.txt` holding `name`; answers its id.
fn place(job: &Job, name: &str) -> u64 {
    let file = format!("{name}.txt");
    job.fake.add_artifact(name, zip_of(&[(&file, name.as_bytes())]), "application/zip")
}

#[test]
fn by_name_the_newest_lands_in_the_path_itself() {
    let job = Job::new("by-name");
    job.fake.add_artifact("same", zip_of(&[("v.txt", b"old")]), "application/zip");
    job.fake.add_artifact("same", zip_of(&[("v.txt", b"new")]), "application/zip");
    let ran = job.run(download::run, &job.env(&[("name", "same"), ("path", "out")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert!(ran.has("::debug::More than one artifact found for a single name, returning newest (id: 2)"));
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("v.txt", b"new")]));
}

#[test]
fn a_pattern_picks_by_name_into_a_directory_each_or_merged() {
    let job = Job::new("pattern");
    for name in ["logs-a", "logs-b", "other"] {
        place(&job, name);
    }
    let ran = job.run(download::run, &job.env(&[("pattern", "logs-*"), ("path", "out")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    let shown = ran.shown();
    assert_eq!(
        shown[..5],
        [
            "Found 3 artifact(s)",
            "Filtering artifacts by pattern 'logs-*'",
            "Preparing to download the following artifacts:",
            &format!("- logs-b (ID: 2, Size: {}, Expected Digest: {})", size(&job, 2), digest(&job, 2)),
            &format!("- logs-a (ID: 1, Size: {}, Expected Digest: {})", size(&job, 1), digest(&job, 1)),
        ]
    );
    assert_eq!(shown[shown.len() - 2..], ["Total of 2 artifact(s) downloaded", "Download artifact has finished successfully"]);
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("logs-a/logs-a.txt", b"logs-a"), ("logs-b/logs-b.txt", b"logs-b")]));

    let merged = job.run(download::run, &job.env(&[("pattern", "logs-*"), ("merge-multiple", "true"), ("path", "merged")]));
    assert!(!merged.failed, "{:#?}", merged.lines);
    assert_eq!(tree(&job.workspace.join("merged")), expected(&[("logs-a.txt", b"logs-a"), ("logs-b.txt", b"logs-b")]));
}

fn size(job: &Job, id: u64) -> u64 {
    job.fake.inner().artifacts.iter().find(|artifact| artifact.id == id).unwrap().size
}

fn digest(job: &Job, id: u64) -> String {
    job.fake.inner().artifacts.iter().find(|artifact| artifact.id == id).unwrap().digest.clone()
}

#[test]
fn artifact_ids_pick_some_and_name_the_missing() {
    let job = Job::new("ids");
    for name in ["x", "y", "z"] {
        place(&job, name);
    }
    let ran = job.run(download::run, &job.env(&[("artifact-ids", "1, 3,99"), ("path", "out")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert_eq!(
        ran.shown()[..3],
        ["Downloading artifacts by ID", "Found 3 artifact(s)", "::warning::Could not find the following artifact IDs: 99"]
    );
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("x/x.txt", b"x"), ("z/z.txt", b"z")]));
}

#[test]
fn a_whole_run_comes_down_each_artifact_in_its_own_directory() {
    let job = Job::new("whole-run");
    let names = ["a1", "a2", "a3", "a4", "a5", "a6", "a7"];
    for name in names {
        place(&job, name);
    }
    let ran = job.run(download::run, &job.env(&[("path", "all")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert_eq!(
        ran.shown()[..3],
        [
            "Found 7 artifact(s)",
            "No input name, artifact-ids or pattern filtered specified, downloading all artifacts",
            "An extra directory with the artifact name will be created for each download",
        ]
    );
    let files: Vec<(String, Vec<u8>)> = names.iter().map(|name| (format!("{name}/{name}.txt"), name.as_bytes().to_vec())).collect();
    let files: Vec<(&str, &[u8])> = files.iter().map(|(path, data)| (path.as_str(), data.as_slice())).collect();
    assert_eq!(tree(&job.workspace.join("all")), expected(&files));
    assert!(ran.has("Total of 7 artifact(s) downloaded"));
    assert_eq!(job.outputs()["download-path"], job.path("all"));
}

#[test]
fn nothing_matching_succeeds_and_makes_no_directory() {
    let job = Job::new("nothing");
    place(&job, "only");
    let ran = job.run(download::run, &job.env(&[("pattern", "nope*"), ("path", "none")]));
    assert!(!ran.failed);
    assert_eq!(
        ran.shown(),
        [
            "Found 1 artifact(s)",
            "Filtering artifacts by pattern 'nope*'",
            "Total of 0 artifact(s) downloaded",
            "Download artifact has finished successfully",
        ]
    );
    assert!(!job.workspace.join("none").exists());
    assert_eq!(job.outputs()["download-path"], job.path("none"));
}

#[test]
fn with_a_token_the_rest_api_lists_and_its_redirect_is_read_without_the_token() {
    let job = Job::new("rest");
    let a = place(&job, "a");
    let b = place(&job, "b");
    job.fake.set(|state| state.stale_urls = 1);
    let token = [("github-token", "rest-token"), ("repository", "other/repo"), ("run-id", "99")];
    let ran = job.run(download::run, &job.env(&[&token[..], &[("path", "out")]].concat()));
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert_eq!(
        ran.shown()[..4],
        [
            "Fetching artifact list for workflow run 99 in repository other/repo",
            "Found 2 artifact(s)",
            "No input name, artifact-ids or pattern filtered specified, downloading all artifacts",
            "An extra directory with the artifact name will be created for each download",
        ]
    );
    assert!(ran.has("Downloading artifact '1' from 'other/repo'"));
    assert!(ran.has(&format!("Redirecting to blob download url: {}/blob/b", job.fake.addr)));
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("a/a.txt", b"a"), ("b/b.txt", b"b")]));
    {
        let state = job.fake.inner();
        let paths: Vec<&str> = state.rest_calls.iter().map(|call| call.path.as_str()).collect();
        assert_eq!(paths[0], "/repos/other/repo/actions/runs/99/artifacts");
        let redirects = paths.iter().filter(|path| path.ends_with("/zip")).count();
        assert_eq!(redirects, 3, "one each, and one more for the stale URL: {paths:?}");
        assert!(paths.contains(&format!("/repos/other/repo/actions/artifacts/{a}/zip").as_str()));
        assert!(paths.contains(&format!("/repos/other/repo/actions/artifacts/{b}/zip").as_str()));
        assert_eq!(state.authorized_reads, 0, "blob storage never sees the token");
        assert!(state.calls.is_empty(), "the artifact service is not asked");
    }

    let named = job.run(download::run, &job.env(&[&token[..], &[("name", "b"), ("path", "named")]].concat()));
    assert!(!named.failed, "{:#?}", named.lines);
    assert_eq!(job.fake.inner().rest_calls.iter().rev().nth(1).unwrap().query["name"], "b");
    assert_eq!(tree(&job.workspace.join("named")), expected(&[("b.txt", b"b")]));

    let refused = job.run(download::run, &job.env(&[("github-token", "wrong"), ("repository", "other/repo"), ("name", "b")]));
    assert!(refused.failed);
    assert_eq!(refused.lines.last().unwrap(), "::error::Unable to download artifact(s): Bad credentials - https://docs.github.com/rest");
}

#[test]
fn an_expired_service_url_is_signed_again() {
    let job = Job::new("resign");
    place(&job, "late");
    job.fake.set(|state| state.stale_urls = 1);
    let ran = job.run(download::run, &job.env(&[("name", "late"), ("path", "out")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    let signed = job.fake.inner().calls.iter().filter(|call| call.method == "GetSignedArtifactURL").count();
    assert_eq!(signed, 2);
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("late.txt", b"late")]));
}

#[test]
fn a_digest_mismatch_does_what_digest_mismatch_says() {
    let job = Job::new("digest");
    place(&job, "bad");
    let real = digest(&job, 1);
    let listed = format!("sha256:{}", "0".repeat(64));
    job.fake.set(|state| state.artifacts[0].digest = listed.clone());
    let line = "Artifact 'bad' digest validation failed. Please verify the integrity of the artifact.";
    for (setting, said) in [("ignore", None), ("info", Some(line.to_owned())), ("warn", Some(format!("::warning::{line}")))] {
        let ran = job.run(download::run, &job.env(&[("name", "bad"), ("path", setting), ("digest-mismatch", setting)]));
        assert!(!ran.failed, "{setting}: {:#?}", ran.lines);
        assert_eq!(ran.lines.iter().any(|shown| shown.contains(line)), said.is_some(), "{setting}");
        if let Some(said) = said {
            assert!(ran.has(&said), "{setting}");
        }
        assert!(ran.has(&format!("::debug::Computed digest: {real}")));
        assert!(ran.has(&format!("::debug::Expected digest: {listed}")));
    }
    let ran = job.run(download::run, &job.env(&[("name", "bad"), ("path", "error")]));
    assert!(ran.failed);
    assert_eq!(
        ran.lines.last().unwrap(),
        "::error::Unable to download artifact(s): Digest validation failed for artifact(s): bad. Use 'digest-mismatch: warn' to continue on mismatch."
    );
    assert!(!ran.has("Total of 1 artifact(s) downloaded"));
    assert_eq!(fs::read(job.workspace.join("error/bad.txt")).unwrap(), b"bad", "the files are there all the same");
}

#[test]
fn a_payload_that_is_not_a_zip_is_saved_under_its_disposition_name() {
    let job = Job::new("raw");
    let notes = "caf\u{e9} notes\n".repeat(1000).into_bytes();
    job.fake.add_artifact("notes", notes.clone(), "text/plain");
    job.fake.set(|state| {
        state.blobs.get_mut("notes").unwrap().content_disposition =
            "attachment; filename=\"r?sum?.txt\"; filename*=UTF-8''r%C3%A9sum%C3%A9.txt".to_owned();
    });
    let ran = job.run(download::run, &job.env(&[("name", "notes"), ("path", "out")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    let file = job.path("out/r\u{e9}sum\u{e9}.txt");
    assert!(ran.has(&format!("Downloading raw file (non-zip) to: {file}")));
    assert!(ran.has(&format!("SHA256 digest of downloaded artifact is {}", sha256_hex(&notes))));
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("r\u{e9}sum\u{e9}.txt", &notes)]));
}

#[test]
fn skip_decompress_keeps_a_zip_as_it_came() {
    let job = Job::new("skip");
    let zip = zip_of(&[("inside.txt", b"stays zipped")]);
    job.fake.add_artifact("kept", zip.clone(), "application/zip");
    let ran = job.run(download::run, &job.env(&[("name", "kept"), ("path", "out"), ("skip-decompress", "true")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert!(ran.has(
        "::debug::Content-Type: application/zip, mimeType: application/zip, urlEndsWithZip: false, isZip: true, skipDecompress: true"
    ));
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("artifact", &zip)]));
}

#[test]
fn a_blob_read_that_keeps_failing_fails_without_its_signature() {
    let job = Job::new("read-fails");
    place(&job, "flaky");
    job.fake.set(|state| state.fail_ranges = u32::MAX);
    let ran = job.run(download::run, &job.env(&[("name", "flaky"), ("path", "out")]));
    assert!(ran.failed);
    let last = ran.lines.last().unwrap();
    let start = format!(
        "::error::Unable to download artifact(s): Unable to download and extract artifact: reading the size of {}/blob/flaky: HTTP 500",
        job.fake.addr
    );
    assert!(last.starts_with(&start), "{last}");
    assert!(Path::new(&job.path("out")).exists(), "the directory is made before the read");
}

/// The silence the stall cases give a request, short so they stay fast.
const SILENCE: std::time::Duration = std::time::Duration::from_millis(300);

/// The longest a stall case may take: past the silence and its retries, short of the fake's
/// own hold.
const STALL_CASE_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

#[test]
fn a_first_range_read_that_never_answers_is_read_again_once_silent() {
    let mut job = Job::new("stalled-range");
    job.silence = SILENCE;
    place(&job, "logs");
    job.fake.set(|s| {
        s.stall.insert(0);
    });
    let start = std::time::Instant::now();
    let ran = job.run(download::run, &job.env(&[("name", "logs"), ("path", "out")]));
    let took = start.elapsed();
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert!(took >= SILENCE && took < STALL_CASE_LIMIT, "{took:?}");
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("logs.txt", b"logs")]));
    assert_eq!(job.fake.inner().ranges.iter().filter(|range| **range == (0, 0)).count(), 2, "the bytes=0-0 read, again");
}

#[test]
fn a_download_whose_every_request_stalls_fails_with_a_line_and_does_not_hang() {
    let mut job = Job::new("stalled-download");
    job.silence = SILENCE;
    place(&job, "logs");
    job.fake.set(|s| s.stall_every = true);
    let start = std::time::Instant::now();
    let ran = job.run(download::run, &job.env(&[("name", "logs"), ("path", "out")]));
    assert!(start.elapsed() < STALL_CASE_LIMIT, "{:?}", start.elapsed());
    assert!(ran.failed);
    let last = ran.lines.last().unwrap();
    assert!(
        last.starts_with("::error::Unable to download artifact(s): Unable to download and extract artifact: reading the size of ")
            && last.contains("timeout"),
        "{last}"
    );
}

/// The stock text of a name the run does not hold, as the error line starts.
const NOT_FOUND: &str = "::error::Unable to download artifact(s): Artifact not found for name: ";

/// The service calls of `job` of `method`.
fn calls_of(job: &Job, method: &str) -> Vec<serde_json::Value> {
    job.fake.inner().calls.iter().filter(|call| call.method == method).map(|call| call.body.clone()).collect()
}

/// How long the service retry rules let a lagging listing be asked again in the lagging cases.
const LISTING_BOUND: std::time::Duration = std::time::Duration::from_millis(300);

/// Listings that leave out an artifact just finalized, in the stale-listing case.
const STALE_LISTINGS: u32 = 3;

#[test]
fn a_name_finalized_just_before_and_not_listed_yet_is_listed_again_and_downloaded() {
    let mut job = Job::new("stale-listing");
    job.twirp_base = std::time::Duration::from_secs(5);
    place(&job, "fresh");
    job.fake.set(|s| {
        s.unlisted.insert("fresh".to_owned(), STALE_LISTINGS);
    });
    let ran = job.run(download::run, &job.env(&[("name", "fresh"), ("path", "out")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert_eq!(tree(&job.workspace.join("out")), expected(&[("fresh.txt", b"fresh")]));
    let lists = calls_of(&job, "ListArtifacts").len();
    assert_eq!(lists, usize::try_from(STALE_LISTINGS).unwrap() + 1, "listed again until listed, and no more");
    assert_eq!(calls_of(&job, "GetSignedArtifactURL").len(), 2, "one to learn it exists, one to download it");
    assert!(!ran.lines.iter().any(|line| line.starts_with("::warning::") || line.starts_with("::error::")), "{:#?}", ran.lines);
}

#[test]
fn a_name_the_run_does_not_hold_fails_at_once_with_the_stock_text() {
    let mut job = Job::new("absent-name");
    job.twirp_base = std::time::Duration::from_secs(5);
    place(&job, "other");
    let start = std::time::Instant::now();
    let ran = job.run(download::run, &job.env(&[("name", "absent"), ("path", "out")]));
    assert!(start.elapsed() < LISTING_BOUND, "{:?}", start.elapsed());
    assert!(ran.failed);
    let error = ran.lines.iter().find(|line| line.starts_with("::error::")).unwrap();
    assert!(error.starts_with(&format!("{NOT_FOUND}absent%0A")), "{error}");
    assert_eq!(calls_of(&job, "ListArtifacts").len(), 1, "no listing again");
    assert_eq!(calls_of(&job, "GetSignedArtifactURL").len(), 1, "one ask, answered not_found");
}

#[test]
fn a_listing_that_never_shows_a_signed_artifact_ends_at_the_bound_with_the_stock_text() {
    let mut job = Job::new("never-listed");
    job.twirp_base = LISTING_BOUND;
    place(&job, "lagging");
    job.fake.set(|s| {
        s.unlisted.insert("lagging".to_owned(), u32::MAX);
    });
    let start = std::time::Instant::now();
    let ran = job.run(download::run, &job.env(&[("name", "lagging"), ("path", "out")]));
    let took = start.elapsed();
    assert!(took >= LISTING_BOUND && took < LISTING_BOUND * 10, "{took:?}");
    assert!(ran.failed);
    let error = ran.lines.iter().find(|line| line.starts_with("::error::")).unwrap();
    assert!(error.starts_with(&format!("{NOT_FOUND}lagging%0A")), "{error}");
    assert!(calls_of(&job, "ListArtifacts").len() > 2, "listed again, back to back, until the bound");
    assert!(!job.workspace.join("out").exists());
}

#[test]
fn a_download_lists_no_artifact_by_id_and_signs_each_as_listed() {
    let job = Job::new("no-id-listing");
    for name in ["x", "y"] {
        place(&job, name);
    }
    for inputs in [&[("name", "x"), ("path", "a")][..], &[("pattern", "*"), ("path", "b")], &[("artifact-ids", "1,2"), ("path", "c")]] {
        let ran = job.run(download::run, &job.env(inputs));
        assert!(!ran.failed, "{inputs:?}: {:#?}", ran.lines);
    }
    let lists = calls_of(&job, "ListArtifacts");
    assert!(lists.iter().all(|body| body.get("id_filter").is_none()), "{lists:#?}");
    assert_eq!(lists.len(), 3, "one listing a download");
    let signed: Vec<String> = calls_of(&job, "GetSignedArtifactURL").iter().map(|body| body["name"].as_str().unwrap().to_owned()).collect();
    assert_eq!(signed.len(), 5, "x; x and y; x and y");
    assert_eq!(tree(&job.workspace.join("a")), expected(&[("x.txt", b"x")]));
}
