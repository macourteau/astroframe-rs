//! Keyword text, as both containers and both directions read it.
//!
//! A keyword is a name, a value text, a comment and a value kind, and it is the same keyword
//! whether a FITS card or an XISF `FITSKeyword` element carried it. What decides that is here:
//! which names are commentary, how the three texts are packed, how a `HIERARCH` name folds,
//! what a quoted value holds, and what a value text lexes to (FITS 4.0 §4.2). A decoder calls
//! these to report a keyword; anything that has to know what a decoder will report calls the
//! same functions, which is the only way the two answers stay one answer.
//!
//! Nothing here lays out a record. A function that renders a value and the function that reads
//! one back never share a file with each other's callers. The writer's half is the inverse of
//! the reader's, and is kept beside it so the two cannot drift: the quoting rule beside
//! [`quoted_content`], the §4.2 value predicate beside the lexers it is built from, and the
//! table of the keywords FITS 4.0 defines, with the type of each.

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

/// `bytes[from..to]`, clamped — this module never indexes hostile input.
pub(crate) fn field(bytes: &[u8], from: usize, to: usize) -> &[u8] {
    let to = to.min(bytes.len());
    let from = from.min(to);
    &bytes[from..to]
}

/// Split a card body at the comment separator: the first `/` outside a quoted string.
///
/// Here rather than beside the card fold because the writer asks the same question of a
/// record it lays out: whether the reader's split of it returns the value and the comment it
/// was given.
pub(crate) fn split_value_comment(body: &[u8]) -> (&[u8], Option<&[u8]>) {
    let mut quoted = false;
    let mut i = 0;
    while let Some(&b) = body.get(i) {
        if quoted {
            if b == b'\'' {
                if body.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                quoted = false;
            }
        } else if b == b'\'' {
            quoted = true;
        } else if b == b'/' {
            return (field(body, 0, i), Some(field(body, i + 1, body.len())));
        }
        i += 1;
    }
    (body, None)
}

/// The comment a card carries, if it carries one at all.
pub(crate) fn comment_text(comment_part: Option<&[u8]>) -> Option<String> {
    comment_part.map(|text| String::from_utf8_lossy(text).trim().to_owned())
}

/// Decode text that the character-set rule tolerates: lossily, right-trimmed only.
pub(crate) fn trim_end_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.trim_ascii_end()).into_owned()
}

// ------------------------------------------------------------------ what only the writer uses

/// Whether `name` is a FITS 4.0 §4.1.2.1 keyword name: one to eight of `A`–`Z`, `0`–`9`, `-`
/// and `_`. The blank name of commentary is not one; [`is_commentary_name`] has it.
#[cfg(feature = "write")]
pub(crate) fn is_name(name: &str) -> bool {
    (1..=8).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Whether a `HIERARCH` record gives the reader `name` back: [`hierarch`]'s fold collapses
/// every run of whitespace and stops the name at the first `=`, so the name is exactly the
/// words it would rebuild. Every character in 0x21 to 0x7E or a single space between two of
/// them, no `=`.
#[cfg(feature = "write")]
pub(crate) fn holds_hierarch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(' ')
        && !name.ends_with(' ')
        && !name.contains("  ")
        && name
            .bytes()
            .all(|b| b == b' ' || (0x21..=0x7e).contains(&b) && b != b'=')
}

/// The quoting rule of §4.2.1.1: every quote in a character string doubled.
#[cfg(feature = "write")]
pub(crate) fn escape(text: &str) -> Cow<'_, str> {
    match text.contains('\'') {
        true => Cow::Owned(text.replace('\'', "''")),
        false => Cow::Borrowed(text),
    }
}

/// Whether trimmed value text is a §4.2 value of a kind other than a character string: a
/// logical, an integer, a real with an upper-case `E` or `D` exponent, a complex pair, or
/// empty (the undefined value). The reader lexes each kind with the functions above, which
/// accept a lower-case exponent; §4.2.4 does not.
#[cfg(feature = "write")]
pub(crate) fn is_value(text: &str) -> bool {
    text.is_empty()
        || lex_logical(text).is_some() && text.len() == 1
        || lex_integer(text).is_some()
        || is_real(text)
        || is_complex_pair(text)
}

