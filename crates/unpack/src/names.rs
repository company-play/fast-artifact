//! What the stock download makes of an entry's name, and which names are refused.
//!
//! The stock download (`unzip-stream` 0.3.4 under `actions/download-artifact`) decodes a name
//! as UTF-8 when flag 11 is set, else from an Info-ZIP Unicode path field, else as CP437;
//! turns each part made only of two or more dots into `.`; and joins the result to the
//! destination with Node's `path.join`, which drops empty and `.` parts. A name ending in a
//! slash or backslash, of size 0, is a directory. Here the same is done, except that names
//! the stock download would quietly rewrite to stay inside the destination are refused.

use zipfmt::read::Central;

/// Flag 11: the name is UTF-8.
const UTF8: u16 = 1 << 11;
/// Flag 3: the sizes follow the data, and the local header's sizes are zero.
const DESCRIPTOR: u16 = 1 << 3;
const UNICODE_PATH: u16 = 0x7075;
const LINK_TYPE: u32 = 0o120_000;
const TYPE_MASK: u32 = 0o170_000;
/// The longest symbolic link target Linux stores.
const LINK_MAX: u64 = 4_095;

/// Why a name is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It starts with `/` or `\`.
    Absolute,
    /// It starts with a drive letter.
    Drive,
    /// A part is `..`.
    Parent,
    /// It holds a NUL byte.
    Nul,
    /// A file whose name has no part left, such as `.`.
    Empty,
    /// A symbolic link whose target leaves the destination.
    LinkOut,
    /// A file whose name ends in a slash; the stock download fails to open it as a file.
    SlashFile,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Absolute => "it is an absolute path",
            Self::Drive => "it starts with a drive letter",
            Self::Parent => "a part of it is `..`",
            Self::Nul => "it holds a NUL byte",
            Self::Empty => "it names no file",
            Self::LinkOut => "it is a symbolic link to a place outside the destination",
            Self::SlashFile => "its name ends in a slash, but it holds data",
        })
    }
}

/// An entry's name as the stock download decodes it.
pub fn decode(entry: &Central) -> String {
    if entry.flags & UTF8 != 0 {
        return String::from_utf8_lossy(&entry.name).into_owned();
    }
    if let Some(path) = unicode_path(&entry.extra).filter(|path| !path.is_empty()) {
        return path;
    }
    entry.name.iter().map(|&byte| cp437(byte)).collect()
}

/// The path of the last Info-ZIP Unicode path field of version 1. As in the stock download,
/// it runs from the field's start to the end of all extra fields, not to the field's end.
fn unicode_path(extra: &[u8]) -> Option<String> {
    let mut found = None;
    let mut at = 0usize;
    while at + 4 <= extra.len() {
        let id = u16::from_le_bytes([extra[at], extra[at + 1]]);
        let size = usize::from(u16::from_le_bytes([extra[at + 2], extra[at + 3]]));
        if id == UNICODE_PATH && extra.get(at + 4) == Some(&1) && at + 9 <= extra.len() {
            found = Some(String::from_utf8_lossy(&extra[at + 9..]).into_owned());
        }
        at += 4 + size;
    }
    found
}

/// Whether the stock download makes the entry a directory: its name ends in a slash or a
/// backslash and the local header's size is 0, which it is whenever the sizes follow the data.
pub fn is_dir(entry: &Central, name: &str) -> bool {
    (name.ends_with('/') || name.ends_with('\\')) && (entry.size == 0 || entry.flags & DESCRIPTOR != 0)
}

/// Whether the entry is a Unix symbolic link, which is written as a file holding its target,
/// as the stock download writes it.
pub fn is_link(entry: &Central) -> bool {
    entry.unix_mode().is_some_and(|mode| mode & TYPE_MASK == LINK_TYPE) && entry.size <= LINK_MAX
}

/// The parts of the path the entry is written to, under the destination.
pub fn parts(name: &str) -> Result<Vec<String>, Refusal> {
    if name.contains('\0') {
        return Err(Refusal::Nul);
    }
    if name.starts_with(['/', '\\']) {
        return Err(Refusal::Absolute);
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(Refusal::Drive);
    }
    if name.split(['/', '\\']).any(|piece| piece == "..") {
        return Err(Refusal::Parent);
    }
    Ok(name
        .split('/')
        .map(|part| part.split('\\').map(|piece| if dots(piece) { "." } else { piece }).collect::<Vec<_>>().join("\\"))
        .filter(|part| !part.is_empty() && part != ".")
        .collect())
}

