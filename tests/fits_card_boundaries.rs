//! Criterion *Card formatting at every boundary*: each case asserts the records the writer
//! lays out for its keywords against typed lines, the findings on each keyword, and, through
//! this crate's reader, the tuples the file rereads as. The two sweeps of the criterion are
//! the cards set of `tests/write_matrix.rs`.
//!
//! The records are those of a 1 × 1 `U8` image after its five mandatory cards and before
//! `END`, each trimmed at its end. Every record of a `Strict` header also parses under
//! Appendix A. The bytes half calls no reader; the reread is added where `read` is on.

#![cfg(all(feature = "write", feature = "fits"))]

mod common;

use std::time::{Duration, UNIX_EPOCH};

use Conformance::{Lenient, Strict};
use FitsStringPadding::{Eight, Natural};
use astroframe::{
    Cause, Conformance, Document, Effect, FitsLayout, FitsStringPadding, Format, ImageSpec,
    Keyword, SampleFormat, SampleSlice, WriteOptions,
};
use common::appendix_a::assert_every_record_parses;
use common::roundtrip::Tuple;

type Shape = (Effect, Option<Cause>);

const NOTE_TF: Shape = (Effect::Note, Some(Cause::TargetFormat));
const ALTERED_TF: Shape = (Effect::Altered, Some(Cause::TargetFormat));
const LOST_TF: Shape = (Effect::NotWritten, Some(Cause::TargetFormat));
const LOST_CONF: Shape = (Effect::NotWritten, Some(Cause::Conformance));
const NONCONF: Shape = (Effect::NonConforming, Some(Cause::Conformance));

fn lit(name: &str, text: &str) -> Keyword {
    Keyword::literal(name, text)
}

fn string(name: &str, value: &str) -> Keyword {
    Keyword::string(name, value)
}

fn commentary(name: &str, text: &str) -> Keyword {
    Keyword::commentary(name, text)
}

fn x(n: usize) -> String {
    "x".repeat(n)
}

fn c(n: usize) -> String {
    "c".repeat(n)
}

/// What a case rereads as. Without `read` nothing rereads it.
#[derive(Clone)]
#[cfg_attr(not(feature = "read"), allow(dead_code))]
enum Reread {
    /// The keywords it was given, as given.
    Input,
    /// Exactly these tuples, in order.
    Tuples(Vec<Tuple>),
}

/// One boundary case.
struct Case {
    what: String,
    conformance: Conformance,
    padding: FitsStringPadding,
    layout: FitsLayout,
    keywords: Vec<Keyword>,
    document: Vec<Keyword>,
    records: Vec<String>,
    /// `(image, position, finding)` for every finding on a keyword, in report order.
    findings: Vec<(Option<usize>, usize, Shape)>,
    reread: Reread,
}

fn case(what: &str, keywords: Vec<Keyword>, records: Vec<String>) -> Case {
    Case {
        what: what.to_owned(),
        conformance: Strict,
        padding: Eight,
        layout: FitsLayout::Derived,
        keywords,
        document: Vec::new(),
        records,
        findings: Vec::new(),
        reread: Reread::Input,
    }
}

impl Case {
    fn under(mut self, conformance: Conformance) -> Case {
        self.conformance = conformance;
        self
    }

    fn padded(mut self, padding: FitsStringPadding) -> Case {
        self.padding = padding;
        self
    }

    fn found(mut self, findings: &[(usize, Shape)]) -> Case {
        self.findings
            .extend(findings.iter().map(|&(p, s)| (Some(0), p, s)));
        self
    }

    fn rereads(mut self, tuples: Vec<Tuple>) -> Case {
        self.reread = Reread::Tuples(tuples);
        self
    }
}

fn t(name: &str, value: &str, kind: astroframe::ValueKind, comment: Option<&str>) -> Tuple {
    (
        name.to_owned(),
        value.to_owned(),
        kind,
        comment.map(str::to_owned),
    )
}

fn ts(name: &str, value: &str, comment: Option<&str>) -> Tuple {
    t(name, value, astroframe::ValueKind::CharacterString, comment)
}

fn tl(name: &str, value: &str, comment: Option<&str>) -> Tuple {
    t(name, value, astroframe::ValueKind::Other, comment)
}

