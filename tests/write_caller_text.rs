//! Criterion *No caller text changes the structure of the output*: under both conformance
//! values, text that could open, close or add a record is placed in each text field of a
//! keyword, and the output parses to the stated items only.
//!
//! For a FITS card the fields are the name, a string value, a bare value, a comment and
//! commentary text, and the payloads are those § Hardening names: a byte outside 0x20 to 0x7E,
//! a quote that ends the string early, a bare value holding ` / ` or a second value, the names
//! `END`, `SIMPLE`, `XTENSION` and `CONTINUE`, with markup and white space beside them. Each
//! unit writes the keyword between two sentinels and asserts on the bytes that the header is
//! the mandatory cards, the records of the keyword, the closing sentinel and one `END`, with
//! the data unit where the geometry puts it. `fitsrs` reads every file as one image of the
//! stated sample, and where `read` is on, this crate's reader rereads the sentinels around the
//! keyword and nothing else: the keyword as stated, or a finding on it.

#![cfg(feature = "write")]

mod common;

#[cfg(feature = "fits")]
mod fits {
    use std::time::{Duration, UNIX_EPOCH};

    use astroframe::{
        Cause, Conformance, Document, Effect, Format, ImageSpec, Keyword, SampleFormat,
        SampleSlice, WriteOptions, WritePlan,
    };

    use super::common::appendix_a::assert_every_record_parses;
    use super::common::independent::assert_fitsrs_reads;
    use super::common::roundtrip::Native;

    /// Text that could alter the structure of a header, field by field.
    const ANYWHERE: [&str; 16] = [
        "'",
        "a'b",
        "a' / c",
        "/",
        "a / b",
        "END",
        "END     ",
        "SIMPLE  =                    T",
        "<a href='x'>&amp;</a>",
        "<!-- c --><?pi?>",
        " lead",
        "trail ",
        "a\tb",
        "a\nb",
        "a\rb",
        "\u{0}\u{1f}\u{7f}\u{e9}\u{fffd}",
    ];

    const NAMES: [&str; 12] = [
        "END", "SIMPLE", "XTENSION", "CONTINUE", "BITPIX", "NAXIS1", "A'B", "A/B", "A=B", "<A>",
        "A B", "A\u{0}B",
    ];

    const BARE: [&str; 10] = [
        "1 / 2", "1 2", "T F", "'x'", "1'2", "1 = 2", "(1, 2) 3", "END", "1\t", "\u{1f}1",
    ];

    /// One keyword with its text in one field, named by the field and the text.
    fn keywords() -> Vec<(String, Keyword)> {
        let mut out = Vec::new();
        let named = |field: &str, text: &str| format!("{field} {text:?}");
        for text in ANYWHERE.iter().chain(&NAMES) {
            out.push((named("name", text), Keyword::literal(text, "1")));
            out.push((
                named("commentary name", text),
                Keyword::commentary(text, "x"),
            ));
        }
        for text in ANYWHERE {
            out.push((named("string value", text), Keyword::string("KEY", text)));
            out.push((
                named("string value before a comment", text),
                Keyword::string("KEY", text).with_comment("c"),
            ));
            out.push((
                named("comment", text),
                Keyword::string("KEY", "v").with_comment(text),
            ));
            out.push((
                named("comment of a bare value", text),
                Keyword::literal("KEY", "1").with_comment(text),
            ));
            for name in ["COMMENT", "HISTORY", ""] {
                out.push((
                    named(&format!("{name:?} commentary text"), text),
                    Keyword::commentary(name, text),
                ));
            }
            // At the length where a string splits, so each text also meets a `CONTINUE` cut.
            out.push((
                named("string value across a split", text),
                Keyword::string("KEY", &format!("{}{text}", "x".repeat(64))),
            ));
        }
        for text in ANYWHERE.iter().chain(&BARE) {
            out.push((named("bare value", text), Keyword::literal("KEY", text)));
        }
        out
    }