/// A §4.2.4 real, an integer spelling included: what [`lex_number`] reads, with the exponent
/// in upper case.
#[cfg(feature = "write")]
fn is_real(text: &str) -> bool {
    lex_number(text).is_some() && !text.contains(['e', 'd'])
}

/// A §4.2.5 or §4.2.6 complex value, `(real, imaginary)`, with blanks allowed around each
/// part. The reader has no lexer for a pair, so this is built from the two it has.
#[cfg(feature = "write")]
pub(crate) fn is_complex_pair(text: &str) -> bool {
    let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) else {
        return false;
    };
    let mut parts = inner.split(',');
    let (Some(real), Some(imaginary), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let part = |p: &str| {
        let p = p.trim_matches(' ');
        lex_integer(p).is_some() || is_real(p)
    };
    part(real) && part(imaginary)
}

/// The type a FITS 4.0 definition gives a reserved keyword's value.
#[cfg(feature = "write")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Declared {
    String,
    Logical,
    Integer,
    Real,
}

/// Why a reserved name has no meaning in an image HDU.
#[cfg(feature = "write")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    /// `PTYPEn`, `PSCALn`, `PZEROn` (§6).
    RandomGroups,
    /// The keywords that define the structure of a table (§7.2, §7.3).
    Table,
    /// The tile-compression set of §10.
    TileCompression,
    /// "Must not be used in images" (§9.4.1, §9.4.2).
    TimeInImages,
}

