//! Upload's input cases: finding nothing, bad retention, overwrite, unzipped files, level 0,
//! GHES, and a failing block.

mod common;

use std::fs;

use common::{Job, sha256_hex};
use fast_artifact::upload;

#[test]
fn finding_nothing_does_what_if_no_files_found_says() {
    let job = Job::new("no-files");
    let text = "No files were found with the provided path: missing/. No artifacts will be uploaded.";
    for (setting, line, failed) in
        [("warn", format!("::warning::{text}"), false), ("error", format!("::error::{text}"), true), ("ignore", text.to_owned(), false)]
    {
        let ran = job.run(upload::run, &job.env(&[("path", "missing/"), ("if-no-files-found", setting)]));
        assert_eq!(ran.shown(), [line]);
        assert_eq!(ran.failed, failed, "{setting}");
    }
    assert!(job.fake.inner().calls.is_empty(), "nothing reaches the service");
}

#[test]
fn a_bad_retention_fails_the_step_and_the_upload_still_runs() {
    let job = Job::new("retention");
    common::write_files(&job.workspace, &[("f.txt", b"x")]);
    let ran = job.run(upload::run, &job.env(&[("name", "soon"), ("path", "f.txt"), ("retention-days", "soon")]));
    assert_eq!(ran.lines[0], "::error::Invalid retention-days");
    assert!(ran.failed);
    assert!(ran.has("Artifact soon successfully finalized. Artifact ID 1"));
    assert!(job.fake.inner().calls[0].body.get("expires_at").is_none(), "no retention asked");

    let ran = job.run(upload::run, &job.env(&[("name", "kept"), ("path", "f.txt"), ("retention-days", "120")]));
    assert!(!ran.failed);
    assert!(ran.has(
        "::warning::Retention days cannot be greater than the maximum allowed retention set within the repository. Using 90 instead."
    ));
    let create = job.fake.inner().calls.iter().rfind(|call| call.method == "CreateArtifact").unwrap().body.clone();
    assert_eq!(create["expires_at"], "2027-03-13T12:00:00Z", "90 days from the clock");
}

#[test]
fn overwrite_deletes_first_and_without_it_create_is_refused() {
    let job = Job::new("overwrite");
    common::write_files(&job.workspace, &[("f.txt", b"first")]);
    let first = job.run(upload::run, &job.env(&[("name", "dup"), ("path", "f.txt"), ("overwrite", "true")]));
    assert!(!first.failed, "{:#?}", first.lines);
    assert!(first.has("::debug::Skipping deletion of 'dup', it does not exist"));

    let again = job.run(upload::run, &job.env(&[("name", "dup"), ("path", "f.txt")]));
    assert!(again.failed);
    assert_eq!(
        again.lines.last().unwrap(),
        "::error::Failed to CreateArtifact: Received non-retryable error: Failed request: (409) Conflict: an artifact with this name already exists on the workflow run"
    );

    let replaced = job.run(upload::run, &job.env(&[("name", "dup"), ("path", "f.txt"), ("overwrite", "true")]));
    assert!(!replaced.failed, "{:#?}", replaced.lines);
    let shown = replaced.shown();
    assert_eq!(shown[0], "With the provided path, there will be 1 file uploaded");
    assert_eq!(shown[1], "Artifact 'dup' (ID: 1) deleted");
    assert!(replaced.has("Artifact dup successfully finalized. Artifact ID 2"));
    let ids: Vec<u64> = job.fake.inner().artifacts.iter().map(|artifact| artifact.id).collect();
    assert_eq!(ids, [2]);
}

