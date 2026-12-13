//! Upload then download of a mixed tree, and each side against the stock action's other side.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use common::{Job, expected, mixed, sha256_hex, tree};
use fast_artifact::{download, upload};

/// A tree of every kind of entry under `root/src`, and a file outside it that a link reaches.
fn mixed_tree(root: &Path) -> Vec<u8> {
    let src = root.join("src");
    let big = mixed(9 << 20, 7);
    common::write_files(
        &src,
        &[
            ("a.txt", b"hello\n"),
            ("nested/deep/b.bin", &big),
            ("nested/empty.txt", b""),
            ("nested/.config/c.txt", b"hidden in a hidden directory"),
            (".hidden", b"dot file"),
            ("\u{fc}n\u{ef}c\u{f8}d\u{e9}/\u{65e5}\u{672c}.txt", "\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}".as_bytes()),
        ],
    );
    fs::create_dir_all(src.join("nested/void")).unwrap();
    fs::write(root.join("outside.txt"), b"reached through a link").unwrap();
    symlink(root.join("outside.txt"), src.join("link.txt")).unwrap();
    big
}

/// The tree the stock action's upload and download leave of `mixed_tree`.
fn uploaded_tree(big: &[u8], hidden: bool) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    let mut files: Vec<(&str, &[u8])> = vec![
        ("a.txt", b"hello\n"),
        ("link.txt", b"reached through a link"),
        ("nested/deep/b.bin", big),
        ("nested/empty.txt", b""),
        ("\u{fc}n\u{ef}c\u{f8}d\u{e9}/\u{65e5}\u{672c}.txt", "\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}".as_bytes()),
    ];
    if hidden {
        files.push((".hidden", b"dot file"));
        files.push(("nested/.config/c.txt", b"hidden in a hidden directory"));
    }
    expected(&files)
}

/// Takes the `Uploaded bytes` lines out of `shown`: one a block, growing, the last the size.
fn take_progress(shown: &mut Vec<String>, size: u64) {
    let counts: Vec<u64> =
        shown.iter().filter_map(|line| line.strip_prefix("Uploaded bytes ")).map(|count| count.parse().unwrap()).collect();
    assert_eq!(counts.len() as u64, size.div_ceil(1 << 20), "one progress line a block: {counts:?}");
    assert!(counts.windows(2).all(|pair| pair[0] < pair[1]) && counts.last() == Some(&size), "{counts:?}");
    let at = shown.iter().position(|line| line.starts_with("Uploaded bytes ")).unwrap();
    shown.retain(|line| !line.starts_with("Uploaded bytes "));
    shown.insert(at, "<progress>".to_owned());
}

#[test]
fn a_mixed_tree_comes_back_as_the_stock_actions_leave_it() {
    for hidden in [false, true] {
        let job = Job::new("roundtrip");
        let big = mixed_tree(&job.workspace);
        let up = job.run(
            upload::run,
            &job.env(&[("name", "tree"), ("path", "src/"), ("include-hidden-files", if hidden { "true" } else { "false" })]),
        );
        assert!(!up.failed, "{:#?}", up.lines);
        let (size, digest) = {
            let state = job.fake.inner();
            let blob = &state.blobs["tree"].data;
            assert_eq!(state.artifacts[0].digest, format!("sha256:{}", sha256_hex(blob)));
            (blob.len() as u64, sha256_hex(blob))
        };
        let count = if hidden { 7 } else { 5 };
        let mut shown = up.shown();
        take_progress(&mut shown, size);
        assert_eq!(
            shown,
            [
                format!("With the provided path, there will be {count} files uploaded"),
                "Artifact name is valid!".to_owned(),
                "Root directory input is valid!".to_owned(),
                "Uploading artifact: tree.zip".to_owned(),
                "Beginning upload of artifact content to blob storage".to_owned(),
                "<progress>".to_owned(),
                "Finished uploading artifact content to blob storage!".to_owned(),
                format!("SHA256 digest of uploaded artifact is {digest}"),
                "Finalizing artifact upload".to_owned(),
                "Artifact tree successfully finalized. Artifact ID 1".to_owned(),
                format!("Artifact tree has been successfully uploaded! Final size is {size} bytes. Artifact ID is 1"),
                "Artifact download URL: https://github.com/o/r/actions/runs/7/artifacts/1".to_owned(),
            ]
        );
        assert!(up.has("::debug::Creating Artifact archive with compressionLevel: 6"));
        assert_eq!(job.fake.inner().commits[0].1, "application/zip");

        let down = job.run(download::run, &job.env(&[("name", "tree"), ("path", "out")]));
        assert!(!down.failed, "{:#?}", down.lines);
        let out = job.path("out");
        assert_eq!(
            down.shown(),
            [
                "Downloading single artifact".to_owned(),
                "Preparing to download the following artifacts:".to_owned(),
                format!("- tree (ID: 1, Size: {size}, Expected Digest: sha256:{digest})"),
                format!("Redirecting to blob download url: {}/blob/tree", job.fake.addr),
                format!("Starting download of artifact to: {out}"),
                format!("SHA256 digest of downloaded artifact is {digest}"),
                "Artifact download completed successfully.".to_owned(),
                "Total of 1 artifact(s) downloaded".to_owned(),
                "Download artifact has finished successfully".to_owned(),
            ]
        );
        assert_eq!(tree(Path::new(&out)), uploaded_tree(&big, hidden));
        let outputs = job.outputs();
        assert_eq!(outputs["artifact-id"], "1");
        assert_eq!(outputs["artifact-digest"], digest);
        assert_eq!(outputs["artifact-url"], "https://github.com/o/r/actions/runs/7/artifacts/1");
        assert_eq!(outputs["download-path"], out);
    }
}

#[test]
fn the_stock_download_unpacks_what_upload_sent() {
    let Some(stock) = stock::ready() else { return };
    let job = Job::new("stock-reads");
    let big = mixed_tree(&job.workspace);
    let up = job.run(upload::run, &job.env(&[("name", "tree"), ("path", "src")]));
    assert!(!up.failed, "{:#?}", up.lines);
    let runner = job.stock_job();
    let down = runner.run(&stock.download, &[("name", "tree"), ("path", "out")]).unwrap().ok().unwrap();
    assert!(down.info().contains(&"Artifact download completed successfully."));
    assert_eq!(tree(&job.workspace.join("out")), uploaded_tree(&big, false));
}

#[test]
fn download_unpacks_what_the_stock_upload_sent() {
    let Some(stock) = stock::ready() else { return };
    let job = Job::new("reads-stock");
    let big = mixed_tree(&job.workspace);
    let runner = job.stock_job();
    let inputs = [("name", "stock"), ("path", "src"), ("include-hidden-files", "true")];
    let up = runner.run(&stock.upload, &inputs).unwrap().ok().unwrap();
    let id = up.outputs["artifact-id"].clone();
    let down = job.run(download::run, &job.env(&[("artifact-ids", &id), ("path", "out")]));
    assert!(!down.failed, "{:#?}", down.lines);
    assert!(down.has("Found 1 artifact(s)"));
    assert_eq!(tree(&job.workspace.join("out")), uploaded_tree(&big, true), "every file, links read through");
}
