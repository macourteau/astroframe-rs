//! Criterion: *Commentary is commentary in both formats* — the reader's half, one hand-built
//! fixture per rule, each asserting the whole reported tuple: name, value, text and kind.
//!
//! FITS 4.0 §4.4.2.4 gives three names to commentary: `COMMENT`, `HISTORY` and the blank
//! name. A record under one of them has no value, whatever follows the name. The same keyword
//! in an XISF `FITSKeyword` element has an empty `value` and its text in `comment`, and is
//! reported the same way, so a commentary keyword is one thing read from either container.
//! Where `write` is on, the XISF fixtures are also described, written back and reread.

// The reading API exists under `read`, and each half below needs its format to build a
// fixture a reader accepts; without `read`, or with neither format, this file compiles to
// nothing.
#![cfg(all(feature = "read", any(feature = "fits", feature = "xisf")))]
#![forbid(unsafe_code)]

mod common;

use std::io::Cursor;

use astroframe::{Header, Keyword, Reader, ValueKind};

/// What a keyword reports, whole: a rule that moved one field and not another shows here.
type Reported<'a> = (&'a str, &'a str, Option<&'a str>, ValueKind);

fn reported(keyword: &Keyword) -> Reported<'_> {
    (
        keyword.name(),
        keyword.value(),
        keyword.comment(),
        keyword.value_kind(),
    )
}

fn first_header(bytes: Vec<u8>) -> Header {
    let mut reader = Reader::seekable(Cursor::new(bytes)).expect("construct");
    assert!(reader.next_image().expect("advance"), "a first image");
    reader.current_header().expect("the advanced position")
}

/// The keywords the fixture added, in file order: everything the image itself does not need.
fn added(header: &Header, structural: &[&str]) -> Vec<(String, String, Option<String>, ValueKind)> {
    header
        .keywords()
        .iter()
        .filter(|k| !structural.contains(&k.name()))
        .map(|k| {
            let (name, value, comment, kind) = reported(k);
            (
                name.to_owned(),
                value.to_owned(),
                comment.map(str::to_owned),
                kind,
            )
        })
        .collect()
}

fn commentary(name: &str, text: &str) -> (String, String, Option<String>, ValueKind) {
    (
        name.to_owned(),
        String::new(),
        Some(text.to_owned()),
        ValueKind::Commentary,
    )
}

#[cfg(feature = "fits")]
mod fits {
    use super::*;
    use common::{Hdu, file};

    const STRUCTURAL: &[&str] = &["SIMPLE", "BITPIX", "NAXIS", "NAXIS1", "NAXIS2"];

    fn header_with(cards: &[&[u8]]) -> Header {
        let mut hdu = Hdu::primary().image_2d(16, 2, 1);
        for card in cards {
            hdu = hdu.raw(card);
        }
        first_header(file(&[hdu.data_i16(&[1, 2])]))
    }

    /// A record under a commentary name is commentary **whatever follows the name**, `= `
    /// in bytes 9 and 10 included. Its value is empty and its text is bytes 9 to 80, trimmed
    /// at the end and nowhere else: the leading `= ` is text.
    #[test]
    fn a_fits_record_under_a_commentary_name_is_commentary_whatever_follows_the_name() {
        let header = header_with(&[
            b"COMMENT = 'x' / y",
            b"HISTORY = 'x' / y",
            b"        = 'x' / y",
            // A value indicator and nothing after it: the text is the indicator.
            b"COMMENT =",
            // Text no value parser accepts. It is not parsed, so it faults nothing.
            b"HISTORY = 'an unterminated string",
        ]);
        assert_eq!(
            added(&header, STRUCTURAL),
            vec![
                commentary("COMMENT", "= 'x' / y"),
                commentary("HISTORY", "= 'x' / y"),
                commentary("", "= 'x' / y"),
                commentary("COMMENT", "="),
                commentary("HISTORY", "= 'an unterminated string"),
            ]
        );
    }

