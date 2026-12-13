//! minimatch 3.1.5 with the options `@actions/glob` gives it: `dot`, `nobrace`, `nocomment`,
//! `noext` and `nonegate`, case-sensitive.
//!
//! A pattern is split at `/` into parts. A part is `**` (any number of whole parts), a literal,
//! or a small regular expression of `*`, `?` and bracket sets ([`Tok`]). `.` and `..` are never
//! matched by a wildcard, even with `dot`.

use crate::Error;
use crate::js;
use crate::segment::{self, Class, Tok};

/// Characters minimatch escapes in the expressions it builds.
const SPECIALS: &str = "().*{}+?[]^$\\!";
/// How deep `**` sections nest before matching gives up, as in minimatch 3.1.5.
const MAX_GLOBSTAR_DEPTH: usize = 200;
/// The longest pattern minimatch takes.
pub(crate) const MAX_PATTERN: usize = 64 * 1024;

/// One part of a split pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// `**`.
    Globstar,
    /// A part with no magic, compared as it is.
    Literal(String),
    /// A part with magic.
    Toks(Vec<Tok>),
}

impl Part {
    fn hit(&self, text: &str) -> bool {
        match self {
            Self::Globstar => false,
            Self::Literal(literal) => literal == text,
            Self::Toks(toks) => segment::matches(toks, text),
        }
    }
}

/// `text.split(/\/+/)`.
pub(crate) fn slash_split(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'/' {
            parts.push(&text[start..at]);
            while at < bytes.len() && bytes[at] == b'/' {
                at += 1;
            }
            start = at;
        } else {
            at += 1;
        }
    }
    parts.push(&text[start..]);
    parts
}

/// A compiled pattern.
#[derive(Clone, Debug)]
pub(crate) struct Minimatch {
    empty: bool,
    parts: Vec<Part>,
}

impl Minimatch {
    /// Compiles `pattern`, trimmed first as minimatch trims it.
    pub(crate) fn new(pattern: &str) -> Result<Self, Error> {
        if pattern.encode_utf16().count() > MAX_PATTERN {
            return Err(Error::PatternTooLong);
        }
        let pattern = js::trim(pattern);
        if pattern.is_empty() {
            return Ok(Self {
                empty: true,
                parts: Vec::new(),
            });
        }
        Ok(Self {
            empty: false,
            parts: slash_split(pattern).into_iter().map(parse).collect(),
        })
    }

    /// Whether the whole of `path` matches.
    pub(crate) fn matches(&self, path: &str) -> bool {
        if self.empty {
            return path.is_empty();
        }
        self.match_one(&slash_split(path), false)
    }

    /// minimatch's `matchOne` over the split `file`; `partial` asks whether a longer path could match.
    pub(crate) fn match_one(&self, file: &[&str], partial: bool) -> bool {
        if self.empty {
            return false;
        }
        if self.parts.contains(&Part::Globstar) {
            match_globstar(file, &self.parts, partial, 0, 0)
        } else {
            match_plain(file, &self.parts, partial, 0, 0)
        }
    }
}

fn traversal(part: &str) -> bool {
    part == "." || part == ".."
}

fn match_plain(
    file: &[&str],
    pattern: &[Part],
    partial: bool,
    file_at: usize,
    pattern_at: usize,
) -> bool {
    let (mut fi, mut pi) = (file_at, pattern_at);
    while fi < file.len() && pi < pattern.len() {
        if !pattern[pi].hit(file[fi]) {
            return false;
        }
        fi += 1;
        pi += 1;
    }
    if fi == file.len() && pi == pattern.len() {
        true
    } else if fi == file.len() {
        partial
    } else if pi == pattern.len() {
        fi + 1 == file.len() && file[fi].is_empty()
    } else {
        false
    }
}