fn tc(name: &str, text: &str) -> Tuple {
    t(name, "", astroframe::ValueKind::Commentary, Some(text))
}

fn lines(records: &[&str]) -> Vec<String> {
    records.iter().map(|&r| r.to_owned()).collect()
}

/// Writes a case, and grades its records, its findings and its reread.
fn run(case: &Case) {
    let what = &case.what;
    let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes");
    spec.keywords_mut().extend(case.keywords.iter().cloned());
    let mut document = Document::from(spec);
    document
        .keywords_mut()
        .extend(case.document.iter().cloned());
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let options = WriteOptions::new(Format::Fits)
        .with_creation_time(time)
        .with_conformance(case.conformance)
        .with_fits_string_padding(case.padding)
        .with_fits_layout(case.layout);
    let plan = options.plan(&document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    let findings: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter_map(|f| Some((f.image(), f.position()?, (f.effect(), f.cause()))))
        .collect();
    assert_eq!(
        findings,
        case.findings,
        "{what}: the findings\n{}",
        plan.report()
    );
    let mut writer = plan.sequential(Vec::new()).expect("opens");
    writer.write_image(SampleSlice::U8(&[7])).expect("writes");
    let bytes = writer.finish().expect("finishes").0;
    if case.conformance == Strict {
        assert_every_record_parses(&bytes, what);
    }
    let end = (0..bytes.len() / 80)
        .position(|r| bytes[80 * r..].starts_with(b"END     "))
        .expect("END");
    let records: Vec<String> = (5..end)
        .map(|r| {
            String::from_utf8(bytes[80 * r..80 * r + 80].to_vec())
                .expect("UTF-8")
                .trim_end_matches(' ')
                .to_owned()
        })
        .collect();
    assert_eq!(records, case.records, "{what}: the records");
    reread(&bytes, case);
}

/// The keyword tuples the file rereads as, after the mandatory cards, against the case's.
#[cfg(feature = "read")]
fn reread(bytes: &[u8], case: &Case) {
    use astroframe::Reader;
    use common::roundtrip::tuples;
    let mut reader = Reader::sequential(std::io::Cursor::new(bytes)).expect("reads");
    assert!(reader.next_image().expect("an image"), "{}", case.what);
    let header = reader.current_header().expect("a header");
    let mandatory = ["SIMPLE", "BITPIX", "NAXIS", "NAXIS1", "NAXIS2"];
    let got = tuples(
        header
            .keywords()
            .iter()
            .filter(|k| !mandatory.contains(&k.name())),
    );
    let want = match &case.reread {
        Reread::Input => tuples(case.keywords.iter().chain(&case.document)),
        Reread::Tuples(want) => want.clone(),
    };
    assert_eq!(got, want, "{}: the reread", case.what);
}

#[cfg(not(feature = "read"))]
fn reread(_: &[u8], _: &Case) {}

// ------------------------------------------------------------------ string values

/// String values of length 0, 1, 8, 67 and 68 (the last that fits one record), 69 (the first
/// with a `CONTINUE` record), 134 (the last that fits two), 135 (the first with a third) and
/// 1000, lengths counted after quote doubling.
#[test]
fn string_lengths_at_each_record_boundary() {
    let continued = |_: usize| [(0, NOTE_TF)];
    let mut chain = vec![format!("K       = '{}&'", x(67))];
    for _ in 0..13 {
        chain.push(format!("CONTINUE  '{}&'", x(67)));
    }
    chain.push(format!("CONTINUE  '{}'", x(1000 - 14 * 67)));
    let cases = [
        case("length 0", vec![string("K", "")], lines(&["K       = ''"])),
        case(
            "length 1",
            vec![string("K", "x")],
            lines(&["K       = 'x       '"]),
        ),
        case(
            "length 8",
            vec![string("K", &x(8))],
            lines(&["K       = 'xxxxxxxx'"]),
        ),
        case(
            "length 8 by doubling",
            vec![string("K", "''''")],
            lines(&["K       = ''''''''''"]),
        ),
        case(
            "length 67",
            vec![string("K", &x(67))],
            vec![format!("K       = '{}'", x(67))],
        ),
        case(
            "length 68",
            vec![string("K", &x(68))],
            vec![format!("K       = '{}'", x(68))],
        ),
        case(
            "length 69",
            vec![string("K", &x(69))],
            vec![
                format!("K       = '{}&'", x(67)),
                "CONTINUE  'xx'".to_owned(),
            ],
        )
        .found(&continued(1)),
        case(
            "length 134",
            vec![string("K", &x(134))],
            vec![
                format!("K       = '{}&'", x(67)),
                format!("CONTINUE  '{}'", x(67)),
            ],
        )
        .found(&continued(1)),
        case(
            "length 135",
            vec![string("K", &x(135))],
            vec![
                format!("K       = '{}&'", x(67)),
                format!("CONTINUE  '{}&'", x(67)),
                "CONTINUE  'x'".to_owned(),
            ],
        )
        .found(&continued(1)),
        case("length 1000", vec![string("K", &x(1000))], chain).found(&continued(1)),
    ];
    for case in &cases {
        run(case);
    }
}

/// Lengths 0 to 9 under `Eight` and under `Natural`, each with no comment, with one that fits
/// beside the padded string (57 characters after ` / ` beside the 20 bytes of a padded card),
/// and with one that fits only beside the unpadded string: 60 characters, one more than the
/// bare slash leaves beside a padded card. The null string is never padded, and at eight
/// characters and more there is nothing to pad, so there the third comment is the longest
/// that fits beside ` / `.
#[test]
fn padding_at_lengths_0_to_9() {
    for length in 0..=9 {
        let value = x(length);
        let short = (1..8).contains(&length);
        // What `Eight` writes inside the quotes: the value padded to eight, the null string
        // and a value of eight or more as they are.
        let padded = if short {
            format!("{value:<8}")
        } else {
            value.clone()
        };
        let (unpadded_only, separator) = match length {
            1..=5 => (c(60), " / "),
            6 | 7 => (c(60), "/"),
            _ => (c(65 - length), " / "),
        };
        for (padding, inside) in [(Eight, padded.as_str()), (Natural, value.as_str())] {
            let what = |s: &str| format!("length {length}, {padding:?}, {s}");
            run(&case(
                &what("no comment"),
                vec![string("K", &value)],
                vec![format!("K       = '{inside}'")],
            )
            .padded(padding));
            // At nine characters even the unpadded string leaves only 56.
            let fits = c(57.min(65 - length));
            run(&case(
                &what("a comment that fits padded"),
                vec![string("K", &value).with_comment(&fits)],
                vec![format!("K       = '{inside}' / {fits}")],
            )
            .padded(padding));
            run(&case(
                &what("a comment that fits only unpadded"),
                vec![string("K", &value).with_comment(&unpadded_only)],
                vec![format!("K       = '{value}'{separator}{unpadded_only}")],
            )
            .padded(padding));
        }
    }
}

/// A `CONTINUE` piece and a string under a `HIERARCH` name are never padded, under either
/// padding.
#[test]
fn a_continue_piece_and_a_hierarch_string_are_never_padded() {
    for padding in [Eight, Natural] {
        run(&case(
            &format!("{padding:?}, a CONTINUE piece"),
            vec![string("K", &x(69))],
            vec![
                format!("K       = '{}&'", x(67)),
                "CONTINUE  'xx'".to_owned(),
            ],
        )
        .padded(padding)
        .found(&[(0, NOTE_TF)]));
        run(&case(
            &format!("{padding:?}, a HIERARCH string"),
            vec![string("ESO DET CHIP", "x")],
            lines(&["HIERARCH ESO DET CHIP = 'x'"]),
        )
        .padded(padding)
        .found(&[(0, NOTE_TF)]));
    }
}

// ------------------------------------------------------------------ quotes and ampersands

/// A quote as the last character before a split, at each of the three offsets around the
/// split point after 67 characters: a doubled quote is never divided between records
/// (§4.2.1.2), and every case rereads as the input.
#[test]
fn a_doubled_quote_is_never_divided() {
    let q = |n: usize| "q".repeat(n);
    let cases = [
        // The doubled quote ends the first substring exactly.
        (
            65,
            vec![
                format!("K       = '{}''&'", q(65)),
                "CONTINUE  'rrrrr'".to_owned(),
            ],
        ),
        // It would straddle the cut, so the cut moves left of it.
        (
            66,
            vec![
                format!("K       = '{}&'", q(66)),
                "CONTINUE  '''rrrrr'".to_owned(),
            ],
        ),
        // It starts the second substring.
        (
            67,
            vec![
                format!("K       = '{}&'", q(67)),
                "CONTINUE  '''rrrrr'".to_owned(),
            ],
        ),
    ];
    for (at, records) in cases {
        let value = format!("{}'rrrrr", q(at));
        run(&case(
            &format!("a quote at {at}"),
            vec![string("K", &value)],
            records,
        )
        .found(&[(0, NOTE_TF)]));
    }
}

/// A value made only of quotes: in one record, and across a split, where every cut falls
/// between two doubled quotes.
#[test]
fn a_value_made_only_of_quotes() {
    run(&case(
        "three quotes, doubled to six and padded",
        vec![string("K", "'''")],
        lines(&["K       = '''''''  '"]),
    ));
    let quotes = "'".repeat(40);
    run(&case(
        "forty quotes",
        vec![string("K", &quotes)],
        vec![
            format!("K       = '{}&'", "'".repeat(66)),
            format!("CONTINUE  '{}'", "'".repeat(14)),
        ],
    )
    .found(&[(0, NOTE_TF)]));
}

/// A value ending in `&`: alone in its one record; with its `&` in the last substring of a
/// chain; before the extra `CONTINUE  ''` record that carries its comment, where the reread
/// value ends in exactly one `&`; and followed in the list by an orphan `CONTINUE` keyword.
#[test]
fn a_value_ending_in_an_ampersand() {
    run(&case(
        "alone in its record",
        vec![string("K", "hello&")],
        lines(&["K       = 'hello&  '"]),
    ));
    run(&case(
        "in the last substring of a chain",
        vec![string("K", &format!("{}&", x(70)))],
        vec![
            format!("K       = '{}&'", x(67)),
            "CONTINUE  'xxx&'".to_owned(),
        ],
    )
    .found(&[(0, NOTE_TF)]));
    run(&case(
        "before the record that carries its comment",
        vec![string("K", "abc&").with_comment(&c(64))],
        vec![
            "K       = 'abc&&'".to_owned(),
            format!("CONTINUE  '' / {}", c(64)),
        ],
    )
    .found(&[(0, NOTE_TF)]));
    // An orphan `CONTINUE` whose text does not begin with a quoted string stays an orphan:
    // read strictly, it is left out under `Strict` and written under `Lenient`.
    run(&case(
        "followed by an orphan CONTINUE, Strict",
        vec![string("K", "hello&"), commentary("CONTINUE", "plain")],
        lines(&["K       = 'hello&  '"]),
    )
    .found(&[(1, LOST_CONF)])
    .rereads(vec![ts("K", "hello&", None)]));
    run(&case(
        "followed by an orphan CONTINUE, Lenient",
        vec![string("K", "hello&"), commentary("CONTINUE", "plain")],
        lines(&["K       = 'hello&  '", "CONTINUEplain"]),
    )
    .under(Lenient)
    .found(&[(1, NONCONF)]));
    // One whose text begins with a quoted string would continue the value: never written.
    for conformance in [Strict, Lenient] {
        run(&case(
            &format!("followed by a CONTINUE that would continue it, {conformance:?}"),
            vec![string("K", "hello&"), commentary("CONTINUE", "  'foo'")],
            lines(&["K       = 'hello&  '"]),
        )
        .under(conformance)
        .found(&[(1, LOST_TF)])
        .rereads(vec![ts("K", "hello&", None)]));
    }
}

/// Under `PrimaryImage`, image 0's last keyword a string ending in `&` and the first document
/// keyword a commentary `CONTINUE` whose text begins with a quoted string: that document
/// keyword is `NotWritten`, `TargetFormat`, at document scope.
#[test]
fn an_orphan_continue_after_the_first_images_keywords() {
    let mut case = case(
        "PrimaryImage, a document CONTINUE",
        vec![string("K", "hello&")],
        lines(&["K       = 'hello&  '", "ORIGIN  = 'here    '"]),
    );
    case.layout = FitsLayout::PrimaryImage;
    case.document = vec![commentary("CONTINUE", "  'foo'"), string("ORIGIN", "here")];
    case.findings = vec![(None, 0, LOST_TF)];
    case.reread = Reread::Tuples(vec![ts("K", "hello&", None), ts("ORIGIN", "here", None)]);
    run(&case);
}

/// `Keyword::string("K", "hello&")` with a comment long enough to need the empty-string
/// record, followed by a commentary `CONTINUE` with text `'foo'`: the `CONTINUE` keyword is
/// `NotWritten`, `TargetFormat`.
#[test]
fn a_continue_after_a_comment_record() {
    run(&case(
        "hello& with its comment record, then CONTINUE 'foo'",
        vec![
            string("K", "hello&").with_comment(&c(62)),
            commentary("CONTINUE", "  'foo'"),
        ],
        vec![
            "K       = 'hello&&'".to_owned(),
            format!("CONTINUE  '' / {}", c(62)),
        ],
    )
    .found(&[(0, NOTE_TF), (1, LOST_TF)])
    .rereads(vec![ts("K", "hello&", Some(&c(62)))]));
}

// ------------------------------------------------------------------ blanks and comments

/// Leading blanks are kept and reread; trailing blanks are written as given and are
/// `Altered`, since the reader strips them.
#[test]
fn leading_and_trailing_blanks() {
    run(&case(
        "leading blanks",
        vec![string("K", "  M31")],
        lines(&["K       = '  M31   '"]),
    ));
    run(&case(
        "trailing blanks",
        vec![string("K", "M31  ")],
        lines(&["K       = 'M31     '"]),
    )
    .found(&[(0, ALTERED_TF)])
    .rereads(vec![ts("K", "M31", None)]));
}

/// `Keyword::string("K", "a ")` with a 67-character comment under a name the standard does not
/// define: the comment rides a `CONTINUE  ''` record with a bare slash, the trailing blank
/// rereads because the `&` follows it, and there is no `Altered` finding.
#[test]
fn a_trailing_blank_kept_by_the_comment_record() {
    run(&case(
        "a with a blank, 67-character comment",
        vec![string("K", "a ").with_comment(&c(67))],
        vec![
            "K       = 'a &'".to_owned(),
            format!("CONTINUE  ''/{}", c(67)),
        ],
    )
    .found(&[(0, NOTE_TF)]));
}

/// A comment that fits its record exactly (64 characters beside the bare slash of the last
/// single-record step, under either padding), and one character more, which is carried on a
/// last `CONTINUE  ''` record; one that does not fit
/// beside a keyword that may not be continued is left out alone, `Conformance`; an absent
/// comment writes nothing and an empty one a bare slash.
#[test]
fn comments_at_the_edge_of_their_record() {
    for padding in [Eight, Natural] {
        run(&case(
            &format!("{padding:?}, a comment that fits exactly"),
            vec![string("K", "abc").with_comment(&c(64))],
            vec![format!("K       = 'abc'/{}", c(64))],
        )
        .padded(padding));
        run(&case(
            &format!("{padding:?}, one character over"),
            vec![string("K", "abc").with_comment(&c(65))],
            vec![
                "K       = 'abc&'".to_owned(),
                format!("CONTINUE  '' / {}", c(65)),
            ],
        )
        .padded(padding)
        .found(&[(0, NOTE_TF)]));
    }
    run(&case(
        "a comment beside OBJECT, which may not be continued",
        vec![string("OBJECT", "abc").with_comment(&c(66))],
        lines(&["OBJECT  = 'abc     '"]),
    )
    .found(&[(0, LOST_CONF)])
    .rereads(vec![ts("OBJECT", "abc", None)]));
    run(&case(
        "absent against empty",
        vec![
            string("K", "a"),
            string("K", "a").with_comment(""),
            lit("N", "1"),
            lit("N", "1").with_comment(""),
        ],
        lines(&[
            "K       = 'a       '",
            "K       = 'a       ' /",
            "N       =                    1",
            "N       =                    1 /",
        ]),
    ));
}

// ------------------------------------------------------------------ other values

/// A non-string value of 20 characters is written fixed format, ending in byte 30, and one of
/// 21 free format from byte 11 (visible beside a comment); the longest that fits is 70
/// characters, and 71 is `NotWritten`; a comment that fits exactly at the last fit step, and
/// one that does not, `NotWritten` alone.
#[test]
fn non_string_values_at_each_boundary() {
    let digits = |n: usize| "1".repeat(n);
    run(&case(
        "20 characters",
        vec![lit("N", &digits(20)).with_comment("c")],
        vec![format!("N       = {} / c", digits(20))],
    ));
    run(&case(
        "21 characters",
        vec![lit("N", &digits(21)).with_comment("c")],
        vec![format!("N       = {} / c", digits(21))],
    ));
    run(&case(
        "short, fixed format",
        vec![lit("N", "12").with_comment("c")],
        lines(&["N       =                   12 / c"]),
    ));
    run(&case(
        "70 characters",
        vec![lit("N", &digits(70))],
        vec![format!("N       = {}", digits(70))],
    ));
    run(&case("71 characters", vec![lit("N", &digits(71))], vec![])
        .found(&[(0, LOST_TF)])
        .rereads(vec![]));
    run(&case(
        "a comment that fits exactly",
        vec![lit("N", "1").with_comment(&c(68))],
        vec![format!("N       = 1/{}", c(68))],
    ));
    run(&case(
        "a comment that does not fit",
        vec![lit("N", "1").with_comment(&c(69))],
        lines(&["N       =                    1"]),
    )
    .found(&[(0, LOST_TF)])
    .rereads(vec![tl("N", "1", None)]));
}

/// `Keyword::literal("FLAG", "  T ")` and `Keyword::literal("N", " 5")` are written as given,
/// right-justified to byte 30, are `Altered`, and reread `T` and `5`.
#[test]
fn a_bare_value_with_outer_blanks() {
    run(&case(
        "outer blanks",
        vec![lit("FLAG", "  T "), lit("N", " 5")],
        lines(&[
            "FLAG    =                   T",
            "N       =                    5",
        ]),
    )
    .found(&[(0, ALTERED_TF), (1, ALTERED_TF)])
    .rereads(vec![tl("FLAG", "T", None), tl("N", "5", None)]));
}

/// Under `Lenient` the bare value `1'2` alone is written; with a comment the value is written
/// and the comment alone is `NotWritten`, `TargetFormat`, since the quote hides the slash.
#[test]
fn a_bare_value_whose_quote_hides_the_slash() {
    run(&case(
        "1'2 alone",
        vec![lit("ODD", "1'2")],
        lines(&["ODD     =                  1'2"]),
    )
    .under(Lenient)
    .found(&[(0, NONCONF)]));
    run(&case(
        "1'2 with a comment",
        vec![lit("ODD", "1'2").with_comment("c")],
        lines(&["ODD     =                  1'2"]),
    )
    .under(Lenient)
    .found(&[(0, LOST_TF), (0, NONCONF)])
    .rereads(vec![tl("ODD", "1'2", None)]));
}

// ------------------------------------------------------------------ commentary

/// Commentary that opens with `= ` under `COMMENT` rereads as stated; commentary of 0, 72, 73
/// and 145 characters, split from 73 on and then `Altered`; and `a`, one hundred blanks, `b`
/// under `HISTORY`, cut at 72 because the window holds nothing but blanks.
#[test]
fn commentary_at_each_boundary() {
    run(&case(
        "= under COMMENT",
        vec![commentary("COMMENT", "= x / y")],
        lines(&["COMMENT = x / y"]),
    ));
    let e = |n: usize| "e".repeat(n);
    run(&case(
        "0 characters",
        vec![commentary("COMMENT", "")],
        lines(&["COMMENT"]),
    ));
    run(&case(
        "72 characters",
        vec![commentary("COMMENT", &e(72))],
        vec![format!("COMMENT {}", e(72))],
    ));
    run(&case(
        "73 characters",
        vec![commentary("COMMENT", &e(73))],
        vec![format!("COMMENT {}", e(72)), "COMMENT e".to_owned()],
    )
    .found(&[(0, ALTERED_TF)])
    .rereads(vec![tc("COMMENT", &e(72)), tc("COMMENT", "e")]));
    run(&case(
        "145 characters",
        vec![commentary("COMMENT", &e(145))],
        vec![
            format!("COMMENT {}", e(72)),
            format!("COMMENT {}", e(72)),
            "COMMENT e".to_owned(),
        ],
    )
    .found(&[(0, ALTERED_TF)])
    .rereads(vec![
        tc("COMMENT", &e(72)),
        tc("COMMENT", &e(72)),
        tc("COMMENT", "e"),
    ]));
    let text = format!("a{}b", " ".repeat(100));
    run(&case(
        "a, a hundred blanks, b under HISTORY",
        vec![commentary("HISTORY", &text)],
        vec![
            "HISTORY a".to_owned(),
            "HISTORY".to_owned(),
            format!("HISTORY {}b", " ".repeat(28)),
        ],
    )
    .found(&[(0, ALTERED_TF)])
    .rereads(vec![
        tc("HISTORY", "a"),
        tc("HISTORY", ""),
        tc("HISTORY", &format!("{}b", " ".repeat(28))),
    ]));
}

// ------------------------------------------------------------------ names

/// Names of one and of eight characters, and names made only of digits, hyphen and
/// underscore, are written in the name field.
#[test]
fn names_in_the_name_field() {
    run(&case(
        "short and long names",
        vec![
            lit("A", "1"),
            lit("ABCDEFGH", "2"),
            lit("0-9_", "3"),
            lit("--__09", "4"),
        ],
        lines(&[
            "A       =                    1",
            "ABCDEFGH=                    2",
            "0-9_    =                    3",
            "--__09  =                    4",
        ]),
    ));
}

/// Names of nine characters, with lower case, and with an embedded blank are written in the
/// `HIERARCH` form, each a `Note`.
#[test]
fn names_in_the_hierarch_form() {
    run(&case(
        "HIERARCH names",
        vec![lit("NINECHARS", "1"), lit("lower", "2"), lit("A B", "3")],
        lines(&[
            "HIERARCH NINECHARS = 1",
            "HIERARCH lower = 2",
            "HIERARCH A B = 3",
        ]),
    )
    .found(&[(0, NOTE_TF), (1, NOTE_TF), (2, NOTE_TF)]));
}

/// A valued name the reader does not fold back from a `HIERARCH` record: of more than eight
/// characters it is `NotWritten`, `TargetFormat`, under both settings; of at most eight it is
/// `NotWritten`, `Conformance`, under `Strict`, and written in the name field under `Lenient`.
#[test]
fn names_the_reader_does_not_fold_back() {
    for conformance in [Strict, Lenient] {
        run(&case(
            &format!("over eight, {conformance:?}"),
            vec![lit("TOO  MANY", "1"), lit("A=BCDEFGHI", "2")],
            vec![],
        )
        .under(conformance)
        .found(&[(0, LOST_TF), (1, LOST_TF)])
        .rereads(vec![]));
    }
    run(
        &case("at most eight, Strict", vec![lit("a  b", "1")], vec![])
            .found(&[(0, LOST_CONF)])
            .rereads(vec![]),
    );
    run(&case(
        "at most eight, Lenient",
        vec![lit("a  b", "1")],
        lines(&["a  b    =                    1"]),
    )
    .under(Lenient)
    .found(&[(0, NONCONF)]));
}

/// A string under a `HIERARCH` name that fits its one record is written; one that does not is
/// `NotWritten` under `Strict`, with no `CONTINUE` record in the bytes, and the chain under
/// `Lenient`.
#[test]
fn a_hierarch_string_and_its_record() {
    run(&case(
        "fits",
        vec![string("ESO DET CHIP", &x(56))],
        vec![format!("HIERARCH ESO DET CHIP='{}'", x(56))],
    )
    .found(&[(0, NOTE_TF)]));
    run(&case(
        "does not fit, Strict",
        vec![string("ESO DET CHIP", &x(100))],
        vec![],
    )
    .found(&[(0, LOST_CONF)])
    .rereads(vec![]));
    run(&case(
        "does not fit, Lenient",
        vec![string("ESO DET CHIP", &x(100))],
        vec![
            format!("HIERARCH ESO DET CHIP = '{}&'", x(53)),
            format!("CONTINUE  '{}'", x(47)),
        ],
    )
    .under(Lenient)
    .found(&[(0, NOTE_TF), (0, NONCONF)]));
}

/// `NAXIS01`, `NAXIS0`, `PTYPE01` and `PV1_01` are left out under `Strict`, beside `TEMP01`
/// and `PV1_0`, which pass; `DATEFLAG = T` and a 69-character string under `DATEFLAG` are
/// both written under `Strict`, the string as a `CONTINUE` chain.
#[test]
fn reserved_roots_and_dateflag() {
    run(&case(
        "zero-led reserved roots",
        vec![
            lit("NAXIS01", "1"),
            lit("NAXIS0", "1"),
            lit("PTYPE01", "1"),
            lit("PV1_01", "1"),
            lit("TEMP01", "1"),
            lit("PV1_0", "1"),
        ],
        lines(&[
            "TEMP01  =                    1",
            "PV1_0   =                    1",
        ]),
    )
    .found(&[
        (0, LOST_CONF),
        (1, LOST_CONF),
        (2, LOST_CONF),
        (3, LOST_CONF),
    ])
    .rereads(vec![tl("TEMP01", "1", None), tl("PV1_0", "1", None)]));
    run(&case(
        "DATEFLAG",
        vec![lit("DATEFLAG", "T"), string("DATEFLAG", &x(69))],
        vec![
            "DATEFLAG=                    T".to_owned(),
            format!("DATEFLAG= '{}&'", x(67)),
            "CONTINUE  'xx'".to_owned(),
        ],
    )
    .found(&[(1, NOTE_TF)]));
}

// ------------------------------------------------------------------ the character set

/// 0x1F, 0x7F and a non-ASCII character in a name and in a value are `NotWritten`,
/// `TargetFormat`, under both settings, with nothing substituted; in a comment, `Strict` leaves
/// the comment alone out and `Lenient` writes it as UTF-8, with room counted in bytes.
#[test]
fn characters_outside_the_header_set() {
    for conformance in [Strict, Lenient] {
        for ch in ['\u{1f}', '\u{7f}', '\u{e9}'] {
            let what = format!("{ch:?}, {conformance:?}");
            run(&case(
                &format!("{what}, in a name and in a value"),
                vec![lit(&format!("A{ch}"), "1"), string("B", &format!("x{ch}"))],
                vec![],
            )
            .under(conformance)
            .found(&[(0, LOST_TF), (1, LOST_TF)])
            .rereads(vec![]));
        }
    }
    for ch in ['\u{1f}', '\u{7f}', '\u{e9}'] {
        run(&case(
            &format!("{ch:?} in a comment, Strict"),
            vec![string("K", "a").with_comment(&format!("x{ch}"))],
            lines(&["K       = 'a       '"]),
        )
        .found(&[(0, LOST_CONF)])
        .rereads(vec![ts("K", "a", None)]));
        let comment = format!("x{ch}");
        run(&case(
            &format!("{ch:?} in a comment, Lenient"),
            vec![string("K", "a").with_comment(&comment)],
            vec![format!("K       = 'a       ' / {comment}")],
        )
        .under(Lenient)
        .found(&[(0, NONCONF)]));
    }
    // Room is counted in bytes: thirty-two two-byte characters fill the 64 bytes beside
    // `K       = 'a' / `, and a thirty-third fits only beside the bare slash.
    let e = |n: usize| "\u{e9}".repeat(n);
    run(&case(
        "a comment filling its record in bytes",
        vec![string("K", "a").with_comment(&e(32))],
        vec![format!("K       = 'a' / {}", e(32))],
    )
    .under(Lenient)
    .padded(Natural)
    .found(&[(0, NONCONF)]));
    run(&case(
        "one character more",
        vec![string("K", "a").with_comment(&e(33))],
        vec![format!("K       = 'a'/{}", e(33))],
    )
    .under(Lenient)
    .padded(Natural)
    .found(&[(0, NONCONF)]));
}