/// The standard keywords FITS 4.0 defines in §4.4, §6, §8 (Table 22) and §9, with the type each
/// definition gives its value, and checked against Appendix C. The commentary names, `END`
/// and `CONTINUE` carry no type and are not here; the names of [`NEVER_WRITTEN`] are §7's
/// and §10's.
///
/// A lower-case letter is a placeholder: `n`, `i`, `j` and `k` a positive counter, `m` a
/// parameter index from 0 (§8.2), and a final `a` an optional version letter `A` to `Z`.
/// Every other character stands for itself. The table and pixel-list forms of Table 22 are in
/// it, since §8.2 reserves them without forbidding them in an image HDU.
#[cfg(feature = "write")]
const STANDARD: &[(&str, Declared)] = {
    use Declared::{Integer as I, Logical as L, Real as R, String as S};
    &[
        // §4.4.1, §4.4.2: the mandatory and the general reserved keywords.
        ("SIMPLE", L),
        ("BITPIX", I),
        ("NAXIS", I),
        ("NAXISn", I),
        ("XTENSION", S),
        ("PCOUNT", I),
        ("GCOUNT", I),
        ("EXTEND", L),
        ("BSCALE", R),
        ("BZERO", R),
        ("BUNIT", S),
        ("BLANK", I),
        ("DATAMAX", R),
        ("DATAMIN", R),
        ("DATE", S),
        ("ORIGIN", S),
        ("BLOCKED", L),
        ("AUTHOR", S),
        ("REFERENC", S),
        ("DATE-OBS", S),
        ("TELESCOP", S),
        ("INSTRUME", S),
        ("OBSERVER", S),
        ("OBJECT", S),
        ("EPOCH", R),
        ("EXTNAME", S),
        ("EXTVER", I),
        ("EXTLEVEL", I),
        ("INHERIT", L),
        ("CHECKSUM", S),
        ("DATASUM", S),
        // §6: random groups. `GROUPS` alone has a reading in an image HDU's primary.
        ("GROUPS", L),
        ("PTYPEn", S),
        ("PSCALn", R),
        ("PZEROn", R),
        // §8, Table 22: the image forms.
        ("WCSAXESa", I),
        ("CTYPEia", S),
        ("CUNITia", S),
        ("CRVALia", R),
        ("CDELTia", R),
        ("CRPIXja", R),
        ("CROTAi", R),
        ("PCi_ja", R),
        ("CDi_ja", R),
        ("PVi_ma", R),
        ("PSi_ma", S),
        ("WCSNAMEa", S),
        ("CNAMEia", S),
        ("CRDERia", R),
        ("CSYERia", R),
        ("LONPOLEa", R),
        ("LATPOLEa", R),
        ("EQUINOXa", R),
        ("RADECSYS", S),
        ("RADESYSa", S),
        ("RESTFREQ", R),
        ("RESTFRQa", R),
        ("RESTWAVa", R),
        ("SPECSYSa", S),
        ("SSYSOBSa", S),
        ("SSYSSRCa", S),
        ("OBSGEO-X", R),
        ("OBSGEO-Y", R),
        ("OBSGEO-Z", R),
        ("VELOSYSa", R),
        ("ZSOURCEa", R),
        ("VELANGLa", R),
        ("CZPHSia", R),
        ("CPERIia", R),
        // Table 22: the binary-table vector and pixel-list forms.
        ("WCAXna", I),
        ("iCTYPn", S),
        ("iCTYna", S),
        ("TCTYPn", S),
        ("TCTYna", S),
        ("iCUNIn", S),
        ("iCUNna", S),
        ("TCUNIn", S),
        ("TCUNna", S),
        ("iCRVLn", R),
        ("iCRVna", R),
        ("TCRVLn", R),
        ("TCRVna", R),
        ("iCDLTn", R),
        ("iCDEna", R),
        ("TCDLTn", R),
        ("TCDEna", R),
        ("jCRPXn", R),
        ("jCRPna", R),
        ("TCRPXn", R),
        ("TCRPna", R),
        ("iCROTn", R),
        ("TCROTn", R),
        ("ijPCna", R),
        ("TPCn_ka", R),
        ("TPn_ka", R),
        ("ijCDna", R),
        ("TCDn_ka", R),
        ("TCn_ka", R),
        ("iPVn_ma", R),
        ("iVn_ma", R),
        ("TPVn_ma", R),
        ("TVn_ma", R),
        ("iVn_Xa", R),
        ("iPSn_ma", S),
        ("iSn_ma", S),
        ("TPSn_ma", S),
        ("TSn_ma", S),
        ("WCSNna", S),
        ("WCSna", S),
        ("TWCSna", S),
        ("iCNAna", S),
        ("TCNAna", S),
        ("iCRDna", R),
        ("TCRDna", R),
        ("iCSYna", R),
        ("TCSYna", R),
        ("WCSTna", S),
        ("WCSXna", S),
        ("LONPna", R),
        ("LATPna", R),
        ("EQUIna", R),
        ("RADEna", S),
        ("RFRQna", R),
        ("RWAVna", R),
        ("SPECna", S),
        ("SOBSna", S),
        ("SSRCna", S),
        ("OBSGXn", R),
        ("OBSGYn", R),
        ("OBSGZn", R),
        ("VSYSna", R),
        ("ZSOUna", R),
        ("VANGna", R),
        ("iCZPHn", R),
        ("iCZPna", R),
        ("TCZPHn", R),
        ("TCZPna", R),
        ("iCPERn", R),
        ("iCPRna", R),
        ("TCPERn", R),
        ("TCPRna", R),
        // §9 and Table 22: the date-time keywords. Of the `DATE` names, the ones the standard
        // names, and not the prefix.
        ("DATE-AVG", S),
        ("DATE-BEG", S),
        ("DATE-END", S),
        ("DATEREF", S),
        ("DOBSn", S),
        ("DAVGn", S),
        ("MJD-OBS", R),
        ("MJD-AVG", R),
        ("MJD-BEG", R),
        ("MJD-END", R),
        ("MJDOBn", R),
        ("MJDAn", R),
        ("MJDREF", R),
        ("MJDREFI", I),
        ("MJDREFF", R),
        ("JDREF", R),
        ("JDREFI", I),
        ("JDREFF", R),
        ("BEPOCH", R),
        ("JEPOCH", R),
        ("TSTART", R),
        ("TSTOP", R),
        ("XPOSURE", R),
        ("TELAPSE", R),
        ("TIMESYS", S),
        ("TREFPOS", S),
        ("TREFDIR", S),
        ("TRPOSn", S),
        ("TRDIRn", S),
        ("PLEPHEM", S),
        ("TIMEUNIT", S),
        ("TIMSYER", R),
        ("TIMRDER", R),
        ("iCSYEn", R),
        ("TCSYn", R),
        ("iCRDEn", R),
        ("TCRDn", R),
        ("OBSGEO-B", R),
        ("OBSGEO-L", R),
        ("OBSGEO-H", R),
        ("OBSORBIT", S),
    ]
};

