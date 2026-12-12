//! Keyword text, as both containers and both directions read it.
//!
//! A keyword is a name, a value text, a comment and a value kind, and it is the same keyword
//! whether a FITS card or an XISF `FITSKeyword` element carried it. What decides that is here:
//! which names are commentary, how the three texts are packed, how a `HIERARCH` name folds,
//! what a quoted value holds, and what a value text lexes to (FITS 4.0 §4.2). A decoder calls
//! these to report a keyword; anything that has to know what a decoder will report calls the
//! same functions, which is the only way the two answers stay one answer.
//!
//! Nothing here formats. A function that renders a value and the function that reads one back
//! never share a file with each other's callers.

use std::borrow::Cow;

use crate::metadata::{Keyword, KeywordOrigin, KeywordSet, ValueKind};

/// Whether a keyword name is one of the three FITS 4.0 §4.4.2.4 gives to commentary:
/// `COMMENT`, `HISTORY`, and the blank name.
///
/// The name arrives trimmed, as both containers report it, so the blank name is the empty
/// string. One predicate for both containers: a commentary keyword has to be the same thing
/// read from a card and read from a `FITSKeyword` element.
pub(crate) fn is_commentary_name(name: &str) -> bool {
    matches!(name, "COMMENT" | "HISTORY" | "")
}

impl Keyword {
    /// Pack the three texts into one allocation.
    pub(crate) fn new(
        name: &str,
        value: &str,
        comment: Option<&str>,
        origin: KeywordOrigin,
        value_kind: ValueKind,
    ) -> Keyword {
        let mut buf = String::with_capacity(name.len() + value.len() + comment.map_or(0, str::len));
        buf.push_str(name);
        buf.push_str(value);
        let name_end = name.len();
        let value_end = comment.map(|c| {
            let at = buf.len();
            buf.push_str(c);
            at
        });
        Keyword {
            buf: std::sync::Arc::from(buf),
            name_end,
            value_end,
            origin,
            value_kind,
        }
    }
}

impl KeywordSet {
    /// The two pieces a header reports, own cards first. Here beside [`Keyword::new`] because
    /// the two have the same callers: whatever assembles a keyword list.
    pub(crate) fn new(
        own: std::sync::Arc<[Keyword]>,
        inherited: std::sync::Arc<[Keyword]>,
    ) -> KeywordSet {
        KeywordSet { own, inherited }
    }
}

/// Collapse runs of whitespace to single spaces and trim.
///
/// One `HIERARCH` name is spelled across both containers — a card body on the FITS side, a
/// `name` or `value` attribute on the XISF side — and the collapsing rule that turns either
/// spelling into a lookup key is the same rule. It lives here, below both, because the two
/// halves of it that *are* format-specific stay in their own modules: the FITS side reaches
/// this over `&[u8]` cards decoded lossily, the XISF side over `&str` attributes. There is no
/// format-specific content left in the collapse itself, and two copies of it is two places for
/// a name to start reading differently through the two containers.
///
/// Folded into the `String` rather than collected into a `Vec` and joined: the intermediate
/// vector is a second allocation for a name whose length is already known to be short.
pub(crate) fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace()
        .fold(String::new(), |mut out, word| {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
            out
        })
}