    /// The rule is about three names. Under any other name `= ` in bytes 9 and 10 is the
    /// value indicator it always was, and the same bytes report a value and a comment.
    #[test]
    fn a_fits_record_under_any_other_name_keeps_its_value() {
        let header = header_with(&[b"OBSERVER= 'x' / y", b"COMMENTS= 'x' / y"]);
        let valued = |name: &str| {
            (
                name.to_owned(),
                "x".to_owned(),
                Some("y".to_owned()),
                ValueKind::CharacterString,
            )
        };
        assert_eq!(
            added(&header, STRUCTURAL),
            vec![valued("OBSERVER"), valued("COMMENTS")]
        );
    }

    /// Commentary without a value indicator reads as it always has, and a record that is
    /// blank from end to end still reports nothing.
    #[test]
    fn fits_commentary_without_a_value_indicator_is_unchanged() {
        let header = header_with(&[
            b"COMMENT   two leading blanks are text",
            b"",
            b"          a blank name with text",
        ]);
        assert_eq!(
            added(&header, STRUCTURAL),
            vec![
                commentary("COMMENT", "  two leading blanks are text"),
                commentary("", "  a blank name with text"),
            ]
        );
    }

    /// **An assembled `CONTINUE` string is not trimmed at the end of its chain.** Each
    /// record's string loses its own trailing blanks (§4.2.1.1) before its `&` is asked
    /// about, so the blanks ahead of an `&` are kept, and a chain whose remaining records add
    /// nothing ends in them. A single record could not report that string; a chain does.
    #[test]
    fn a_fits_continue_chain_is_not_trimmed_where_it_ends() {
        let header = header_with(&[b"LONGSTR = 'head  &'", b"CONTINUE  ''"]);
        let got = added(&header, STRUCTURAL);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            (got[0].0.as_str(), got[0].1.as_str(), got[0].3),
            ("LONGSTR", "head  ", ValueKind::CharacterString)
        );
    }

    /// FITS commentary written to XISF rereads as commentary, the same tuples in the same
    /// order, and no finding reports it `Altered`. A blank-named record crosses under
    /// `Lenient`; `Strict` leaves a blank-named XISF keyword out, a `NotWritten`.
    #[cfg(all(feature = "write", feature = "xisf"))]
    #[test]
    fn fits_commentary_written_to_xisf_rereads_as_commentary() {
        use astroframe::{
            Conformance, Document, Effect, Format, SampleSlice, Subject, WriteOptions,
        };
        let named: &[&[u8]] = &[
            b"COMMENT   a note",
            b"HISTORY   calibrated",
            b"COMMENT = 'x' / y",
            b"HISTORY",
        ];
        let blank: &[&[u8]] = &[b"COMMENT   a note", b"          under the blank name"];
        for (cards, conformance) in [
            (named, Conformance::Strict),
            (named, Conformance::Lenient),
            (blank, Conformance::Lenient),
        ] {
            let mut hdu = Hdu::primary().image_2d(8, 2, 1);
            for card in cards {
                hdu = hdu.raw(card);
            }
            let header = first_header(file(&[hdu.data_u8(&[1, 2])]));
            let read = added(&header, STRUCTURAL);
            assert!(
                read.iter().all(|k| k.3 == ValueKind::Commentary),
                "{read:?}"
            );
            let plan = WriteOptions::new(Format::Xisf)
                .with_conformance(conformance)
                .with_creation_time(std::time::UNIX_EPOCH)
                .plan(&Document::from_header(&header).expect("describes"));
            let altered = plan.report().findings().iter().any(|f| {
                f.effect() == Effect::Altered && matches!(f.subject(), Subject::Keyword(_))
            });
            assert!(!altered, "{conformance:?}: {}", plan.report());
            assert!(
                plan.metadata_lossless(),
                "{conformance:?}: {}",
                plan.report()
            );
            let mut writer = plan.sequential(Vec::new()).expect("opens");
            writer
                .write_image(SampleSlice::U8(&[1, 2]))
                .expect("writes");
            let bytes = writer.finish().expect("finishes").0;
            assert_eq!(
                added(&first_header(bytes), STRUCTURAL),
                read,
                "{conformance:?}"
            );
        }
    }
}

