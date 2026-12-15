//! FITS to FITS copies: a file built byte by byte below is read, described with the header
//! constructors, written to FITS with nothing supplied by the caller or a converter, and
//! reread. Criterion 45, *Metadata crosses verbatim where the target holds it*, for FITS; the
//! closure of § Writing FITS for conforming sources; and criterion 58, *A same-format copy
//! drops nothing but the listed exceptions*, on a fixture holding the FITS rows of the rules
//! `Conformance` moves.

#![cfg(all(feature = "read", feature = "write", feature = "fits"))]

mod common;

use std::io::Cursor;
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Conformance, Document, Effect, Format, Header, Reader, Samples, ValueKind, WriteOptions,
    WritePlan,
};
use common::roundtrip::{Native, Tuple, assert_same_samples, fits_pair, tuples};
use common::{Hdu, file};

/// The names the writer owns on an image HDU: a copy's are the writer's cards, not the
/// caller's.
const OWNED: [&str; 13] = [
    "SIMPLE", "XTENSION", "BITPIX", "NAXIS", "NAXIS1", "NAXIS2", "NAXIS3", "PCOUNT", "GCOUNT",
    "EXTEND", "BSCALE", "BZERO", "END",
];

/// Every position of `bytes`: its header and its samples.
fn read(bytes: &[u8]) -> Vec<(Header, Samples)> {
    let mut reader = Reader::seekable(Cursor::new(bytes.to_vec())).expect("reads");
    let mut out = Vec::new();
    while reader.next_image().expect("walks") {
        let header = reader.current_header().expect("a header");
        let samples = reader.read_samples().expect("samples");
        out.push((header, samples));
    }
    out
}

/// The plan of a copy of every position of `source` to FITS under `conformance`, and the
/// file it writes from the source's own samples.
fn copy(source: &[u8], conformance: Conformance) -> (WritePlan, Vec<u8>) {
    let positions = read(source);
    let mut document = Document::new();
    for (header, _) in &positions {
        document.push_header(header).expect("a decodable position");
    }
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let options = WriteOptions::new(Format::Fits)
        .with_creation_time(time)
        .with_conformance(conformance);
    let plan = options.plan(&document);
    assert!(!plan.is_refused(), "{}", plan.report());
    let mut writer = options
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens");
    for (_, samples) in &positions {
        writer.write_image(samples.as_slice()).expect("writes");
    }
    let (bytes, report) = writer.finish().expect("finishes");
    common::appendix_a::assert_conforming_fits_parses(&bytes, &report, "the copy");
    (plan, bytes)
}

/// The tuples a header reports, the owned names left out.
fn kept(header: &Header) -> Vec<Tuple> {
    tuples(
        header
            .keywords()
            .iter()
            .filter(|k| !OWNED.contains(&k.name())),
    )
}

/// The copy rereads position by position as the source: the keywords the writer does not own
/// as the same tuples in order, the scaling pair by bits, and every sample by bits.
fn assert_rereads_as_the_source(source: &[u8], copy: &[u8]) {
    let (before, after) = (read(source), read(copy));
    assert_eq!(after.len(), before.len(), "the positions");
    for (i, ((h0, s0), (h1, s1))) in before.iter().zip(&after).enumerate() {
        assert_eq!(kept(h1), kept(h0), "position {i}: the keywords");
        assert_eq!(
            fits_pair(h1.scaling()),
            fits_pair(h0.scaling()),
            "position {i}"
        );
        assert_eq!(h1.sample_format(), h0.sample_format(), "position {i}");
        assert_same_samples(Native::from(s1), Native::from(s0), &format!("position {i}"));
    }
}

/// Criterion 45 for FITS: everything a header reports crosses untouched but the writer-owned
/// keywords, with nothing supplied: strings padded and not, literals in their own spelling, an
/// absent, an empty and a bare-slash comment, a `CONTINUE` chain with its comment, a `HIERARCH`
/// name, the three commentary names, duplicates, and the Table 11 pair of unsigned samples.
#[test]
fn a_fits_copy_crosses_everything_but_the_owned_keywords() {
    let source = file(&[Hdu::primary()
        .image_2d(16, 2, 2)
        .unsigned_convention(16)
        .card("OBJECT", "'M31     '")
        .card_with_comment("EXPTIME", "300.0", "[s] exposure")
        .card("RATIO", "3.0E2")
        .raw(b"EMPTYC  = 'a' /")
        .raw(b"BARE    = 1/tight")
        .card("OBJECT", "'M31'")
        .raw(b"LONG    = 'abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmno&'")
        .raw(b"CONTINUE  'pqrstuvwxyz' / the long one")
        .raw(b"HIERARCH ESO DET CHIP = 'CCD-1' / the chip")
        .commentary("HISTORY", "calibrated")
        .commentary("COMMENT", "a note")
        .raw(b"        blank-name commentary")
        .card("DATE-OBS", "'2026-01-01T00:00:00'")
        .data_i16(&[-32768, -1, 0, 32767])]);
    let (plan, bytes) = copy(&source, Conformance::Strict);
    let losses: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| matches!(f.effect(), Effect::NotWritten | Effect::Altered))
        .collect();
    assert!(losses.is_empty(), "{}", plan.report());
    assert_rereads_as_the_source(&source, &bytes);
}

