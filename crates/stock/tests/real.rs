//! The real pinned bundles against the fake: the stock upload's artifact comes back through the
//! stock download, by the service and by the REST API, under a name URLs must encode. Fails
//! without `node` or without GitHub to fetch the bundles from.

use std::fs;
use std::path::{Path, PathBuf};

use fake_github::Fake;
use stock::Job;

fn root(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("stock-real-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_stock_upload_and_download_round_trip_on_the_fake() {
    let stock = stock::ready();
    let fake = Fake::start();
    let job = Job::on(&fake, &root("round-trip")).unwrap();
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let big: Vec<u8> = (0..20_000_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    fs::create_dir_all(job.workspace.join("src/deep")).unwrap();
    fs::write(job.workspace.join("src/deep/big.bin"), &big).unwrap();
    fs::write(job.workspace.join("src/a.txt"), "hello").unwrap();

    let uploaded = job.run(&stock.upload, &[("name", "logs (1)"), ("path", "src/")]).unwrap().ok().unwrap();
    assert_eq!(uploaded.outputs["artifact-id"], "1");
    let size = fake.inner().artifacts[0].size;
    assert!(
        uploaded
            .info()
            .contains(&format!("Artifact logs (1) has been successfully uploaded! Final size is {size} bytes. Artifact ID is 1").as_str())
    );
    assert!(fake.inner().block_puts.len() >= 3, "the 20 MB file went up in several 8 MiB blocks");
    assert_eq!(fake.inner().commits[0].1, "application/zip");

    for (dest, token) in [("by-service", ""), ("by-rest", "rest-token")] {
        let inputs = [("name", "logs (1)"), ("path", dest), ("github-token", token)];
        let down = job.run(&stock.download, &inputs).unwrap().ok().unwrap();
        assert_eq!(down.outputs["download-path"], job.workspace.join(dest).to_string_lossy());
        assert_eq!(fs::read(job.workspace.join(dest).join("deep/big.bin")).unwrap(), big, "{dest}");
        assert_eq!(fs::read(job.workspace.join(dest).join("a.txt")).unwrap(), b"hello", "{dest}");
    }
    assert_eq!(fake.inner().rest_calls.len(), 2, "the token sends the listing and the redirect by REST");
}

#[test]
fn a_failing_step_says_what_it_wrote() {
    let stock = stock::ready();
    let fake = Fake::start();
    let job = Job::on(&fake, &root("failing")).unwrap();
    let ran = job.run(&stock.download, &[("name", "never")]).unwrap();
    assert!(!ran.success);
    assert!(ran.commands("error")[0].starts_with("Unable to download artifact(s): Artifact not found for name: never\n"), "{ran:?}");
    let error = ran.ok().unwrap_err().to_string();
    assert!(error.contains("dist/index.js failed") && error.contains("::error::Unable to download artifact(s)"), "{error}");
}

#[test]
fn every_pinned_release_is_fetched_and_runs_on_the_node_the_table_names() {
    let stock = stock::ready();
    let fetched: Vec<String> = stock.uploads.iter().chain(&stock.downloads).map(|fetched| fetched.release.to_string()).collect();
    assert_eq!(fetched, releases::RELEASES.iter().map(ToString::to_string).collect::<Vec<_>>());
    for fetched in stock.uploads.iter().chain(&stock.downloads) {
        assert_eq!(fetched.action.using, fetched.release.node, "{}", fetched.release);
        let behaviour = releases::Behaviour::of(fetched.release);
        for input in ["archive", "skip-decompress", "digest-mismatch"] {
            let declared = fetched.action.inputs.iter().any(|declared| declared.name == input);
            let applies = (input == "archive") == (fetched.release.action == releases::Action::Upload);
            assert_eq!(declared, applies && behaviour.reads_input(input), "{} {input}", fetched.release);
        }
    }
    assert_eq!(stock.upload.dir, stock.uploads[3].action.dir);
    assert_eq!(stock.download.dir, stock.downloads[4].action.dir);
}