#[cfg(feature = "xisf")]
mod xisf {
    use super::*;
    use common::xisf::{Unit, le_u16};

    fn header_with(keywords: &str) -> Header {
        let template =
            format!(r#"<Image geometry="2:1:1" sampleFormat="UInt16" {{loc}}>{keywords}</Image>"#);
        first_header(Unit::new().attached(&template, le_u16(&[1, 2])).build())
    }

    /// A `COMMENT` or `HISTORY` keyword with an empty value is commentary. Its text is the
    /// `comment` attribute, and the empty text when the element has none.
    #[test]
    fn an_xisf_comment_or_history_keyword_with_an_empty_value_is_commentary() {
        let header = header_with(concat!(
            r#"<FITSKeyword name="HISTORY" value="" comment="stacked from 12 subs"/>"#,
            r#"<FITSKeyword name="HISTORY" value=""/>"#,
            r#"<FITSKeyword name="COMMENT" value="" comment="a note"/>"#,
            r#"<FITSKeyword name="COMMENT" value=""/>"#,
        ));
        assert_eq!(
            added(&header, &[]),
            vec![
                commentary("HISTORY", "stacked from 12 subs"),
                commentary("HISTORY", ""),
                commentary("COMMENT", "a note"),
                commentary("COMMENT", ""),
            ]
        );
    }

    /// A keyword with an empty `name` and an empty `value` is commentary by the same rule:
    /// it is the blank-named record.
    #[test]
    fn an_xisf_keyword_with_an_empty_name_and_an_empty_value_is_commentary() {
        let header = header_with(concat!(
            r#"<FITSKeyword name="" value="" comment="under the blank name"/>"#,
            r#"<FITSKeyword name="" value=""/>"#,
        ));
        assert_eq!(
            added(&header, &[]),
            vec![commentary("", "under the blank name"), commentary("", "")]
        );
    }

    /// "An empty value" is one test for all three names: the attribute is absent, empty, or
    /// ASCII blanks only.
    #[test]
    fn an_empty_xisf_value_is_absent_empty_or_ascii_blanks() {
        for name in ["COMMENT", "HISTORY", ""] {
            for value in ["", r#"value="""#, r#"value="   ""#] {
                let header = header_with(&format!(
                    r#"<FITSKeyword name="{name}" {value} comment="text"/>"#
                ));
                assert_eq!(
                    added(&header, &[]),
                    vec![commentary(name, "text")],
                    "name {name:?}, {value:?}"
                );
            }
        }
    }

    /// `value="''"` is the null string, which is a value. Under the three names it stays a
    /// valued keyword, as under every other name, and so does any value that is not empty.
    #[test]
    fn an_xisf_null_string_under_a_commentary_name_stays_a_valued_keyword() {
        for name in ["COMMENT", "HISTORY", ""] {
            let header = header_with(&format!(
                concat!(
                    r#"<FITSKeyword name="{name}" value="''" comment="text"/>"#,
                    r#"<FITSKeyword name="{name}" value="'x'" comment="text"/>"#,
                ),
                name = name
            ));
            let valued = |value: &str| {
                (
                    name.to_owned(),
                    value.to_owned(),
                    Some("text".to_owned()),
                    ValueKind::CharacterString,
                )
            };
            assert_eq!(
                added(&header, &[]),
                vec![valued(""), valued("x")],
                "name {name:?}"
            );
        }
    }

    /// A blank is the space, the character FITS pads a field with. A tab written as a
    /// character reference is a value of one character, and the keyword stays valued.
    #[test]
    fn an_xisf_value_holding_other_white_space_is_not_empty() {
        let header = header_with(r#"<FITSKeyword name="COMMENT" value="&#9;" comment="text"/>"#);
        let got = added(&header, &[]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            (got[0].0.as_str(), got[0].2.as_deref()),
            ("COMMENT", Some("text"))
        );
        assert_ne!(got[0].3, ValueKind::Commentary);
    }

    /// The rule is about three names. An empty value under any other name is not commentary.
    #[test]
    fn an_xisf_empty_value_under_any_other_name_is_not_commentary() {
        let header = header_with(r#"<FITSKeyword name="OBSERVER" value="" comment="text"/>"#);
        let got = added(&header, &[]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            (got[0].0.as_str(), got[0].1.as_str(), got[0].2.as_deref()),
            ("OBSERVER", "", Some("text"))
        );
        assert_ne!(got[0].3, ValueKind::Commentary);
    }

    /// The writer's half: a commentary keyword read from a hand-built unit, described and
    /// written back to XISF under `conformance`, rereads as the same tuple.
    #[cfg(feature = "write")]
    fn written_back(keywords: &str, conformance: astroframe::Conformance) {
        use astroframe::{Document, Format, SampleSlice, WriteOptions};
        let header = header_with(keywords);
        let read = added(&header, &[]);
        let document = Document::from_header(&header).expect("describes");
        let options = WriteOptions::new(Format::Xisf)
            .with_conformance(conformance)
            .with_creation_time(std::time::UNIX_EPOCH);
        let plan = options.plan(&document);
        assert!(plan.is_lossless(), "{keywords}: {}", plan.report());
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        writer
            .write_image(SampleSlice::U16(&[1, 2]))
            .expect("writes");
        let bytes = writer.finish().expect("finishes").0;
        assert_eq!(added(&first_header(bytes), &[]), read, "{keywords}");
    }

    /// `HISTORY` with an empty value and a `comment` attribute: read as commentary whose text
    /// is the attribute, and written back to XISF as the same tuple.
    #[cfg(feature = "write")]
    #[test]
    fn history_with_an_empty_value_and_a_comment_is_written_back_as_itself() {
        let keyword = r#"<FITSKeyword name="HISTORY" value="" comment="stacked from 12 subs"/>"#;
        assert_eq!(
            added(&header_with(keyword), &[]),
            vec![commentary("HISTORY", "stacked from 12 subs")]
        );
        for conformance in [
            astroframe::Conformance::Strict,
            astroframe::Conformance::Lenient,
        ] {
            written_back(keyword, conformance);
        }
    }

    /// `HISTORY` with an empty value and no `comment` attribute: commentary of the empty text,
    /// written back as the same tuple.
    #[cfg(feature = "write")]
    #[test]
    fn history_with_an_empty_value_and_no_comment_is_written_back_as_itself() {
        let keyword = r#"<FITSKeyword name="HISTORY" value=""/>"#;
        assert_eq!(
            added(&header_with(keyword), &[]),
            vec![commentary("HISTORY", "")]
        );
        for conformance in [
            astroframe::Conformance::Strict,
            astroframe::Conformance::Lenient,
        ] {
            written_back(keyword, conformance);
        }
    }

    /// An empty `name` and an empty `value`: commentary under the blank name, written back
    /// under `Lenient` as the same tuple. `Strict` leaves a blank-named XISF keyword out.
    #[cfg(feature = "write")]
    #[test]
    fn a_blank_named_keyword_is_written_back_as_itself_under_lenient() {
        let keyword = r#"<FITSKeyword name="" value="" comment="under the blank name"/>"#;
        assert_eq!(
            added(&header_with(keyword), &[]),
            vec![commentary("", "under the blank name")]
        );
        written_back(keyword, astroframe::Conformance::Lenient);
    }

    /// **An assembled `CONTINUE` string is not trimmed at the end of its chain**, here as in
    /// a FITS header: the blanks ahead of an `&` are kept, and a chain whose remaining
    /// records add nothing ends in them.
    #[test]
    fn an_xisf_continue_chain_is_not_trimmed_where_it_ends() {
        let header = header_with(concat!(
            r#"<FITSKeyword name="LONGSTR" value="'head  &amp;'" comment=""/>"#,
            r#"<FITSKeyword name="CONTINUE" value="''" comment=""/>"#,
        ));
        let got = added(&header, &[]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            (got[0].0.as_str(), got[0].1.as_str(), got[0].3),
            ("LONGSTR", "head  ", ValueKind::CharacterString)
        );
    }
}
