//! The FITS keyword layout: the records a keyword becomes (FITS 4.0 §4.1, §4.2).
//!
//! One function, [`lay_out`], serves the plan and the renderer. It takes a keyword as the plan
//! resolved it (the name's form, the value, the comment, and what the plan allows: a chain, a
//! split, padding) and returns the 80-byte records, or the reason none holds the value. It
//! judges nothing: which form a name takes, whether a chain is allowed and what a dropped
//! comment means are the plan's. It never panics and writes nothing.
//!
//! The shapes are tried in the fixed order of § Card rendering, each giving up a
//! recommendation of the standard and never a requirement: the space before the comment's
//! slash (§4.1.2.3), then fixed format outside the mandatory keywords (§4.2). A comment no
//! shape holds is left off the records, and the layout says so.

use crate::keyword_text::escape;

/// One header record.
pub(crate) const RECORD: usize = 80;

/// One header record, as it will be written.
pub(crate) type Record = [u8; RECORD];

/// The longest substring of a `CONTINUE` chain, after quote doubling (§4.2.1.2): 70 bytes of
/// value field, less the two quotes and the `&`.
const PIECE: usize = 67;

/// The commentary text one record holds, bytes 9 to 80.
pub(crate) const COMMENTARY: usize = 72;

/// How a keyword's name is written.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Name<'a> {
    /// In bytes 1 to 8, blank-filled. A name longer than eight bytes has no such form.
    Field(&'a str),
    /// The `HIERARCH` record: `HIERARCH <name> = <value> / <comment>`. Values only.
    Hierarch(&'a str),
}

/// A keyword's value, by the kind that chooses its layout.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Value<'a> {
    /// A character string: the content, unquoted. The layout doubles each quote.
    String(&'a str),
    /// A value that is not a string, as given: never reformatted.
    Bare(&'a str),
    /// No value field: the text in bytes 9 to 80.
    Commentary(&'a str),
}

/// A keyword to lay out, as the plan resolved it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Card<'a> {
    pub(crate) name: Name<'a>,
    pub(crate) value: Value<'a>,
    /// `None` writes no slash; `Some("")` writes the separator alone.
    pub(crate) comment: Option<&'a str>,
    /// A mandatory keyword: fixed format only, and a string always padded to eight.
    pub(crate) mandatory: bool,
    /// `FitsStringPadding::Eight`: a short single-record string padded inside its quotes.
    pub(crate) pad: bool,
    /// Whether the keyword may take more than one record: a `CONTINUE` chain for a string, a
    /// split across records of the same name for commentary.
    pub(crate) spans: bool,
}

/// Why no record holds a keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// The name's form has no room: a name field longer than eight bytes, a `HIERARCH`
    /// record whose name leaves no room for the value, or commentary under `HIERARCH`.
    Name,
    /// The value fits no record, and the keyword may not span records.
    Value,
}

/// The records of one keyword, and what a reader of them needs to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    /// The records, in order.
    pub(crate) records: Vec<Record>,
    /// Where the value field of the first record begins: after `= ` in bytes 9 and 10 of a
    /// name field, after the `=` of a `HIERARCH` record.
    pub(crate) value_at: usize,
    /// Whether the comment is in the records.
    pub(crate) comment: bool,
    /// Whether the string is a `CONTINUE` chain.
    pub(crate) chained: bool,
    /// Whether the comment rides a last `CONTINUE  ''` record of its own.
    pub(crate) comment_record: bool,
    /// For a string, the byte of the value at which its last substring starts. For a split
    /// commentary text, whether concatenating the records' texts gives the text back.
    pub(crate) tail: usize,
    /// For commentary: concatenation of the records rereads the text.
    pub(crate) recoverable: bool,
}

/// The records of `card`, or why none holds it.
pub(crate) fn lay_out(card: &Card<'_>) -> Result<Layout, Unfit> {
    match card.value {
        Value::Commentary(text) => match card.name {
            Name::Field(name) if name.len() <= 8 => commentary(name, text, card.spans),
            _ => Err(Unfit::Name),
        },
        Value::Bare(text) => bare(card, text),
        Value::String(text) => string(card, text),
    }
}

/// A record of `parts` in order, blank-filled; `None` past 80 bytes.
fn record(parts: &[&[u8]]) -> Option<Record> {
    let mut out = [b' '; RECORD];
    let mut at: usize = 0;
    for part in parts {
        let end = at.checked_add(part.len()).filter(|&end| end <= RECORD)?;
        out[at..end].copy_from_slice(part);
        at = end;
    }
    Some(out)
}

/// The name field: the name in bytes 1 to 8, blank-filled, or `None` past eight bytes.
fn name_field(name: &str) -> Option<[u8; 8]> {
    let mut out = [b' '; 8];
    out.get_mut(..name.len())?.copy_from_slice(name.as_bytes());
    Some(out)
}

/// The opening of a valued record and the offset of its value field, for each value
/// indicator a `HIERARCH` record may use, widest first. A name field has one.
fn heads(name: Name<'_>) -> Result<Vec<(Vec<u8>, usize)>, Unfit> {
    match name {
        Name::Field(name) => {
            let mut head = name_field(name).ok_or(Unfit::Name)?.to_vec();
            head.extend_from_slice(b"= ");
            Ok(vec![(head, 10)])
        }
        Name::Hierarch(name) => Ok([" = ", "="]
            .iter()
            .map(|indicator| {
                let head = format!("HIERARCH {name}{indicator}").into_bytes();
                // The reader's value field starts after the `=`.
                let at = 9 + name.len() + indicator.find('=').unwrap_or(0) + 1;
                (head, at)
            })
            .collect()),
    }
}

