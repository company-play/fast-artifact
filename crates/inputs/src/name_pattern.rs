//! The download action's `pattern` input: minimatch 10.1 with its default options, matched
//! against artifact names; or minimatch 9, which download v4.1 to v7 use and which differs only
//! in its brace expansion: there a `\` turns into a `.` only before a `.`, where minimatch 10.1
//! turns a `\` before any character into a `.`.
//!
//! Covered: a leading `#` (a comment, matching nothing), leading `!`s (each one flips),
//! `{a,b}` and `{1..3}` braces, `*`, `?`, `[...]` sets with `!` or `^`, `\` escapes, `**` and
//! `/` parts. Names starting with `.` match only a pattern part that starts with `.`.
//! Extglobs (`@(a|b)` and kin) and POSIX classes (`[[:alpha:]]`) fail with an error rather than
//! match differently. Braces stop expanding at 100,000 patterns, where the stock code goes on;
//! [`NamePattern::capped`] says when that happened.

use std::cell::Cell;
use std::collections::HashSet;

use crate::Error;
use crate::minimatch::{MAX_PATTERN, slash_split};
use crate::segment::{self, Class, Tok};

/// The POSIX classes minimatch knows inside brackets.
const POSIX_CLASSES: [&str; 14] = [
    "[:alnum:]",
    "[:alpha:]",
    "[:ascii:]",
    "[:blank:]",
    "[:cntrl:]",
    "[:digit:]",
    "[:graph:]",
    "[:lower:]",
    "[:print:]",
    "[:punct:]",
    "[:space:]",
    "[:upper:]",
    "[:word:]",
    "[:xdigit:]",
];
/// How many patterns braces may expand to, as in brace-expansion.
pub(crate) const EXPANSION_MAX: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Globstar,
    Toks(Vec<Tok>),
}

/// A compiled `pattern` input.
#[derive(Clone, Debug)]
pub(crate) struct NamePattern {
    comment: bool,
    empty: bool,
    negate: bool,
    capped: bool,
    set: Vec<Vec<Part>>,
}

impl NamePattern {
    /// Compiles `pattern`; with `any_escape` a `\` before any character in a braced pattern
    /// turns into a `.`, as in minimatch 10.1, else only before a `.`, as in minimatch 9.
    pub(crate) fn new(pattern: &str, any_escape: bool) -> Result<Self, Error> {
        if pattern.encode_utf16().count() > MAX_PATTERN {
            return Err(Error::PatternTooLong);
        }
        let mut out = Self { comment: false, empty: false, negate: false, capped: false, set: Vec::new() };
        if pattern.starts_with('#') {
            out.comment = true;
            return Ok(out);
        }
        if pattern.is_empty() {
            out.empty = true;
            return Ok(out);
        }
        let bangs = pattern.chars().take_while(|&c| c == '!').count();
        out.negate = bangs % 2 == 1;
        let body = &pattern[bangs..];
        let mut expanded: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        let expander = Expander { pattern: body, any_escape, capped: Cell::new(false) };
        let patterns = expander.brace_expand()?;
        out.capped = expander.capped.get();
        for one in patterns {
            if seen.insert(one.clone()) {
                expanded.push(one);
            }
        }
        for one in expanded {
            let parts = level_one(slash_split(&one));
            out.set.push(parts.iter().map(|part| parse(part, pattern)).collect::<Result<_, _>>()?);
        }
        Ok(out)
    }

    /// Whether brace expansion stopped at its most patterns, so names past them do not match
    /// where the stock code's would.
    pub(crate) fn capped(&self) -> bool {
        self.capped
    }

    /// Whether the artifact `name` matches.
    pub(crate) fn matches(&self, name: &str) -> bool {
        if self.comment {
            return false;
        }
        if self.empty {
            return name.is_empty();
        }
        let file = slash_split(name);
        if self.set.iter().any(|pattern| match_one(&file, pattern)) {
            return !self.negate;
        }
        self.negate
    }
}

/// `levelOneOptimize`: adjacent `**` made one, and `x/..` dropped.
fn level_one(parts: Vec<&str>) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for part in parts {
        let previous = out.last().copied();
        if part == "**" && previous == Some("**") {
            continue;
        }
        if part == ".." && previous.is_some_and(|previous| !matches!(previous, ".." | "." | "**")) {
            out.pop();
            continue;
        }
        out.push(part);
    }
    if out.is_empty() { vec![""] } else { out }
}

