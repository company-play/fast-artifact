//! The client against an in-process fake of the artifact service and blob storage.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use fake_github::{self as fake, Fake};
use ghartifact::{
    BackendIds, Blob, BlobOptions, BlockUpload, Config, Filter, Level, Progress, Rest, RestArtifact, RestConfig, RestRetry, Retry, Run,
    Service, TwirpRetry, UploadOptions, user_agent,
};
use sha2::{Digest, Sha256};

fn service(fake: &Fake) -> Service {
    Service::new(Config {
        results_url: fake.addr.clone(),
        token: "runtime-token".into(),
        ids: BackendIds { run: "run-a".into(), job: "job-a".into() },
        user_agent: user_agent(None),
        retry: TwirpRetry { attempts: 5, base: Duration::from_millis(1), multiplier: 1.5, max_total: Duration::from_secs(1) },
        log: Arc::new(|_, _| {}),
    })
}

/// Retries without waits, so failures stay fast.
fn quick() -> Retry {
    Retry { tries: 3, delay: Duration::ZERO, max_delay: Duration::ZERO }
}

fn upload_options(connections: usize, queue: usize) -> UploadOptions {
    UploadOptions { block_size: 1024, connections, queue, retry: quick(), ..UploadOptions::default() }
}

fn blob_options() -> BlobOptions {
    BlobOptions { connections: 8, retry: quick(), user_agent: user_agent(None) }
}

/// Bytes that differ at every offset of interest.
fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 + i / 251) as u8).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn no_resign() -> ghartifact::Resign {
    Box::new(|| panic!("no new URL is expected"))
}

#[test]
fn an_upload_commits_the_bytes_written_on_parallel_connections() {
    let fake = Fake::start();
    fake.set(|s| s.block_delay = Duration::from_millis(20));
    let url = service(&fake).create("out", "application/zip", None).unwrap();
    let data = bytes(10_500);
    let mut upload = BlockUpload::new(&url, upload_options(4, 2)).unwrap();
    for piece in data.chunks(333) {
        upload.write_all(piece).unwrap();
    }
    let uploaded = upload.finish().unwrap();

    assert_eq!(uploaded.size, 10_500);
    assert_eq!(uploaded.blocks, 11);
    assert_eq!(uploaded.sha256_hex(), hex(&Sha256::digest(&data)));
    let state = fake.inner();
    assert_eq!(*state.blobs["out"].data, data);
    assert_eq!(state.blobs["out"].content_type, "application/zip");
    assert_eq!(state.block_puts.len(), 11);
    assert_eq!(state.max_in_flight, 4, "every connection sent at once");
    let (ids, _) = &state.commits[0];
    assert_eq!(ids.len(), 11);
    assert!(ids.iter().all(|id| id.len() == 64 && id[..48] == ids[0][..48]));
}