/// A layout of one record that carries no string and no split.
fn single(records: Record, value_at: usize, comment: bool) -> Layout {
    Layout {
        records: vec![records],
        value_at,
        comment,
        chained: false,
        comment_record: false,
        tail: 0,
        recoverable: true,
    }
}

/// One shape of the fit rule: the name's head, the value, the separator before the comment, and
/// where the value starts in the record.
type Shape<'a> = (&'a [u8], &'a [u8], &'a [u8], usize);

/// A value that is not a string: fixed format when it is at most 20 bytes, in a name field.
fn bare(card: &Card<'_>, text: &str) -> Result<Layout, Unfit> {
    let value = text.as_bytes();
    let heads = heads(card.name)?;
    let field = matches!(card.name, Name::Field(_));
    // Fixed format: right-justified to byte 30, the undefined value as 20 blanks.
    let fixed = (field && value.len() <= 20).then(|| format!("{text:>20}").into_bytes());
    if card.mandatory && fixed.is_none() {
        return Err(Unfit::Value);
    }
    if let Some(comment) = card.comment {
        let comment = comment.as_bytes();
        let mut shapes: Vec<Shape<'_>> = Vec::new();
        for (head, at) in &heads {
            if let Some(fixed) = &fixed {
                shapes.push((head, fixed, b" / ", *at));
                if card.mandatory {
                    shapes.push((head, fixed, b"/", *at));
                }
            }
            if !card.mandatory {
                shapes.push((head, value, b" / ", *at));
                shapes.push((head, value, b"/", *at));
            }
        }
        // `HIERARCH`'s three shapes are ` = ` with ` / `, ` = ` with `/`, then `=` with `/`.
        let shapes = shapes.into_iter().filter(|(head, _, separator, _)| {
            !(head.ends_with(b"=") && *separator == b" / ") || field
        });
        for (head, value, separator, at) in shapes {
            if let Some(r) = record(&[head, value, trimmed(separator, comment), comment]) {
                return Ok(single(r, at, true));
            }
        }
    }
    for (head, at) in &heads {
        let value: &[u8] = fixed.as_deref().unwrap_or(value);
        if let Some(r) = record(&[head, value]) {
            return Ok(single(r, *at, false));
        }
    }
    match card.name {
        Name::Hierarch(name) if 9 + name.len() + 1 >= RECORD => Err(Unfit::Name),
        _ => Err(Unfit::Value),
    }
}

/// The separator before an empty comment loses its trailing blank: ` /`, which the reader
/// reports as an empty comment.
fn trimmed<'s>(separator: &'s [u8], comment: &[u8]) -> &'s [u8] {
    if comment.is_empty() {
        separator.trim_ascii_end()
    } else {
        separator
    }
}

/// A character string: one record if it fits, padded under `Eight` where a shape holds the
/// padded card with its comment; otherwise, where the plan allows one, a `CONTINUE` chain.
fn string(card: &Card<'_>, text: &str) -> Result<Layout, Unfit> {
    let escaped = escape(text);
    let heads = heads(card.name)?;
    let field = matches!(card.name, Name::Field(_));
    let pad = field && (card.pad || card.mandatory) && (1..8).contains(&escaped.len());
    let padded = format!("'{escaped:<8}'").into_bytes();
    let natural = format!("'{escaped}'").into_bytes();
    let mut values: Vec<&[u8]> = Vec::new();
    if pad {
        values.push(&padded);
    }
    if !(pad && card.mandatory) {
        values.push(&natural);
    }
    let one = |comment: Option<&[u8]>| -> Option<(Record, usize)> {
        for value in &values {
            for (i, (head, at)) in heads.iter().enumerate() {
                let found = match comment {
                    None => record(&[head, value]),
                    Some(comment) => [b" / ".as_slice(), b"/"]
                        .iter()
                        .filter(|separator| !(i > 0 && **separator == b" / "))
                        .find_map(|separator| {
                            record(&[head, value, trimmed(separator, comment), comment])
                        }),
                };
                if let Some(r) = found {
                    return Some((r, *at));
                }
            }
        }
        None
    };
    let one_record = |r: Record, at: usize, comment: bool| Layout {
        records: vec![r],
        value_at: at,
        comment,
        chained: false,
        comment_record: false,
        tail: 0,
        recoverable: true,
    };
    let comment = card.comment.map(str::as_bytes);
    let spans = card.spans && !card.mandatory;
    let mut chained = None;
    if let Some(comment) = comment {
        if let Some((r, at)) = one(Some(comment)) {
            return Ok(one_record(r, at, true));
        }
        // Step 3: a chain, where the plan allows one, carries the comment on its last record.
        chained = spans.then(|| chain(&heads, text, Some(comment))).flatten();
        if let Some(layout) = chained.take_if(|l| l.comment) {
            return Ok(layout);
        }
    }
    if let Some((r, at)) = one(None) {
        return Ok(one_record(r, at, false));
    }
    match chained.or_else(|| spans.then(|| chain(&heads, text, comment)).flatten()) {
        Some(layout) => Ok(layout),
        None if heads
            .iter()
            .all(|(head, _)| head.len() + b"''".len() > RECORD) =>
        {
            Err(Unfit::Name)
        }
        None => Err(Unfit::Value),
    }
}

