//! The client against an in-process fake of the artifact service and blob storage.

mod fake;

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use fake::Fake;
use ghartifact::{
    BackendIds, Blob, BlobOptions, BlockUpload, Config, Filter, Retry, Service, TwirpRetry,
    UploadOptions, user_agent,
};
use sha2::{Digest, Sha256};

fn service(fake: &Fake) -> Service {
    Service::new(Config {
        results_url: fake.addr.clone(),
        token: "runtime-token".into(),
        ids: BackendIds {
            run: "run-a".into(),
            job: "job-a".into(),
        },
        user_agent: user_agent(None),
        retry: TwirpRetry {
            attempts: 5,
            base: Duration::from_millis(1),
            multiplier: 1.5,
            max_total: Duration::from_secs(1),
        },
        log: |_| {},
    })
}

/// Retries without waits, so failures stay fast.
fn quick() -> Retry {
    Retry {
        tries: 3,
        delay: Duration::ZERO,
        max_delay: Duration::ZERO,
    }
}

fn upload_options(connections: usize, queue: usize) -> UploadOptions {
    UploadOptions {
        block_size: 1024,
        connections,
        queue,
        retry: quick(),
        ..UploadOptions::default()
    }
}

fn blob_options() -> BlobOptions {
    BlobOptions {
        connections: 8,
        retry: quick(),
        user_agent: user_agent(None),
    }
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
    let url = service(&fake)
        .create("out", "application/zip", None)
        .unwrap();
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
    assert_eq!(state.blobs["out"].data, data);
    assert_eq!(state.blobs["out"].content_type, "application/zip");
    assert_eq!(state.block_puts.len(), 11);
    assert_eq!(state.max_in_flight, 4, "every connection sent at once");
    let (ids, _) = &state.commits[0];
    assert_eq!(ids.len(), 11);
    assert!(
        ids.iter()
            .all(|id| id.len() == 64 && id[..48] == ids[0][..48])
    );
}

#[test]
fn service_calls_send_the_stock_requests_and_read_both_namings() {
    let fake = Fake::start();
    let service = service(&fake);
    let expires = UNIX_EPOCH + Duration::from_millis(1_765_627_200_123);
    service
        .create("logs", "application/zip", Some(expires))
        .unwrap();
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
    assert_eq!(
        by_id[0].ids,
        BackendIds {
            run: "run-b".into(),
            job: "job-b".into()
        }
    );
    assert_eq!(
        all,
        [by_name[0].clone(), by_id[0].clone()],
        "camelCase answers read the same"
    );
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
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    assert_eq!(
        calls[0].body,
        with(
            serde_json::json!({"name": "logs", "expires_at": "2025-12-13T12:00:00.123Z", "version": 7, "mime_type": "application/zip"})
        )
    );
    assert_eq!(
        calls[1].body,
        with(serde_json::json!({"name": "logs", "size": "123", "hash": "sha256:abcd"}))
    );
    assert_eq!(
        calls[2].body,
        with(serde_json::json!({"name_filter": "logs"}))
    );
    assert_eq!(calls[3].body, with(serde_json::json!({"id_filter": "7"})));
    assert_eq!(calls[4].body, with(serde_json::json!({"name": "logs"})));
    assert_eq!(
        calls[5].body,
        serde_json::json!({"workflow_run_backend_id": "run-b", "workflow_job_run_backend_id": "job-b", "name": "other"})
    );
    assert_eq!(calls[6].body, ids);
    assert_eq!(
        calls[8].body["workflow_run_backend_id"], "run-b",
        "delete names the artifact's own run"
    );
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
    let error = service
        .create("b", "application/zip", None)
        .unwrap_err()
        .to_string();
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
    assert_eq!(fake.inner().blobs["once"].data, data);
    assert_eq!(
        fake.inner().block_puts.iter().filter(|&&i| i == 2).count(),
        2
    );

    fake.set(|s| {
        s.fail_block.insert(1, u32::MAX);
        s.block_puts.clear();
    });
    let mut upload = BlockUpload::new(&fake.url("never", 0), upload_options(2, 2)).unwrap();
    upload.write_all(&data).unwrap();
    let error = upload.finish().unwrap_err().to_string();
    assert!(error.starts_with("uploading a block to "), "{error}");
    assert!(
        error.contains("/blob/never: HTTP 500: <Error><Code>InternalError"),
        "{error}"
    );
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
    assert!(
        !returned.load(Ordering::SeqCst),
        "write returned with every slot full"
    );

    fake.set(|s| s.gate_closed = false);
    let uploaded = writer.join().unwrap().finish().unwrap();
    assert_eq!(uploaded.blocks, 6);
    assert_eq!(fake.inner().blobs["slow"].data, data);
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
    assert!(
        past.contains("asked for bytes 9999-10000/, got Content-Range 'bytes 9999-9999/10000'"),
        "{past}"
    );
    let beyond = blob.read_range(10_000, 1).unwrap_err().to_string();
    assert!(beyond.contains("HTTP 416"), "{beyond}");
    let empty = Blob::new(fake.url("empty", 0), no_resign(), &blob_options());
    assert_eq!(empty.size().unwrap(), 0);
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
    assert_eq!(
        state.stalled, 1,
        "the first request is still held when the read returns"
    );
    assert_eq!(state.ranges.iter().filter(|r| r.0 == 40_960).count(), 2);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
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
            scope.spawn(move || {
                assert_eq!(
                    blob.read_range(i * 1024, 1024).unwrap(),
                    data[i as usize * 1024..][..1024]
                )
            });
        }
    });
    assert_eq!(signed.load(Ordering::SeqCst), 1);

    let stale = fake.url("logs", 1);
    let blob = Blob::new(
        fake.url("logs", 1),
        Box::new(move || Ok(stale.clone())),
        &blob_options(),
    );
    let error = blob.read_range(0, 10).unwrap_err().to_string();
    assert!(
        error.contains("/blob/logs: HTTP 403: <Error><Code>AuthenticationFailed"),
        "{error}"
    );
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
    assert!(
        error.contains("/blob/flaky: HTTP 500: <Error><Code>InternalError"),
        "{error}"
    );
    assert_eq!(fake.inner().ranges.len(), 3);
}