#[test]
fn service_calls_send_the_stock_requests_and_read_both_namings() {
    let fake = Fake::start();
    let service = service(&fake);
    let expires = UNIX_EPOCH + Duration::from_millis(1_765_627_200_123);
    service.create("logs", "application/zip", Some(expires)).unwrap();
    assert_eq!(service.finalize("logs", 123, "abcd").unwrap(), 1);
    fake.set(|s| {
        s.artifacts.push(fake::Stored {
            name: "other".into(),
            id: 7,
            size: 5,
            digest: "sha256:ff".into(),
            run: "run-b".into(),
            job: "job-b".into(),
        });
        s.sig = 9;
    });
    let by_name = service.list(&Filter::Name("logs".into())).unwrap();
    let by_id = service.list(&Filter::Id(7)).unwrap();
    let url = service.signed_url("logs").unwrap();
    let other = service.signed_url_of(&by_id[0]).unwrap();
    fake.set(|s| s.camel = true);
    let all = service.list(&Filter::All).unwrap();
    assert_eq!(service.delete("other").unwrap(), 7);

    assert_eq!(by_name.len(), 1);
    assert_eq!((by_name[0].id, by_name[0].size), (1, 123));
    assert_eq!(by_name[0].digest.as_deref(), Some("sha256:abcd"));
    assert_eq!(by_name[0].created_at, Some(expires));
    assert_eq!(by_id[0].ids, BackendIds { run: "run-b".into(), job: "job-b".into() });
    assert_eq!(all, [by_name[0].clone(), by_id[0].clone()], "camelCase answers read the same");
    assert_eq!(url, format!("{}/blob/logs?sv=1&sig=9", fake.addr));
    assert!(other.ends_with("/blob/other?sv=1&sig=9"));

    let calls = fake.inner().calls.clone();
    let methods: Vec<&str> = calls.iter().map(|c| c.method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "CreateArtifact",
            "FinalizeArtifact",
            "ListArtifacts",
            "ListArtifacts",
            "GetSignedArtifactURL",
            "GetSignedArtifactURL",
            "ListArtifacts",
            "ListArtifacts",
            "DeleteArtifact"
        ]
    );
    let ids = serde_json::json!({"workflow_run_backend_id": "run-a", "workflow_job_run_backend_id": "job-a"});
    let with = |extra: serde_json::Value| {
        let mut body = ids.clone();
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        body
    };
    assert_eq!(
        calls[0].body,
        with(serde_json::json!({"name": "logs", "expires_at": "2025-12-13T12:00:00.123Z", "version": 7, "mime_type": "application/zip"}))
    );
    assert_eq!(calls[1].body, with(serde_json::json!({"name": "logs", "size": "123", "hash": "sha256:abcd"})));
    assert_eq!(calls[2].body, with(serde_json::json!({"name_filter": "logs"})));
    assert_eq!(calls[3].body, with(serde_json::json!({"id_filter": "7"})));
    assert_eq!(calls[4].body, with(serde_json::json!({"name": "logs"})));
    assert_eq!(
        calls[5].body,
        serde_json::json!({"workflow_run_backend_id": "run-b", "workflow_job_run_backend_id": "job-b", "name": "other"})
    );
    assert_eq!(calls[6].body, ids);
    assert_eq!(calls[8].body["workflow_run_backend_id"], "run-b", "delete names the artifact's own run");
    let headers = &calls[0].headers;
    assert_eq!(headers["authorization"], "Bearer runtime-token");
    assert_eq!(headers["content-type"], "application/json");
    assert!(headers["user-agent"].starts_with("@actions/artifact-"));
}

#[test]
fn a_service_call_retries_503_and_gives_up_after_five_attempts() {
    let fake = Fake::start();
    let service = service(&fake);
    fake.set(|s| s.fail_calls = 2);
    service.create("a", "application/zip", None).unwrap();
    assert_eq!(fake.inner().calls.len(), 3);

    fake.set(|s| s.fail_calls = u32::MAX);
    let error = service.create("b", "application/zip", None).unwrap_err().to_string();
    assert_eq!(
        error,
        "Failed to CreateArtifact: Failed to make request after 5 attempts: Failed request: (503) Service Unavailable: try later"
    );
    assert_eq!(fake.inner().calls.len(), 8);
}

#[test]
fn a_failed_block_is_sent_again_and_one_that_keeps_failing_fails_the_upload() {
    let fake = Fake::start();
    let data = bytes(4096);
    fake.set(|s| {
        s.fail_block.insert(2, 1);
    });
    let mut upload = BlockUpload::new(&fake.url("once", 0), upload_options(2, 2)).unwrap();
    upload.write_all(&data).unwrap();
    upload.finish().unwrap();
    assert_eq!(*fake.inner().blobs["once"].data, data);
    assert_eq!(fake.inner().block_puts.iter().filter(|&&i| i == 2).count(), 2);

    fake.set(|s| {
        s.fail_block.insert(1, u32::MAX);
        s.block_puts.clear();
    });
    let mut upload = BlockUpload::new(&fake.url("never", 0), upload_options(2, 2)).unwrap();
    upload.write_all(&data).unwrap();
    let start = Instant::now();
    let written = loop {
        if let Err(error) = upload.write_all(&data[..1]) {
            break error.to_string();
        }
        assert!(start.elapsed() < Duration::from_secs(5), "writes go on after the block failed");
        thread::sleep(Duration::from_millis(1));
    };
    assert!(written.starts_with("uploading a block to "), "a write after the failure fails with it: {written}");
    let error = upload.abort().unwrap().to_string();
    assert!(error.starts_with("uploading a block to "), "{error}");
    assert!(error.contains("/blob/never: HTTP 500: <Error><Code>InternalError"), "{error}");
    assert!(!error.contains("sig="), "the signature stays out of errors");
    let state = fake.inner();
    assert_eq!(state.block_puts.iter().filter(|&&i| i == 1).count(), 3);
    assert_eq!(state.commits.len(), 1, "the failed upload commits nothing");
}