fn hidden(part: &str) -> bool {
    part == "." || part == ".." || part.starts_with('.')
}

/// minimatch's `matchOne` without `dot`.
fn match_one(file: &[&str], pattern: &[Part]) -> bool {
    let (mut fi, mut pi) = (0, 0);
    while fi < file.len() && pi < pattern.len() {
        match &pattern[pi] {
            Part::Globstar => {
                if pi + 1 == pattern.len() {
                    return !file[fi..].iter().any(|part| hidden(part));
                }
                let mut from = fi;
                while from < file.len() {
                    if match_one(&file[from..], &pattern[pi + 1..]) {
                        return true;
                    }
                    if hidden(file[from]) {
                        break;
                    }
                    from += 1;
                }
                return false;
            }
            Part::Toks(toks) => {
                if !segment::matches(toks, file[fi]) {
                    return false;
                }
            }
        }
        fi += 1;
        pi += 1;
    }
    if fi == file.len() && pi == pattern.len() {
        true
    } else if fi == file.len() {
        false
    } else {
        fi + 1 == file.len() && file[fi].is_empty()
    }
}

fn unsupported(what: &'static str, pattern: &str) -> Error {
    Error::Unsupported { what, pattern: pattern.to_owned() }
}

/// One part as minimatch 10's `AST` compiles a part without extglobs.
fn parse(part: &str, pattern: &str) -> Result<Part, Error> {
    if part == "**" {
        return Ok(Part::Globstar);
    }
    let chars: Vec<char> = part.chars().collect();
    let mut toks = Vec::new();
    let mut escaping = false;
    // After a `[` that never closes, minimatch reads the rest as inside brackets: no extglobs.
    let mut open_bracket = false;
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if escaping {
            escaping = false;
            segment::push_lit(&mut toks, c);
            at += 1;
            continue;
        }
        if c == '\\' {
            if at + 1 == chars.len() {
                segment::push_lit(&mut toks, '\\');
            } else {
                escaping = true;
            }
            at += 1;
            continue;
        }
        if !open_bracket && matches!(c, '?' | '*' | '+' | '@' | '!') && chars.get(at + 1) == Some(&'(') {
            return Err(unsupported("extglob groups", pattern));
        }
        if c == '[' {
            match parse_class(&chars, at, pattern)? {
                Some((tok, used)) => {
                    toks.push(tok);
                    at += used;
                    continue;
                }
                None => open_bracket = true,
            }
        }
        match c {
            '*' => toks.push(if chars.len() == 1 { Tok::StarNonEmpty } else { Tok::Star }),
            '?' => toks.push(Tok::Any),
            c => segment::push_lit(&mut toks, c),
        }
        at += 1;
    }
    let first_wild = matches!(toks.first(), Some(Tok::Any | Tok::Star | Tok::StarNonEmpty | Tok::Class(_) | Tok::Never));
    let dot = u16::from(b'.');
    let guard = if part == "." || part == ".." {
        None
    } else if toks.first() == Some(&Tok::Lit(dot))
        && (matches!(toks.get(1), Some(Tok::Any | Tok::Star | Tok::StarNonEmpty | Tok::Class(_) | Tok::Never))
            || toks.get(1) == Some(&Tok::Lit(dot))
                && matches!(toks.get(2), Some(Tok::Any | Tok::Star | Tok::StarNonEmpty | Tok::Class(_) | Tok::Never)))
    {
        Some(Tok::NoTraversal)
    } else if first_wild {
        Some(Tok::NoDot)
    } else {
        None
    };
    if let Some(guard) = guard {
        toks.insert(0, guard);
    }
    Ok(Part::Toks(toks))
}