fn match_globstar(
    file: &[&str],
    pattern: &[Part],
    partial: bool,
    mut file_at: usize,
    pattern_at: usize,
) -> bool {
    let Some(first) = pattern[pattern_at..]
        .iter()
        .position(|part| *part == Part::Globstar)
        .map(|at| at + pattern_at)
    else {
        return match_plain(file, pattern, partial, file_at, pattern_at);
    };
    let last = pattern
        .iter()
        .rposition(|part| *part == Part::Globstar)
        .unwrap_or(first);
    let head = &pattern[pattern_at..first];
    let body = if partial {
        &pattern[first + 1..]
    } else {
        &pattern[first + 1..last.max(first + 1)]
    };
    let tail: &[Part] = if partial { &[] } else { &pattern[last + 1..] };
    if !head.is_empty() {
        let from = file_at.min(file.len());
        let to = (file_at + head.len()).min(file.len());
        if !match_plain(&file[from..to], head, partial, 0, 0) {
            return false;
        }
        file_at += head.len();
    }
    let mut tail_taken = 0;
    if !tail.is_empty() {
        if tail.len() + file_at > file.len() {
            return false;
        }
        let tail_start = file.len() - tail.len();
        if match_plain(file, tail, partial, tail_start, 0) {
            tail_taken = tail.len();
        } else {
            if file.last() != Some(&"") || file_at + tail.len() == file.len() {
                return false;
            }
            if !match_plain(file, tail, partial, tail_start - 1, 0) {
                return false;
            }
            tail_taken = tail.len() + 1;
        }
    }
    if body.is_empty() {
        let mut saw_some = tail_taken != 0;
        let end = file.len() - tail_taken;
        for part in file.get(file_at..end).unwrap_or_default() {
            saw_some = true;
            if traversal(part) {
                return false;
            }
        }
        return partial || saw_some;
    }
    let mut sections: Vec<(Vec<Part>, isize)> = vec![(Vec::new(), 0)];
    let mut plain = 0usize;
    let mut sums = vec![0usize];
    for part in body {
        if *part == Part::Globstar {
            sums.push(plain);
            sections.push((Vec::new(), 0));
        } else if let Some(section) = sections.last_mut() {
            section.0.push(part.clone());
            plain += 1;
        }
    }
    let length = (file.len() - tail_taken) as isize;
    let count = sections.len();
    for (at, section) in sections.iter_mut().enumerate() {
        section.1 = length - (sums[count - 1 - at] + section.0.len()) as isize;
    }
    match_sections(file, &sections, file_at, 0, (partial, 0), tail_taken != 0) == Some(true)
}

/// `_matchGlobStarBodySections`: `None` stands for JavaScript's `null`, which ends the search.
fn match_sections(
    file: &[&str],
    sections: &[(Vec<Part>, isize)],
    mut file_at: usize,
    section_at: usize,
    (partial, depth): (bool, usize),
    saw_tail: bool,
) -> Option<bool> {
    let Some((body, after)) = sections.get(section_at) else {
        let mut saw_tail = saw_tail;
        for part in file.iter().skip(file_at) {
            saw_tail = true;
            if traversal(part) {
                return Some(false);
            }
        }
        return Some(saw_tail);
    };
    while file_at as isize <= *after {
        let end = (file_at + body.len()).min(file.len());
        let hit = file_at <= end && match_plain(&file[..end], body, partial, file_at, 0);
        if hit && depth < MAX_GLOBSTAR_DEPTH {
            let sub = match_sections(
                file,
                sections,
                file_at + body.len(),
                section_at + 1,
                (partial, depth + 1),
                saw_tail,
            );
            if sub != Some(false) {
                return sub;
            }
        }
        if file.get(file_at).is_some_and(|part| traversal(part)) {
            return Some(false);
        }
        file_at += 1;
    }
    if partial { Some(true) } else { None }
}

/// A piece of the expression minimatch builds, before bracket sets are resolved.
#[derive(Clone, Debug)]
enum Re {
    Lit(char),
    Star,
    Qmark,
    Open,
    /// A character inside brackets; `raw` when it went into the expression unescaped.
    Item(char, bool),
    Close,
    NonEmpty,
    NoTraversal,
}