/// The closure for conforming sources: a keyword the writer does not own, read from a record
/// of the standard's grammar, rereads from the written file as the same tuple, a comment that
/// fitted its source record beside a bare slash included. The one loss precedes the writer:
/// `' '` and `''` are one tuple to the reader.
#[test]
fn closure_for_conforming_sources() {
    let c = |n: usize| "c".repeat(n);
    let records: Vec<String> = vec![
        format!("N       = 1/{}", c(68)),
        format!("K       = 'abc'/{}", c(64)),
        format!("KP      = 'abc     '/{}", c(59)),
        format!("F       =                    T /{}", c(48)),
        format!("HIERARCH ESO A B = 1/{}", c(59)),
        format!("COMMENT {}", c(72)),
        format!("HISTORY {}", c(72)),
        format!("        {}", c(72)),
        "S1      = ' '".to_owned(),
        "S0      = ''".to_owned(),
        "Q       = 'O''Brien' / quoted".to_owned(),
        "E       = 1.5E-7 /".to_owned(),
        "D       = 1.5D-7".to_owned(),
        "Z       = (1, 2)".to_owned(),
    ];
    let mut hdu = Hdu::primary().image_2d(8, 1, 1);
    for record in &records {
        hdu = hdu.raw(record.as_bytes());
    }
    let source = file(&[hdu.data_u8(&[7])]);
    let header = &read(&source)[0].0;
    let one = |name: &str| {
        header
            .keywords()
            .iter()
            .find(|k| k.name() == name)
            .map(|k| (k.value().to_owned(), k.value_kind()))
    };
    assert_eq!(one("S1"), Some((String::new(), ValueKind::CharacterString)));
    assert_eq!(
        one("S1"),
        one("S0"),
        "' ' and '' are one tuple to the reader"
    );
    let (plan, bytes) = copy(&source, Conformance::Strict);
    let losses: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| matches!(f.effect(), Effect::NotWritten | Effect::Altered))
        .collect();
    assert!(losses.is_empty(), "{}", plan.report());
    assert_rereads_as_the_source(&source, &bytes);
}

/// Criterion 58, for FITS: a file holding the FITS rows of the rules `Conformance` moves, as
/// records the reader accepts, copied FITS to FITS under `Lenient`. The plan is not refused,
/// no keyword is `NotWritten` or `Altered`, and the copy rereads as the source.
#[test]
fn a_lenient_fits_copy_of_every_moved_rule_drops_nothing() {
    let x = |n: usize| "x".repeat(n);
    let rules: Vec<String> = vec![
        "NAXIS01 =                    1".into(),
        "NAXIS0  =                    1".into(),
        "PTYPE01 =                    1".into(),
        "PV1_01  =                    1".into(),
        "PV01_1  =                    1".into(),
        "PTYPE1  = 'x       '".into(),
        "PSCAL1  =                  1.0".into(),
        "PZERO1  =                  0.0".into(),
        "GROUPS  =                    F".into(),
        "TFIELDS =                    1".into(),
        "TFORM1  = 'J       '".into(),
        "THEAP   =                    0".into(),
        "TDMAX1  =                    1".into(),
        "ZIMAGE  =                    T".into(),
        "ZTILE1  =                    1".into(),
        "ZBLANK  =                    1".into(),
        "TIMEDEL =                  1.0".into(),
        "TIMEOFFS=                  1.0".into(),
        "TIMEPIXR=                  0.5".into(),
        "OBJECT  =                   42".into(),
        "EXTNAME =                    T".into(),
        "DATAMAX = 'n/a     '".into(),
        "BLANK   = '5       '".into(),
        "EXTNAME x".into(),
        "TCRVL1  = 'x       '".into(),
        "OBJECT  = M31".into(),
        "a  b    =                    1".into(),
        "note    x".into(),
        "FOO     =               1.0e-5".into(),
        "FOO     =           2026-01-01".into(),
        "FOO     =                  1'2".into(),
        format!("OBJECT  = '{}&'", x(67)),
        format!("CONTINUE  '{}'", x(33)),
        format!("OBJECT  = '{}&'", x(67)),
        "CONTINUE  'xx'".into(),
        format!("HIERARCH LONGER NAME = '{}&'", x(54)),
        format!("CONTINUE  '{}'", x(46)),
        "PLAIN   =                    1".into(),
        "CONTINUE  plain".into(),
    ];
    let mut primary = Hdu::primary().image_2d(16, 2, 1);
    for record in &rules {
        primary = primary.raw(record.as_bytes());
    }
    let extension = Hdu::extension("IMAGE")
        .image_2d(-32, 2, 1)
        .card("PCOUNT", "0")
        .card("GCOUNT", "1")
        .card("BLOCKED", "T")
        .card("BLANK", "5")
        .data_f32(&[1.5, -0.0]);
    let source = file(&[primary.data_i16(&[1, -2]), extension]);
    let positions = read(&source);
    assert_eq!(positions.len(), 2);
    // Every rule reaches the description: 39 records, three of them `CONTINUE` pieces.
    assert_eq!(kept(&positions[0].0).len(), 36);
    let (plan, bytes) = copy(&source, Conformance::Lenient);
    let losses: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| matches!(f.effect(), Effect::NotWritten | Effect::Altered))
        .collect();
    assert!(losses.is_empty(), "{}", plan.report());
    assert!(
        !plan.report().is_conforming(),
        "the rules are non-conforming"
    );
    assert_rereads_as_the_source(&source, &bytes);
}