/// A `CONTINUE` chain: substrings of at most 67 bytes after quote doubling, cut greedily and
/// never inside a doubled quote, `&` after every one but the last. The comment goes on the
/// last record, or on one more record beside an empty string, or nowhere. `None` when the
/// first record has no room for a substring and its `&`.
fn chain(heads: &[(Vec<u8>, usize)], text: &str, comment: Option<&[u8]>) -> Option<Layout> {
    // The first record uses the widest value indicator that leaves room for `'&'`.
    let (head, at) = heads
        .iter()
        .find(|(head, _)| head.len() + b"'&'".len() <= RECORD)?;
    let first_room = (RECORD - head.len() - b"'&'".len()).min(PIECE);
    // Byte offsets into `text` where each substring starts.
    let mut starts = vec![0usize];
    let mut room = first_room;
    let mut width = 0;
    for (i, c) in text.char_indices() {
        let w = if c == '\'' { 2 } else { c.len_utf8() };
        if width + w > room {
            starts.push(i);
            room = PIECE;
            width = 0;
        }
        width += w;
    }
    let piece = |k: usize| -> &str {
        let from = starts[k];
        let to = starts.get(k + 1).copied().unwrap_or(text.len());
        &text[from..to]
    };
    let quoted = |k: usize, amp: bool| -> Vec<u8> {
        let mut out = vec![b'\''];
        out.extend_from_slice(escape(piece(k)).as_bytes());
        if amp {
            out.push(b'&');
        }
        out.push(b'\'');
        out
    };
    let last = starts.len() - 1;
    let continue_head = b"CONTINUE  ".as_slice();
    let mut records = Vec::with_capacity(starts.len() + 1);
    for k in 0..last {
        let h: &[u8] = if k == 0 { head } else { continue_head };
        records.push(record(&[h, &quoted(k, true)])?);
    }
    let last_head: &[u8] = if last == 0 { head } else { continue_head };
    let mut layout = Layout {
        records,
        value_at: *at,
        comment: false,
        chained: false,
        comment_record: false,
        tail: starts[last],
        recoverable: true,
    };
    if let Some(comment) = comment {
        let on_last = [b" / ".as_slice(), b"/"].iter().find_map(|separator| {
            record(&[
                last_head,
                &quoted(last, false),
                trimmed(separator, comment),
                comment,
            ])
        });
        if let Some(r) = on_last {
            layout.records.push(r);
            layout.comment = true;
            layout.chained = layout.records.len() > 1;
            return Some(layout);
        }
        let own = [b" / ".as_slice(), b"/"].iter().find_map(|separator| {
            record(&[continue_head, b"''", trimmed(separator, comment), comment])
        });
        if let Some(r) = own {
            layout
                .records
                .push(record(&[last_head, &quoted(last, true)])?);
            layout.records.push(r);
            layout.comment = true;
            layout.comment_record = true;
            layout.chained = true;
            layout.tail = text.len();
            return Some(layout);
        }
    }
    layout
        .records
        .push(record(&[last_head, &quoted(last, false)])?);
    // A string that needed no second record is not a chain.
    layout.chained = layout.records.len() > 1;
    Some(layout)
}

/// Commentary: the name field and the text in bytes 9 to 80. Text over 72 bytes is split when
/// the plan allows it, each cut moved left past the characters the reader trims from the end
/// of a record and never inside a character; a window made only of such characters is cut at
/// 72, and that record rereads as empty.
fn commentary(name: &str, text: &str, spans: bool) -> Result<Layout, Unfit> {
    let head = name_field(name).ok_or(Unfit::Name)?;
    if text.len() > COMMENTARY && !spans {
        return Err(Unfit::Value);
    }
    let mut records = Vec::new();
    let mut recoverable = true;
    let mut rest = text;
    loop {
        if rest.len() <= COMMENTARY {
            records.push(record(&[&head, rest.as_bytes()]).ok_or(Unfit::Value)?);
            break;
        }
        let mut window = COMMENTARY;
        while !rest.is_char_boundary(window) {
            window -= 1;
        }
        let bytes = rest.as_bytes();
        let cut = (1..=window)
            .rev()
            .find(|&c| rest.is_char_boundary(c) && !is_trimmed(bytes[c - 1]))
            .unwrap_or_else(|| {
                recoverable = false;
                window
            });
        let (piece, after) = rest.split_at(cut);
        records.push(record(&[&head, piece.as_bytes()]).ok_or(Unfit::Value)?);
        rest = after;
    }
    // The last record's trailing blanks are the reader's to trim as well.
    if text.ends_with(|c: char| c.is_ascii() && is_trimmed(c as u8)) {
        recoverable = false;
    }
    Ok(Layout {
        records,
        value_at: 8,
        comment: true,
        chained: false,
        comment_record: false,
        tail: 0,
        recoverable,
    })
}

/// The `END` record: the name, then blanks in bytes 9 to 80 (§4.4.1.1).
const END: Record = {
    let mut end = [b' '; RECORD];
    end[0] = b'E';
    end[1] = b'N';
    end[2] = b'D';
    end
};

/// One header block (§3.1).
const BLOCK: usize = 2880;

/// Header steps 1 to 5 into `out`: each card's records, in order, as [`lay_out`] gives them,
/// the cards of step 4 among them when the caller passes them last, then `END` and ASCII
/// spaces to the 2880-byte boundary (§3.3.1). Returns the records written, `END` included. A
/// card no record holds adds none: the plan kept only cards that lay out, and the caller
/// compares the count with the plan's.
pub(crate) fn header<'a>(cards: impl IntoIterator<Item = Card<'a>>, out: &mut Vec<u8>) -> u64 {
    let start = out.len();
    let mut records = 0u64;
    for card in cards {
        if let Ok(layout) = lay_out(&card) {
            for record in &layout.records {
                out.extend_from_slice(record);
                records += 1;
            }
        }
    }
    out.extend_from_slice(&END);
    let fill = (BLOCK - (out.len() - start) % BLOCK) % BLOCK;
    out.resize(out.len() + fill, b' ');
    records + 1
}