fn parse(part: &str) -> Part {
    if part == "**" {
        return Part::Globstar;
    }
    if part.is_empty() {
        return Part::Literal(String::new());
    }
    let chars: Vec<char> = part.chars().collect();
    let (re, magic) = build(&chars, false);
    if !magic {
        return Part::Literal(glob_unescape(part));
    }
    Part::Toks(to_toks(&re))
}

fn literal_undefined() -> (Vec<Re>, bool) {
    ("undefined".chars().map(Re::Lit).collect(), false)
}

/// minimatch's `parse`: the expression pieces and whether any is magic.
fn build(chars: &[char], sub: bool) -> (Vec<Re>, bool) {
    // A sub-parse of `**` or of nothing hands back a value without `[0]`, printed as `undefined`.
    if sub && (chars.is_empty() || chars == ['*', '*']) {
        return literal_undefined();
    }
    let mut re = Vec::new();
    let mut magic = false;
    let mut escaping = false;
    let mut in_class = false;
    let mut class_start = 0usize;
    let mut re_class_start = 0usize;
    for (at, &c) in chars.iter().enumerate() {
        let push = |re: &mut Vec<Re>, in_class: bool, c: char, raw: bool| {
            re.push(if in_class {
                Re::Item(c, raw)
            } else {
                Re::Lit(c)
            });
        };
        if escaping && SPECIALS.contains(c) {
            push(&mut re, in_class, c, false);
            escaping = false;
            continue;
        }
        match c {
            '\\' => escaping = true,
            '?' | '*' | '+' | '@' | '!' => {
                if in_class {
                    let c = if c == '!' && at == class_start + 1 {
                        '^'
                    } else {
                        c
                    };
                    re.push(Re::Item(c, true));
                } else if c == '*' {
                    re.push(Re::Star);
                    magic = true;
                } else if c == '?' {
                    re.push(Re::Qmark);
                    magic = true;
                } else {
                    re.push(Re::Lit(c));
                }
            }
            '(' => push(&mut re, in_class, c, true),
            ')' => push(&mut re, in_class, c, false),
            '|' => {
                push(&mut re, in_class, c, false);
                escaping = false;
            }
            '[' => {
                if in_class {
                    re.push(Re::Item(c, false));
                } else {
                    in_class = true;
                    class_start = at;
                    re_class_start = re.len();
                    re.push(Re::Open);
                }
            }
            ']' => {
                if at == class_start + 1 || !in_class {
                    push(&mut re, in_class, c, false);
                    escaping = false;
                    continue;
                }
                let inside = &chars[class_start + 1..at];
                if !js_class_valid(inside) {
                    let (sub_re, sub_magic) = build(inside, true);
                    re.truncate(re_class_start);
                    re.push(Re::Lit('['));
                    re.extend(sub_re);
                    re.push(Re::Lit(']'));
                    magic = magic || sub_magic;
                    in_class = false;
                    continue;
                }
                magic = true;
                in_class = false;
                re.push(Re::Close);
            }
            _ => {
                let raw = escaping || !(SPECIALS.contains(c) && !(c == '^' && in_class));
                escaping = false;
                push(&mut re, in_class, c, raw);
            }
        }
    }
    if in_class {
        let (sub_re, sub_magic) = build(&chars[class_start + 1..], true);
        re.truncate(re_class_start);
        re.push(Re::Lit('['));
        re.extend(sub_re);
        magic = magic || sub_magic;
    }
    if escaping {
        re.push(Re::Lit('\\'));
    }
    let add_start = matches!(re.first(), Some(Re::Star | Re::Qmark | Re::Open));
    if !re.is_empty() && magic {
        re.insert(0, Re::NonEmpty);
    }
    if add_start && chars.first() != Some(&'.') {
        re.insert(0, Re::NoTraversal);
    }
    (re, magic)
}