    fn plan(keyword: &Keyword, conformance: Conformance) -> WritePlan {
        let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::I16).expect("sizes");
        let list = spec.keywords_mut();
        list.push(Keyword::literal("BEFORE", "1"));
        list.push(keyword.clone());
        list.push(Keyword::literal("AFTER", "2"));
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        WriteOptions::new(Format::Fits)
            .with_creation_time(time)
            .with_conformance(conformance)
            .plan(&Document::from(spec))
    }

    /// The header is the five mandatory cards, `BEFORE`, the keyword's records, `AFTER` and one
    /// `END`, the rest of its block blank, and the data unit is the next block.
    fn assert_structure(bytes: &[u8], what: &str) {
        let record = |r: usize| &bytes[80 * r..80 * r + 80];
        let at = |name: &[u8]| {
            (0..bytes.len() / 80)
                .filter(|&r| record(r).starts_with(name))
                .collect::<Vec<_>>()
        };
        let ends = at(b"END     ");
        assert_eq!(ends.len(), 1, "{what}: END records at {ends:?}");
        let end = ends[0];
        assert!(record(end)[3..].iter().all(|&b| b == b' '), "{what}: END");
        assert_eq!(at(b"BEFORE  = "), [5], "{what}: BEFORE");
        assert_eq!(at(b"AFTER   = "), [end - 1], "{what}: AFTER");
        assert_eq!(at(b"SIMPLE  = "), [0], "{what}: SIMPLE");
        assert!(at(b"XTENSION").is_empty(), "{what}: an XTENSION record");
        let data = (end / 36 + 1) * 2880;
        assert!(
            bytes[80 * (end + 1)..data].iter().all(|&b| b == b' '),
            "{what}: the header fill"
        );
        assert_eq!(bytes.len(), data + 2880, "{what}: one data block");
        assert_eq!(
            bytes[data..data + 2],
            (-2i16).to_be_bytes(),
            "{what}: the sample"
        );
    }

    /// Under both settings, every keyword: a refused plan writes nothing, and every file
    /// written holds the stated items only.
    #[test]
    fn no_caller_text_changes_the_structure_of_a_fits_header() {
        let keywords = keywords();
        let mut written = 0;
        for conformance in [Conformance::Strict, Conformance::Lenient] {
            for (case, keyword) in &keywords {
                let plan = plan(keyword, conformance);
                let what = format!("{conformance:?}, {case}\n{}", plan.report());
                assert!(!plan.is_refused(), "{what}");
                let lost = plan.report().findings().iter().any(|f| {
                    f.position() == Some(1)
                        && (matches!(f.effect(), Effect::NotWritten | Effect::Altered)
                            || f.cause() == Some(Cause::WriterOwned))
                });
                let mut writer = plan.sequential(Vec::new()).expect("opens");
                writer.write_image(SampleSlice::I16(&[-2])).expect("writes");
                let bytes = writer.finish().expect("finishes").0;
                assert_structure(&bytes, &what);
                if conformance == Conformance::Strict {
                    assert_every_record_parses(&bytes, &what);
                }
                assert_fitsrs_reads(&bytes, &[Some(Native::I16(vec![-2]))], &what);
                reread(&bytes, keyword, lost, &what);
                written += 1;
            }
        }
        assert_eq!(written, 2 * keywords.len());
    }

    /// The reread holds `BEFORE`, then the keyword as stated unless a finding says it was not
    /// written, was altered or is the writer's own (an agreeing copy of a mandatory card is
    /// not written), then `AFTER`, and nothing else.
    #[cfg(feature = "read")]
    fn reread(bytes: &[u8], keyword: &Keyword, lost: bool, what: &str) {
        use super::common::roundtrip::{tuple, tuples};
        let mut reader =
            astroframe::Reader::sequential(std::io::Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"), "{what}");
        let header = reader.current_header().expect("a header");
        let got = tuples(header.keywords().iter().skip(5));
        assert_eq!(
            got.first(),
            Some(&tuple(&Keyword::literal("BEFORE", "1"))),
            "{what}"
        );
        assert_eq!(
            got.last(),
            Some(&tuple(&Keyword::literal("AFTER", "2"))),
            "{what}"
        );
        let between = &got[1..got.len() - 1];
        let mandatory = tuples(header.keywords().iter().take(5));
        if !lost {
            // An agreeing copy of a mandatory card is that card.
            let as_card = between.is_empty() && mandatory.contains(&tuple(keyword));
            assert!(
                as_card || between == [tuple(keyword)],
                "{what}: the keyword rereads apart: {between:?}"
            );
        } else {
            // What survives a loss is the keyword's own remainder, never another item.
            for t in between {
                assert_eq!(
                    t.0,
                    keyword.name(),
                    "{what}: an item the keyword did not state"
                );
            }
        }
    }

    #[cfg(not(feature = "read"))]
    fn reread(_: &[u8], _: &Keyword, _: bool, _: &str) {}
}