/// `parseClass`: a set starting at `chars[start]`, and how many characters it takes; `None`
/// when the brackets do not close, leaving `[` a literal.
fn parse_class(chars: &[char], start: usize, pattern: &str) -> Result<Option<(Tok, usize)>, Error> {
    let mut ranges: Vec<(u16, u16)> = Vec::new();
    let mut at = start + 1;
    let mut saw_start = false;
    let mut escaping = false;
    let mut negate = false;
    let mut end = None;
    let mut range_start: Option<char> = None;
    while at < chars.len() {
        let c = chars[at];
        if (c == '!' || c == '^') && at == start + 1 {
            negate = true;
            at += 1;
            continue;
        }
        if c == ']' && saw_start && !escaping {
            end = Some(at + 1);
            break;
        }
        saw_start = true;
        if c == '\\' && !escaping {
            escaping = true;
            at += 1;
            continue;
        }
        if c == '[' && !escaping && POSIX_CLASSES.iter().any(|class| chars[at..].starts_with(&class.chars().collect::<Vec<_>>())) {
            return Err(unsupported("POSIX character classes", pattern));
        }
        escaping = false;
        if let Some(low) = range_start.take() {
            if c > low {
                push_range(&mut ranges, low, c);
            } else if c == low {
                push_range(&mut ranges, c, c);
            }
            at += 1;
            continue;
        }
        if chars.get(at + 1) == Some(&'-') && chars.get(at + 2) == Some(&']') {
            push_range(&mut ranges, c, c);
            push_range(&mut ranges, '-', '-');
            at += 2;
            continue;
        }
        if chars.get(at + 1) == Some(&'-') {
            range_start = Some(c);
            at += 2;
            continue;
        }
        push_range(&mut ranges, c, c);
        at += 1;
    }
    let Some(end) = end else { return Ok(None) };
    if ranges.is_empty() {
        return Ok(Some((Tok::Never, chars.len() - start)));
    }
    // One character, not negated, is a plain literal: no magic, so no guard against a leading dot.
    if let [(low, high)] = ranges[..]
        && !negate
        && low == high
    {
        return Ok(Some((Tok::Lit(low), end - start)));
    }
    Ok(Some((Tok::Class(Class { negate, ranges }), end - start)))
}

fn push_range(ranges: &mut Vec<(u16, u16)>, low: char, high: char) {
    let unit = |c: char| -> u16 {
        let mut buffer = [0u16; 2];
        c.encode_utf16(&mut buffer)[0]
    };
    ranges.push((unit(low), unit(high)));
}

// Brace expansion, as @isaacs/brace-expansion does it. Escaped braces, commas and periods are
// swapped for markers that hold a NUL, which an environment variable cannot.
const ESC_SLASH: &str = "\0SLASH\0";
const ESC_OPEN: &str = "\0OPEN\0";
const ESC_CLOSE: &str = "\0CLOSE\0";
const ESC_COMMA: &str = "\0COMMA\0";
const ESC_PERIOD: &str = "\0PERIOD\0";

/// Brace expansion of one pattern, as the stock download's brace expansion package does it.
struct Expander<'a> {
    /// The pattern, for errors.
    pattern: &'a str,
    /// Whether a `\` before any character turns into a `.` (minimatch 10.1), not only before
    /// a `.` (minimatch 9).
    any_escape: bool,
    /// Set when an expansion stopped at [`EXPANSION_MAX`].
    capped: Cell<bool>,
}

impl Expander<'_> {
    /// minimatch's `braceExpand`: braces expanded only when a `{` is followed by a `}`.
    fn brace_expand(&self) -> Result<Vec<String>, Error> {
        let pattern = self.pattern;
        let has_braces = pattern.split('{').skip(1).any(|after| {
            let line = after.split(['\n', '\r', '\u{2028}', '\u{2029}']).next().unwrap_or("");
            line.contains('}')
        });
        if !has_braces {
            return Ok(vec![pattern.to_owned()]);
        }
        let text = match pattern.strip_prefix("{}") {
            Some(rest) => format!("\\{{\\}}{rest}"),
            None => pattern.to_owned(),
        };
        let escaped = escape_braces(&text, self.any_escape);
        Ok(self.expand(&escaped, true)?.iter().map(|one| unescape_braces(one)).collect())
    }
}