#[test]
fn write_waits_while_every_connection_is_busy_and_the_queue_is_full() {
    let fake = Fake::start();
    fake.set(|s| s.gate_closed = true);
    let data = bytes(6 * 1024);
    let mut upload = BlockUpload::new(&fake.url("slow", 0), upload_options(2, 3)).unwrap();
    upload.write_all(&data[..2048]).unwrap();
    fake.wait_until(|s| s.in_flight == 2);
    upload.write_all(&data[2048..5120]).unwrap();
    assert_eq!(upload.waiting(), 3);

    let returned = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&returned);
    let tail = data[5120..].to_vec();
    let writer = thread::spawn(move || {
        upload.write_all(&tail).unwrap();
        flag.store(true, Ordering::SeqCst);
        upload
    });
    thread::sleep(Duration::from_millis(100));
    assert!(!returned.load(Ordering::SeqCst), "write returned with every slot full");

    fake.set(|s| s.gate_closed = false);
    let uploaded = writer.join().unwrap().finish().unwrap();
    assert_eq!(uploaded.blocks, 6);
    assert_eq!(*fake.inner().blobs["slow"].data, data);
}

#[test]
fn ranges_at_the_blob_edges_read_exactly_and_reuse_one_connection() {
    let fake = Fake::start();
    let data = bytes(10_000);
    fake.put_blob("edges", data.clone());
    fake.put_blob("empty", Vec::new());
    fake.set(|s| s.range_delay = Duration::from_millis(5));
    let blob = Blob::new(fake.url("edges", 0), no_resign(), &blob_options());

    assert_eq!(blob.size().unwrap(), 10_000);
    assert_eq!(blob.read_range(0, 1).unwrap(), data[..1]);
    assert_eq!(blob.read_range(9_999, 1).unwrap(), data[9_999..]);
    assert_eq!(blob.read_range(9_000, 1_000).unwrap(), data[9_000..]);
    assert_eq!(blob.read_range(0, 10_000).unwrap(), data);
    assert_eq!(fake.inner().connections, 1);

    let past = blob.read_range(9_999, 2).unwrap_err().to_string();
    assert!(past.contains("asked for bytes 9999-10000/, got Content-Range 'bytes 9999-9999/10000'"), "{past}");
    let beyond = blob.read_range(10_000, 1).unwrap_err().to_string();
    assert!(beyond.contains("HTTP 416"), "{beyond}");
    let empty = Blob::new(fake.url("empty", 0), no_resign(), &blob_options());
    assert_eq!(empty.size().unwrap(), 0);
}

#[test]
fn a_stalled_block_is_sent_again_and_the_upload_does_not_wait_for_it() {
    let fake = Fake::start();
    fake.set(|s| {
        s.block_delay = Duration::from_millis(2);
        s.stall_block.insert(9);
    });
    let url = service(&fake).create("out", "application/zip", None).unwrap();
    let data = bytes(12 * 1024);

    let start = Instant::now();
    let mut upload = BlockUpload::new(&url, upload_options(2, 2)).unwrap();
    upload.write_all(&data).unwrap();
    let uploaded = upload.finish().unwrap();

    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    assert_eq!((uploaded.blocks, uploaded.raced), (12, 1));
    let state = fake.inner();
    assert_eq!(*state.blobs["out"].data, data);
    assert_eq!(state.stalled_blocks, 1, "the first request is still held when the upload ends");
    assert_eq!(state.block_puts.iter().filter(|index| **index == 9).count(), 2);
}