/// A piece of two or more dots and nothing else, which the stock download turns into `.`.
fn dots(piece: &str) -> bool {
    piece.len() >= 2 && piece.bytes().all(|byte| byte == b'.')
}

/// Whether a symbolic link at `parts` to `target` stays inside the destination.
pub fn link_stays_in(parts: &[String], target: &[u8]) -> bool {
    if target.first() == Some(&b'/') {
        return false;
    }
    let mut depth = parts.len().saturating_sub(1);
    for piece in target.split(|&byte| byte == b'/') {
        match piece {
            b"" | b"." => {}
            b".." => match depth.checked_sub(1) {
                Some(up) => depth = up,
                None => return false,
            },
            _ => depth += 1,
        }
    }
    true
}

fn cp437(byte: u8) -> char {
    const LOW: [char; 32] = [
        '\u{0}', '\u{263a}', '\u{263b}', '\u{2665}', '\u{2666}', '\u{2663}', '\u{2660}', '\u{2022}', '\u{25d8}', '\u{25cb}', '\u{25d9}',
        '\u{2642}', '\u{2640}', '\u{266a}', '\u{266b}', '\u{263c}', '\u{25ba}', '\u{25c4}', '\u{2195}', '\u{203c}', '\u{b6}', '\u{a7}',
        '\u{25ac}', '\u{21a8}', '\u{2191}', '\u{2193}', '\u{2192}', '\u{2190}', '\u{221f}', '\u{2194}', '\u{25b2}', '\u{25bc}',
    ];
    // From 0x7F; the stock table ends in a plain space where CP437 has a no-break space.
    const HIGH: [char; 129] = [
        '\u{2302}', '\u{c7}', '\u{fc}', '\u{e9}', '\u{e2}', '\u{e4}', '\u{e0}', '\u{e5}', '\u{e7}', '\u{ea}', '\u{eb}', '\u{e8}', '\u{ef}',
        '\u{ee}', '\u{ec}', '\u{c4}', '\u{c5}', '\u{c9}', '\u{e6}', '\u{c6}', '\u{f4}', '\u{f6}', '\u{f2}', '\u{fb}', '\u{f9}', '\u{ff}',
        '\u{d6}', '\u{dc}', '\u{a2}', '\u{a3}', '\u{a5}', '\u{20a7}', '\u{192}', '\u{e1}', '\u{ed}', '\u{f3}', '\u{fa}', '\u{f1}',
        '\u{d1}', '\u{aa}', '\u{ba}', '\u{bf}', '\u{2310}', '\u{ac}', '\u{bd}', '\u{bc}', '\u{a1}', '\u{ab}', '\u{bb}', '\u{2591}',
        '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}', '\u{2561}', '\u{2562}', '\u{2556}', '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}',
        '\u{255d}', '\u{255c}', '\u{255b}', '\u{2510}', '\u{2514}', '\u{2534}', '\u{252c}', '\u{251c}', '\u{2500}', '\u{253c}', '\u{255e}',
        '\u{255f}', '\u{255a}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}', '\u{2550}', '\u{256c}', '\u{2567}', '\u{2568}', '\u{2564}',
        '\u{2565}', '\u{2559}', '\u{2558}', '\u{2552}', '\u{2553}', '\u{256b}', '\u{256a}', '\u{2518}', '\u{250c}', '\u{2588}', '\u{2584}',
        '\u{258c}', '\u{2590}', '\u{2580}', '\u{3b1}', '\u{df}', '\u{393}', '\u{3c0}', '\u{3a3}', '\u{3c3}', '\u{b5}', '\u{3c4}',
        '\u{3a6}', '\u{398}', '\u{3a9}', '\u{3b4}', '\u{221e}', '\u{3c6}', '\u{3b5}', '\u{2229}', '\u{2261}', '\u{b1}', '\u{2265}',
        '\u{2264}', '\u{2320}', '\u{2321}', '\u{f7}', '\u{2248}', '\u{b0}', '\u{2219}', '\u{b7}', '\u{221a}', '\u{207f}', '\u{b2}',
        '\u{25a0}', '\u{20}',
    ];
    match byte {
        0..32 => LOW[usize::from(byte)],
        32..127 => char::from(byte),
        _ => HIGH[usize::from(byte - 127)],
    }
}