/// The bytes `trim_ascii_end` removes: space, tab, line feed, form feed, carriage return.
pub(crate) fn is_trimmed(b: u8) -> bool {
    b.is_ascii_whitespace()
}

/// A real the writer formats itself (`BSCALE`, `BZERO`): the exact decimal integer for an
/// integral value of magnitude up to 2^64, the sign of a zero kept; otherwise the shorter of
/// `Display` and the upper-case exponent form, `Display` on a tie. Both are shortest
/// round-trip and both are §4.2.4 reals. Rust's `Display` of 2^63 is `9223372036854776000`,
/// which parses back to the same `f64` and is 192 off as an integer.
pub(crate) fn real(value: f64) -> String {
    const TWO_64: f64 = 18_446_744_073_709_551_616.0;
    if value.fract() == 0.0 && value.abs() <= TWO_64 {
        // Exact: an integral `f64` of this magnitude is an integer `i128` holds.
        let integer = value as i128;
        if integer == 0 && value.is_sign_negative() {
            return "-0".to_owned();
        }
        return integer.to_string();
    }
    let display = value.to_string();
    let exponent = format!("{value:E}");
    if exponent.len() < display.len() {
        exponent
    } else {
        display
    }
}

// ------------------------------------------------------------------ CHECKSUM and DATASUM
//
// Written from the prose of FITS 4.0 §4.4.2.7 and Appendix J.1 and J.2 alone, never from the
// appendix's code listings.

/// `DATASUM` while its HDU is incomplete: eight blanks, the value §4.4.2.7 gives for
/// "unknown", and never the null string.
pub(crate) const UNKNOWN_DATASUM: &str = "        ";

/// `CHECKSUM` while its HDU is incomplete: sixteen blanks, so that its quotes stand in bytes 11
/// and 28 as they will in the final card.
pub(crate) const UNKNOWN_CHECKSUM: &str = "                ";

/// `CHECKSUM` while the header is summed: sixteen ASCII zeros (Appendix J.1), which the
/// encoded complement then replaces.
pub(crate) const SUMMED_CHECKSUM: &str = "0000000000000000";

/// Where `CHECKSUM`'s value starts in its record: byte 12, after `CHECKSUM= '`.
const CHECKSUM_VALUE: usize = 11;

/// Header step 4: `DATASUM`, then `CHECKSUM`, neither with a comment, since the timestamp
/// §4.4.2.7 recommends there would make two writes of one document differ. `DATASUM` follows
/// the string padding like any string card (`pad` is `FitsStringPadding::Eight`); `CHECKSUM`'s
/// sixteen characters are never padded, so the card is fixed format with its quotes in bytes
/// 11 and 28, as Appendix J requires.
pub(crate) fn sum_cards<'a>(datasum: &'a str, checksum: &'a str, pad: bool) -> [Card<'a>; 2] {
    let card = |name, value, pad| Card {
        name: Name::Field(name),
        value: Value::String(value),
        comment: None,
        mandatory: false,
        pad,
        spans: false,
    };
    [
        card("DATASUM", datasum, pad),
        card("CHECKSUM", checksum, false),
    ]
}

/// Writes the encoding of `complement` (Appendix J.2) over the sixteen zeros of a `CHECKSUM`
/// record laid out by [`sum_cards`].
pub(crate) fn seal(record: &mut [u8], complement: u32) {
    if let Some(value) = record.get_mut(CHECKSUM_VALUE..CHECKSUM_VALUE + 16) {
        value.copy_from_slice(&encode_checksum(complement));
    }
}