#[test]
fn a_stalled_range_is_raced_and_the_second_request_wins() {
    let fake = Fake::start();
    let data = bytes(64 << 10);
    fake.put_blob("big", data.clone());
    fake.set(|s| s.range_delay = Duration::from_millis(2));
    let blob = Blob::new(fake.url("big", 0), no_resign(), &blob_options());
    for offset in (0..8).map(|i| i * 4096) {
        blob.read_range(offset, 4096).unwrap();
    }
    fake.set(|s| {
        s.stall.insert(40_960);
    });

    let start = Instant::now();
    let read = blob.read_range(40_960, 4096).unwrap();

    assert_eq!(read, data[40_960..45_056]);
    let state = fake.inner();
    assert_eq!(state.stalled, 1, "the first request is still held when the read returns");
    assert_eq!(state.ranges.iter().filter(|r| r.0 == 40_960).count(), 2);
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
}

#[test]
fn an_expired_url_is_signed_anew_once_for_all_threads() {
    let fake = Fake::start();
    let data = bytes(8192);
    fake.put_blob("logs", data.clone());
    fake.set(|s| s.sig = 2);
    let signed = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&signed);
    let fresh = fake.url("logs", 2);
    let resign = Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(fresh.clone())
    });
    let blob = Blob::new(fake.url("logs", 1), resign, &blob_options());

    thread::scope(|scope| {
        for i in 0..8 {
            let (blob, data) = (&blob, &data);
            scope.spawn(move || assert_eq!(blob.read_range(i * 1024, 1024).unwrap(), data[i as usize * 1024..][..1024]));
        }
    });
    assert_eq!(signed.load(Ordering::SeqCst), 1);

    let stale = fake.url("logs", 1);
    let blob = Blob::new(fake.url("logs", 1), Box::new(move || Ok(stale.clone())), &blob_options());
    let error = blob.read_range(0, 10).unwrap_err().to_string();
    assert!(error.contains("/blob/logs: HTTP 403: <Error><Code>AuthenticationFailed"), "{error}");
}

#[test]
fn a_failed_range_is_read_again_on_a_new_connection_then_fails_loudly() {
    let fake = Fake::start();
    let data = bytes(4096);
    fake.put_blob("flaky", data.clone());
    let blob = Blob::new(fake.url("flaky", 0), no_resign(), &blob_options());
    fake.set(|s| s.fail_ranges = 1);
    assert_eq!(blob.read_range(100, 200).unwrap(), data[100..300]);
    assert_eq!(fake.inner().connections, 2);

    fake.set(|s| {
        s.fail_ranges = u32::MAX;
        s.ranges.clear();
    });
    let error = blob.read_range(0, 10).unwrap_err().to_string();
    assert!(error.contains("/blob/flaky: HTTP 500: <Error><Code>InternalError"), "{error}");
    assert_eq!(fake.inner().ranges.len(), 3);
}

#[test]
fn progress_hears_every_block_once_with_a_growing_count() {
    let fake = Fake::start();
    let url = service(&fake).create("counted", "application/zip", None).unwrap();
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let into = Arc::clone(&heard);
    let options = UploadOptions { progress: Some(Progress(Arc::new(move |sent| into.lock().unwrap().push(sent)))), ..upload_options(3, 2) };
    let mut upload = BlockUpload::new(&url, options).unwrap();
    upload.write_all(&bytes(5_000)).unwrap();
    let uploaded = upload.finish().unwrap();
    let heard = heard.lock().unwrap().clone();
    assert_eq!(heard.len() as u64, uploaded.blocks);
    assert!(heard.windows(2).all(|pair| pair[0] < pair[1]), "{heard:?}");
    assert_eq!(heard.last(), Some(&5_000));
}

#[test]
fn the_head_gives_the_content_type_and_file_name_also_of_an_empty_blob() {
    let fake = Fake::start();
    fake.add_artifact("report.txt", b"hello".to_vec(), "text/plain");
    fake.add_artifact("empty.txt", Vec::new(), "text/plain");
    fake.add_artifact("bundle", b"PK".to_vec(), "application/zip");
    let head = |name: &str| Blob::new(fake.url(name, 0), no_resign(), &blob_options()).head().unwrap().clone();
    let report = head("report.txt");
    assert_eq!(report.size, 5);
    assert_eq!(report.content_type.as_deref(), Some("text/plain"));
    assert_eq!(report.content_disposition.as_deref(), Some("attachment; filename=\"report.txt\"; filename*=UTF-8''report.txt"));
    let empty = head("empty.txt");
    assert_eq!((empty.size, empty.content_type.as_deref()), (0, Some("text/plain")));
    let bundle = head("bundle");
    assert_eq!((bundle.content_type.as_deref(), bundle.content_disposition), (Some("application/zip"), None));
}

