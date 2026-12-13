//! The JavaScript and Node.js behaviour the stock actions lean on: `trim`, `parseInt`,
//! number printing and Node's POSIX `path` functions.

/// Whether `c` is white space to JavaScript's `String.prototype.trim`.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{B}' | '\u{C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `text.trim()`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Whether `c` ends a line to a JavaScript regular expression's `.`.
pub(crate) fn is_line_end(unit: u16) -> bool {
    matches!(unit, 0x0A | 0x0D | 0x2028 | 0x2029)
}

/// `parseInt(text, radix)`, `None` standing for `NaN`: leading white space and a sign are
/// skipped, `0x` switches to base 16 when no other base is given, and the longest run of
/// digits counts while anything after it is ignored.
pub fn parse_int(text: &str, radix: Option<u32>) -> Option<f64> {
    let text = text.trim_start_matches(is_space);
    let (negative, text) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let mut base = radix.unwrap_or(0);
    let mut strip = true;
    if base == 0 {
        base = 10;
    } else {
        if !(2..=36).contains(&base) {
            return None;
        }
        strip = base == 16;
    }
    let text = match text.get(..2) {
        Some("0x" | "0X") if strip => {
            base = 16;
            &text[2..]
        }
        _ => text,
    };
    let end = text
        .find(|c: char| c.to_digit(base).is_none())
        .unwrap_or(text.len());
    let digits = &text[..end];
    if digits.is_empty() {
        return None;
    }
    let value = if base == 10 {
        digits.parse::<f64>().ok()?
    } else {
        digits.chars().fold(0.0, |sum, c| {
            sum * f64::from(base) + f64::from(c.to_digit(base).unwrap_or(0))
        })
    };
    Some(if negative { -value } else { value })
}

/// A JavaScript number as an integer, saturating as Rust's `as` does.
pub fn to_i64(value: f64) -> i64 {
    value as i64
}

/// `String(number)` for the numbers the actions print: integers, and `NaN`.
pub fn number_to_string(value: Option<f64>) -> String {
    let Some(value) = value else {
        return "NaN".to_owned();
    };
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if value.abs() < 1e21 {
        // Rust prints the shortest round-trip digits without an exponent, as JavaScript does here.
        return if value == 0.0 {
            "0".to_owned()
        } else {
            format!("{value}")
        };
    }
    let text = format!("{value:e}");
    match text.split_once('e') {
        Some((mantissa, exponent)) if !exponent.starts_with('-') => {
            format!("{mantissa}e+{exponent}")
        }
        _ => text,
    }
}

/// The parts of `path` with `.` dropped and `..` taking off the part before it; a `..` with
/// nothing before it stays only when `above_root` allows it.
fn normalize_parts(path: &str, above_root: bool) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else if above_root {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// Node's `path.normalize`.
pub fn normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/');
    let mut out = normalize_parts(path, !absolute);
    if out.is_empty() {
        if absolute {
            return "/".to_owned();
        }
        return if trailing { "./" } else { "." }.to_owned();
    }
    if trailing {
        out.push('/');
    }
    if absolute { format!("/{out}") } else { out }
}

/// Node's `path.resolve(path)` with `cwd` as the current directory.
pub fn resolve(cwd: &str, path: &str) -> String {
    let joined = if path.starts_with('/') {
        path.to_owned()
    } else if path.is_empty() {
        cwd.to_owned()
    } else {
        format!("{cwd}/{path}")
    };
    format!("/{}", normalize_parts(&joined, false))
}

/// Node's `path.join(a, b)`.
pub fn join(a: &str, b: &str) -> String {
    let joined = match (a.is_empty(), b.is_empty()) {
        (true, true) => return ".".to_owned(),
        (false, true) => a.to_owned(),
        (true, false) => b.to_owned(),
        (false, false) => format!("{a}/{b}"),
    };
    normalize(&joined)
}

/// Node's `path.dirname`.
pub fn dirname(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return ".".to_owned();
    }
    let rooted = bytes[0] == b'/';
    let mut end = None;
    let mut matched_slash = true;
    for at in (1..bytes.len()).rev() {
        if bytes[at] == b'/' {
            if !matched_slash {
                end = Some(at);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end {
        None => if rooted { "/" } else { "." }.to_owned(),
        Some(1) if rooted => "//".to_owned(),
        Some(end) => path[..end].to_owned(),
    }
}

/// Node's `path.basename`.
pub fn basename(path: &str) -> &str {
    let bytes = path.as_bytes();
    let mut start = 0;
    let mut end = None;
    for at in (0..bytes.len()).rev() {
        if bytes[at] == b'/' {
            if end.is_some() {
                start = at + 1;
                break;
            }
        } else if end.is_none() {
            end = Some(at + 1);
        }
    }
    end.map_or("", |end| &path[start..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_takes_what_javascript_takes() {
        assert_eq!(trim("\u{FEFF} a \u{3000}\r\n"), "a");
        // U+0085 is white space to Rust but not to JavaScript.
        assert_eq!(trim("\u{85}a"), "\u{85}a");
    }

    #[test]
    fn parse_int_reads_a_prefix() {
        assert_eq!(parse_int("5days", None), Some(5.0));
        assert_eq!(parse_int("  -3.9", None), Some(-3.0));
        assert_eq!(parse_int("0x10", None), Some(16.0));
        assert_eq!(parse_int("0x10", Some(10)), Some(0.0));
        assert_eq!(parse_int("1e3", None), Some(1.0));
        assert_eq!(parse_int("+7", None), Some(7.0));
        assert_eq!(parse_int("abc", None), None);
        assert_eq!(parse_int("", None), None);
        assert_eq!(parse_int("0x", None), None);
        assert_eq!(parse_int("99999999999999999999", None), Some(1e20));
    }

    #[test]
    fn numbers_print_as_javascript_prints_them() {
        assert_eq!(number_to_string(Some(123.0)), "123");
        assert_eq!(number_to_string(None), "NaN");
        assert_eq!(number_to_string(Some(-0.0)), "0");
        assert_eq!(
            number_to_string(Some(12345678901234567890.0)),
            "12345678901234567000"
        );
        assert_eq!(number_to_string(Some(1e21)), "1e+21");
    }

    #[test]
    fn paths_follow_node() {
        assert_eq!(normalize("/a//b/./c/../"), "/a/b/");
        assert_eq!(normalize("../a/.."), "..");
        assert_eq!(normalize("/.."), "/");
        assert_eq!(resolve("/w/x", "../y/"), "/w/y");
        assert_eq!(resolve("/w", "/abs//p"), "/abs/p");
        assert_eq!(resolve("/w", ""), "/w");
        assert_eq!(join("/w", ".."), "/");
        assert_eq!(join("/w/", "a"), "/w/a");
        assert_eq!(dirname("/a/b/"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(dirname("a"), ".");
        assert_eq!(dirname("//a"), "//");
        assert_eq!(basename("/a/b/"), "b");
        assert_eq!(basename("/"), "");
    }
}