/// The stock code's five replacements in turn: `\\`, then `\{`, `\}`, `\,`, and last `\.`;
/// with `any_escape` that last one takes a backslash before any other character, as minimatch
/// 10.1's expression does where it meant `\.` alone, and so turns it into a `.`.
fn escape_braces(text: &str, any_escape: bool) -> String {
    let mut pending = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'\\') {
            chars.next();
            pending.push_str(ESC_SLASH);
            continue;
        }
        pending.push(c);
    }
    let mut out = String::with_capacity(pending.len());
    for (from, marker) in [('{', ESC_OPEN), ('}', ESC_CLOSE), (',', ESC_COMMA)] {
        out = pending.replace(&format!("\\{from}"), marker);
        pending = out.clone();
    }
    if !any_escape {
        return pending.replace("\\.", ESC_PERIOD);
    }
    out.clear();
    let mut chars = pending.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && !matches!(next, '\n' | '\r' | '\u{2028}' | '\u{2029}')
        {
            chars.next();
            out.push_str(ESC_PERIOD);
            continue;
        }
        out.push(c);
    }
    out
}

fn unescape_braces(text: &str) -> String {
    text.replace(ESC_SLASH, "\\").replace(ESC_OPEN, "{").replace(ESC_CLOSE, "}").replace(ESC_COMMA, ",").replace(ESC_PERIOD, ".")
}

/// `str.indexOf(c, from)`, -1 when absent.
fn index_of(text: &str, c: char, from: isize) -> isize {
    let from = usize::try_from(from.max(0)).unwrap_or(0);
    text.get(from..).and_then(|rest| rest.find(c)).map_or(-1, |at| isize::try_from(at + from).unwrap_or(-1))
}

/// balanced-match's `range`: the first balanced `{...}`, as the indexes of its `{` and `}`.
fn balanced(text: &str) -> Option<(usize, usize)> {
    let mut a = index_of(text, '{', 0);
    let mut b = index_of(text, '}', a + 1);
    if a < 0 || b <= 0 {
        return None;
    }
    let mut at = a;
    let mut begins: Vec<isize> = Vec::new();
    let mut left = isize::try_from(text.len()).unwrap_or(isize::MAX);
    let mut right = None;
    let mut result = None;
    while at >= 0 && result.is_none() {
        if at == a {
            begins.push(at);
            a = index_of(text, '{', at + 1);
        } else if begins.len() == 1 {
            result = begins.pop().map(|begin| (begin, b));
        } else {
            if let Some(begin) = begins.pop()
                && begin < left
            {
                left = begin;
                right = Some(b);
            }
            b = index_of(text, '}', at + 1);
        }
        at = if a < b && a >= 0 { a } else { b };
    }
    if !begins.is_empty()
        && let Some(right) = right
    {
        result = Some((left, right));
    }
    result.and_then(|(open, close)| Some((usize::try_from(open).ok()?, usize::try_from(close).ok()?)))
}

fn is_numeric_sequence(body: &str) -> bool {
    let parts: Vec<&str> = body.split("..").collect();
    let number = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    };
    (parts.len() == 2 || parts.len() == 3) && parts.iter().all(|part| number(part))
}

fn is_alpha_sequence(body: &str) -> bool {
    let parts: Vec<&str> = body.split("..").collect();
    let letter = |text: &str| text.len() == 1 && text.bytes().all(|b| b.is_ascii_alphabetic());
    let number = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    };
    (parts.len() == 2 || parts.len() == 3) && letter(parts[0]) && letter(parts[1]) && parts.get(2).is_none_or(|part| number(part))
}

/// `parseCommaParts`: split at commas outside nested braces.
fn comma_parts(text: &str) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let Some((start, end)) = balanced(text) else {
        return text.split(',').map(str::to_owned).collect();
    };
    let (pre, body, post) = (&text[..start], &text[start + 1..end], &text[end + 1..]);
    let mut parts: Vec<String> = pre.split(',').map(str::to_owned).collect();
    if let Some(last) = parts.last_mut() {
        last.push('{');
        last.push_str(body);
        last.push('}');
    }
    if !post.is_empty() {
        let mut post_parts = comma_parts(post);
        let first = post_parts.remove(0);
        if let Some(last) = parts.last_mut() {
            last.push_str(&first);
        }
        parts.extend(post_parts);
    }
    parts
}