/// The reserved names the standard allows outside an image HDU and not in one, by family.
/// `GROUPS`, `BLOCKED` and `BLANK` depend on their value or their HDU, and the plan judges them.
#[cfg(feature = "write")]
const NEVER_WRITTEN: &[(&str, Family)] = {
    use Family::{RandomGroups, Table, TileCompression, TimeInImages};
    &[
        ("PTYPEn", RandomGroups),
        ("PSCALn", RandomGroups),
        ("PZEROn", RandomGroups),
        ("TFIELDS", Table),
        ("TFORMn", Table),
        ("TBCOLn", Table),
        ("TTYPEn", Table),
        ("TUNITn", Table),
        ("TSCALn", Table),
        ("TZEROn", Table),
        ("TNULLn", Table),
        ("TDISPn", Table),
        ("TDIMn", Table),
        ("THEAP", Table),
        ("TDMAXn", Table),
        ("TDMINn", Table),
        ("TLMAXn", Table),
        ("TLMINn", Table),
        // Appendix C's list, and `ZBLANK`, which §10.1.3 defines as a header keyword and the
        // appendix omits.
        ("ZIMAGE", TileCompression),
        ("ZTABLE", TileCompression),
        ("ZBITPIX", TileCompression),
        ("ZNAXIS", TileCompression),
        ("ZNAXISn", TileCompression),
        ("ZCMPTYPE", TileCompression),
        ("ZTILEn", TileCompression),
        ("ZNAMEi", TileCompression),
        ("ZVALi", TileCompression),
        ("ZMASKCMP", TileCompression),
        ("ZQUANTIZ", TileCompression),
        ("ZDITHER0", TileCompression),
        ("ZBLANK", TileCompression),
        ("ZSIMPLE", TileCompression),
        ("ZEXTEND", TileCompression),
        ("ZBLOCKED", TileCompression),
        ("ZTENSION", TileCompression),
        ("ZPCOUNT", TileCompression),
        ("ZGCOUNT", TileCompression),
        ("ZHECKSUM", TileCompression),
        ("ZDATASUM", TileCompression),
        ("ZFORMn", TileCompression),
        ("ZCTYPn", TileCompression),
        ("ZTILELEN", TileCompression),
        ("ZTHEAP", TileCompression),
        ("FZTILELN", TileCompression),
        ("FZALGOR", TileCompression),
        ("FZALGn", TileCompression),
        ("TIMEOFFS", TimeInImages),
        ("TIMEDEL", TimeInImages),
        ("TIMEPIXR", TimeInImages),
    ]
};

/// Whether `name` matches a pattern of [`STANDARD`] or [`NEVER_WRITTEN`]. `loose` admits any
/// digit run as a counter, which is how a zero or zero-led counter is told from a name of no
/// reserved family.
#[cfg(feature = "write")]
fn matches(pattern: &[u8], name: &[u8], loose: bool) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'a', [])) => name.is_empty() || matches!(name, [b'A'..=b'Z']),
        Some((&p @ (b'n' | b'i' | b'j' | b'k' | b'm'), rest)) => {
            let digits = name.iter().take_while(|b| b.is_ascii_digit()).count();
            (1..=digits).any(|len| {
                let counter = &name[..len];
                let single = counter[0] != b'0' || (p == b'm' && len == 1);
                (loose || single) && matches(rest, &name[len..], loose)
            })
        }
        Some((&c, rest)) => name.first() == Some(&c) && matches(rest, &name[1..], loose),
    }
}

