//! Edge cases of zip layout and of names, and the zips that are refused.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io;

use common::{Raw, build, listing, mixed, scratch, shasum, small, unpack_bytes};
use unpack::{Error, Ranges, Refusal};

fn files(pairs: &[(&str, Option<&[u8]>)]) -> BTreeMap<String, Option<Vec<u8>>> {
    pairs.iter().map(|(name, data)| ((*name).to_owned(), data.map(<[u8]>::to_vec))).collect()
}

#[test]
fn an_empty_zip_unpacks_to_nothing() {
    let dest = scratch("empty-zip");
    let unpacked = unpack_bytes(&build(&[], b"", false), &dest, small(4096)).unwrap();
    assert_eq!((unpacked.files, unpacked.dirs), (0, 0));
    assert!(listing(&dest).is_empty());
    assert_eq!(unpacked.digest.to_string(), shasum(&dest.with_extension("zip")));
}

#[test]
fn an_empty_body_unpacks_to_nothing_as_the_stock_download_does() {
    let dest = scratch("empty-body");
    let unpacked = unpack_bytes(b"", &dest, small(4096)).unwrap();
    assert_eq!(unpacked.files, 0);
    assert_eq!(unpacked.digest.to_string(), "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
}

#[test]
fn empty_files_and_empty_and_nested_directories() {
    let dest = scratch("empties");
    let zip = build(
        &[
            Raw::file("empty.txt", b""),
            Raw::file("stored-empty", b"").stored(),
            Raw::dir("lonely/"),
            Raw::dir("deep/er/est/"),
            Raw { descriptor: true, ..Raw::file("described-empty", b"") },
        ],
        b"",
        false,
    );
    let unpacked = unpack_bytes(&zip, &dest, small(4096)).unwrap();
    assert_eq!(
        listing(&dest),
        files(&[
            ("deep", None),
            ("deep/er", None),
            ("deep/er/est", None),
            ("described-empty", Some(b"")),
            ("empty.txt", Some(b"")),
            ("lonely", None),
            ("stored-empty", Some(b"")),
        ])
    );
    assert_eq!((unpacked.files, unpacked.dirs), (3, 4));
}

#[test]
fn entries_on_both_sides_of_span_boundaries() {
    // Stored entries with regions of exactly one span, one byte less and one byte more.
    let span = 4096usize;
    let region = |len: usize| vec![b'x'; len - 30 - 1 - 4];
    let entries: Vec<Raw> = [span, span - 1, span + 1, span, 1 + 30 + 4, span]
        .iter()
        .enumerate()
        .map(|(at, &len)| Raw::file(&format!("{at}"), &region(len)).stored())
        .collect();
    let zip = build(&entries, b"", false);
    let dest = scratch("boundaries");
    unpack_bytes(&zip, &dest, small(span)).unwrap();
    let want: BTreeMap<_, _> = entries.iter().map(|e| (String::from_utf8(e.name.clone()).unwrap(), Some(e.data.clone()))).collect();
    assert_eq!(listing(&dest), want);
}

#[test]
fn one_entry_over_many_spans_and_many_entries_in_one_span() {
    let big = mixed(3_000_000, 7);
    let mut entries = vec![Raw::file("big.bin", &big), Raw { descriptor: true, ..Raw::file("big-described.bin", &big[..1_000_000]) }];
    entries.extend((0..600).map(|at| Raw::file(&format!("tiny/{at:03}"), format!("tiny file {at}").as_bytes())));
    let zip = build(&entries, b"", false);
    let dest = scratch("many-spans");
    let unpacked = unpack_bytes(&zip, &dest, small(64 << 10)).unwrap();
    assert_eq!(unpacked.files, 602);
    assert!(fs::read(dest.join("big.bin")).unwrap() == big);
    assert!(fs::read(dest.join("big-described.bin")).unwrap() == big[..1_000_000]);
    assert_eq!(fs::read(dest.join("tiny/599")).unwrap(), b"tiny file 599");
    assert_eq!(unpacked.digest.to_string(), shasum(&dest.with_extension("zip")));
}

#[test]
fn names_in_utf8_cp437_and_with_spaces() {
    let mut cp437 = Raw::file("x", b"dos name");
    cp437.name = b"caf\x82 men\xa4.txt".to_vec();
    cp437.utf8 = false;
    let zip = build(
        &[
            Raw::file("\u{65e5}\u{672c}/\u{1f600} emoji.txt", b"utf8"),
            Raw::file("with space/a file.txt", b"space"),
            cp437,
            Raw::file("./dot//slashes/./x", b"joined"),
            Raw::file("dots/.../three", b"three dots are one"),
            Raw::file("back\\slash", b"literal backslash"),
        ],
        b"",
        false,
    );
    let dest = scratch("names");
    unpack_bytes(&zip, &dest, small(4096)).unwrap();
    assert_eq!(
        listing(&dest),
        files(&[
            ("back\\slash", Some(b"literal backslash")),
            ("caf\u{e9} men\u{f1}.txt", Some(b"dos name")),
            ("dot", None),
            ("dot/slashes", None),
            ("dot/slashes/x", Some(b"joined")),
            ("dots", None),
            ("dots/three", Some(b"three dots are one")),
            ("with space", None),
            ("with space/a file.txt", Some(b"space")),
            ("\u{65e5}\u{672c}", None),
            ("\u{65e5}\u{672c}/\u{1f600} emoji.txt", Some(b"utf8")),
        ])
    );
}

#[test]
fn a_later_entry_of_the_same_name_wins() {
    let zip = build(&[Raw::file("dup", b"first"), Raw::file("other", b"o"), Raw::file("./dup", b"second")], b"", false);
    let dest = scratch("duplicates");
    let unpacked = unpack_bytes(&zip, &dest, small(4096)).unwrap();
    assert_eq!(unpacked.files, 2);
    assert_eq!(fs::read(dest.join("dup")).unwrap(), b"second");
}

#[test]
fn zip64_records_made_by_hand() {
    let entries =
        [Raw { zip64: true, ..Raw::file("wide/one", &mixed(100_000, 1)) }, Raw { zip64: true, descriptor: true, ..Raw::file("two", b"2") }];
    let zip = build(&entries, b"", true);
    let dest = scratch("zip64");
    let unpacked = unpack_bytes(&zip, &dest, small(16 << 10)).unwrap();
    assert_eq!(unpacked.files, 2);
    assert!(fs::read(dest.join("wide/one")).unwrap() == mixed(100_000, 1));
    assert_eq!(fs::read(dest.join("two")).unwrap(), b"2");
}

#[test]
fn zip64_entries_from_this_repositorys_writer() {
    let mut writer = zipfmt::Writer::new(Vec::new());
    let data = mixed(200_000, 3);
    let mut deflated = Vec::new();
    pardeflate::Compressor::new(6).unwrap().chunk(&data, pardeflate::Place::Last, &mut deflated);
    writer.start(zipfmt::Meta { name: "declared-large".into(), mode: 0o644, mtime: 0 }, zipfmt::ZIP64_FROM).unwrap();
    writer.data(&deflated).unwrap();
    writer.end(zipfmt::Sums { crc: pardeflate::crc32(0, &data), compressed: deflated.len() as u64, size: data.len() as u64 }).unwrap();
    let (_, zip) = writer.finish().unwrap();
    let dest = scratch("zip64-writer");
    unpack_bytes(&zip, &dest, small(32 << 10)).unwrap();
    assert!(fs::read(dest.join("declared-large")).unwrap() == data);
}

#[test]
fn a_central_directory_larger_than_the_first_read_and_a_comment() {
    let entries: Vec<Raw> =
        (0..3000).map(|at| Raw::file(&format!("a-long-directory-name-to-grow-the-central-directory/file-{at:05}"), b"x")).collect();
    let zip = build(&entries, b"an archive comment, PK\x05\x06 included", false);
    let end = zipfmt::read::end_record(&zip, zip.len() as u64).unwrap();
    assert!(end.size > 3 * zipfmt::read::TAIL_LEN as u64, "the central directory is larger than the first read");
    let dest = scratch("large-directory");
    let unpacked = unpack_bytes(&zip, &dest, small(64 << 10)).unwrap();
    assert_eq!(unpacked.files, 3000);
    assert_eq!(unpacked.digest.to_string(), shasum(&dest.with_extension("zip")));
}

#[test]
fn symbolic_links_become_files_holding_their_target() {
    let link = |name: &str, target: &str| Raw { mode: Some(0o120_777), ..Raw::file(name, target.as_bytes()).stored() };
    let dest = scratch("links");
    let zip = build(&[link("a/up-one", "../b"), Raw::file("b", b"b")], b"", false);
    unpack_bytes(&zip, &dest, small(4096)).unwrap();
    let meta = fs::symlink_metadata(dest.join("a/up-one")).unwrap();
    assert!(meta.is_file());
    assert_eq!(fs::read(dest.join("a/up-one")).unwrap(), b"../b");
}

fn refused(zip: &[u8], name: &str) -> Error {
    unpack_bytes(zip, &scratch(name), small(4096)).expect_err("the zip is refused")
}

#[test]
fn names_that_leave_the_destination_are_refused() {
    for (name, why) in [
        ("../escape", Refusal::Parent),
        ("a/../../escape", Refusal::Parent),
        ("..\\escape", Refusal::Parent),
        ("/etc/escape", Refusal::Absolute),
        ("\\escape", Refusal::Absolute),
        ("C:\\escape", Refusal::Drive),
        ("c:escape", Refusal::Drive),
        (".", Refusal::Empty),
        ("dir-with-data/", Refusal::SlashFile),
    ] {
        let error = refused(&build(&[Raw::file("fine", b"ok"), Raw::file(name, b"bad")], b"", false), "escape");
        assert!(matches!(&error, Error::Refused { name: refused, why: found } if refused == name && *found == why), "{name}: {error}");
    }
    let link = Raw { mode: Some(0o120_777), ..Raw::file("a/link", b"../../out").stored() };
    assert!(matches!(refused(&build(&[link], b"", false), "link-out"), Error::Refused { why: Refusal::LinkOut, .. }));
    let link = Raw { mode: Some(0o120_777), ..Raw::file("link", b"/etc/passwd").stored() };
    assert!(matches!(refused(&build(&[link], b"", false), "link-absolute"), Error::Refused { why: Refusal::LinkOut, .. }));
}

#[test]
fn a_file_where_a_directory_is_needed_is_refused() {
    let zip = build(&[Raw::file("a", b"file"), Raw::file("a/b", b"under a file")], b"", false);
    assert!(matches!(refused(&zip, "conflict"), Error::Conflict { name } if name == "a"));
}

#[test]
fn a_crc_mismatch_is_refused_naming_the_entry() {
    for (name, data) in [("small", mixed(1000, 2)), ("streamed", mixed(200_000, 2))] {
        let zip = build(&[Raw { stated_crc: Some(7), ..Raw::file(name, &data) }], b"", false);
        let error = refused(&zip, "crc");
        assert!(matches!(&error, Error::Crc { name: found, stated: 7, .. } if found == name), "{error}");
    }
}

#[test]
fn a_size_mismatch_is_refused_naming_the_entry() {
    for stated in [999, 1001] {
        let zip = build(&[Raw { stated_size: Some(stated), ..Raw::file("small", &mixed(1000, 2)) }], b"", false);
        assert!(matches!(refused(&zip, "size"), Error::Inflate { name, .. } if name == "small"));
    }
    for stated in [199_999, 200_001] {
        let zip = build(&[Raw { stated_size: Some(stated), ..Raw::file("streamed", &mixed(200_000, 2)) }], b"", false);
        let error = refused(&zip, "size-streamed");
        assert!(matches!(&error, Error::Size { name, stated: s, .. } if name == "streamed" && *s == stated), "{error}");
    }
    let zip = build(&[Raw { stated_size: Some(3), ..Raw::file("stored", b"four").stored() }], b"", false);
    assert!(matches!(refused(&zip, "size-stored"), Error::Size { name, .. } if name == "stored"));
}

#[test]
fn a_truncated_zip_is_refused() {
    let zip = build(&[Raw::file("a", &mixed(50_000, 4))], b"", false);
    for cut in [zip.len() - 1, zip.len() - 30, zip.len() / 2, 10] {
        assert!(matches!(refused(&zip[..cut], "truncated"), Error::Zip(_)), "cut at {cut}");
    }
}

#[test]
fn a_source_that_answers_short_is_refused() {
    struct Short(Vec<u8>);
    impl Ranges for Short {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_range(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
            Ok(self.0[offset as usize..offset as usize + len - usize::from(offset == 0)].to_vec())
        }
    }
    let zip = build(&[Raw::file("a", &mixed(50_000, 4))], b"", false);
    let error = unpack::unpack(&Short(zip), &scratch("short"), small(4096)).expect_err("a short read is refused");
    assert!(matches!(error, Error::Short { offset: 0, .. }), "{error}");
}

#[test]
fn garbage_is_refused() {
    assert!(matches!(refused(&mixed(10_000, 9), "garbage"), Error::Zip(zipfmt::read::ReadError::NoEnd)));
    // A zip whose first bytes are not a record: the stock download refuses it, so does this.
    let mut zip = build(&[Raw::file("a", b"a")], b"", false);
    zip[..4].copy_from_slice(b"MZ\x90\x00");
    assert!(matches!(refused(&zip, "not-a-record"), Error::NotZip));
}

#[test]
fn encrypted_and_unknown_methods_are_refused() {
    let mut zip = build(&[Raw::file("secret", b"data")], b"", false);
    let central = zip.len() - 22 - (46 + 6);
    zip[central + 8] |= 1;
    assert!(matches!(refused(&zip, "encrypted"), Error::Encrypted { .. }));
    let mut zip = build(&[Raw::file("bzip", b"data")], b"", false);
    let central = zip.len() - 22 - (46 + 4);
    zip[central + 10] = 12;
    assert!(matches!(refused(&zip, "method"), Error::Method { method: 12, .. }));
}