#[cfg(test)]
mod tests {
    use zipfmt::read::Central;

    use super::{Refusal, decode, is_dir, link_stays_in, parts};

    fn entry(name: &[u8], flags: u16, extra: &[u8], size: u64) -> Central {
        Central {
            made_by: 3 << 8,
            flags,
            method: 8,
            crc: 0,
            compressed: 0,
            size,
            offset: 0,
            external: 0,
            name: name.to_vec(),
            extra: extra.to_vec(),
        }
    }

    #[test]
    fn names_decode_as_the_stock_download_decodes_them() {
        assert_eq!(decode(&entry("caf\u{e9}/\u{65e5}".as_bytes(), 1 << 11, &[], 0)), "caf\u{e9}/\u{65e5}");
        // CP437 without the flag: 0x82 is e-acute, 0xFF a plain space.
        assert_eq!(decode(&entry(b"caf\x82\xff", 0, &[], 0)), "caf\u{e9} ");
        // The Unicode path field runs to the end of all extra fields.
        let mut extra = vec![0x75, 0x70, 7, 0, 1, 0, 0, 0, 0, b'u', b'p'];
        assert_eq!(decode(&entry(b"x", 0, &extra, 0)), "up");
        extra.extend_from_slice(&[0x55, 0x54, 1, 0, 9]);
        assert_eq!(decode(&entry(b"x", 0, &extra, 0)), "upUT\u{1}\0\t");
    }

    #[test]
    fn paths_follow_the_stock_join_and_refuse_escapes() {
        let ok = |name: &str| parts(name).unwrap().join("|");
        assert_eq!(ok("a/b.txt"), "a|b.txt");
        assert_eq!(ok("./a//b/./c/"), "a|b|c");
        assert_eq!(ok("a/.../b"), "a|b");
        assert_eq!(ok("a\\b"), "a\\b");
        assert_eq!(ok("x\\...\\y"), "x\\.\\y");
        assert_eq!(ok("with space/and \u{65e5}"), "with space|and \u{65e5}");
        assert_eq!(ok("..."), "");
        assert_eq!(parts("../escape"), Err(Refusal::Parent));
        assert_eq!(parts("a/../../b"), Err(Refusal::Parent));
        assert_eq!(parts("a\\..\\..\\b"), Err(Refusal::Parent));
        assert_eq!(parts("/etc/passwd"), Err(Refusal::Absolute));
        assert_eq!(parts("\\windows"), Err(Refusal::Absolute));
        assert_eq!(parts("C:/x"), Err(Refusal::Drive));
        assert_eq!(parts("c:x"), Err(Refusal::Drive));
        assert_eq!(parts("a\0b"), Err(Refusal::Nul));
    }

    #[test]
    fn directories_are_slash_names_of_size_zero() {
        assert!(is_dir(&entry(b"d/", 0, &[], 0), "d/"));
        assert!(is_dir(&entry(b"d\\", 0, &[], 0), "d\\"));
        assert!(!is_dir(&entry(b"d/", 0, &[], 5), "d/"));
        assert!(is_dir(&entry(b"d/", 1 << 3, &[], 5), "d/"));
        assert!(!is_dir(&entry(b"d", 0, &[], 0), "d"));
    }

    #[test]
    fn links_must_stay_inside() {
        let at = |path: &str| path.split('/').map(String::from).collect::<Vec<_>>();
        assert!(link_stays_in(&at("a/link"), b"target"));
        assert!(link_stays_in(&at("a/link"), b"../b/c"));
        assert!(link_stays_in(&at("a/b/link"), b"../../top"));
        assert!(!link_stays_in(&at("a/link"), b"../../out"));
        assert!(!link_stays_in(&at("link"), b".."));
        assert!(!link_stays_in(&at("a/link"), b"/etc/passwd"));
        assert!(!link_stays_in(&at("a/link"), b"x/../../.."));
    }
}