fn rest(fake: &Fake, lines: &Arc<std::sync::Mutex<Vec<(Level, String)>>>) -> Rest {
    let into = Arc::clone(lines);
    Rest::new(RestConfig {
        api_url: fake.api(),
        token: "rest-token".into(),
        user_agent: user_agent(None),
        retry: RestRetry { retries: 2, unit: Duration::ZERO },
        log: Arc::new(move |level, line| into.lock().unwrap().push((level, line.to_owned()))),
    })
}

#[test]
fn a_rest_listing_reads_every_page_up_to_the_most_asked() {
    let fake = Fake::start();
    for i in 0..205 {
        fake.add_artifact(&format!("a{i}"), vec![1], "application/zip");
    }
    let lines = Arc::default();
    let run = Run { owner: "o".into(), repo: "r".into(), run_id: Some(42) };
    let all = rest(&fake, &lines).list(&run, 1000).unwrap();
    assert_eq!(all.len(), 205);
    assert_eq!(all[204], RestArtifact { name: "a204".into(), id: 205, size: 1, digest: all[204].digest.clone() });
    assert!(all[0].digest.as_deref().unwrap().starts_with("sha256:"));
    let calls = fake.inner().rest_calls.clone();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[2].path, "/repos/o/r/actions/runs/42/artifacts");
    assert_eq!((calls[2].query["per_page"].as_str(), calls[2].query["page"].as_str()), ("100", "3"));
    let headers = &calls[0].headers;
    assert_eq!(headers["authorization"], "token rest-token");
    assert_eq!(headers["accept"], "application/vnd.github.v3+json");
    assert_eq!(headers["x-github-api-version"], "2022-11-28");
    assert!(headers["user-agent"].starts_with("@actions/artifact-"));
    assert_eq!(
        lines.lock().unwrap().clone(),
        [
            (Level::Info, "Fetching artifact list for workflow run 42 in repository o/r".to_owned()),
            (Level::Debug, "GitHub client configured with: (retries: 2, retry-exempt-status-code: 400,401,403,404,422)".to_owned()),
            (Level::Debug, "Fetching page 2 of artifact list".to_owned()),
            (Level::Debug, "Fetching page 3 of artifact list".to_owned()),
        ]
    );

    let lines = Arc::default();
    let capped = rest(&fake, &lines).list(&run, 150).unwrap();
    assert_eq!(capped.len(), 200, "whole pages up to the most asked");
    assert_eq!(lines.lock().unwrap()[2], (Level::Warning, "Workflow run 42 has 205 artifacts, exceeding the limit of 150. Results will be incomplete as only the first 150 artifacts will be returned".to_owned()));
}

#[test]
fn a_rest_download_url_is_the_redirect_location_not_followed() {
    let fake = Fake::start();
    let id = fake.add_artifact("logs", vec![1, 2, 3], "application/zip");
    let lines = Arc::default();
    let rest = rest(&fake, &lines);
    let run = Run { owner: "o".into(), repo: "r".into(), run_id: None };
    assert_eq!(rest.download_url(&run, id).unwrap(), fake.url("logs", 0));
    let state = fake.inner();
    assert_eq!(state.authorized_reads + state.ranges.len(), 0, "the blob is not read by the REST client");
    drop(state);
    let missing = rest.download_url(&run, 99).unwrap_err().to_string();
    assert_eq!(missing, "Not Found - https://docs.github.com/rest");
    let found = rest.by_name(&run, "logs").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(fake.inner().rest_calls.last().unwrap().path, "/repos/o/r/actions/runs/NaN/artifacts");

    fake.set(|s| s.rest_token = "other".into());
    let refused = rest.list(&run, 1000).unwrap_err().to_string();
    assert_eq!(refused, "Bad credentials - https://docs.github.com/rest");
    assert_eq!(fake.inner().rest_calls.len(), 4, "a 401 is not tried again");
}