/// Lex an integer-valued keyword. `None` if the text is not a conforming integer value.
///
/// §4.2.3, and nothing beyond it: no radix prefix, no digit separator, no surrounding
/// blanks — a valued card's text arrives already trimmed. A value too large for `i64`
/// is `None` rather than a wrapped number; [`lex_number`] is what reads it.
pub(crate) fn lex_integer(value: &str) -> Option<i64> {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// Lex a real-valued keyword, accepting FITS's `D` exponent character as well as `E`.
/// `None` if the text is not a conforming numeric value.
///
/// §4.2.4's grammar is checked here rather than delegated: Rust's float parser accepts
/// `inf`, `NaN` and `1_0`, none of which are FITS values. An integer-spelled value is a
/// valid real value, which is what reads the unsigned-64 convention's `BZERO` of 2^63 —
/// it exceeds `i64::MAX` and has no integer lexing.
pub(crate) fn lex_number(value: &str) -> Option<f64> {
    let bytes = value.as_bytes();
    let mut i = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        i = 1;
    }
    let mantissa_start = i;
    while matches!(bytes.get(i), Some(b) if b.is_ascii_digit()) {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while matches!(bytes.get(i), Some(b) if b.is_ascii_digit()) {
            i += 1;
        }
    }
    // At least one digit, wherever the decimal point sits.
    if !value
        .get(mantissa_start..i)?
        .bytes()
        .any(|b| b.is_ascii_digit())
    {
        return None;
    }
    if matches!(bytes.get(i), Some(b'E' | b'e' | b'D' | b'd')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exponent_start = i;
        while matches!(bytes.get(i), Some(b) if b.is_ascii_digit()) {
            i += 1;
        }
        if i == exponent_start {
            return None;
        }
    }
    if i != bytes.len() {
        return None;
    }
    // The rewrite only where there is something to rewrite: `D` is the rare spelling, and an
    // ordinary `1.234E+02` — or a plain integer — would otherwise allocate a copy of itself to
    // hand to a parser that would have taken the original.
    let parsed: f64 = match value.contains(['D', 'd']) {
        true => value.replace(['D', 'd'], "E").parse().ok()?,
        false => value.parse().ok()?,
    };
    // A grammatical value whose magnitude no `f64` holds is not a value this can report.
    parsed.is_finite().then_some(parsed)
}

/// Lex a logical-valued keyword (`T` / `F`). `None` otherwise.
pub(crate) fn lex_logical(value: &str) -> Option<bool> {
    match value.trim() {
        "T" => Some(true),
        "F" => Some(false),
        _ => None,
    }
}

/// The multi-word name a `HIERARCH` record carries, in either of the two spellings an XISF
/// writer can reach for.
///
/// `HIERARCH` appears nowhere in FITS 4.0; it is an ESO convention that carries the name in the
/// card body, so a writer serializing one into §11.6.1's three attributes may put the whole
/// name in `name` or the whole card body in `value`. Both resolve to the full multi-word name,
/// never the bare `HIERARCH`.
///
/// The name is a [`Cow`] because the ordinary record — every record that is not a `HIERARCH`
/// one — carries its name already collapsed, so the two `HIERARCH` spellings are the only ones
/// that build anything. § Fuzzing's bound counts every allocation and not the peak, so a copy
/// that dies inside the fold's `Keyword::new` call costs exactly what a kept one does.
pub(crate) fn hierarch<'a>(name: &'a str, value: &'a str) -> (Cow<'a, str>, &'a str) {
    if let Some(rest) = name.strip_prefix("HIERARCH")
        && rest.starts_with(|c: char| c.is_ascii_whitespace())
    {
        let collapsed = collapse_whitespace(rest);
        if !collapsed.is_empty() {
            return (Cow::Owned(collapsed), value);
        }
    }
    if name == "HIERARCH"
        && let Some((multi_word, rest)) = value.split_once('=')
        // A quote before the value indicator makes this a value rather than a name:
        // `HIERARCH = 'x=y'` names nothing and is an ordinary keyword called `HIERARCH`.
        && !multi_word.contains('\'')
    {
        let collapsed = collapse_whitespace(multi_word);
        if !collapsed.is_empty() {
            return (Cow::Owned(collapsed), rest);
        }
    }
    (Cow::Borrowed(name), value)
}

/// A FITS character-string value's content (§4.2.1) **as the source spells it**: the text
/// between the opening quote and the closing one, doubled quotes still doubled and trailing
/// blanks still there. `None` if the text does not open with a quote or never closes one.
///
/// Split out of [`unquote`] because the fold has to decide whether a `CONTINUE` record
/// continues the chain before it decides whether the chain is worth assembling at all, and
/// that decision reads the tail rather than the text. Scanning is free; the copy is the cost,
/// and this is the half that does not copy.
pub(crate) fn quoted_content(text: &str) -> Option<&str> {
    let body = text.trim_ascii_start().strip_prefix('\'')?;
    let mut from = 0;
    loop {
        let quote = from + body[from..].find('\'')?;
        // A doubled quote is one literal quote rather than the end of the value.
        match body[quote + 1..].starts_with('\'') {
            true => from = quote + 2,
            false => return Some(&body[..quote]),
        }
    }
}