/// Appendix J.2: the sixteen characters of `CHECKSUM` for the complement of an HDU's sum.
///
/// Each of the complement's four bytes, most significant first, is divided into four parts as
/// near equal as they can be, the remainder going to the first, and 48 (`0`) is added to each.
/// The four parts of a byte form two pairs; within a pair the first is incremented and the
/// second decremented, which keeps their sum, until both are digits or letters. The sixteen
/// characters are then interleaved byte by byte, so that each byte's parts fall in that byte's
/// column of the 32-bit words, and rotated right by one, because the value starts at byte 12 of
/// its card, which is the last byte of a word. In place of the zeros, the parts add the
/// complement to the sum, which makes the HDU's sum all ones.
pub(crate) fn encode_checksum(complement: u32) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (byte, value) in complement.to_be_bytes().into_iter().enumerate() {
        let (quarter, remainder) = (value / 4, value % 4);
        let mut parts = [quarter + remainder, quarter, quarter, quarter].map(|p| p + b'0');
        for pair in parts.as_chunks_mut::<2>().0 {
            // Every byte value terminates within the ASCII range: the unit test runs all 256.
            while !(pair[0].is_ascii_alphanumeric() && pair[1].is_ascii_alphanumeric()) {
                pair[0] += 1;
                pair[1] -= 1;
            }
        }
        for (part, character) in parts.into_iter().enumerate() {
            out[4 * part + byte] = character;
        }
    }
    out.rotate_right(1);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(r: &Record) -> &str {
        std::str::from_utf8(r).expect("ASCII")
    }

    fn card<'a>(name: Name<'a>, value: Value<'a>, comment: Option<&'a str>) -> Card<'a> {
        Card {
            name,
            value,
            comment,
            mandatory: false,
            pad: true,
            spans: true,
        }
    }

    fn lines(layout: &Layout) -> Vec<String> {
        layout
            .records
            .iter()
            .map(|r| text(r).trim_end().to_owned())
            .collect()
    }

    #[test]
    fn a_short_bare_value_is_fixed_format() {
        let layout = lay_out(&card(Name::Field("N"), Value::Bare("5"), None)).expect("fits");
        assert_eq!(
            text(&layout.records[0]),
            format!("N       = {:>20}{:50}", "5", "")
        );
        let commented =
            lay_out(&card(Name::Field("N"), Value::Bare("5"), Some("c"))).expect("fits");
        assert_eq!(lines(&commented), [format!("N       = {:>20} / c", "5")]);
        assert_eq!(commented.value_at, 10);
    }

    #[test]
    fn a_bare_value_gives_up_the_space_then_fixed_format() {
        // 20 characters is fixed format; a comment of 47 fits after ` / `.
        let v20 = "1".repeat(20);
        let c47 = "c".repeat(47);
        let fixed = lay_out(&card(Name::Field("N"), Value::Bare(&v20), Some(&c47))).unwrap();
        assert_eq!(lines(&fixed), [format!("N       = {v20} / {c47}")]);
        // 48 no longer fits fixed with ` / `: free format with ` / `.
        let v5 = "12345";
        let c62 = "c".repeat(62);
        let free = lay_out(&card(Name::Field("N"), Value::Bare(v5), Some(&c62))).unwrap();
        assert_eq!(lines(&free), [format!("N       = {v5} / {c62}")]);
        // One more: the bare slash.
        let c64 = "c".repeat(64);
        let tight = lay_out(&card(Name::Field("N"), Value::Bare(v5), Some(&c64))).unwrap();
        assert_eq!(lines(&tight), [format!("N       = {v5}/{c64}")]);
        assert!(tight.comment);
        // And past that the comment is left off.
        let c65 = "c".repeat(65);
        let off = lay_out(&card(Name::Field("N"), Value::Bare(v5), Some(&c65))).unwrap();
        assert!(!off.comment);
        assert_eq!(lines(&off), [format!("N       = {:>20}", v5)]);
    }

    #[test]
    fn a_bare_value_past_seventy_bytes_has_no_record() {
        let v70 = "1".repeat(70);
        let v71 = "1".repeat(71);
        let laid = lay_out(&card(Name::Field("N"), Value::Bare(&v70), None)).unwrap();
        assert_eq!(lines(&laid), [format!("N       = {v70}")]);
        assert_eq!(
            lay_out(&card(Name::Field("N"), Value::Bare(&v71), None)),
            Err(Unfit::Value)
        );
    }

    #[test]
    fn a_mandatory_card_is_fixed_format_and_its_comment_fits_or_goes() {
        let mandatory = |comment: &'static str| Card {
            mandatory: true,
            ..card(Name::Field("BITPIX"), Value::Bare("16"), Some(comment))
        };
        let c47 = "c".repeat(47).leak();
        let c49 = "c".repeat(49).leak();
        let c50 = "c".repeat(50).leak();
        assert!(lines(&lay_out(&mandatory(c47)).unwrap())[0].contains(" / "));
        let tight = lay_out(&mandatory(c49)).unwrap();
        assert_eq!(lines(&tight), [format!("BITPIX  = {:>20}/{c49}", "16")]);
        let off = lay_out(&mandatory(c50)).unwrap();
        assert!(!off.comment);
        // `XTENSION`'s string is always `'IMAGE   '`, in bytes 11 to 20: 57 and 59 after it.
        let xtension = |comment: &'static str| Card {
            mandatory: true,
            pad: false,
            ..card(
                Name::Field("XTENSION"),
                Value::String("IMAGE"),
                Some(comment),
            )
        };
        let c57 = "c".repeat(57).leak();
        let c59 = "c".repeat(59).leak();
        let c60 = "c".repeat(60).leak();
        assert_eq!(
            lines(&lay_out(&xtension(c57)).unwrap()),
            [format!("XTENSION= 'IMAGE   ' / {c57}")]
        );
        assert_eq!(
            lines(&lay_out(&xtension(c59)).unwrap()),
            [format!("XTENSION= 'IMAGE   '/{c59}")]
        );
        let off = lay_out(&xtension(c60)).unwrap();
        assert_eq!((off.comment, off.records.len()), (false, 1));
        assert_eq!(lines(&off), ["XTENSION= 'IMAGE   '"]);
    }

    #[test]
    fn an_empty_comment_is_the_separator_alone() {
        let laid = lay_out(&card(Name::Field("N"), Value::Bare("5"), Some(""))).unwrap();
        assert_eq!(lines(&laid), [format!("N       = {:>20} /", "5")]);
        let none = lay_out(&card(Name::Field("N"), Value::Bare("5"), None)).unwrap();
        assert!(!text(&none.records[0]).contains('/'));
    }

    #[test]
    fn strings_pad_to_eight_only_where_the_comment_still_fits() {
        let s = |value: &'static str, comment: Option<&'static str>, pad: bool| Card {
            pad,
            ..card(Name::Field("OBJECT"), Value::String(value), comment)
        };
        let padded = lay_out(&s("M31", None, true)).unwrap();
        assert_eq!(lines(&padded), ["OBJECT  = 'M31     '"]);
        let natural = lay_out(&s("M31", None, false)).unwrap();
        assert_eq!(lines(&natural), ["OBJECT  = 'M31'"]);
        // 10 + 3 + 57 = 70: padded, ` / `. 10 + 1 + 59 = 70: padded, `/`. 60 fits only
        // unpadded (5 + 3 + 60 = 68 <= 70).
        let c57 = "c".repeat(57).leak();
        let c59 = "c".repeat(59).leak();
        let c60 = "c".repeat(60).leak();
        assert_eq!(
            lines(&lay_out(&s("M31", Some(c57), true)).unwrap()),
            [format!("OBJECT  = 'M31     ' / {c57}")]
        );
        assert_eq!(
            lines(&lay_out(&s("M31", Some(c59), true)).unwrap()),
            [format!("OBJECT  = 'M31     '/{c59}")]
        );
        let unpadded = lay_out(&s("M31", Some(c60), true)).unwrap();
        assert_eq!(lines(&unpadded), [format!("OBJECT  = 'M31' / {c60}")]);
        // The null string is never padded.
        assert_eq!(
            lines(&lay_out(&s("", None, true)).unwrap()),
            ["OBJECT  = ''"]
        );
    }

    #[test]
    fn a_string_is_one_record_up_to_68_and_a_chain_after() {
        let s68 = "a".repeat(68);
        let one = lay_out(&card(Name::Field("K"), Value::String(&s68), None)).unwrap();
        assert_eq!((one.records.len(), one.chained), (1, false));
        let s69 = "a".repeat(69);
        let two = lay_out(&card(Name::Field("K"), Value::String(&s69), None)).unwrap();
        assert_eq!(
            lines(&two),
            [
                format!("K       = '{}&'", "a".repeat(67)),
                "CONTINUE  'aa'".to_owned()
            ]
        );
        assert!(two.chained);
        let s134 = "a".repeat(134);
        assert_eq!(
            lay_out(&card(Name::Field("K"), Value::String(&s134), None))
                .unwrap()
                .records
                .len(),
            2
        );
        let s135 = "a".repeat(135);
        assert_eq!(
            lay_out(&card(Name::Field("K"), Value::String(&s135), None))
                .unwrap()
                .records
                .len(),
            3
        );
        // Not allowed to span: a string past one record has none.
        let fixed = Card {
            spans: false,
            ..card(Name::Field("K"), Value::String(&s69), None)
        };
        assert_eq!(lay_out(&fixed), Err(Unfit::Value));
    }

    #[test]
    fn a_doubled_quote_is_never_divided() {
        for at in 64..=68 {
            let mut value = "a".repeat(at);
            value.push('\'');
            value.push_str("bbb");
            let laid = lay_out(&card(Name::Field("K"), Value::String(&value), None)).unwrap();
            for r in &laid.records {
                let t = text(r);
                let content = &t[10..].trim_end();
                // Every quote inside the quotes is doubled.
                let inner = &content[1..content.len() - 1];
                assert_eq!(inner.matches('\'').count() % 2, 0, "{at}: {t}");
            }
        }
    }

    #[test]
    fn the_comment_rides_the_last_record_or_its_own() {
        let s69 = "a".repeat(69);
        let c = "c".repeat(60);
        let last = lay_out(&card(Name::Field("K"), Value::String(&s69), Some(&c))).unwrap();
        assert_eq!(lines(&last)[1], format!("CONTINUE  'aa' / {c}"));
        assert!(!last.comment_record);
        // A string that fits alone but not beside its comment: the comment record, 65 bytes
        // after ` / ` and 67 after `/`.
        let ten = "a".repeat(10);
        let c65 = "c".repeat(65);
        let own = lay_out(&card(Name::Field("K"), Value::String(&ten), Some(&c65))).unwrap();
        assert_eq!(
            lines(&own),
            [
                format!("K       = '{ten}&'"),
                format!("CONTINUE  '' / {c65}")
            ]
        );
        assert!(own.comment_record && own.comment && own.chained);
        let c67 = "c".repeat(67);
        let blank = lay_out(&card(Name::Field("K"), Value::String("a "), Some(&c67))).unwrap();
        assert_eq!(
            lines(&blank),
            ["K       = 'a &'".to_owned(), format!("CONTINUE  ''/{c67}")]
        );
        let c68 = "c".repeat(68);
        let off = lay_out(&card(Name::Field("K"), Value::String(&ten), Some(&c68))).unwrap();
        assert!(!off.comment);
        assert_eq!(lines(&off), [format!("K       = '{ten}'")]);
    }

    #[test]
    fn a_hierarch_record_is_not_padded_and_tries_three_shapes() {
        let h = |value: Value<'static>, comment: Option<&'static str>| {
            card(Name::Hierarch("ESO DET NAME"), value, comment)
        };
        assert_eq!(
            lines(&lay_out(&h(Value::String("ab"), None)).unwrap()),
            ["HIERARCH ESO DET NAME = 'ab'"]
        );
        assert_eq!(
            lines(&lay_out(&h(Value::Bare("5"), Some("c"))).unwrap()),
            ["HIERARCH ESO DET NAME = 5 / c"]
        );
        // 21 + 3 + 1 = 25 before the comment: 52 after ` / `, 54 after `/`, 56 after `=`.
        let c54 = "c".repeat(54).leak();
        assert_eq!(
            lines(&lay_out(&h(Value::Bare("5"), Some(c54))).unwrap()),
            [format!("HIERARCH ESO DET NAME = 5/{c54}")]
        );
        let c56 = "c".repeat(56).leak();
        assert_eq!(
            lines(&lay_out(&h(Value::Bare("5"), Some(c56))).unwrap()),
            [format!("HIERARCH ESO DET NAME=5/{c56}")]
        );
        let c57 = "c".repeat(57).leak();
        assert!(!lay_out(&h(Value::Bare("5"), Some(c57))).unwrap().comment);
    }

    #[test]
    fn commentary_splits_off_the_characters_the_reader_trims() {
        let comment = |text: &'static str| Card {
            spans: true,
            ..card(Name::Field("HISTORY"), Value::Commentary(text), None)
        };
        let t72 = "a".repeat(72).leak();
        assert_eq!(lay_out(&comment(t72)).unwrap().records.len(), 1);
        let t73 = "a".repeat(73).leak();
        let split = lay_out(&comment(t73)).unwrap();
        assert_eq!(split.records.len(), 2);
        assert!(split.recoverable);
        // `a`, one hundred blanks, `b`: the first cut moves left to `a`, the next window is all
        // blanks and is cut at 72.
        let spaced = format!("a{}b", " ".repeat(100)).leak();
        let laid = lay_out(&comment(spaced)).unwrap();
        assert_eq!(
            lines(&laid),
            [
                "HISTORY a".to_owned(),
                "HISTORY".to_owned(),
                format!("HISTORY {}b", " ".repeat(28))
            ]
        );
        assert!(!laid.recoverable);
        // Under any other name nothing splits.
        let other = Card {
            spans: false,
            ..card(Name::Field("NOTE"), Value::Commentary(t73), None)
        };
        assert_eq!(lay_out(&other), Err(Unfit::Value));
    }

    #[test]
    fn a_split_never_falls_inside_a_character() {
        let text = format!("{}é{}", "a".repeat(71), "b".repeat(10)).leak();
        let laid = lay_out(&Card {
            spans: true,
            ..card(Name::Field("COMMENT"), Value::Commentary(text), None)
        })
        .unwrap();
        for r in &laid.records {
            assert!(std::str::from_utf8(r).is_ok());
        }
        // A window of blanks whose last character straddles the cut: no cut avoids the blanks,
        // and the one taken is still on a character boundary.
        let text = format!("{}é{}", " ".repeat(71), "b".repeat(10)).leak();
        let laid = lay_out(&Card {
            spans: true,
            ..card(Name::Field("COMMENT"), Value::Commentary(text), None)
        })
        .unwrap();
        assert!(!laid.recoverable);
        for r in &laid.records {
            assert!(std::str::from_utf8(r).is_ok());
        }
    }

    #[test]
    fn the_writer_formats_scaling_exactly() {
        assert_eq!(real(32_768.0), "32768");
        assert_eq!(real(2_147_483_648.0), "2147483648");
        assert_eq!(real(9_223_372_036_854_775_808.0), "9223372036854775808");
        assert_eq!(real(-0.0), "-0");
        assert_eq!(real(1.0), "1");
        assert_eq!(real(0.1), "0.1");
        assert_eq!(real(1e300), "1E300");
        assert_eq!(real(1.5e-7), "1.5E-7");
    }

    /// The text of `real(v)` is a §4.2.4 real the reader's lexer reads back as `v`, bit for
    /// bit.
    fn assert_reparses(value: f64) {
        let text = real(value);
        let back = crate::keyword_text::lex_number(&text);
        assert_eq!(
            back.map(f64::to_bits),
            Some(value.to_bits()),
            "{value:e} ({:#018x}) is written {text:?}",
            value.to_bits()
        );
    }

    #[test]
    fn the_scaling_formatter_reparses_at_each_boundary() {
        let boundaries = [
            0.0,
            f64::from_bits(1),
            f64::MIN_POSITIVE - f64::from_bits(1),
            f64::MIN_POSITIVE,
            0.1,
            1.0 / 3.0,
            9_007_199_254_740_991.0,
            9_007_199_254_740_993.0,
            f64::MAX,
        ];
        for value in boundaries {
            assert_reparses(value);
            assert_reparses(-value);
        }
    }

    /// 2^20 bit patterns from a fixed xorshift seed, every finite one of them.
    #[test]
    fn the_scaling_formatter_reparses_seeded_patterns() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut finite = 0;
        for _ in 0..1 << 20 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let value = f64::from_bits(state);
            if value.is_finite() {
                assert_reparses(value);
                finite += 1;
            }
        }
        assert!(finite > 1 << 19, "{finite} finite patterns");
    }

    #[test]
    fn the_layout_is_total() {
        // Hostile shapes return a reason, never a panic.
        let long = "x".repeat(200);
        for name in [Name::Field(&long), Name::Hierarch(&long), Name::Field("")] {
            for value in [
                Value::String(&long),
                Value::Bare(&long),
                Value::Commentary(&long),
                Value::String(""),
            ] {
                for comment in [None, Some(""), Some(long.as_str())] {
                    for mandatory in [false, true] {
                        let _ = lay_out(&Card {
                            name,
                            value,
                            comment,
                            mandatory,
                            pad: true,
                            spans: true,
                        });
                    }
                }
            }
        }
    }

    /// The worked example of Appendix J.3.
    #[test]
    fn the_checksum_encoding_has_the_appendix_j3_answer() {
        assert_eq!(&encode_checksum(0xCC3F_DFE2), b"hcHjjc9ghcEghc9g");
    }

    /// Every byte value encodes to four digits or letters that add up to it, in its own column
    /// of the words, so any complement adds itself to the sum.
    #[test]
    fn every_byte_encodes_to_alphanumerics_in_its_column() {
        for value in 0..=u8::MAX {
            for column in 0..4 {
                let complement = u32::from(value) << (8 * (3 - column));
                let mut encoded = encode_checksum(complement);
                assert!(encoded.iter().all(u8::is_ascii_alphanumeric), "{value}");
                // Undo the rotation, then each column holds one byte's four parts.
                encoded.rotate_left(1);
                for c in 0..4 {
                    let parts: u32 = (0..4).map(|p| u32::from(encoded[4 * p + c]) - 48).sum();
                    let want = if c == column { u32::from(value) } else { 0 };
                    assert_eq!(parts, want, "{value} in column {column}");
                }
            }
        }
    }

    #[test]
    fn the_sum_cards_have_no_comment_and_checksum_is_fixed_format() {
        let records = |datasum, checksum, pad| -> Vec<String> {
            sum_cards(datasum, checksum, pad)
                .iter()
                .map(|card| {
                    let laid = lay_out(card).expect("lays out");
                    assert_eq!(laid.records.len(), 1);
                    text(&laid.records[0]).to_owned()
                })
                .collect()
        };
        let unknown = records(UNKNOWN_DATASUM, UNKNOWN_CHECKSUM, true);
        assert_eq!(unknown[0], format!("{:<80}", "DATASUM = '        '"));
        assert_eq!(
            unknown[1],
            format!("{:<80}", "CHECKSUM= '                '")
        );
        assert_eq!((&unknown[1][10..11], &unknown[1][27..28]), ("'", "'"));
        assert_eq!(
            records("0", SUMMED_CHECKSUM, true),
            [
                format!("{:<80}", "DATASUM = '0       '"),
                format!("{:<80}", "CHECKSUM= '0000000000000000'")
            ]
        );
        assert_eq!(
            records("1234567890", SUMMED_CHECKSUM, false)[0],
            format!("{:<80}", "DATASUM = '1234567890'")
        );
        assert_eq!(
            records("0", SUMMED_CHECKSUM, false)[0],
            format!("{:<80}", "DATASUM = '0'")
        );
        let mut checksum = records("0", SUMMED_CHECKSUM, true)[1].clone().into_bytes();
        seal(&mut checksum, 0xCC3F_DFE2);
        assert_eq!(
            String::from_utf8(checksum).expect("ASCII"),
            format!("{:<80}", "CHECKSUM= 'hcHjjc9ghcEghc9g'")
        );
    }

    /// The records the layout emits are folded back by this crate's own reader to the keyword
    /// they were laid out from: the `HIERARCH` form and the `CONTINUE` chain are the inverse
    /// of `fold_cards` and of nothing else.
    #[cfg(feature = "read")]
    mod reread {
        use super::*;
        use crate::fits::cards::fold_cards;
        use crate::metadata::{Keyword, KeywordOrigin, ValueKind};

        fn fold(layout: &Layout) -> Vec<Keyword> {
            let mut region: Vec<u8> = layout.records.concat();
            region.extend_from_slice(&record(&[b"END"]).expect("short"));
            region.resize(region.len().next_multiple_of(2880), b' ');
            fold_cards(&region, KeywordOrigin::Image, 1 << 20, 1 << 20).expect("folds")
        }

        fn tuple(k: &Keyword) -> (&str, &str, Option<&str>, ValueKind) {
            (k.name(), k.value(), k.comment(), k.value_kind())
        }

        #[test]
        fn a_hierarch_record_folds_back_to_its_name() {
            for name in ["ESO DET CHIP NAME", "lower", "a.b-c_d+e", "NINECHARS"] {
                for value in [Value::String("v'1"), Value::Bare("42")] {
                    for comment in [None, Some(""), Some("note")] {
                        let laid = lay_out(&card(Name::Hierarch(name), value, comment)).unwrap();
                        let (text, kind) = match value {
                            Value::String(t) => (t, ValueKind::CharacterString),
                            Value::Bare(t) => (t, ValueKind::Other),
                            Value::Commentary(_) => unreachable!(),
                        };
                        assert_eq!(
                            fold(&laid).iter().map(tuple).collect::<Vec<_>>(),
                            [(name, text, comment, kind)]
                        );
                    }
                }
            }
        }

        #[test]
        fn a_hierarch_chain_folds_back_under_lenient() {
            let value = "x".repeat(150);
            let laid = lay_out(&card(
                Name::Hierarch("ESO LONG STRING"),
                Value::String(&value),
                Some("end"),
            ))
            .unwrap();
            assert!(laid.chained);
            assert_eq!(
                fold(&laid).iter().map(tuple).collect::<Vec<_>>(),
                [(
                    "ESO LONG STRING",
                    value.as_str(),
                    Some("end"),
                    ValueKind::CharacterString
                )]
            );
        }

        #[test]
        fn every_string_length_folds_back_with_its_comment() {
            for length in 0..=300 {
                for comment in [None, Some(""), Some("c"), Some(&*"c".repeat(67))] {
                    let value: String = (0..length)
                        .map(|i| if i % 13 == 5 { '\'' } else { 'v' })
                        .collect();
                    let laid = lay_out(&card(
                        Name::Field("LONGKEY"),
                        Value::String(&value),
                        comment,
                    ))
                    .unwrap();
                    let back = fold(&laid);
                    assert_eq!(back.len(), 1, "{length}");
                    assert_eq!(back[0].value(), value, "{length}");
                    if laid.comment {
                        assert_eq!(back[0].comment(), comment, "{length}");
                    }
                }
            }
        }

        #[test]
        fn a_trailing_blank_rereads_only_through_the_comment_record() {
            let c67 = "c".repeat(67);
            let laid = lay_out(&card(Name::Field("K"), Value::String("a "), Some(&c67))).unwrap();
            assert!(laid.comment_record);
            assert_eq!(fold(&laid)[0].value(), "a ");
            let plain = lay_out(&card(Name::Field("K"), Value::String("a "), None)).unwrap();
            assert_eq!(fold(&plain)[0].value(), "a");
        }
    }
}