/// The type the standard gives the value of the keyword named `name`, if it defines one.
#[cfg(feature = "write")]
pub(crate) fn declared_type(name: &str) -> Option<Declared> {
    STANDARD
        .iter()
        .find(|(pattern, _)| matches(pattern.as_bytes(), name.as_bytes(), false))
        .map(|&(_, declared)| declared)
}

/// The family of a reserved name an image HDU may not carry (§ Keywords never written).
#[cfg(feature = "write")]
pub(crate) fn never_written(name: &str) -> Option<Family> {
    NEVER_WRITTEN
        .iter()
        .find(|(pattern, _)| matches(pattern.as_bytes(), name.as_bytes(), false))
        .map(|&(_, family)| family)
}

/// Whether `name` is a reserved indexed root with a zero or zero-led counter: `NAXIS01`,
/// `NAXIS0`, `PTYPE01`, `PV1_00`. §4.1.2.1's rule is for a single positive counter, and §8.2's
/// parameter index `m` runs from 0, so `PV1_0` is a standard keyword. A name of no reserved
/// family, such as `TEMP01`, is not one.
#[cfg(feature = "write")]
pub(crate) fn zero_led(name: &str) -> bool {
    let roots = STANDARD
        .iter()
        .map(|&(pattern, _)| pattern)
        .chain(NEVER_WRITTEN.iter().map(|&(pattern, _)| pattern));
    let mut loose = roots.filter(|pattern| {
        pattern.bytes().any(|b| b"nijkm".contains(&b))
            && matches(pattern.as_bytes(), name.as_bytes(), true)
    });
    loose.next().is_some() && declared_type(name).is_none() && never_written(name).is_none()
}