/// A `copy_lenient` reproducer: a name outside the keyword alphabet in
/// the name field, beside a comment its 80-byte record holds and the `HIERARCH` record of the
/// same name does not. `Lenient` keeps the name-field form, so the copy rereads as the source;
/// `Strict` keeps the `HIERARCH` form, and the comment alone is not written.
#[test]
fn a_lenient_copy_keeps_the_name_field_form_where_hierarch_drops_the_comment() {
    let comment = format!("CCD-1' / the chip{}HISTORY calibr", " ".repeat(38));
    let record = format!("ET CHIP = /{comment}");
    assert_eq!(record.len(), 80);
    let source = file(&[Hdu::primary()
        .image_2d(8, 1, 1)
        .raw(record.as_bytes())
        .data_u8(&[7])]);
    let (plan, bytes) = copy(&source, Conformance::Lenient);
    let losses: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| matches!(f.effect(), Effect::NotWritten | Effect::Altered))
        .collect();
    assert!(losses.is_empty(), "{}", plan.report());
    assert!(
        !plan.report().is_conforming(),
        "the name field holds a blank"
    );
    assert_rereads_as_the_source(&source, &bytes);

    let (plan, bytes) = copy(&source, Conformance::Strict);
    let effects: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .map(|f| (f.effect(), f.cause()))
        .collect();
    assert_eq!(
        effects,
        [(Effect::NotWritten, Some(astroframe::Cause::TargetFormat))]
    );
    let written = &read(&bytes)[0].0;
    let chip = written.keyword("ET CHIP").expect("the keyword");
    assert_eq!(chip.comment(), None);
    assert!(
        bytes
            .chunks(80)
            .any(|r| r.starts_with(b"HIERARCH ET CHIP = ")),
        "Strict writes the HIERARCH form"
    );
}

/// The other `copy_lenient` reproducer: the reader consults the first `BLANK` alone, so a
/// later one whose value no integer lexes is an ordinary keyword. `Lenient` writes it, and the
/// copy rereads as the source; `Strict` holds it to its type, as any reserved keyword.
#[test]
fn a_later_blank_the_reader_does_not_consult_is_an_ordinary_keyword() {
    let source = file(&[Hdu::primary()
        .image_2d(16, 2, 1)
        .card("BLANK", "5")
        .raw(b"BLANK   =                    5                        *")
        .data_i16(&[1, -2])]);
    let effects = |plan: &WritePlan| -> Vec<_> {
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.position() == Some(6))
            .map(|f| (f.effect(), f.cause()))
            .collect()
    };
    let (plan, bytes) = copy(&source, Conformance::Lenient);
    assert_eq!(
        effects(&plan),
        [(Effect::NonConforming, Some(astroframe::Cause::Conformance))]
    );
    assert_rereads_as_the_source(&source, &bytes);
    let (plan, _) = copy(&source, Conformance::Strict);
    assert_eq!(
        effects(&plan),
        [(Effect::NotWritten, Some(astroframe::Cause::Conformance))]
    );
}
