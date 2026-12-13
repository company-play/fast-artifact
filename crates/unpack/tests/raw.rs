//! A payload that is not unpacked: saved whole, named as the stock download names it.

mod common;

use std::fs;

use common::{mixed, scratch, shasum, small};
use unpack::{Error, FileRanges, is_zip, raw_name, save};

#[test]
fn a_raw_payload_is_saved_whole_with_its_digest() {
    for len in [0usize, 1, 4096, 1_000_003] {
        let dir = scratch("raw");
        let source = dir.join("payload.bin");
        fs::write(&source, mixed(len, 3)).unwrap();
        let target = dir.join("saved.bin");
        let digest = save(&FileRanges::open(&source).unwrap(), &target, small(4096)).unwrap();
        assert!(fs::read(&target).unwrap() == mixed(len, 3), "{len} bytes");
        assert_eq!(digest.to_string(), shasum(&source), "{len} bytes");
    }
}

#[test]
fn raw_payloads_are_named_from_content_disposition_as_the_stock_download_names_them() {
    for (header, name) in [
        ("", "artifact"),
        ("attachment", "artifact"),
        ("attachment; filename=\"report.txt\"", "report.txt"),
        ("attachment; FILENAME = report.txt", "report.txt"),
        ("attachment; filename='quoted.bin'", "quoted.bin"),
        ("attachment; filename*=UTF-8''%E6%97%A5%20x.txt; filename=\"plain.txt\"", "\u{65e5} x.txt"),
        ("attachment; filename=\"plain.txt\"; filename*=utf-8''star.txt", "star.txt"),
        ("attachment; filename*=UTF-8''; filename=\"fallback.txt\"", "fallback.txt"),
        ("attachment; filename=\"../../etc/passwd\"", "passwd"),
        ("attachment; filename=\"a/b/\"", "b"),
        ("attachment; filename=\"\"", "artifact"),
    ] {
        assert_eq!(raw_name(header).unwrap(), name, "{header}");
    }
    for header in ["attachment; filename=\"/\"", "attachment; filename=\"..\"", "attachment; filename=.", "attachment; filename=%ZZ"] {
        assert!(matches!(raw_name(header), Err(Error::FileName(_))), "{header}");
    }
}

#[test]
fn zip_bodies_are_known_by_type_or_path() {
    assert!(is_zip("application/zip", "/a"));
    assert!(is_zip("Application/X-Zip-Compressed; charset=binary", "/a"));
    assert!(is_zip("application/zip-compressed", "/a"));
    assert!(is_zip("application/octet-stream", "/runs/artifact.ZIP"));
    assert!(!is_zip("application/octet-stream", "/runs/artifact.tar"));
    assert!(!is_zip("", "/runs/artifact"));
}