/// `s.replace(/\\(.)/g, '$1')`.
fn glob_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && !matches!(next, '\n' | '\r' | '\u{2028}' | '\u{2029}')
        {
            out.push(next);
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

fn to_toks(re: &[Re]) -> Vec<Tok> {
    let mut toks = Vec::new();
    let mut items: Option<Vec<(u16, bool)>> = None;
    for piece in re {
        match (piece, items.as_mut()) {
            (Re::Item(c, raw), Some(items)) => {
                let mut buffer = [0u16; 2];
                items.extend(c.encode_utf16(&mut buffer).iter().map(|&unit| (unit, *raw)));
            }
            (Re::Close, Some(_)) => {
                let Some(class) = items.take().and_then(|items| js_class(&items)) else {
                    // An expression JavaScript refuses compiles to one that matches nothing.
                    return vec![Tok::Never];
                };
                toks.push(Tok::Class(class));
            }
            (Re::Open, _) => items = Some(Vec::new()),
            (Re::Lit(c), _) => segment::push_lit(&mut toks, *c),
            (Re::Star, _) => toks.push(Tok::Star),
            (Re::Qmark, _) => toks.push(Tok::Any),
            (Re::NonEmpty, _) => toks.push(Tok::NonEmpty),
            (Re::NoTraversal, _) => toks.push(Tok::NoTraversal),
            (Re::Item(..) | Re::Close, None) => {}
        }
    }
    toks
}

/// The set a JavaScript bracket expression of `items` stands for; `None` when it is not valid.
fn js_class(items: &[(u16, bool)]) -> Option<Class> {
    let caret = u16::from(b'^');
    let dash = u16::from(b'-');
    let negate = items.first() == Some(&(caret, true));
    let items = if negate { &items[1..] } else { items };
    let mut ranges = Vec::new();
    let mut at = 0;
    while at < items.len() {
        let (low, _) = items[at];
        if at + 2 < items.len() && items[at + 1] == (dash, true) {
            let (high, _) = items[at + 2];
            if low > high {
                return None;
            }
            ranges.push((low, high));
            at += 3;
        } else {
            ranges.push((low, low));
            at += 1;
        }
    }
    Some(Class { negate, ranges })
}

/// Whether `new RegExp('[' + inside + ']')` compiles: no range runs backwards.
fn js_class_valid(inside: &[char]) -> bool {
    let units: Vec<u16> = inside.iter().collect::<String>().encode_utf16().collect();
    let mut atoms: Vec<Option<u16>> = Vec::new();
    let mut dashes: Vec<bool> = Vec::new();
    let mut at = usize::from(units.first() == Some(&u16::from(b'^')));
    while at < units.len() {
        let unit = units[at];
        if unit == u16::from(b']') {
            break;
        }
        if unit != u16::from(b'\\') {
            atoms.push(Some(unit));
            dashes.push(unit == u16::from(b'-'));
            at += 1;
            continue;
        }
        if at + 1 >= units.len() {
            return false;
        }
        let (value, used) = escape_value(&units[at + 1..]);
        atoms.push(value);
        dashes.push(false);
        at += 1 + used;
    }
    let mut index = 0;
    while index < atoms.len() {
        if index + 2 < atoms.len() && dashes[index + 1] {
            if let (Some(low), Some(high)) = (atoms[index], atoms[index + 2])
                && low > high
            {
                return false;
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    true
}

/// The unit a JavaScript class escape stands for (`None` for `\d` and its kin) and the units it takes.
fn escape_value(rest: &[u16]) -> (Option<u16>, usize) {
    let first = rest[0];
    let hex = |units: &[u16]| -> Option<u16> {
        let text = String::from_utf16(units).ok()?;
        u16::from_str_radix(&text, 16)
            .ok()
            .filter(|_| text.chars().all(|c| c.is_ascii_hexdigit()))
    };
    match char::from_u32(u32::from(first)).unwrap_or('\0') {
        'd' | 'D' | 'w' | 'W' | 's' | 'S' => (None, 1),
        'b' => (Some(8), 1),
        't' => (Some(9), 1),
        'n' => (Some(10), 1),
        'v' => (Some(11), 1),
        'f' => (Some(12), 1),
        'r' => (Some(13), 1),
        'x' => rest
            .get(1..3)
            .and_then(hex)
            .map_or((Some(first), 1), |value| (Some(value), 3)),
        'u' => rest
            .get(1..5)
            .and_then(hex)
            .map_or((Some(first), 1), |value| (Some(value), 5)),
        'c' => match rest
            .get(1)
            .and_then(|&unit| char::from_u32(u32::from(unit)))
        {
            Some(letter) if letter.is_ascii_alphanumeric() || letter == '_' => {
                (Some(letter as u16 % 32), 2)
            }
            _ => (Some(u16::from(b'\\')), 0),
        },
        '0'..='7' => {
            let longest = if first <= u16::from(b'3') { 3 } else { 2 };
            let digits = rest
                .iter()
                .take(longest)
                .take_while(|&&unit| (u16::from(b'0')..=u16::from(b'7')).contains(&unit))
                .count();
            let value = rest[..digits]
                .iter()
                .fold(0u16, |sum, &unit| sum * 8 + (unit - u16::from(b'0')));
            (Some(value), digits)
        }
        _ => (Some(first), 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mm(pattern: &str) -> Minimatch {
        Minimatch::new(pattern).unwrap()
    }

    #[test]
    fn slash_split_keeps_empty_ends() {
        assert_eq!(slash_split("/a//b/"), ["", "a", "b", ""]);
        assert_eq!(slash_split(""), [""]);
    }

    #[test]
    fn stars_stay_in_one_part_and_take_dot_files() {
        assert!(mm("/w/*.txt").matches("/w/a.txt"));
        assert!(mm("/w/*").matches("/w/.hidden"));
        assert!(!mm("/w/*").matches("/w/a/b"));
        assert!(!mm("/w/*").matches("/w/.."));
        // A trailing `/` on the path is an empty last part, which a finished pattern allows.
        assert!(mm("/w/a*").matches("/w/a/"));
    }

    #[test]
    fn globstar_takes_any_number_of_parts_but_not_dot_parts() {
        assert!(mm("/w/**/x").matches("/w/x"));
        assert!(mm("/w/**/x").matches("/w/a/b/x"));
        assert!(mm("/w/**").matches("/w/"));
        assert!(!mm("/w/**").matches("/w"));
        assert!(!mm("/w/**/x").matches("/w/../x"));
        assert!(mm("/w/**").match_one(&slash_split("/w"), true));
        assert!(mm("/w/a/*.c").match_one(&slash_split("/w/a"), true));
        assert!(!mm("/w/a/*.c").match_one(&slash_split("/w/b"), true));
    }

    #[test]
    fn brackets_follow_javascript_sets() {
        assert!(mm("/[ab]c").matches("/bc"));
        assert!(mm("/[!ab]c").matches("/xc"));
        assert!(!mm("/[^ab]c").matches("/ac"));
        assert!(mm("/[]a]").matches("/]"));
        assert!(mm("/[[]x").matches("/[x"));
        // A range that runs backwards is not a set, so the brackets are literal.
        assert!(mm("/[z-a]").matches("/[z-a]"));
        assert!(mm("/a[b").matches("/a[b"));
    }

    #[test]
    fn escapes_and_extglob_characters_are_literal() {
        assert!(mm("/a\\*b").matches("/a*b"));
        assert!(!mm("/a\\*b").matches("/axb"));
        assert!(mm("/+(a)").matches("/+(a)"));
        assert!(mm("/{a,b}").matches("/{a,b}"));
        assert!(mm("/!x").matches("/!x"));
    }

    #[test]
    fn an_unclosed_set_after_magic_is_odd() {
        // minimatch splices the word `undefined` in for a set left open at the end.
        assert!(mm("/*a[").matches("/xa[undefined"));
        assert!(!mm("/*a[").matches("/xa["));
    }
}