impl Expander<'_> {
    /// The items of a sequence `{x..y}` or `{x..y..step}`.
    fn sequence(&self, parts: &[&str], alpha: bool) -> Result<Vec<String>, Error> {
        let pattern = self.pattern;
        let numeric = |text: &str| -> i64 {
            if alpha && !text.starts_with('-') && !text.bytes().all(|b| b.is_ascii_digit()) {
                text.chars().next().map_or(0, |c| i64::from(u32::from(c)))
            } else {
                text.parse().unwrap_or(0)
            }
        };
        let (x, y) = (numeric(parts[0]), numeric(parts[1]));
        let width = parts[0].len().max(parts[1].len());
        let mut step = parts.get(2).map_or(1, |text| text.parse::<i64>().unwrap_or(0).abs());
        if step == 0 {
            return Err(unsupported("a brace sequence with a step of 0", pattern));
        }
        if y < x {
            step = -step;
        }
        let padded = parts.iter().any(|part| {
            let digits = part.strip_prefix('-').unwrap_or(part);
            digits.len() > 1 && digits.starts_with('0') && digits.as_bytes()[1].is_ascii_digit()
        });
        let mut out = Vec::new();
        let mut at = x;
        while if step > 0 { at <= y } else { at >= y } {
            if out.len() >= EXPANSION_MAX {
                self.capped.set(true);
                break;
            }
            let item = if alpha {
                match char::from_u32(u32::try_from(at).unwrap_or(0)) {
                    Some('\\') | None => String::new(),
                    Some(c) => c.to_string(),
                }
            } else {
                let mut item = at.to_string();
                if padded && item.len() < width {
                    let zeros = "0".repeat(width - item.len());
                    item = if at < 0 { format!("-{zeros}{}", &item[1..]) } else { format!("{zeros}{item}") };
                }
                item
            };
            out.push(item);
            at += step;
        }
        Ok(out)
    }

    /// brace-expansion's `expand`.
    fn expand(&self, text: &str, top: bool) -> Result<Vec<String>, Error> {
        let Some((start, end)) = balanced(text) else {
            return Ok(vec![text.to_owned()]);
        };
        let (pre, body, post_text) = (&text[..start], &text[start + 1..end], &text[end + 1..]);
        let post = if post_text.is_empty() { vec![String::new()] } else { self.expand(post_text, false)? };
        let mut out = Vec::new();
        if pre.ends_with('$') {
            for one in &post {
                if out.len() >= EXPANSION_MAX {
                    self.capped.set(true);
                    break;
                }
                out.push(format!("{pre}{{{body}}}{one}"));
            }
            return Ok(out);
        }
        let numeric = is_numeric_sequence(body);
        let alpha = is_alpha_sequence(body);
        let is_sequence = numeric || alpha;
        if !is_sequence && !body.contains(',') {
            // `/,(?!,).*\}/`: a comma not followed by a comma, then a `}` on the same line.
            let later = post_text.char_indices().any(|(at, c)| {
                c == ','
                    && !post_text[at + 1..].starts_with(',')
                    && post_text[at + 1..].split(['\n', '\r', '\u{2028}', '\u{2029}']).next().is_some_and(|line| line.contains('}'))
            });
            if later {
                return self.expand(&format!("{pre}{{{body}{ESC_CLOSE}{post_text}"), true);
            }
            return Ok(vec![text.to_owned()]);
        }
        let items = if is_sequence {
            let parts: Vec<&str> = body.split("..").collect();
            self.sequence(&parts, alpha && !numeric)?
        } else {
            let parts = comma_parts(body);
            if parts.len() == 1 {
                let inner: Vec<String> = self.expand(&parts[0], false)?.into_iter().map(|one| format!("{{{one}}}")).collect();
                if inner.len() == 1 {
                    return Ok(post.iter().map(|one| format!("{pre}{}{one}", inner[0])).collect());
                }
                let mut items = Vec::new();
                for one in inner {
                    items.extend(self.expand(&one, false)?);
                }
                items
            } else {
                let mut items = Vec::new();
                for part in parts {
                    items.extend(self.expand(&part, false)?);
                }
                items
            }
        };
        for item in &items {
            for one in &post {
                if out.len() >= EXPANSION_MAX {
                    self.capped.set(true);
                    break;
                }
                let expansion = format!("{pre}{item}{one}");
                if !top || is_sequence || !expansion.is_empty() {
                    out.push(expansion);
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, name: &str) -> bool {
        NamePattern::new(pattern, true).unwrap().matches(name)
    }

    fn brace_expand(pattern: &str) -> Result<Vec<String>, Error> {
        Expander { pattern, any_escape: true, capped: Cell::new(false) }.brace_expand()
    }

    #[test]
    fn stars_skip_names_starting_with_a_dot() {
        assert!(matches("build-*", "build-linux"));
        assert!(!matches("*", ".hidden"));
        assert!(matches(".*", ".hidden"));
        assert!(!matches("*", ""));
        assert!(matches("**", "anything"));
        assert!(matches("**/x", "x"));
        assert!(!matches("x/", "x"));
    }

    #[test]
    fn braces_expand() {
        assert_eq!(brace_expand("a{b,c}d").unwrap(), ["abd", "acd"]);
        assert_eq!(brace_expand("x{1..3}").unwrap(), ["x1", "x2", "x3"]);
        assert_eq!(brace_expand("{01..3}").unwrap(), ["01", "02", "03"]);
        assert_eq!(brace_expand("{a..c..2}").unwrap(), ["a", "c"]);
        assert_eq!(brace_expand("a{b}c").unwrap(), ["a{b}c"]);
        assert_eq!(brace_expand("a{,b}").unwrap(), ["a", "ab"]);
        assert_eq!(brace_expand("${a,b}").unwrap(), ["${a,b}"]);
        assert_eq!(brace_expand("a\\{b,c}").unwrap(), ["a{b,c}"]);
        assert_eq!(brace_expand("{a,{b,c}}").unwrap(), ["a", "b", "c"]);
        // Any other escape in a braced pattern turns into a `.`, as in minimatch 10.1.
        assert_eq!(brace_expand("a\\*b{x,y}").unwrap(), ["a.bx", "a.by"]);
        assert_eq!(brace_expand("a\\\\b{x,y}").unwrap(), ["a\\bx", "a\\by"]);
    }

    #[test]
    fn minimatch_9_keeps_an_escape_that_is_not_before_a_period() {
        let expand = |pattern| Expander { pattern, any_escape: false, capped: Cell::new(false) }.brace_expand().unwrap();
        assert_eq!(expand("a\\*b{x,y}"), ["a\\*bx", "a\\*by"]);
        assert_eq!(expand("a\\.b{x,y}"), ["a.bx", "a.by"]);
        assert!(NamePattern::new("a\\*b{x,y}", false).unwrap().matches("a*bx"));
        assert!(!NamePattern::new("a\\*b{x,y}", false).unwrap().matches("a.bx"));
        assert!(NamePattern::new("a\\*b{x,y}", true).unwrap().matches("a.bx"));
    }

    #[test]
    fn an_expansion_past_its_most_patterns_is_capped_and_says_so() {
        let capped = NamePattern::new("v{1..200000}", true).unwrap();
        assert!(capped.capped());
        assert!(capped.matches("v100000") && !capped.matches("v100001"));
        assert!(!NamePattern::new("v{1..99999}", false).unwrap().capped());
        assert!(NamePattern::new("{a,b}{1..60000}", false).unwrap().capped());
    }

    #[test]
    fn negation_and_comments() {
        assert!(matches("!build-*", "test-x"));
        assert!(!matches("!build-*", "build-x"));
        assert!(matches("!!build-*", "build-x"));
        assert!(!matches("#build", "#build"));
        assert!(matches("!", "x"));
    }

    #[test]
    fn sets_and_escapes() {
        assert!(matches("v[0-9]", "v7"));
        assert!(!matches("v[!0-9]", "v7"));
        assert!(matches("a\\*", "a*"));
        assert!(!matches("a\\*", "ab"));
        assert!(matches("[a-]", "-"));
        assert!(!matches("[z-a]", "z"));
    }

    #[test]
    fn unsupported_syntax_fails() {
        assert!(matches!(NamePattern::new("@(a|b)", true), Err(Error::Unsupported { .. })));
        assert!(matches!(NamePattern::new("[[:alpha:]]", false), Err(Error::Unsupported { .. })));
        assert!(matches!(NamePattern::new("v{1..3..0}", false), Err(Error::Unsupported { .. })));
    }
}