/// Whether the standard defines the keyword named `name` (§4.4, §7, §8 Table 22, §9): the
/// commentary names, `CONTINUE`, `END`, the typed keywords of [`STANDARD`] and the reserved
/// names of [`NEVER_WRITTEN`]. `CONTINUE` "must not be used with any of the mandatory or
/// reserved keywords" (§4.2.1.2), so this is what decides whether a string may be continued
/// under `Strict`.
#[cfg(feature = "write")]
pub(crate) fn is_standard(name: &str) -> bool {
    is_commentary_name(name)
        || matches!(name, "CONTINUE" | "END")
        || declared_type(name).is_some()
        || never_written(name).is_some()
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

    /// The writer's half: what only the writer uses, graded against the standard's own lists.
    #[cfg(feature = "write")]
    mod writer {
        use super::*;

        #[test]
        fn the_quoting_rule_doubles_every_quote() {
            assert_eq!(escape("O'Brien"), "O''Brien");
            assert_eq!(escape("''"), "''''");
            assert!(matches!(escape("plain"), Cow::Borrowed("plain")));
        }

        #[test]
        fn a_name_is_one_to_eight_of_the_name_alphabet() {
            for name in ["A", "NAXIS1", "DATE-OBS", "A_B-9", "ABCDEFGH"] {
                assert!(is_name(name), "{name}");
            }
            for name in ["", "ABCDEFGHI", "lower", "A B", "A.B", "É"] {
                assert!(!is_name(name), "{name}");
            }
        }

        #[test]
        fn a_hierarch_name_is_what_the_fold_rebuilds() {
            for name in ["ESO DET CHIP", "lower", "x.y", "NINECHARS"] {
                assert!(holds_hierarch(name), "{name}");
            }
            for name in ["", " A", "A ", "A  B", "A=B", "A\tB", "É"] {
                assert!(!holds_hierarch(name), "{name}");
            }
        }

        #[test]
        fn a_value_of_section_4_2_and_only_one() {
            for text in [
                "",
                "T",
                "F",
                "42",
                "-7",
                "+3",
                "1.5",
                "1.5E3",
                "1.5D-3",
                "(1, 2)",
                "( 1.0E2 ,-3 )",
            ] {
                assert!(is_value(text), "{text}");
            }
            for text in [
                "1.0e-5",
                "1.5d3",
                "t",
                "TT",
                "2024-01-01",
                "M31",
                "(1,2,3)",
                "(1)",
                "1'2",
                "1/2",
            ] {
                assert!(!is_value(text), "{text}");
            }
        }

        #[test]
        fn the_complex_pair_takes_blanks_around_each_part() {
            assert!(is_complex_pair("(1,2)"));
            assert!(is_complex_pair("(  -1.5E3 ,  2 )"));
            assert!(!is_complex_pair("(1,)"));
            assert!(!is_complex_pair("1,2"));
            assert!(!is_complex_pair("(a,b)"));
        }

        #[test]
        fn the_table_gives_each_reserved_keyword_its_type() {
            use Declared::{Integer, Logical, Real, String};
            for (name, declared) in [
                ("OBJECT", String),
                ("DATE-OBS", String),
                ("EXTNAME", String),
                ("EXTEND", Logical),
                ("BLANK", Integer),
                ("EXTVER", Integer),
                ("DATAMAX", Real),
                ("CRVAL1", Real),
                ("CRVAL2A", Real),
                ("CTYPE3", String),
                ("PC1_2", Real),
                ("PV1_0", Real),
                ("PS2_1B", String),
                ("WCSAXES", Integer),
                ("1CTYP2", String),
                ("TCRVL5", Real),
                ("MJDREFI", Integer),
                ("TSTART", Real),
                ("DATEREF", String),
                ("OBSGEO-B", Real),
            ] {
                assert_eq!(declared_type(name), Some(declared), "{name}");
            }
            for name in [
                "DATEFLAG", "EXPTIME", "ROWORDER", "LONGSTRN", "TEMP01", "COMMENT",
            ] {
                assert_eq!(declared_type(name), None, "{name}");
            }
        }

        #[test]
        fn the_never_written_families() {
            for (name, family) in [
                ("PTYPE1", Family::RandomGroups),
                ("TFIELDS", Family::Table),
                ("TFORM12", Family::Table),
                ("ZIMAGE", Family::TileCompression),
                ("ZBLANK", Family::TileCompression),
                ("ZNAME3", Family::TileCompression),
                ("FZALG2", Family::TileCompression),
                ("TIMEDEL", Family::TimeInImages),
            ] {
                assert_eq!(never_written(name), Some(family), "{name}");
            }
            for name in ["GROUPS", "BLOCKED", "BLANK", "OBJECT", "TFORM0"] {
                assert_eq!(never_written(name), None, "{name}");
            }
        }

        #[test]
        fn a_zero_led_counter_on_a_reserved_root() {
            for name in [
                "NAXIS01", "NAXIS0", "PTYPE01", "PV1_01", "PV1_00", "PV01_1", "TFORM0",
            ] {
                assert!(zero_led(name), "{name}");
            }
            for name in ["PV1_0", "TEMP01", "NAXIS1", "CRVAL10", "OBJECT", "DATE-OBS"] {
                assert!(!zero_led(name), "{name}");
            }
        }

        #[test]
        fn the_standard_set_is_the_table_and_the_commentary_names() {
            for name in [
                "OBJECT", "COMMENT", "", "CONTINUE", "END", "TFIELDS", "DATE",
            ] {
                assert!(is_standard(name), "{name}");
            }
            for name in ["DATEFLAG", "EXPTIME", "ROWORDER", "LONGSTRN", "TEMP01"] {
                assert!(!is_standard(name), "{name}");
            }
        }
    }
}