/// What [`unquote`] would return, measured rather than built: its length in bytes and its
/// trailing run of `&`.
///
/// Both read off the source text directly. Collapsing `''` to `'` shortens the content by one
/// byte a pair and introduces neither a blank nor an `&`, so it moves the length by the pair
/// count and cannot move either trim boundary.
pub(crate) fn unquoted_shape(content: &str) -> (usize, usize) {
    // Trailing blanks are not significant; leading blanks are.
    let trimmed = content.trim_ascii_end();
    let len = trimmed.len() - trimmed.matches("''").count();
    (len, trimmed.len() - trimmed.trim_end_matches('&').len())
}

/// Unquote a FITS character-string value (§4.2.1). `None` if the text does not open with a
/// quote or never closes one.
///
/// A doubled quote is the only thing that makes the content differ from the span the source
/// already holds, and the overwhelming majority of values carry none — so the return is a
/// [`Cow`] that borrows the arena on that path and builds only when a pair is actually found.
pub(crate) fn unquote(text: &str) -> Option<Cow<'_, str>> {
    let trimmed = quoted_content(text)?.trim_ascii_end();
    let Some(first) = trimmed.find("''") else {
        return Some(Cow::Borrowed(trimmed));
    };
    let mut rest = trimmed;
    let mut pair = first;
    let mut content = String::with_capacity(trimmed.len());
    loop {
        content.push_str(&rest[..pair + 1]);
        rest = &rest[pair + 2..];
        match rest.find("''") {
            Some(next) => pair = next,
            None => break,
        }
    }
    content.push_str(rest);
    Some(Cow::Owned(content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commentary_names_are_comment_history_and_blank() {
        for name in ["COMMENT", "HISTORY", ""] {
            assert!(is_commentary_name(name), "{name:?}");
        }
        // Exact, like every other keyword lookup: no case fold, no padding, no prefix.
        for name in [
            "comment", "History", "COMMENTS", " ", "CONTINUE", "HIERARCH", "END",
        ] {
            assert!(!is_commentary_name(name), "{name:?}");
        }
    }

    #[test]
    fn lex_integer_accepts_the_conforming_forms_only() {
        assert_eq!(lex_integer("0"), Some(0));
        assert_eq!(lex_integer("42"), Some(42));
        assert_eq!(lex_integer("+42"), Some(42));
        assert_eq!(lex_integer("-32768"), Some(-32768));
        assert_eq!(lex_integer("9223372036854775807"), Some(i64::MAX));
        for reject in [
            "",
            "+",
            "-",
            " 42",
            "42 ",
            "4 2",
            "42.0",
            "1e3",
            "0x10",
            "T",
            "9223372036854775808",
            "-9223372036854775809",
        ] {
            assert_eq!(lex_integer(reject), None, "{reject:?} should not lex");
        }
    }

    #[test]
    fn lex_number_accepts_both_exponent_characters_and_integer_spellings() {
        assert_eq!(lex_number("300"), Some(300.0));
        assert_eq!(lex_number("-0.5"), Some(-0.5));
        assert_eq!(lex_number("+.5"), Some(0.5));
        assert_eq!(lex_number("2."), Some(2.0));
        assert_eq!(lex_number("3.0E+02"), Some(300.0));
        assert_eq!(lex_number("3.0e2"), Some(300.0));
        assert_eq!(lex_number("1.234D+02"), Some(123.4));
        assert_eq!(lex_number("1.234d+02"), Some(123.4));
        for reject in [
            "", "+", ".", "E5", "1e", "1e+", "1.0.0", "1 0", " 1", "inf", "NaN", "1_0", "T",
            "1e999",
        ] {
            assert_eq!(lex_number(reject), None, "{reject:?} should not lex");
        }
    }

    #[test]
    fn lex_number_reads_the_unsigned_64_convention_bzero() {
        // 2^63 exceeds `i64::MAX`, so only the float lexer reaches it.
        let bzero = lex_number("9223372036854775808").expect("2^63 lexes as a real value");
        assert_eq!(bzero, 9_223_372_036_854_775_808.0f64);
        assert_eq!(lex_integer("9223372036854775808"), None);
    }

    #[test]
    fn lex_logical_accepts_t_and_f_only() {
        assert_eq!(lex_logical("T"), Some(true));
        assert_eq!(lex_logical("F"), Some(false));
        assert_eq!(lex_logical("  T "), Some(true));
        for reject in ["", "t", "f", "true", "TF", "1", "0"] {
            assert_eq!(lex_logical(reject), None, "{reject:?} should not lex");
        }
    }
}
