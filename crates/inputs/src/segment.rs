//! Matching one path part against the regular expression minimatch builds for it.
//!
//! Minimatch turns a glob part into a JavaScript regular expression of a few kinds of pieces;
//! [`Tok`] is those pieces and [`matches`] runs them. Like the JavaScript expressions, they run
//! over UTF-16 code units, so `?` takes half of a character outside the Basic Multilingual Plane.

use crate::js;

/// A set of code units in brackets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Class {
    /// `[^...]`.
    pub negate: bool,
    /// Inclusive ranges; a single unit is a range of one.
    pub ranges: Vec<(u16, u16)>,
}

impl Class {
    fn has(&self, unit: u16) -> bool {
        self.ranges
            .iter()
            .any(|&(low, high)| (low..=high).contains(&unit))
            != self.negate
    }
}

/// One piece of a part's regular expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Tok {
    /// One code unit.
    Lit(u16),
    /// `[^/]`: any unit but `/`.
    Any,
    /// `[^/]*?`: any run of units without `/`.
    Star,
    /// `[^/]+?`: a non-empty run of units without `/`.
    StarNonEmpty,
    /// A bracket set.
    Class(Class),
    /// `$.`: nothing matches.
    Never,
    /// `(?=.)`: a unit that is not a line end follows.
    NonEmpty,
    /// `(?!\.)`: no `.` follows.
    NoDot,
    /// `(?!(?:^|\/)\.{1,2}(?:$|\/))`: at the start, the part is not `.` or `..`.
    NoTraversal,
}

/// Pushes the UTF-16 units of `c` as literals.
pub(crate) fn push_lit(toks: &mut Vec<Tok>, c: char) {
    let mut buffer = [0u16; 2];
    toks.extend(
        c.encode_utf16(&mut buffer)
            .iter()
            .map(|&unit| Tok::Lit(unit)),
    );
}

/// Whether `toks`, anchored at both ends, match all of `text`.
pub(crate) fn matches(toks: &[Tok], text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut dead = vec![false; (toks.len() + 1) * (units.len() + 1)];
    step(toks, &units, 0, 0, &mut dead)
}

fn step(toks: &[Tok], text: &[u16], at_tok: usize, at: usize, dead: &mut [bool]) -> bool {
    let key = at_tok * (text.len() + 1) + at;
    if dead[key] {
        return false;
    }
    let next = text.get(at).copied();
    let found = match toks.get(at_tok) {
        None => at == text.len(),
        Some(Tok::Lit(unit)) => next == Some(*unit) && step(toks, text, at_tok + 1, at + 1, dead),
        Some(Tok::Any) => {
            next.is_some_and(|unit| unit != u16::from(b'/'))
                && step(toks, text, at_tok + 1, at + 1, dead)
        }
        Some(Tok::Class(class)) => {
            next.is_some_and(|unit| class.has(unit)) && step(toks, text, at_tok + 1, at + 1, dead)
        }
        Some(Tok::Star | Tok::StarNonEmpty) => {
            let least = usize::from(matches!(toks[at_tok], Tok::StarNonEmpty));
            let run = text[at..]
                .iter()
                .take_while(|&&unit| unit != u16::from(b'/'))
                .count();
            (least..=run).any(|taken| step(toks, text, at_tok + 1, at + taken, dead))
        }
        Some(Tok::Never) => false,
        Some(Tok::NonEmpty) => {
            next.is_some_and(|unit| !js::is_line_end(unit))
                && step(toks, text, at_tok + 1, at, dead)
        }
        Some(Tok::NoDot) => next != Some(u16::from(b'.')) && step(toks, text, at_tok + 1, at, dead),
        Some(Tok::NoTraversal) => {
            let dots = [u16::from(b'.'), u16::from(b'.')];
            let traversal = at == 0 && (text == &dots[..1] || text == &dots[..]);
            !traversal && step(toks, text, at_tok + 1, at, dead)
        }
    };
    if !found {
        dead[key] = true;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lits(text: &str) -> Vec<Tok> {
        let mut toks = Vec::new();
        text.chars().for_each(|c| push_lit(&mut toks, c));
        toks
    }

    #[test]
    fn stars_and_classes_match_like_the_expressions() {
        let mut toks = lits("a");
        toks.push(Tok::Star);
        toks.extend(lits(".txt"));
        assert!(matches(&toks, "a.txt"));
        assert!(matches(&toks, "abc.txt"));
        assert!(!matches(&toks, "abc.txt2"));
        let class = Tok::Class(Class {
            negate: true,
            ranges: vec![(u16::from(b'a'), u16::from(b'c'))],
        });
        assert!(matches(std::slice::from_ref(&class), "d"));
        assert!(!matches(std::slice::from_ref(&class), "b"));
    }

    #[test]
    fn question_marks_take_code_units() {
        assert!(matches(&[Tok::Any, Tok::Any], "\u{1F600}"));
        assert!(!matches(&[Tok::Any], "\u{1F600}"));
    }

    #[test]
    fn lookaheads_take_no_units() {
        assert!(!matches(&[Tok::NonEmpty, Tok::Star], ""));
        assert!(!matches(&[Tok::NonEmpty, Tok::Star], "\nx"));
        assert!(!matches(&[Tok::NoDot, Tok::Star], ".x"));
        assert!(!matches(&[Tok::NoTraversal, Tok::Star], ".."));
        assert!(matches(&[Tok::NoTraversal, Tok::Star], "..x"));
    }
}