#[test]
fn archive_false_uploads_one_file_as_it_is_and_refuses_two() {
    let job = Job::new("unzipped");
    let page = b"<html><body>report</body></html>".repeat(100_000);
    common::write_files(&job.workspace, &[("out/report.html", &page), ("out/other.txt", b"x")]);
    let ran = job.run(upload::run, &job.env(&[("path", "out/report.html"), ("archive", "false")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    {
        let state = job.fake.inner();
        assert_eq!(*state.blobs["report.html"].data, page);
        assert_eq!(state.blobs["report.html"].content_type, "text/html");
        assert_eq!(state.artifacts[0].name, "report.html");
    }
    assert!(ran.has("Uploading artifact: report.html"));
    assert!(ran.has(&format!("::debug::Creating raw file upload stream for: {}", job.path("out/report.html"))));
    let size = page.len();
    assert!(ran.has(&format!("Artifact artifact has been successfully uploaded! Final size is {size} bytes. Artifact ID is 1")));
    assert_eq!(job.outputs()["artifact-digest"], sha256_hex(&page));

    let two = job.run(upload::run, &job.env(&[("path", "out/"), ("archive", "false")]));
    assert!(two.failed);
    assert_eq!(
        two.shown(),
        [
            "With the provided path, there will be 2 files uploaded",
            "::error::When 'archive' is set to false, only a single file can be uploaded. Found 2 files to upload.",
        ]
    );
    assert_eq!(job.fake.inner().artifacts.len(), 1, "nothing more was created");
}

#[test]
fn compression_level_0_stores_and_still_unpacks() {
    let job = Job::new("level-0");
    let text = b"the same line again and again\n".repeat(50_000);
    common::write_files(&job.workspace, &[("logs/a.log", &text)]);
    let ran = job.run(upload::run, &job.env(&[("name", "stored"), ("path", "logs"), ("compression-level", "0")]));
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert!(ran.has("::debug::Creating Artifact archive with compressionLevel: 0"));
    let size = job.fake.inner().blobs["stored"].data.len();
    assert!(size > text.len(), "level 0 stores: {size} bytes for {} of text", text.len());
    let down = job.run(fast_artifact::download::run, &job.env(&[("name", "stored"), ("path", "back")]));
    assert!(!down.failed, "{:#?}", down.lines);
    assert_eq!(fs::read(job.workspace.join("back/a.log")).unwrap(), text);
}

#[test]
fn ghes_is_refused_as_the_stock_client_refuses_it() {
    let job = Job::new("ghes");
    common::write_files(&job.workspace, &[("f.txt", b"x")]);
    let mut env = job.env(&[("path", "f.txt"), ("overwrite", "true")]);
    env.insert("GITHUB_SERVER_URL".into(), "https://github.acme.internal".into());
    let ran = job.run(upload::run, &env);
    assert!(ran.failed);
    let refusal = "@actions/artifact v2.0.0+, upload-artifact@v4+ and download-artifact@v4+ are not currently supported on GHES.";
    let advice = "%0A%0AErrors can be temporary, so please try again and optionally run the action with debug mode enabled for more information.%0A%0AIf the error persists, please check whether";
    let after = ran.lines.iter().position(|line| line.starts_with("::debug::Root artifact directory is ")).unwrap();
    assert_eq!(
        ran.lines[after + 1..],
        [
            format!(
                "::warning::Delete Artifact failed with error: GHESNotSupportedError: {refusal}.{advice} Actions and API requests are operating normally at [https://githubstatus.com](https://www.githubstatus.com)."
            ),
            format!("::debug::Unable to delete artifact: {refusal}"),
            format!(
                "::warning::Artifact upload failed with error: GHESNotSupportedError: {refusal}.{advice} Actions is operating normally at [https://githubstatus.com](https://www.githubstatus.com)."
            ),
            format!("::error::{refusal}"),
        ]
    );
    assert!(job.fake.inner().calls.is_empty());
}

#[test]
fn a_block_that_keeps_failing_fails_the_upload_without_its_signature() {
    let job = Job::new("block-fails");
    common::write_files(&job.workspace, &[("big.bin", &common::mixed(3 << 20, 3))]);
    job.fake.set(|state| {
        state.fail_block.insert(0, u32::MAX);
    });
    let ran = job.run(upload::run, &job.env(&[("name", "doomed"), ("path", "big.bin"), ("compression-level", "0")]));
    assert!(ran.failed);
    let last = ran.lines.last().unwrap();
    assert!(last.starts_with(&format!("::error::uploading a block to {}/blob/doomed: HTTP 500", job.fake.addr)), "{last}");
    let state = job.fake.inner();
    assert!(state.commits.is_empty() && state.artifacts.is_empty(), "nothing committed or finalized");
}

/// The silence the stall cases give a request, short so they stay fast.
const SILENCE: std::time::Duration = std::time::Duration::from_millis(300);

/// The longest a stall case may take: past the silence and its retries, short of the fake's
/// own hold.
const STALL_CASE_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

#[test]
fn a_first_and_only_block_whose_answer_never_comes_is_won_by_its_racer_once_silent() {
    let mut job = Job::new("stalled-block");
    job.silence = SILENCE;
    common::write_files(&job.workspace, &[("f.txt", b"one small file")]);
    job.fake.set(|s| {
        s.stall_block.insert(0);
    });
    let start = std::time::Instant::now();
    let ran = job.run(upload::run, &job.env(&[("name", "one"), ("path", "f.txt")]));
    let took = start.elapsed();
    assert!(!ran.failed, "{:#?}", ran.lines);
    assert!(took >= SILENCE && took < STALL_CASE_LIMIT, "{took:?}");
    assert_eq!(job.fake.inner().block_puts, [0, 0]);
    assert!(ran.lines.iter().any(|line| line == "1 block request(s) ran long and were sent again on a new connection"), "{:#?}", ran.lines);
}

/// The upload timeout of the every-racer-silent case, in ms: past the silences that start
/// every racer.
const RACED_UPLOAD_TIMEOUT_MS: &str = "1500";

/// Requests that race for one block at most.
const RACERS: usize = 3;

#[test]
fn an_upload_whose_every_racer_is_silent_fails_as_stock_once_no_block_is_sent_for_the_upload_timeout() {
    let mut job = Job::new("stalled-upload");
    job.silence = SILENCE;
    common::write_files(&job.workspace, &[("f.txt", b"one small file")]);
    job.fake.set(|s| s.stall_every = true);
    let mut env = job.env(&[("name", "one"), ("path", "f.txt")]);
    env.insert("ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS".to_owned(), RACED_UPLOAD_TIMEOUT_MS.to_owned());
    let start = std::time::Instant::now();
    let ran = job.run(upload::run, &env);
    assert!(start.elapsed() < STALL_CASE_LIMIT, "{:?}", start.elapsed());
    assert!(ran.failed);
    let shown = ran.shown();
    assert_eq!(shown[shown.len() - 2..], ["Beginning upload of artifact content to blob storage", "::error::Upload progress stalled."]);
    assert_eq!(job.fake.inner().block_puts.len(), RACERS, "every racer, and no try again");
}

#[test]
fn no_block_sent_for_the_upload_timeout_fails_as_stock_and_a_bad_one_fails_at_once() {
    let job = Job::new("upload-timeout");
    common::write_files(&job.workspace, &[("f.txt", b"one small file")]);
    job.fake.set(|s| s.block_delay = std::time::Duration::from_secs(1));
    let mut env = job.env(&[("name", "slow"), ("path", "f.txt")]);
    env.insert("ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS".to_owned(), "50".to_owned());
    let start = std::time::Instant::now();
    let ran = job.run(upload::run, &env);
    assert!(start.elapsed() < STALL_CASE_LIMIT, "{:?}", start.elapsed());
    assert!(ran.failed);
    let shown = ran.shown();
    assert_eq!(shown[shown.len() - 2..], ["Beginning upload of artifact content to blob storage", "::error::Upload progress stalled."]);
    assert!(!job.fake.inner().calls.iter().any(|call| call.method == "FinalizeArtifact"));

    env.insert("ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS".to_owned(), "soon".to_owned());
    env.insert("INPUT_NAME".to_owned(), "bad".to_owned());
    let ran = job.run(upload::run, &env);
    assert!(ran.failed);
    let shown = ran.shown();
    assert_eq!(
        shown[shown.len() - 2..],
        [
            "Beginning upload of artifact content to blob storage",
            "::error::Invalid value set for ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS env variable"
        ]
    );
    assert!(!job.fake.inner().block_puts.is_empty(), "the slow upload's block, and none of this one's");
    assert_eq!(job.fake.inner().block_puts.len(), 1);
}
