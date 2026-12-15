//! Every row of the tables of § Conformance, graded once each, and the §7.1 baseline-encoder
//! claim graded whole.
//!
//! The four tables of *Rules the setting moves* are one list of rows (`fits_rows` and
//! `xisf_written::rows`), and three tests run over it: under the default options, which are
//! `Strict` and not set here, each row has its `Conformance` finding, the written bytes lack
//! the item (for an image attribute the plan is refused and the sink is never called), and the
//! report conforms; under `Lenient` each row is written, with one `NonConforming` finding and
//! no other of its cause, and the item rereads as stated; and a test counts the rows each
//! table has against the rows it should have. *Rules the setting does not move* is a second
//! list (`unmoved_rows`) whose findings are the same under both values, and a document whose
//! `Strict` plan has no `Conformance` finding is the same bytes under both.
//!
//! The FITS target's rules are also graded with their wording (the section that forbids the
//! item and the setting that writes it) in `fits_target`, where `Lenient` is graded with the
//! reader behaviour that reads it back. The `xisf_written` module grades the named `Strict`
//! cases of the scalar-text table and each `Refused` image-attribute row at every opener. The
//! `baseline` module is XISF §7.1: one test for each of the encoder's eight abilities, under
//! `Strict`, and the scalar-property ability as text.
//!
//! Where `read` is on, every unit written here also passes the criterion 27 check, so it
//! rereads as the plan says. Without it, the same tests grade the plan and the bytes alone.

#![cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]

mod common;

use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Cause, Conformance, Document, Effect, Finding, Format, ImageSpec, Keyword, SampleFormat,
    Samples, Subject, WriteOptions, WritePlan,
};

use common::sinks::Recording;

type Shape = (Effect, Option<Cause>);

const LOST_CONF: Shape = (Effect::NotWritten, Some(Cause::Conformance));
#[cfg(feature = "fits")]
const NONCONF: Shape = (Effect::NonConforming, Some(Cause::Conformance));
const LOST_TF: Shape = (Effect::NotWritten, Some(Cause::TargetFormat));
#[cfg(feature = "fits")]
const NOTE_TF: Shape = (Effect::Note, Some(Cause::TargetFormat));
const ALTERED_TF: Shape = (Effect::Altered, Some(Cause::TargetFormat));
const LOST_WO: Shape = (Effect::NotWritten, Some(Cause::WriterOwned));
const LOST_INVALID: Shape = (Effect::NotWritten, Some(Cause::Invalid));
const REFUSED_TF: Shape = (Effect::Refused, Some(Cause::TargetFormat));

fn lit(name: &str, text: &str) -> Keyword {
    Keyword::literal(name, text)
}

fn string(name: &str, value: &str) -> Keyword {
    Keyword::string(name, value)
}

fn commentary(name: &str, text: &str) -> Keyword {
    Keyword::commentary(name, text)
}

fn image(format: SampleFormat) -> ImageSpec {
    ImageSpec::new(4, 3, 1, format).expect("sizes")
}

/// Whether the build writes `target`: a plan for a target it lacks is refused whatever the
/// document, so a row of that target has no case there.
fn built(target: Format) -> bool {
    let (fits, xisf) = (cfg!(feature = "fits"), cfg!(feature = "xisf"));
    if target == Format::Fits { fits } else { xisf }
}

/// The options a test that compares bytes states, with every setting the plan reads at its
/// default: `Strict`, in particular, is not set.
fn options(target: Format) -> WriteOptions {
    WriteOptions::new(target).with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
}

fn lenient(target: Format) -> WriteOptions {
    options(target).with_conformance(Conformance::Lenient)
}

/// Zero samples in the format of `spec`, for the formats the rows use.
fn zeros(spec: &ImageSpec) -> Samples {
    let n = (spec.width() * spec.height() * spec.channels()) as usize;
    match spec.sample_format() {
        SampleFormat::U8 => Samples::U8(vec![0; n]),
        SampleFormat::U16 => Samples::U16(vec![0; n]),
        SampleFormat::F32 => Samples::F32(vec![0.0; n]),
        other => panic!("no zero samples for {other:?}"),
    }
}

/// The unit `document` writes under `options`, as zero samples. Where the build reads, it is
/// the unit of criterion 27 *The query and the write agree*: reread and graded against the plan.
#[cfg(feature = "read")]
fn written(options: &WriteOptions, document: &Document, what: &str) -> Vec<u8> {
    use common::roundtrip::Native;
    let plan = options.plan(document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    let samples: Vec<Native> = plan
        .document()
        .images()
        .iter()
        .map(|s| Native::from(zeros(s)))
        .collect();
    common::agree::assert_query_and_write_agree(options, document, &samples, what)
}

#[cfg(not(feature = "read"))]
fn written(options: &WriteOptions, document: &Document, what: &str) -> Vec<u8> {
    let plan = options.plan(document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    let planned = plan.document().clone();
    let mut writer = plan.sequential(Vec::new()).expect("opens");
    for spec in planned.images() {
        writer.write_image(zeros(spec).as_slice()).expect("writes");
    }
    let bytes = writer.finish().expect("finishes").0;
    #[cfg(feature = "xisf")]
    if options.format == Format::Xisf {
        common::xml::assert_xisf_header_parses(&bytes, &planned, what);
    }
    bytes
}

/// The header text of an XISF unit.
#[cfg(feature = "xisf")]
fn xisf_header(bytes: &[u8]) -> &str {
    let length = u32::from_le_bytes(bytes[8..12].try_into().expect("a length")) as usize;
    std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8")
}

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    count(bytes, needle) > 0
}

fn count(bytes: &[u8], needle: &[u8]) -> usize {
    bytes.windows(needle.len()).filter(|w| *w == needle).count()
}

/// A finding with what places it: effect, cause, subject, image and position.
type Key = (Shape, String, Option<usize>, Option<usize>);

fn key(f: &Finding) -> Key {
    (
        (f.effect(), f.cause()),
        format!("{:?}", f.subject()),
        f.image(),
        f.position(),
    )
}

/// The findings about an item of the document: a keyword, a property, a list of properties or
/// an image attribute. The generated notes of the `Metadata` element are about none.
fn about_items(plan: &WritePlan) -> Vec<Key> {
    plan.report()
        .findings()
        .iter()
        .filter(|f| {
            matches!(
                f.subject(),
                Subject::Keyword(_)
                    | Subject::Property(_)
                    | Subject::Properties
                    | Subject::Attribute(_)
            )
        })
        .map(key)
        .collect()
}

fn conformance_findings(plan: &WritePlan) -> Vec<&Finding> {
    plan.report()
        .findings()
        .iter()
        .filter(|f| f.cause() == Some(Cause::Conformance))
        .collect()
}

// ------------------------------------------------------------------ the rows

/// The four tables of § Conformance → Rules the setting moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Table {
    FitsKeyword,
    XisfKeyword,
    XisfProperty,
    XisfAttribute,
}

impl Table {
    const ALL: [Table; 4] = [
        Table::FitsKeyword,
        Table::XisfKeyword,
        Table::XisfProperty,
        Table::XisfAttribute,
    ];

    /// How many rows the table has.
    fn rows(self) -> usize {
        match self {
            Table::FitsKeyword => 11,
            Table::XisfKeyword => 8,
            Table::XisfProperty => 12,
            Table::XisfAttribute => 7,
        }
    }

    fn target(self) -> Format {
        match self {
            Table::FitsKeyword => Format::Fits,
            _ => Format::Xisf,
        }
    }

    /// Under `Strict` an attribute outside its rules refuses the plan, where a keyword or a
    /// property is left out.
    fn refuses(self) -> bool {
        self == Table::XisfAttribute
    }
}

/// What a row's item is in the bytes of a unit.
#[derive(Debug)]
enum Item {
    /// A FITS record whose name field is the name.
    #[cfg(feature = "fits")]
    Record(&'static str),
    /// A FITS record of that name holding the text: `Strict` keeps the record, and the part
    /// that is outside the specification is the text.
    #[cfg(feature = "fits")]
    Part(&'static str, String),
    Text(String),
    /// The text, this many times over.
    #[cfg(feature = "xisf")]
    Count(String, usize),
    /// What the item is is the absence of the text, which `Lenient` writes and `Strict` never
    /// reaches: its plan is refused.
    #[cfg(feature = "xisf")]
    Absent(&'static str),
}

/// Whether a FITS unit holds a record whose name field is `name`.
#[cfg(feature = "fits")]
fn has_record(bytes: &[u8], name: &str) -> bool {
    let field = format!("{name:<8}");
    bytes
        .as_chunks::<80>()
        .0
        .iter()
        .any(|r| r.starts_with(field.as_bytes()))
}

impl Item {
    fn is_written(&self, bytes: &[u8]) -> bool {
        match self {
            #[cfg(feature = "fits")]
            Item::Record(name) => has_record(bytes, name),
            #[cfg(feature = "fits")]
            Item::Part(name, text) => has_record(bytes, name) && contains(bytes, text.as_bytes()),
            Item::Text(text) => contains(bytes, text.as_bytes()),
            #[cfg(feature = "xisf")]
            Item::Count(text, n) => count(bytes, text.as_bytes()) >= *n,
            #[cfg(feature = "xisf")]
            Item::Absent(text) => !contains(bytes, text.as_bytes()),
        }
    }
}

struct Row {
    table: Table,
    /// The row's place in its table, from 0.
    row: usize,
    what: String,
    document: Document,
    item: Item,
    /// `Lenient` also reports a difference finding for the item, so it does not reread as
    /// stated and criterion 27 names what differs.
    altered: bool,
}

fn rows() -> Vec<Row> {
    let mut rows = fits_rows();
    rows.extend(xisf_rows());
    rows.retain(|r| built(r.table.target()));
    rows
}

#[cfg(feature = "fits")]
fn fits_rows() -> Vec<Row> {
    fits_target::moved_rules()
        .into_iter()
        .map(|m| Row {
            table: Table::FitsKeyword,
            row: m.row,
            document: fits_target::document(m.format, &m.keywords, m.extension),
            what: m.rule.to_owned(),
            item: m.item,
            altered: m.lenient.is_some(),
        })
        .collect()
}

#[cfg(not(feature = "fits"))]
fn fits_rows() -> Vec<Row> {
    Vec::new()
}

#[cfg(feature = "xisf")]
fn xisf_rows() -> Vec<Row> {
    xisf_written::rows()
}

#[cfg(not(feature = "xisf"))]
fn xisf_rows() -> Vec<Row> {
    Vec::new()
}

/// Criterion 51 on one row: the default plan has the row's finding, the bytes lack the item (a
/// refused plan writes no file), and the report conforms.
fn check_strict(row: &Row) {
    let what = format!("{:?} {}: {}", row.table, row.row, row.what);
    let target = row.table.target();
    let options = options(target);
    assert_eq!(
        options.conformance,
        Conformance::Strict,
        "{what}: the default"
    );
    let plan = options.plan(&row.document);
    let found = conformance_findings(&plan);
    let want = if row.table.refuses() {
        Effect::Refused
    } else {
        Effect::NotWritten
    };
    assert!(!found.is_empty(), "{what}: {}", plan.report());
    assert!(
        found.iter().all(|f| f.effect() == want),
        "{what}: {}",
        plan.report()
    );
    assert!(plan.report().is_conforming(), "{what}");
    assert_eq!(
        plan.is_refused(),
        row.table.refuses(),
        "{what}: {}",
        plan.report()
    );
    if plan.is_refused() {
        let (sink, log) = Recording::new();
        assert!(plan.sequential(sink).is_err(), "{what}");
        assert!(log.borrow().calls.is_empty(), "{what}: the sink saw a call");
        return;
    }
    let bytes = written(&options, &row.document, &what);
    assert!(!row.item.is_written(&bytes), "{what}: the item is written");
    #[cfg(feature = "fits")]
    if let Item::Part(name, _) = &row.item {
        assert!(has_record(&bytes, name), "{what}: the keyword stands");
    }
}

/// Criterion 52 on one row: the plan under `Lenient` is not refused, holds one `NonConforming`
/// finding and no other of its cause, writes the item, and the item rereads as stated.
fn check_lenient(row: &Row) {
    let what = format!("{:?} {}: {}", row.table, row.row, row.what);
    let options = lenient(row.table.target());
    let plan = options.plan(&row.document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    let found = conformance_findings(&plan);
    assert_eq!(found.len(), 1, "{what}: {}", plan.report());
    assert_eq!(found[0].effect(), Effect::NonConforming, "{what}");
    assert!(!plan.report().is_conforming(), "{what}");
    let bytes = written(&options, &row.document, &what);
    assert!(
        row.item.is_written(&bytes),
        "{what}: the item is not written"
    );
    if !row.altered {
        assert_rereads_as_stated(&plan, &bytes, &what);
    }
}

/// The reread of `bytes` has no difference at an item a `NonConforming` finding is about:
/// attribute floats are compared by their bits in the comparator.
#[cfg(feature = "read")]
fn assert_rereads_as_stated(plan: &WritePlan, bytes: &[u8], what: &str) {
    use common::roundtrip::{Address, Native, diff_fits, diff_xisf};
    let samples: Vec<Native> = plan
        .document()
        .images()
        .iter()
        .map(|s| Native::from(zeros(s)))
        .collect();
    let reports = plan.report().images();
    let diff = match plan.report().target() {
        Format::Fits => diff_fits(plan.document(), reports, bytes, &samples),
        _ => diff_xisf(plan.document(), reports, bytes, &samples),
    };
    let nonconforming = plan
        .report()
        .findings()
        .iter()
        .filter(|f| f.effect() == Effect::NonConforming);
    for f in nonconforming {
        for d in &diff {
            let at = match (&d.address, f.subject()) {
                (Address::Attribute(i, name), Subject::Attribute(a)) => {
                    f.image() == Some(*i) && a == *name
                }
                (Address::Keyword(scope, position), Subject::Keyword(_)) => {
                    f.image() == *scope && f.position() == Some(*position)
                }
                (Address::Property(scope, position), Subject::Property(_)) => {
                    f.image() == *scope && f.position() == Some(*position)
                }
                (Address::Property(scope, _), Subject::Properties) => f.image() == *scope,
                _ => false,
            };
            assert!(!at, "{what}: the item rereads otherwise: {}", d.what);
        }
    }
}

#[cfg(not(feature = "read"))]
fn assert_rereads_as_stated(_: &WritePlan, _: &[u8], _: &str) {}

/// Criterion 51, *`Strict` is the default and writes nothing the rules forbid*, on every row
/// of the four tables.
#[test]
fn strict_is_the_default_and_writes_nothing_the_rules_forbid() {
    for row in rows() {
        check_strict(&row);
    }
}

/// Criterion 52, *`Lenient` writes each row and the reader reads it back*, on the same rows.
#[test]
fn lenient_writes_each_row_and_the_reader_reads_it_back() {
    for row in rows() {
        check_lenient(&row);
    }
}

/// Each table has a case for each of its rows, so a row added to a table fails here until it is
/// graded.
#[test]
fn every_row_of_the_four_tables_has_a_case() {
    let rows = rows();
    for table in Table::ALL.into_iter().filter(|t| built(t.target())) {
        for row in 0..table.rows() {
            assert!(
                rows.iter().any(|r| r.table == table && r.row == row),
                "{table:?} row {row} has no case"
            );
        }
        assert!(
            rows.iter()
                .all(|r| r.table != table || r.row < table.rows()),
            "{table:?} has a case for a row it does not have"
        );
    }
}

/// The rules the setting moves on a FITS target, each under both values: the `Strict` finding
/// (`NotWritten`, `Conformance`, worded with the section that forbids the item and the setting
/// that writes it) and the `Lenient` one (written as given, `NonConforming`, worded with the
/// reader behaviour that reads it back), and the rules no setting moves beside them.
#[cfg(feature = "fits")]
mod fits_target {
    use super::*;

    /// One document of one image holding `keywords`, behind a first image when `extension`.
    pub(super) fn document(
        format: SampleFormat,
        keywords: &[Keyword],
        extension: bool,
    ) -> Document {
        let mut spec = image(format);
        spec.keywords_mut().extend_from_slice(keywords);
        if extension {
            let mut document = Document::from(image(SampleFormat::U16));
            document.push(spec);
            document
        } else {
            Document::from(spec)
        }
    }

    /// The plan of `document` under `conformance`.
    fn plan(
        conformance: Conformance,
        format: SampleFormat,
        keywords: &[Keyword],
        extension: bool,
    ) -> WritePlan {
        WriteOptions::new(Format::Fits)
            .with_conformance(conformance)
            .plan(&document(format, keywords, extension))
    }

    /// The findings on the last keyword of the last image, with their details.
    fn last(plan: &WritePlan) -> Vec<(Shape, String)> {
        let image = plan.document().images().len() - 1;
        let position = plan.document().images()[image].keywords().len() - 1;
        plan.report()
            .findings()
            .iter()
            .filter(|f| {
                matches!(f.subject(), Subject::Keyword(_))
                    && f.image() == Some(image)
                    && f.position() == Some(position)
            })
            .map(|f| ((f.effect(), f.cause()), f.detail().to_owned()))
            .collect()
    }

    /// A rule the setting moves: under `Strict` the item, or the part named, is `NotWritten`,
    /// `Conformance`, with the `Strict` wording; under `Lenient` it is written as given with one
    /// `NonConforming` finding, after the difference finding `lenient` names if any.
    pub(super) struct Moved {
        /// The row of the first table of § Conformance → Rules the setting moves, from 0.
        pub(super) row: usize,
        pub(super) rule: &'static str,
        pub(super) keywords: Vec<Keyword>,
        pub(super) format: SampleFormat,
        pub(super) extension: bool,
        /// The section the `Strict` detail cites.
        section: &'static str,
        /// The difference finding under `Lenient`, before the `NonConforming` one.
        pub(super) lenient: Option<Shape>,
        pub(super) item: Item,
    }

    fn moved(
        row: usize,
        rule: &'static str,
        keywords: Vec<Keyword>,
        section: &'static str,
        item: Item,
    ) -> Moved {
        Moved {
            row,
            rule,
            keywords,
            format: SampleFormat::U16,
            extension: false,
            section,
            lenient: None,
            item,
        }
    }

    fn record(name: &'static str) -> Item {
        Item::Record(name)
    }

    fn text(text: &str) -> Item {
        Item::Text(text.to_owned())
    }

    /// Every case of the first table, in its order: its row, then what the item is in the bytes.
    pub(super) fn moved_rules() -> Vec<Moved> {
        let long = "x".repeat(100);
        let fffd = "\u{fffd}".repeat(30);
        vec![
            moved(
                0,
                "zero-led NAXIS01",
                vec![lit("NAXIS01", "1")],
                "§4.1.2.1",
                record("NAXIS01"),
            ),
            moved(
                0,
                "zero-led NAXIS0",
                vec![lit("NAXIS0", "1")],
                "§4.1.2.1",
                record("NAXIS0"),
            ),
            moved(
                0,
                "zero-led PTYPE01",
                vec![lit("PTYPE01", "1")],
                "§4.1.2.1",
                record("PTYPE01"),
            ),
            moved(
                0,
                "zero-led PV1_01",
                vec![lit("PV1_01", "1")],
                "§8.2",
                record("PV1_01"),
            ),
            moved(
                0,
                "zero-led PV01_1",
                vec![lit("PV01_1", "1")],
                "§8.2",
                record("PV01_1"),
            ),
            Moved {
                extension: true,
                ..moved(
                    1,
                    "BLOCKED in an extension",
                    vec![lit("BLOCKED", "T")],
                    "§7.1.2",
                    record("BLOCKED"),
                )
            },
            moved(
                1,
                "PTYPEn",
                vec![string("PTYPE1", "x")],
                "§6",
                record("PTYPE1"),
            ),
            moved(
                1,
                "PSCALn",
                vec![lit("PSCAL1", "1.0")],
                "§6",
                record("PSCAL1"),
            ),
            moved(
                1,
                "PZEROn",
                vec![lit("PZERO1", "0.0")],
                "§6",
                record("PZERO1"),
            ),
            moved(
                1,
                "GROUPS not T",
                vec![lit("GROUPS", "F")],
                "§6",
                record("GROUPS"),
            ),
            moved(
                1,
                "TFIELDS",
                vec![lit("TFIELDS", "1")],
                "§7.2",
                record("TFIELDS"),
            ),
            moved(
                1,
                "TFORMn",
                vec![string("TFORM1", "J")],
                "§7.2",
                record("TFORM1"),
            ),
            moved(1, "THEAP", vec![lit("THEAP", "0")], "§7.2", record("THEAP")),
            moved(
                1,
                "TDMAXn",
                vec![lit("TDMAX1", "1")],
                "§7.2",
                record("TDMAX1"),
            ),
            moved(
                1,
                "ZIMAGE",
                vec![lit("ZIMAGE", "T")],
                "§10",
                record("ZIMAGE"),
            ),
            moved(
                1,
                "ZTILEn",
                vec![lit("ZTILE1", "1")],
                "§10",
                record("ZTILE1"),
            ),
            moved(
                1,
                "ZBLANK",
                vec![lit("ZBLANK", "1")],
                "§10",
                record("ZBLANK"),
            ),
            moved(
                1,
                "TIMEDEL",
                vec![lit("TIMEDEL", "1.0")],
                "§9.4.1",
                record("TIMEDEL"),
            ),
            moved(
                1,
                "TIMEOFFS",
                vec![lit("TIMEOFFS", "1.0")],
                "§9.4.1",
                record("TIMEOFFS"),
            ),
            moved(
                1,
                "TIMEPIXR",
                vec![lit("TIMEPIXR", "0.5")],
                "§9.4.1",
                record("TIMEPIXR"),
            ),
            Moved {
                format: SampleFormat::F32,
                ..moved(
                    1,
                    "BLANK beside float samples",
                    vec![lit("BLANK", "5")],
                    "§4.4.2.5",
                    record("BLANK"),
                )
            },
            moved(
                2,
                "OBJECT = 42",
                vec![lit("OBJECT", "42")],
                "§4.4.2",
                record("OBJECT"),
            ),
            moved(
                2,
                "EXTNAME = T",
                vec![lit("EXTNAME", "T")],
                "§4.4.2",
                record("EXTNAME"),
            ),
            moved(
                2,
                "DATAMAX = 'n/a'",
                vec![string("DATAMAX", "n/a")],
                "§4.4.2",
                record("DATAMAX"),
            ),
            moved(
                2,
                "a quoted BLANK",
                vec![string("BLANK", "5")],
                "§4.4.2",
                record("BLANK"),
            ),
            moved(
                2,
                "commentary named EXTNAME",
                vec![commentary("EXTNAME", "x")],
                "§4.4.2",
                record("EXTNAME"),
            ),
            moved(
                2,
                "a table-form WCS real as text",
                vec![string("TCRVL1", "x")],
                "§4.4.2",
                record("TCRVL1"),
            ),
            moved(
                2,
                "OBJECT as a bare token",
                vec![lit("OBJECT", "M31")],
                "§4.4.2",
                record("OBJECT"),
            ),
            moved(
                3,
                "a valued name in the name field",
                vec![lit("a  b", "1")],
                "§4.1.2.1",
                record("a  b"),
            ),
            moved(
                3,
                "a valued name with =",
                vec![lit("x=y", "1")],
                "§4.1.2.1",
                record("x=y"),
            ),
            moved(
                4,
                "commentary under a lower-case name",
                vec![commentary("note", "x")],
                "§4.1.2.1",
                record("note"),
            ),
            moved(
                5,
                "a lower-case exponent",
                vec![lit("FOO", "1.0e-5")],
                "§4.2",
                record("FOO"),
            ),
            moved(
                5,
                "an unquoted date",
                vec![lit("FOO", "2026-01-01")],
                "§4.2",
                record("FOO"),
            ),
            Moved {
                lenient: Some(LOST_TF),
                ..moved(
                    5,
                    "a bare value whose comment the split breaks",
                    vec![lit("FOO", "1'2").with_comment("c")],
                    "§4.2",
                    record("FOO"),
                )
            },
            moved(
                6,
                "a comment outside 0x20 to 0x7E",
                vec![lit("FOO", "1").with_comment("é")],
                "§3.2",
                Item::Part("FOO", "é".to_owned()),
            ),
            moved(
                6,
                "a control character in a comment",
                vec![lit("FOO", "1").with_comment("a\u{7}b")],
                "§3.2",
                Item::Part("FOO", "a\u{7}b".to_owned()),
            ),
            moved(
                7,
                "commentary outside 0x20 to 0x7E",
                vec![commentary("HISTORY", "é")],
                "§3.2",
                text("é"),
            ),
            moved(
                7,
                "commentary outside 0x20 to 0x7E under another name",
                vec![commentary("NOTE", "é")],
                "§3.2",
                text("é"),
            ),
            Moved {
                lenient: Some(ALTERED_TF),
                ..moved(
                    7,
                    "U+FFFD commentary grown past 72 bytes",
                    vec![commentary("HISTORY", &fffd)],
                    "§3.2",
                    text("\u{fffd}"),
                )
            },
            Moved {
                lenient: Some(NOTE_TF),
                ..moved(
                    8,
                    "a standard string that needs a chain",
                    vec![string("OBJECT", &long)],
                    "§4.2.1.2",
                    record("OBJECT"),
                )
            },
            Moved {
                lenient: Some(NOTE_TF),
                ..moved(
                    8,
                    "a 69-character OBJECT",
                    vec![string("OBJECT", &"x".repeat(69))],
                    "§4.2.1.2",
                    record("OBJECT"),
                )
            },
            Moved {
                lenient: Some(NOTE_TF),
                ..moved(
                    9,
                    "a HIERARCH string too long for its record",
                    vec![string("LONGER NAME", &long)],
                    "§4.2.1.2",
                    text("LONGER NAME"),
                )
            },
            moved(
                10,
                "an orphan CONTINUE",
                vec![commentary("CONTINUE", "x")],
                "§4.2.1.2",
                record("CONTINUE"),
            ),
        ]
    }

    #[test]
    fn each_rule_the_setting_moves_under_both_values() {
        for rule in &moved_rules() {
            let strict = plan(
                Conformance::Strict,
                rule.format,
                &rule.keywords,
                rule.extension,
            );
            let found = last(&strict);
            assert_eq!(found.len(), 1, "{}: {}", rule.rule, strict.report());
            let (shape, detail) = &found[0];
            assert_eq!(*shape, LOST_CONF, "{}: {}", rule.rule, strict.report());
            assert!(detail.contains(rule.section), "{}: {detail}", rule.rule);
            assert!(
                detail.ends_with(
                    "; set `WriteOptions::conformance` to `Conformance::Lenient` to write it as given"
                ),
                "{}: {detail}",
                rule.rule
            );
            assert!(strict.report().is_conforming());

            let lenient = plan(
                Conformance::Lenient,
                rule.format,
                &rule.keywords,
                rule.extension,
            );
            let found = last(&lenient);
            let shapes: Vec<Shape> = found.iter().map(|(shape, _)| *shape).collect();
            let want: Vec<Shape> = rule.lenient.into_iter().chain([NONCONF]).collect();
            assert_eq!(shapes, want, "{}: {}", rule.rule, lenient.report());
            let (_, detail) = found.last().expect("the NonConforming finding");
            assert!(
                detail.contains(
                    "written as given because `WriteOptions::conformance` is `Conformance::Lenient`"
                ),
                "{}: {detail}",
                rule.rule
            );
            assert!(!lenient.report().is_conforming(), "{}", rule.rule);
        }
    }

    /// A part of an item outside the specification under `Strict`: the keyword is written and the
    /// part alone is `NotWritten`, `Conformance`. The comment of a string under a standard keyword
    /// that only a chain carries, and a comment outside 0x20 to 0x7E, are such parts; never
    /// transliterated.
    #[test]
    fn a_part_outside_the_specification_is_left_out_alone_under_strict() {
        let parts = [
            // One record holds the string and not its comment; a `CONTINUE  ''` record would.
            string("OBJECT", &"x".repeat(20)).with_comment(&"c".repeat(60)),
            lit("FOO", "1").with_comment("é"),
            string("OBJECT", "M31").with_comment("é"),
            lit("BITPIX", "16").with_comment("\u{fffd}"),
        ];
        for keyword in parts {
            let strict = plan(
                Conformance::Strict,
                SampleFormat::U16,
                std::slice::from_ref(&keyword),
                false,
            );
            let found = last(&strict);
            assert_eq!(found.len(), 1, "{keyword:?}");
            let (shape, detail) = &found[0];
            assert_eq!(*shape, LOST_CONF, "{keyword:?}");
            assert!(detail.contains("comment"), "{detail}");
            // The keyword stands: what it rereads as differs only by the comment.
            assert!(strict.samples_lossless());
        }
    }

    /// Under `Lenient` a comment that holds U+FFFD and fits no record as UTF-8 is not truncated:
    /// the comment alone is `NotWritten`, `TargetFormat`, and since it is not written it is no
    /// `NonConforming`.
    #[test]
    fn a_comment_grown_past_every_record_is_not_written_under_lenient() {
        let comment = "\u{fffd}".repeat(25);
        let keyword = lit("FOO", "1").with_comment(&comment);
        for conformance in [Conformance::Strict, Conformance::Lenient] {
            let plan = plan(
                conformance,
                SampleFormat::U16,
                std::slice::from_ref(&keyword),
                false,
            );
            let shapes: Vec<_> = last(&plan).into_iter().map(|(s, _)| s).collect();
            assert_eq!(shapes, [LOST_TF], "{conformance:?}");
        }
    }

    /// A rule no setting moves outranks one the setting moves: the item has the same finding under
    /// both values, `TargetFormat`, and no `Conformance` finding.
    #[test]
    fn a_rule_no_setting_moves_outranks_one_it_moves() {
        for keyword in [
            // Outside the name alphabet and no form: the name-field fallback does not hold it.
            lit("lower case name=x", "1"),
            // A value of no form beside a type contradiction.
            lit("OBJECT", "a / b"),
            // Non-ASCII text in a value, under a typed name.
            string("OBJECT", "é"),
            // Commentary that would read as a value, under a name outside the alphabet.
            commentary("note", "= x"),
            // An orphan that would continue.
            commentary("BLANK", "'x'"),
        ] {
            for conformance in [Conformance::Strict, Conformance::Lenient] {
                let plan = plan(
                    conformance,
                    SampleFormat::U16,
                    std::slice::from_ref(&keyword),
                    false,
                );
                let shapes: Vec<_> = last(&plan).into_iter().map(|(s, _)| s).collect();
                assert_eq!(shapes, [LOST_TF], "{keyword:?} {conformance:?}");
            }
        }
    }

    /// Where a conforming form holds the item, both values write it: a `HIERARCH` record for a
    /// lower-case name is a `Note` under both, and no `Conformance` finding under either.
    #[test]
    fn lenient_departs_only_where_strict_reports_a_loss() {
        for keyword in [
            lit("lower", "1"),
            string("Pixel size", "a"),
            string("FOO", &"x".repeat(200)),
        ] {
            let strict = plan(
                Conformance::Strict,
                SampleFormat::U16,
                std::slice::from_ref(&keyword),
                false,
            );
            let lenient = plan(
                Conformance::Lenient,
                SampleFormat::U16,
                std::slice::from_ref(&keyword),
                false,
            );
            let shapes = |plan: &WritePlan| -> Vec<Shape> {
                last(plan).into_iter().map(|(s, _)| s).collect()
            };
            assert_eq!(shapes(&strict), [NOTE_TF], "{keyword:?}");
            assert_eq!(shapes(&strict), shapes(&lenient), "{keyword:?}");
            assert!(lenient.report().is_conforming());
        }
    }

    /// Losslessness and conformance are independent: a document whose only non-conforming item is
    /// a lower-case exponent is `metadata_lossless()` and not `is_conforming()` under `Lenient`, and
    /// the reverse under `Strict`.
    #[test]
    fn losslessness_and_conformance_are_independent() {
        let keywords = [lit("FOO", "1.0e-5")];
        let lenient = plan(Conformance::Lenient, SampleFormat::U16, &keywords, false);
        assert!(lenient.metadata_lossless(), "{}", lenient.report());
        assert!(!lenient.report().is_conforming(), "{}", lenient.report());
        let strict = plan(Conformance::Strict, SampleFormat::U16, &keywords, false);
        assert!(strict.report().is_conforming(), "{}", strict.report());
        assert!(!strict.metadata_lossless(), "{}", strict.report());
    }
}

/// The setting's two constants, as every `Strict` detail with cause `Conformance` spells them.
/// They are built from the field and the variant, which the code names: renaming either fails
/// to compile here, and a message left behind fails below.
fn constants() -> (String, String) {
    // Reading the field: a rename of `WriteOptions::conformance` does not compile.
    let options = WriteOptions::new(Format::Fits);
    assert_eq!(options.conformance, Conformance::Strict);
    let field = "conformance";
    // Naming the variant: a rename of `Conformance::Lenient` does not compile, and its `Debug`
    // spelling is what the detail must carry.
    let variant = format!("{:?}", Conformance::Lenient);
    (
        format!("`WriteOptions::{field}`"),
        format!("`Conformance::{variant}`"),
    )
}

/// The `detail()` of every `Strict` finding with cause `Conformance` names the setting and the
/// value that lifts it, over the rules of this file and over seeded documents and options on
/// each built target.
#[test]
fn every_strict_conformance_detail_names_the_setting_and_the_value() {
    let (setting, value) = constants();
    assert_eq!(setting, "`WriteOptions::conformance`");
    assert_eq!(value, "`Conformance::Lenient`");
    let mut checked = 0;
    let mut grade = |plan: &WritePlan, what: &str| {
        for f in plan.report().findings() {
            if f.cause() == Some(Cause::Conformance) {
                checked += 1;
                let detail = f.detail();
                assert!(
                    detail.contains(&setting) && detail.contains(&value),
                    "{what}: {f}"
                );
            }
        }
    };
    for seed in 0..2_000 {
        let case = common::generate::case(seed);
        let mut options = case.options;
        options.conformance = Conformance::Strict;
        grade(&options.plan(&case.document), &format!("seed {seed}"));
    }
    for keyword in [
        lit("FOO", "1.0e-5"),
        lit("NAXIS01", "1"),
        string("BLANK", "5"),
    ] {
        let mut spec = image(SampleFormat::U16);
        spec.keywords_mut().push(keyword);
        let plan = WriteOptions::new(Format::Fits).plan(&Document::from(spec));
        grade(&plan, "a rule of this file");
    }
    assert!(checked > 0);
}

/// The named `Strict` cases on an XISF target, and the same constants in each detail.
#[cfg(feature = "xisf")]
mod xisf_target {
    use super::*;
    use std::sync::Arc;

    fn with_uuid(uuid: &str) -> WritePlan {
        let mut spec = image(SampleFormat::U16);
        spec.uuid = Some(Arc::from(uuid));
        WriteOptions::new(Format::Xisf).plan(&Document::from(spec))
    }

    fn refusals(plan: &WritePlan) -> Vec<(Shape, String)> {
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.effect() == Effect::Refused)
            .map(|f| ((f.effect(), f.cause()), format!("{:?}", f.subject())))
            .collect()
    }

    /// The control: a canonical lower-case version 4 `uuid` with variant 8 is written.
    #[test]
    fn a_canonical_version_4_uuid_is_written() {
        let plan = with_uuid("123e4567-e89b-42d3-a456-426614174000");
        assert!(refusals(&plan).is_empty(), "{}", plan.report());
    }

    /// When the first `Refused` finding is a `Strict` one with cause `Conformance`, the error
    /// every opener returns names the setting and the value that lifts it.
    #[test]
    fn an_openers_error_names_the_setting_that_lifts_the_refusal() {
        let (setting, value) = constants();
        let plan = || with_uuid("123e4567-e89b-12d3-a456-426614174000");
        let path = std::env::temp_dir().join(format!(
            "astroframe-conformance-opener-{}.xisf",
            std::process::id()
        ));
        let errors = [
            plan().sequential(Vec::new()).map(drop),
            plan().seekable(std::io::Cursor::new(Vec::new())).map(drop),
            plan().create(&path).map(drop),
        ];
        assert!(!path.exists());
        for error in errors {
            let text = error.expect_err("refused").to_string();
            assert!(text.contains(&setting) && text.contains(&value), "{text}");
        }
    }

    /// A `uuid` in canonical lower-case layout whose version digit is 1 is `Refused`,
    /// `Conformance`.
    #[test]
    fn a_version_1_uuid_is_refused() {
        let plan = with_uuid("123e4567-e89b-12d3-a456-426614174000");
        assert_eq!(
            refusals(&plan),
            [(
                (Effect::Refused, Some(Cause::Conformance)),
                format!("{:?}", Subject::Attribute("uuid"))
            )],
            "{}",
            plan.report()
        );
    }

    /// A `uuid` in canonical lower-case layout, version digit 4, whose variant digit is `c` is
    /// `Refused`, `Conformance`.
    #[test]
    fn a_variant_c_uuid_is_refused() {
        let plan = with_uuid("123e4567-e89b-42d3-c456-426614174000");
        assert_eq!(
            refusals(&plan),
            [(
                (Effect::Refused, Some(Cause::Conformance)),
                format!("{:?}", Subject::Attribute("uuid"))
            )],
            "{}",
            plan.report()
        );
        let (setting, value) = constants();
        let detail = plan
            .report()
            .findings()
            .iter()
            .find(|f| f.effect() == Effect::Refused);
        let detail = detail.expect("the refusal").detail();
        assert!(
            detail.contains(&setting) && detail.contains(&value),
            "{detail}"
        );
    }
}

#[cfg(feature = "xisf")]
mod xisf_written {
    use super::*;
    use astroframe::{
        BlockBytes, BlockDimensions, ByteOrder, Cfa, ColorSpace, DeclineClass, ImageType,
        Orientation, Property, PropertyType, Resolution, ResolutionUnit, SampleRange,
    };
    use std::sync::Arc;

    fn options(conformance: Conformance) -> WriteOptions {
        super::options(Format::Xisf).with_conformance(conformance)
    }

    /// The header text of the unit `document` writes under `conformance`, after the criterion 27
    /// check where the build reads.
    fn written(document: &Document, conformance: Conformance) -> String {
        let bytes = super::written(&options(conformance), document, "a conformance row");
        xisf_header(&bytes).to_owned()
    }

    fn u8_image() -> ImageSpec {
        ImageSpec::new(2, 1, 1, SampleFormat::U8).expect("sizes")
    }

    fn with_keywords(keywords: Vec<Keyword>) -> Document {
        let mut spec = u8_image();
        spec.keywords_mut().extend(keywords);
        Document::from(spec)
    }

    fn with_properties(properties: Vec<Property>) -> Document {
        let mut spec = u8_image();
        spec.properties_mut().extend(properties);
        Document::from(spec)
    }

    fn with_image(set: impl FnOnce(&mut ImageSpec)) -> Document {
        let mut spec = u8_image();
        set(&mut spec);
        Document::from(spec)
    }

    fn effects(plan: &WritePlan) -> Vec<Shape> {
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.subject() != Subject::Document)
            .map(|f| (f.effect(), f.cause()))
            .collect()
    }

    /// The XISF rows of the last three tables: the document, and what the item is in the
    /// unit's bytes. Each carries its row of its table, from 0, so *every row has a case* holds
    /// the list to the tables.
    pub(super) fn rows() -> Vec<Row> {
        let p = Property::new;
        let mut repeated_id = with_image(|s| s.id = Some(Arc::from("same")));
        repeated_id.push(with_image(|s| s.id = Some(Arc::from("same"))).images()[0].clone());
        let mut metadata = Document::from(u8_image());
        metadata
            .properties_mut()
            .push(p("Observation:Object:Name", PropertyType::String, "M31"));
        let mut defined = Document::from(u8_image());
        defined
            .properties_mut()
            .push(p("XISF:Title", PropertyType::Int32, "5"));
        let odd = astroframe::DisplayChannels {
            red_gray: f64::NAN,
            green: -f64::NAN,
            blue: f64::NEG_INFINITY,
            lightness: f64::INFINITY,
        };
        let block = |ty: PropertyType, data: &[u8]| {
            Property::block(
                "P:B",
                ty,
                BlockBytes::new(
                    data.to_vec(),
                    BlockDimensions::Unspecified,
                    ByteOrder::Little,
                ),
            )
        };
        let keyword = |row, what: &str, keywords, snippet: &str| {
            (
                Table::XisfKeyword,
                row,
                what.to_owned(),
                with_keywords(keywords),
                Item::Text(snippet.to_owned()),
            )
        };
        let property = |row, what: &str, document, item: Item| {
            (Table::XisfProperty, row, what.to_owned(), document, item)
        };
        let attribute = |row, what: &str, document, item: Item| {
            (Table::XisfAttribute, row, what.to_owned(), document, item)
        };
        let text = |s: &str| Item::Text(s.to_owned());
        let cases = vec![
            keyword(
                0,
                "B-1614",
                vec![lit("low.er", "1")],
                r#"name="low.er" value="1""#,
            ),
            keyword(
                1,
                "B-1617",
                vec![lit("CTYPE01", "1")],
                r#"name="CTYPE01" value="1""#,
            ),
            keyword(
                2,
                "B-1620",
                vec![commentary("", "text")],
                r#"<FITSKeyword name="" value="" comment="text"/>"#,
            ),
            keyword(
                3,
                "B-1623",
                vec![string("KEY", "caf\u{e9}").with_comment("\u{e9}")],
                "name=\"KEY\" value=\"'caf\u{e9}'\" comment=\"\u{e9}\"",
            ),
            keyword(
                4,
                "a comment outside 0x20 to 0x7E",
                vec![lit("KEY", "1").with_comment("\u{e9}")],
                "comment=\"\u{e9}\"",
            ),
            keyword(
                4,
                "commentary outside 0x20 to 0x7E",
                vec![commentary("HISTORY", "\u{e9}")],
                "name=\"HISTORY\" value=\"\" comment=\"\u{e9}\"",
            ),
            keyword(
                5,
                "B-1627",
                vec![lit("KEY", "not a value")],
                r#"value="not a value""#,
            ),
            keyword(
                6,
                "B-1630",
                vec![lit("COMMENT", "5").with_comment("c")],
                r#"<FITSKeyword name="COMMENT" value="5" comment="c"/>"#,
            ),
            keyword(
                7,
                "B-1633",
                vec![commentary("CONTINUE", "text")],
                r#"<FITSKeyword name="CONTINUE" value="" comment="text"/>"#,
            ),
            property(
                0,
                "B-1636",
                metadata,
                text(
                    r#"<Property id="Observation:Object:Name" type="String">M31</Property></Metadata>"#,
                ),
            ),
            property(
                1,
                "B-1638",
                defined,
                text(r#"<Property id="XISF:Title" type="Int32" value="5"/></Metadata>"#),
            ),
            property(
                2,
                "B-1640",
                with_properties(vec![p("Instrument:Camera:Gain", PropertyType::Int32, "3")]),
                text(r#"<Property id="Instrument:Camera:Gain" type="Int32" value="3"/>"#),
            ),
            property(
                3,
                "B-1642",
                with_properties(vec![p("1 bad id", PropertyType::String, "x")]),
                text(r#"<Property id="1 bad id" type="String">x</Property>"#),
            ),
            property(
                4,
                "B-1644",
                with_properties(vec![
                    p("P:X", PropertyType::String, "1"),
                    p("P:X", PropertyType::String, "2"),
                ]),
                text(
                    r#"<Property id="P:X" type="String">1</Property><Property id="P:X" type="String">2</Property>"#,
                ),
            ),
            property(
                5,
                "B-1646",
                with_properties(vec![p("P:I", PropertyType::Int8, "300")]),
                text(r#"<Property id="P:I" type="Int8" value="300"/>"#),
            ),
            property(
                6,
                "B-1648",
                with_properties(vec![p("P:V", PropertyType::UI8Vector, "1 2 3")]),
                text(r#"<Property id="P:V" type="UI8Vector" value="1 2 3"/>"#),
            ),
            property(
                7,
                "raw bytes under a scalar",
                with_properties(vec![block(PropertyType::Int32, &[1, 2, 3, 4])]),
                text(r#"<Property id="P:B" type="Int32""#),
            ),
            property(
                8,
                "a String block that is not UTF-8",
                with_properties(vec![block(PropertyType::String, &[0xff, 0xfe])]),
                text(r#"<Property id="P:B" type="String""#),
            ),
            property(
                8,
                "a String block holding 0x00",
                with_properties(vec![block(PropertyType::String, b"a\0")]),
                text(r#"<Property id="P:B" type="String""#),
            ),
            property(
                9,
                "a zero-length block under a scalar",
                with_properties(vec![block(PropertyType::Int32, &[])]),
                text(r#"<Property id="P:B" type="Int32""#),
            ),
            property(
                10,
                "B-1653",
                with_properties(vec![p("P:O", PropertyType::classify("Custom"), "x")]),
                text(r#"<Property id="P:O" type="Custom" value="x"/>"#),
            ),
            property(
                11,
                "B-1657",
                // The catalog's text holds a character no XML document holds, under both values.
                with_properties(vec![
                    p(
                        "AstrometricSolution:ProjectionSystem",
                        PropertyType::String,
                        "Gnomonic",
                    ),
                    p(
                        "AstrometricSolution:Catalog",
                        PropertyType::String,
                        "a\u{1}b",
                    ),
                ]),
                text(
                    r#"<Property id="AstrometricSolution:ProjectionSystem" type="String">Gnomonic</Property>"#,
                ),
            ),
            attribute(
                0,
                "B-1660",
                Document::from(ImageSpec::new(2, 1, 1, SampleFormat::F32).expect("sizes")),
                Item::Absent("bounds="),
            ),
            attribute(
                1,
                "B-1663",
                with_image(|s| s.color_space = Some(ColorSpace::Rgb)),
                text(r#"colorSpace="RGB""#),
            ),
            attribute(
                2,
                "B-1667 imageType",
                with_image(|s| s.image_type = Some(ImageType::classify("Weird"))),
                text(r#"imageType="Weird""#),
            ),
            attribute(
                2,
                "B-1667 orientation",
                with_image(|s| s.orientation = Some(Orientation::classify("45"))),
                text(r#"orientation="45""#),
            ),
            attribute(
                2,
                "B-1667 resolution unit",
                with_image(|s| {
                    s.resolution =
                        Some(Resolution::new(72.0, 72.0, ResolutionUnit::classify("mm")));
                }),
                text(r#"unit="mm""#),
            ),
            attribute(
                3,
                "B-1671 id",
                with_image(|s| s.id = Some(Arc::from("1 bad"))),
                text(r#"id="1 bad""#),
            ),
            attribute(
                3,
                "B-1671 uuid",
                with_image(|s| s.uuid = Some(Arc::from("NOT-A-UUID"))),
                text(r#"uuid="NOT-A-UUID""#),
            ),
            attribute(
                4,
                "B-1673",
                repeated_id,
                Item::Count(r#"id="same""#.to_owned(), 2),
            ),
            attribute(
                5,
                "B-1675",
                with_image(|s| s.cfa = Some(Cfa::new("RGBX", 3, 0))),
                text(r#"<ColorFilterArray pattern="RGBX" width="3" height="0"/>"#),
            ),
            attribute(
                6,
                "B-1677 +Inf",
                with_image(|s| s.offset = Some(f64::INFINITY)),
                text(r#"offset="+Inf""#),
            ),
            attribute(
                6,
                "B-1677 DisplayFunction",
                with_image(|s| {
                    s.display_function =
                        Some(astroframe::DisplayFunction::default().with_midtones(odd));
                }),
                text(r#"m="NaN:-nan:-Inf:+Inf""#),
            ),
        ];
        cases
            .into_iter()
            .map(|(table, row, what, document, item)| Row {
                table,
                row,
                // A member not written for a reason of its own is left out of the reread
                // whatever the setting: the row's finding is on the namespace.
                altered: what == "B-1657",
                what,
                document,
                item,
            })
            .collect()
    }

    /// The named `Strict` cases of the scalar-text table.
    #[test]
    fn the_named_strict_cases_of_the_scalar_text_table() {
        let i128_min = i128::MIN.to_string();
        let u128_max = u128::MAX.to_string();
        let hex128 = format!("0x8{}", "0".repeat(31));
        let left_out: [(&str, PropertyType, &str); 4] = [
            ("B-2872", PropertyType::Int64, "-0x10"),
            ("B-2873", PropertyType::UInt32, "+0b1"),
            ("B-2874", PropertyType::Int16, "0x80E950AB"),
            ("B-2878", PropertyType::UInt8, "-1"),
        ];
        for (row, ty, text) in left_out {
            for ty in [ty, PropertyType::Int8, PropertyType::UInt64] {
                if row == "B-2874" && ty != PropertyType::Int16
                    || row == "B-2878" && ty != PropertyType::UInt8
                {
                    continue;
                }
                let document = with_properties(vec![Property::new("P:N", ty.clone(), text)]);
                let plan = options(Conformance::Strict).plan(&document);
                assert_eq!(
                    effects(&plan),
                    [LOST_CONF],
                    "{row} {ty:?}: {}",
                    plan.report()
                );
                assert!(
                    !written(&document, Conformance::Strict).contains("P:N"),
                    "{row}"
                );
            }
        }
        let kept: [(&str, PropertyType, &str); 5] = [
            ("B-2875", PropertyType::Int128, &i128_min),
            ("B-2876", PropertyType::Int128, &hex128),
            ("B-2877", PropertyType::UInt128, &u128_max),
            ("B-2879", PropertyType::Int32, "0x80E950AB"),
            ("B-2879", PropertyType::UInt8, "-0"),
        ];
        for (row, ty, text) in kept {
            let document = with_properties(vec![Property::new("P:N", ty.clone(), text)]);
            let plan = options(Conformance::Strict).plan(&document);
            assert!(effects(&plan).is_empty(), "{row}: {}", plan.report());
            let header = written(&document, Conformance::Strict);
            let snippet = format!(
                r#"<Property id="P:N" type="{}" value="{text}"/>"#,
                ty.as_str()
            );
            assert!(header.contains(&snippet), "{row}: {header}");
        }
        // B-2880: an identifier §11.5.3 defines, stated with its own type: no finding.
        let document = with_properties(vec![Property::new(
            "Instrument:Camera:Gain",
            PropertyType::Float32,
            "1.5",
        )]);
        let plan = options(Conformance::Strict).plan(&document);
        assert!(effects(&plan).is_empty(), "B-2880: {}", plan.report());
        assert!(written(&document, Conformance::Strict).contains("Instrument:Camera:Gain"));
    }

    /// B-2888: each `Refused` row of the image-attribute table, under `Strict`, makes every
    /// opener return `Unsupported`, whose `decline_class()` says so, before the sink sees a
    /// call.
    #[test]
    fn each_refused_attribute_row_refuses_every_opener() {
        let float = || ImageSpec::new(2, 1, 1, SampleFormat::F32).expect("sizes");
        let rows: Vec<(&str, Document)> = vec![
            ("float with no bounds", Document::from(float())),
            (
                "RGB on one channel",
                with_image(|s| s.color_space = Some(ColorSpace::Rgb)),
            ),
            (
                "imageType",
                with_image(|s| s.image_type = Some(ImageType::classify("Weird"))),
            ),
            (
                "orientation",
                with_image(|s| s.orientation = Some(Orientation::classify("45"))),
            ),
            ("id", with_image(|s| s.id = Some(Arc::from("1 bad")))),
            (
                "uuid",
                with_image(|s| s.uuid = Some(Arc::from("NOT-A-UUID"))),
            ),
            ("CFA", with_image(|s| s.cfa = Some(Cfa::new("RGBX", 3, 0)))),
            (
                "non-finite resolution",
                with_image(|s| {
                    s.resolution = Some(Resolution::new(f64::INFINITY, 72.0, ResolutionUnit::Inch));
                }),
            ),
            ("repeated id", {
                let mut d = with_image(|s| s.id = Some(Arc::from("same")));
                d.push(d.images()[0].clone());
                d
            }),
        ];
        let mut bounded = float();
        bounded.bounds = SampleRange::new(0.0, 1.0);
        assert!(
            !options(Conformance::Strict)
                .plan(&Document::from(bounded))
                .is_refused()
        );
        for (row, document) in rows {
            let plan = || options(Conformance::Strict).plan(&document);
            assert!(
                effects(&plan()).contains(&(Effect::Refused, Some(Cause::Conformance))),
                "{row}: {}",
                plan().report()
            );
            let (sink, log) = Recording::new();
            let errors = [
                plan().sequential(sink.clone()).map(drop),
                plan().seekable(sink).map(drop),
            ];
            for error in errors {
                let error = error.expect_err(row);
                assert_eq!(common::kind(&error), "Unsupported", "{row}: {error}");
                assert_eq!(
                    error.decline_class(),
                    Some(DeclineClass::Unsupported),
                    "{row}"
                );
            }
            assert!(log.borrow().calls.is_empty(), "{row}: the sink saw a call");
            assert!(log.borrow().bytes.is_empty(), "{row}");
        }
    }
}

// ------------------------------------------------------------------ the rules no setting moves

/// A row of § Conformance → Rules the setting does not move: documents that hold the item, and
/// the one finding each has under both values.
struct Unmoved {
    /// The row of the table, from 0, in its order.
    row: usize,
    what: &'static str,
    target: Format,
    document: Document,
    finding: Shape,
}

/// The rows of the table; a row that names several items has a case for each.
const UNMOVED_ROWS: usize = 13;

fn unmoved_rows() -> Vec<Unmoved> {
    use astroframe::{
        BlockBytes, BlockDimensions, ByteOrder, ColorSpace, Property, PropertyType, Resolution,
        ResolutionUnit,
    };
    let keywords = |target: Format, format: SampleFormat, keywords: &[Keyword]| {
        let mut spec = match target {
            Format::Fits => image(format),
            _ => ImageSpec::new(2, 1, 1, format).expect("sizes"),
        };
        spec.keywords_mut().extend_from_slice(keywords);
        Document::from(spec)
    };
    let xisf_image = |set: &dyn Fn(&mut ImageSpec)| {
        let mut spec = ImageSpec::new(2, 1, 1, SampleFormat::U8).expect("sizes");
        set(&mut spec);
        Document::from(spec)
    };
    let u8s = SampleFormat::U8;
    let u16s = SampleFormat::U16;
    let case = |row, what, target, document, finding| Unmoved {
        row,
        what,
        target,
        document,
        finding,
    };
    let fits = |row, what, ks: Vec<Keyword>, finding| {
        case(
            row,
            what,
            Format::Fits,
            keywords(Format::Fits, u16s, &ks),
            finding,
        )
    };
    let xisf = |row, what, ks: Vec<Keyword>, finding| {
        case(
            row,
            what,
            Format::Xisf,
            keywords(Format::Xisf, u8s, &ks),
            finding,
        )
    };
    let property = |row, what, p: Property, finding| {
        let mut spec = ImageSpec::new(2, 1, 1, SampleFormat::U8).expect("sizes");
        spec.properties_mut().push(p);
        case(row, what, Format::Xisf, Document::from(spec), finding)
    };
    let weird_nan = f64::from_bits(0x7ff8_0000_0000_0001);
    vec![
        fits(0, "a non-ASCII value", vec![string("FOO", "é")], LOST_TF),
        fits(0, "a non-ASCII name", vec![lit("F\u{e9}O", "1")], LOST_TF),
        fits(1, "GROUPS = T", vec![lit("GROUPS", "T")], LOST_TF),
        fits(
            1,
            "a BLANK the reader does not lex",
            vec![lit("BLANK", "1.5")],
            LOST_TF,
        ),
        fits(2, "END", vec![lit("END", "")], LOST_WO),
        fits(
            2,
            "a valued CONTINUE",
            vec![lit("CONTINUE", "'x'")],
            LOST_WO,
        ),
        fits(
            3,
            "a long name no HIERARCH record holds",
            vec![lit("lower case name=x", "1")],
            LOST_TF,
        ),
        fits(
            3,
            "commentary under such a name",
            vec![commentary("lower case name=x", "x")],
            LOST_TF,
        ),
        fits(
            3,
            "commentary named HIERARCH with = after a tab",
            vec![commentary("HIERARCH", "\t= x")],
            LOST_TF,
        ),
        fits(
            4,
            "a value the split would read as a string",
            vec![lit("K", "'abc'xyz")],
            LOST_TF,
        ),
        fits(
            4,
            "commentary opening with = under another name",
            vec![commentary("note", "= x")],
            LOST_TF,
        ),
        fits(
            5,
            "COMMENT with a value",
            vec![lit("COMMENT", "5")],
            ALTERED_TF,
        ),
        fits(
            5,
            "HISTORY with a value",
            vec![lit("HISTORY", "5")],
            ALTERED_TF,
        ),
        xisf(
            6,
            "a keyword outside the XML Char production",
            vec![string("KEY", "a\u{1}b")],
            LOST_TF,
        ),
        case(
            6,
            "an image attribute outside the XML Char production",
            Format::Xisf,
            xisf_image(&|s| s.id = Some(std::sync::Arc::from("a\u{1}b"))),
            REFUSED_TF,
        ),
        xisf(
            7,
            "a name the reader folds",
            vec![lit("HIERARCH foo", "1")],
            LOST_TF,
        ),
        xisf(
            7,
            "a HIERARCH value with =",
            vec![lit("HIERARCH", "a=1")],
            LOST_TF,
        ),
        xisf(
            7,
            "a value the reader reads as a string",
            vec![lit("K", "'abc'xyz")],
            LOST_TF,
        ),
        xisf(
            8,
            "commentary under another name",
            vec![commentary("NOTE", "x")],
            ALTERED_TF,
        ),
        xisf(
            9,
            "COMMENT of kind Other with an empty value",
            vec![lit("COMMENT", "")],
            ALTERED_TF,
        ),
        case(
            10,
            "colorSpace CIELab",
            Format::Xisf,
            xisf_image(&|s| s.color_space = Some(ColorSpace::CieLab)),
            REFUSED_TF,
        ),
        case(
            10,
            "a negative offset",
            Format::Xisf,
            xisf_image(&|s| s.offset = Some(-1.0)),
            REFUSED_TF,
        ),
        case(
            10,
            "a zero resolution",
            Format::Xisf,
            xisf_image(&|s| s.resolution = Some(Resolution::new(0.0, 72.0, ResolutionUnit::Inch))),
            REFUSED_TF,
        ),
        case(
            10,
            "a NaN no spelling returns",
            Format::Xisf,
            xisf_image(&|s| s.offset = Some(weird_nan)),
            REFUSED_TF,
        ),
        property(
            11,
            "bytes whose length is not dimensions times item size",
            Property::block(
                "P:V",
                PropertyType::F64Vector,
                BlockBytes::new(
                    vec![0; 7],
                    BlockDimensions::Vector { length: 1 },
                    ByteOrder::Little,
                ),
            ),
            LOST_INVALID,
        ),
        fits(
            12,
            "a string value ending in a blank",
            vec![string("FOO", "a ")],
            ALTERED_TF,
        ),
        xisf(
            12,
            "a non-string value with outer blanks",
            vec![lit("KEY", " 1 ")],
            ALTERED_TF,
        ),
    ]
}

/// Criterion 53, *The setting moves nothing else*: each row of the table has the same one
/// finding under `Strict` and under `Lenient`.
#[test]
fn the_setting_moves_nothing_else() {
    let rows = unmoved_rows();
    for row in rows.iter().filter(|r| built(r.target)) {
        let what = format!("row {}: {}", row.row, row.what);
        let strict = options(row.target).plan(&row.document);
        let lenient = lenient(row.target).plan(&row.document);
        let found = about_items(&strict);
        assert_eq!(found.len(), 1, "{what}: {}", strict.report());
        assert_eq!(found[0].0, row.finding, "{what}: {}", strict.report());
        assert_eq!(found, about_items(&lenient), "{what}");
        assert!(conformance_findings(&strict).is_empty(), "{what}");
        assert!(conformance_findings(&lenient).is_empty(), "{what}");
        assert_eq!(strict.is_refused(), lenient.is_refused(), "{what}");
    }
}

/// Every row of the table of rules no setting moves has a case, on a build that has the target
/// the row is about.
#[test]
fn every_row_no_setting_moves_has_a_case() {
    let rows = unmoved_rows();
    for index in 0..UNMOVED_ROWS {
        let cases: Vec<&Unmoved> = rows.iter().filter(|r| r.row == index).collect();
        assert!(!cases.is_empty(), "row {index} has no case");
    }
    assert!(rows.iter().all(|r| r.row < UNMOVED_ROWS));
}

/// A document whose `Strict` plan has no `Conformance` finding is written as the same bytes
/// under both values, with a stated creation time: the documents of the table above that are
/// not refused, ordinary ones, and conforming forms a `Lenient` plan has no other reason to
/// write: a `HIERARCH` record for a lower-case name, and a long string by `CONTINUE`.
#[test]
fn a_document_with_no_conformance_finding_is_the_same_bytes_under_both_values() {
    let mut documents: Vec<(String, Format, Document)> = unmoved_rows()
        .into_iter()
        .map(|r| (r.what.to_owned(), r.target, r.document))
        .collect();
    for target in [Format::Fits, Format::Xisf] {
        let mut spec = ImageSpec::new(4, 3, 1, SampleFormat::U8).expect("sizes");
        spec.keywords_mut().extend([
            lit("lower", "1"),
            string("Pixel size", "a"),
            string("FOO", &"x".repeat(200)),
            lit("EXPTIME", "1.5E+2").with_comment("seconds"),
            commentary("HISTORY", "ordinary"),
        ]);
        documents.push(("ordinary keywords".to_owned(), target, Document::from(spec)));
        documents.push((
            "no metadata".to_owned(),
            target,
            Document::from(ImageSpec::new(4, 3, 1, SampleFormat::U8).expect("sizes")),
        ));
    }
    let mut written_pairs = 0;
    for (what, target, document) in documents.iter().filter(|d| built(d.1)) {
        let strict = options(*target).plan(document);
        if !conformance_findings(&strict).is_empty() || strict.is_refused() {
            continue;
        }
        let bytes = written(&options(*target), document, what);
        let again = written(&lenient(*target), document, what);
        assert!(
            bytes == again,
            "{what}: the two values write different bytes"
        );
        written_pairs += 1;
    }
    assert!(written_pairs > 5, "{written_pairs}");
}

/// The same over generated documents and options, on the plan: where `Strict` has no
/// `Conformance` finding, `Lenient` has the same report.
#[test]
fn a_generated_document_with_no_conformance_finding_has_one_report() {
    let mut same = 0;
    for seed in 0..2_000 {
        let case = common::generate::case(seed);
        if !built(case.options.format) {
            continue;
        }
        let mut options = case.options;
        options.conformance = Conformance::Strict;
        let strict = options.plan(&case.document);
        if !conformance_findings(&strict).is_empty() {
            continue;
        }
        options.conformance = Conformance::Lenient;
        let lenient = options.plan(&case.document);
        assert!(
            strict.report() == lenient.report(),
            "seed {seed}: the reports differ\n{}\n{}",
            strict.report(),
            lenient.report()
        );
        same += 1;
    }
    assert!(same > 100, "{same}");
}

// ------------------------------------------------------------------ the message is true

/// Criterion 54: where a `Strict` finding names the setting, the `Lenient` plan of the same
/// document writes the item: the item has a `NonConforming` finding where it stood, over every
/// row and over generated documents.
#[test]
fn a_message_that_names_the_setting_is_true() {
    let (setting, value) = constants();
    let mut checked = 0;
    let mut grade = |options: &WriteOptions, document: &Document, what: &str| {
        let strict = options.plan(document);
        let lenient_options = options.clone().with_conformance(Conformance::Lenient);
        let lenient = lenient_options.plan(document);
        for f in strict.report().findings() {
            if !f.detail().contains(&setting) {
                continue;
            }
            assert!(f.detail().contains(&value), "{what}: {f}");
            assert_eq!(f.cause(), Some(Cause::Conformance), "{what}: {f}");
            // A `Strict` `INHERIT = T` is the one finding whose `Lenient` output conforms, so it
            // has no `NonConforming` counterpart.
            let inherit = matches!(f.subject(), Subject::Keyword(k) if k.name() == "INHERIT");
            let at = |g: &&Finding| {
                g.image() == f.image()
                    && g.position() == f.position()
                    && format!("{:?}", g.subject()) == format!("{:?}", f.subject())
            };
            let item = lenient
                .report()
                .findings()
                .iter()
                .find(|g| at(g) && g.cause() == Some(Cause::Conformance));
            match item {
                Some(g) => assert_eq!(g.effect(), Effect::NonConforming, "{what}: {f}"),
                None => assert!(inherit, "{what}: {f}\n{}", lenient.report()),
            }
            checked += 1;
        }
    };
    for row in rows() {
        grade(&options(row.table.target()), &row.document, &row.what);
    }
    for seed in 0..2_000 {
        let case = common::generate::case(seed);
        if built(case.options.format) {
            grade(&case.options, &case.document, &format!("seed {seed}"));
        }
    }
    assert!(checked > 40, "{checked}");
}

// ------------------------------------------------------------------ the validators

/// Criterion 59, *`Strict` output is what the validators see*: every unit the rows write under
/// `Strict`, and under `Lenient` where the report conforms, passes the independent checks of
/// the suite: the Appendix A classifier of every FITS record, written from the standard's
/// appendix alone, and the independent XML parser for an XISF header.
#[test]
fn strict_output_is_what_the_validators_see() {
    let mut checked = 0;
    let mut grade = |options: &WriteOptions, document: &Document, what: &str| {
        let plan = options.plan(document);
        if plan.is_refused() || !plan.report().is_conforming() {
            return;
        }
        let bytes = written(options, document, what);
        match options.format {
            Format::Fits => {
                common::appendix_a::assert_every_record_parses(&bytes, what);
            }
            #[cfg(feature = "xisf")]
            _ => common::xml::assert_xisf_header_parses(&bytes, plan.document(), what),
            #[cfg(not(feature = "xisf"))]
            _ => unreachable!("{what}"),
        }
        checked += 1;
    };
    for row in rows() {
        let target = row.table.target();
        grade(&options(target), &row.document, &row.what);
        grade(&lenient(target), &row.document, &row.what);
    }
    for row in unmoved_rows().into_iter().filter(|r| built(r.target)) {
        grade(&options(row.target), &row.document, row.what);
        grade(&lenient(row.target), &row.document, row.what);
    }
    assert!(checked > 20, "{checked}");
}

/// The units the maintainer-local checks of § Independent validation run on, all written under
/// `Strict`. Each test is `#[ignore]`d and writes into a subdirectory of the directory
/// `ASTROFRAME_VALIDATION_DIR` names, and skips, saying so, when it is unset: the corpus tier's
/// `cargo test --release -- --ignored` runs every ignored test with the corpus variable alone.
/// The tools that run the validators make the directory and remove it:
///
/// ```text
/// tools/validate-xisf-schema.sh                          # xmllint and the published schema
/// ASTROFRAME_VALIDATION_DIR=DIR cargo test --test conformance_write -- --ignored local_validators
/// fitsverify DIR/fitsverify/*.fits
/// python3 tools/independent-decode.py DIR/decoders      # the system's zlib and liblz4
/// ```
///
/// Nothing here calls a validator, and nothing written here is committed.
mod local_validators {
    use super::*;
    use std::path::PathBuf;

    const VARIABLE: &str = "ASTROFRAME_VALIDATION_DIR";

    /// The subdirectory `sub` of the directory the variable names, emptied of what an earlier run
    /// left, or `None` once the skip is said.
    fn out(sub: &str) -> Option<PathBuf> {
        let Some(root) = std::env::var_os(VARIABLE).map(PathBuf::from) else {
            println!("{VARIABLE} is unset: skipped, nothing was written");
            return None;
        };
        let dir = root.join(sub);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("removes the last run's units");
        }
        std::fs::create_dir_all(&dir).expect("makes the directory");
        Some(dir)
    }

    /// Samples of the format of `spec` that change from one to the next, so that no checksum
    /// sums zeros and a codec has a pattern to find.
    fn ramp(spec: &ImageSpec) -> Samples {
        let n = (spec.width() * spec.height() * spec.channels()) as usize;
        let at = |i: usize| (i * 37 % 251) as u64 + (i / 64) as u64;
        match spec.sample_format() {
            SampleFormat::U8 => Samples::U8((0..n).map(|i| at(i) as u8).collect()),
            SampleFormat::U16 => Samples::U16((0..n).map(|i| (at(i) * 199) as u16).collect()),
            SampleFormat::U32 => Samples::U32((0..n).map(|i| (at(i) << 20) as u32).collect()),
            SampleFormat::U64 => Samples::U64((0..n).map(|i| at(i) << 52).collect()),
            SampleFormat::I16 => Samples::I16((0..n).map(|i| at(i) as i16 - 128).collect()),
            SampleFormat::I32 => Samples::I32((0..n).map(|i| (at(i) as i32 - 128) << 16).collect()),
            SampleFormat::I64 => Samples::I64((0..n).map(|i| (at(i) as i64 - 128) << 40).collect()),
            SampleFormat::F32 => Samples::F32((0..n).map(|i| at(i) as f32 / 256.0).collect()),
            SampleFormat::F64 => Samples::F64((0..n).map(|i| at(i) as f64 / 256.0).collect()),
            other => panic!("no samples for {other:?}"),
        }
    }

    /// The unit `document` writes under `options` from ramp samples, or `None` for a refused
    /// plan. Every unit is `Strict` output (criterion 59), and its report conforms.
    fn unit(options: &WriteOptions, document: &Document, what: &str) -> Option<Vec<u8>> {
        assert_eq!(options.conformance, Conformance::Strict, "{what}");
        let plan = options.plan(document);
        if plan.is_refused() {
            return None;
        }
        assert!(plan.report().is_conforming(), "{what}: {}", plan.report());
        let images = plan.document().images().to_vec();
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for spec in &images {
            writer.write_image(ramp(spec).as_slice()).expect("writes");
        }
        Some(writer.finish().expect("finishes").0)
    }

    /// The documents of the rows of both tables that are for `target`.
    // Called by the FITS test and by the schema test, which needs `checksum`.
    #[cfg(any(feature = "fits", feature = "checksum"))]
    fn row_documents(target: Format) -> Vec<(String, Document)> {
        let mut documents: Vec<(String, Document)> = rows()
            .into_iter()
            .filter(|r| r.table.target() == target)
            .map(|r| (format!("{:?} {}: {}", r.table, r.row, r.what), r.document))
            .collect();
        documents.extend(
            unmoved_rows()
                .into_iter()
                .filter(|r| r.target == target)
                .map(|r| (format!("unmoved {}: {}", r.row, r.what), r.document)),
        );
        documents
    }

    /// Writes `units` into `dir` as `NNN.ext`, with `index.txt` naming what each is.
    // Called by the FITS test and by the schema test, which needs `checksum`.
    #[cfg(any(feature = "fits", feature = "checksum"))]
    fn save(dir: &std::path::Path, ext: &str, units: &[(String, Vec<u8>)]) {
        let mut index = String::new();
        for (n, (what, bytes)) in units.iter().enumerate() {
            std::fs::write(dir.join(format!("{n:03}.{ext}")), bytes).expect("writes a unit");
            index.push_str(&format!("{n:03}.{ext} {what}\n"));
        }
        std::fs::write(dir.join("index.txt"), index).expect("writes the index");
        println!("{} units in {}", units.len(), dir.display());
    }

    /// The headers `tools/validate-xisf-schema.sh` runs `xmllint --schema` over: the XISF units
    /// of the conformance rows that `Strict` writes, and the forms whose validity the
    /// specification's prose alone does not settle, each asserted present so that the schema's
    /// verdict on it is a graded result. The checksummed forms need the `checksum` feature.
    #[cfg(all(feature = "xisf", feature = "checksum"))]
    #[test]
    #[ignore = "maintainer-local: needs ASTROFRAME_VALIDATION_DIR, run by tools/validate-xisf-schema.sh"]
    fn xisf_headers_for_the_schema() {
        use astroframe::{
            BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Checksum, Codec, Compression,
            PixelStorage, Property, PropertyType,
        };
        let Some(dir) = out("schema") else {
            return;
        };
        let xisf = || options(Format::Xisf);
        let block = |id: &str, ty: PropertyType, bytes: Vec<u8>, length: u64| {
            Property::block(
                id,
                ty,
                BlockBytes::new(bytes, BlockDimensions::Vector { length }, ByteOrder::Little),
            )
        };
        let forms = || {
            let mut spec = ImageSpec::new(3, 2, 1, SampleFormat::F32).expect("sizes");
            spec.bounds = astroframe::SampleRange::new(0.0, 1.0);
            spec.offset = Some(-0.0);
            let properties = spec.properties_mut();
            properties.push(block(
                "Sentinel:Block",
                PropertyType::UI8Vector,
                (0..32).collect(),
                32,
            ));
            properties.push(block(
                "Sentinel:Empty",
                PropertyType::F64Vector,
                Vec::new(),
                0,
            ));
            Document::from(spec)
        };
        let mut documents = row_documents(Format::Xisf)
            .into_iter()
            .map(|(what, document)| (what, xisf(), document))
            .collect::<Vec<_>>();
        documents.push((
            "embedded blocks with a checksum".to_owned(),
            xisf()
                .with_location(BlockLocation::EmbeddedBase64)
                .with_checksum(Checksum::Sha256),
            forms(),
        ));
        documents.push((
            "embedded Base16 blocks, compressed, with a checksum".to_owned(),
            xisf()
                .with_location(BlockLocation::EmbeddedBase16)
                .with_compression(Compression::new(Codec::Zlib).with_shuffle(true))
                .with_checksum(Checksum::Sha1),
            forms(),
        ));
        documents.push((
            "inline property blocks".to_owned(),
            xisf().with_max_inline_block_bytes(64),
            forms(),
        ));
        documents.push((
            "attached blocks, compressed in subblocks, aligned, with a checksum".to_owned(),
            xisf()
                .with_compression(
                    Compression::new(Codec::Lz4).with_subblocks(astroframe::Subblocks::Bytes(8)),
                )
                .with_checksum(Checksum::Sha3_512)
                .with_block_alignment(4096)
                .with_byte_order(ByteOrder::Big),
            forms(),
        ));
        let mut normal = ImageSpec::new(4, 2, 3, SampleFormat::U16).expect("sizes");
        normal.pixel_storage = Some(PixelStorage::Normal);
        normal.color_space = Some(astroframe::ColorSpace::Rgb);
        let mut several = Document::from(normal);
        for format in [
            SampleFormat::U8,
            SampleFormat::U32,
            SampleFormat::U64,
            SampleFormat::F64,
        ] {
            let mut spec = ImageSpec::new(2, 2, 1, format).expect("sizes");
            if format == SampleFormat::F64 {
                spec.bounds = astroframe::SampleRange::new(-1.0, 1.0);
            }
            several.push(spec);
        }
        documents.push(("several images".to_owned(), xisf(), several));

        let mut units = Vec::new();
        let mut refused = 0;
        for (what, options, document) in &documents {
            match unit(options, document, what) {
                Some(bytes) => units.push((what.clone(), xisf_header(&bytes).as_bytes().to_vec())),
                None => refused += 1,
            }
        }
        // Each form is graded only if a header holds it.
        let headers: Vec<roxmltree::Document> = units
            .iter()
            .map(|(_, h)| roxmltree::Document::parse(std::str::from_utf8(h).expect("UTF-8")))
            .collect::<Result<_, _>>()
            .expect("every header parses");
        let any = |test: &dyn Fn(roxmltree::Node) -> bool| {
            headers
                .iter()
                .any(|h| h.descendants().any(|n| n.is_element() && test(n)))
        };
        let named = |n: roxmltree::Node, name: &str| n.tag_name().name() == name;
        let data_child = |n: roxmltree::Node| n.children().any(|c| named(c, "Data"));
        let forms_present = [
            (
                "an embedded image block with a checksum",
                any(&|n| {
                    named(n, "Image")
                        && n.attribute("location") == Some("embedded")
                        && n.attribute("checksum").is_some()
                        && data_child(n)
                }),
            ),
            (
                "an embedded property block with a checksum",
                any(&|n| {
                    named(n, "Property")
                        && n.attribute("location") == Some("embedded")
                        && n.attribute("checksum").is_some()
                        && data_child(n)
                }),
            ),
            (
                "an inline property block",
                any(&|n| {
                    named(n, "Property")
                        && n.attribute("location")
                            .is_some_and(|l| l.starts_with("inline:"))
                        && n.text().is_some_and(|t| !t.is_empty())
                }),
            ),
            (
                "an empty vector",
                any(&|n| {
                    named(n, "Property")
                        && n.attribute("type") == Some("F64Vector")
                        && n.attribute("length") == Some("0")
                }),
            ),
            (
                "an Image with offset=\"-0\"",
                any(&|n| named(n, "Image") && n.attribute("offset") == Some("-0")),
            ),
        ];
        for (form, present) in forms_present {
            assert!(present, "no header holds {form}");
        }
        assert!(units.len() > 20, "{} headers", units.len());
        println!("{refused} documents refused under Strict, not written");
        save(&dir, "xml", &units);
    }

    /// The FITS units `fitsverify` runs over: those of the conformance rows that `Strict`
    /// writes, every sample format, the three layouts and the card forms, each once with
    /// `fits_checksum` off and once with it on.
    #[cfg(feature = "fits")]
    #[test]
    #[ignore = "maintainer-local: needs ASTROFRAME_VALIDATION_DIR, for fitsverify"]
    fn fits_units_for_fitsverify() {
        use astroframe::FitsLayout;
        let Some(dir) = out("fitsverify") else {
            return;
        };
        let mut documents = row_documents(Format::Fits)
            .into_iter()
            .map(|(what, document)| (what, FitsLayout::Derived, document))
            .collect::<Vec<_>>();
        let formats = [
            SampleFormat::U8,
            SampleFormat::U16,
            SampleFormat::U32,
            SampleFormat::U64,
            SampleFormat::I16,
            SampleFormat::I32,
            SampleFormat::I64,
            SampleFormat::F32,
            SampleFormat::F64,
        ];
        for format in formats {
            let mut spec = ImageSpec::new(7, 5, 2, format).expect("sizes");
            spec.keywords_mut().extend([
                string("OBJECT", "a synthetic field"),
                lit("EXPTIME", "30.0").with_comment("[s] exposure"),
                lit("FLAG", "T"),
                string("LONGTEXT", &"a long value ".repeat(12)),
                lit("A.Long.Keyword.Name", "42"),
                commentary("HISTORY", "written for fitsverify"),
                commentary("COMMENT", ""),
            ]);
            documents.push((
                format!("{format:?}"),
                FitsLayout::Derived,
                Document::from(spec),
            ));
        }
        let mut several = Document::new();
        several
            .keywords_mut()
            .push(string("OBSERVER", "an observer"));
        for format in [SampleFormat::U16, SampleFormat::F32, SampleFormat::I64] {
            several.push(ImageSpec::new(4, 3, 1, format).expect("sizes"));
        }
        for layout in [
            FitsLayout::Derived,
            FitsLayout::PrimaryImage,
            FitsLayout::Extensions,
        ] {
            documents.push((format!("three images, {layout:?}"), layout, several.clone()));
        }

        let mut units = Vec::new();
        let mut refused = 0;
        for checksum in [false, true] {
            for (what, layout, document) in &documents {
                let options = options(Format::Fits)
                    .with_fits_layout(*layout)
                    .with_fits_checksum(checksum);
                let what = format!("fits_checksum {checksum}, {what}");
                match unit(&options, document, &what) {
                    Some(bytes) => units.push((what, bytes)),
                    None => refused += 1,
                }
            }
        }
        let checksummed = units
            .iter()
            .filter(|(_, b)| has_record(b, "CHECKSUM") && has_record(b, "DATASUM"))
            .count();
        let asked = units
            .iter()
            .filter(|(what, _)| what.starts_with("fits_checksum true"))
            .count();
        assert!(asked > 0, "no unit has fits_checksum on");
        assert_eq!(checksummed, asked, "checksummed units");
        println!("{refused} documents refused under Strict, not written");
        save(&dir, "fits", &units);
    }

    /// The units the independent decodes run over: zlib at levels 1, 6 and 9 and lz4, each
    /// with and without shuffling, as one block and in subblocks of 4 KiB, on a 16-bit and a
    /// 32-bit float image. Beside each `NNN.xisf` is `NNN.raw`, the samples supplied as the
    /// block holds them before shuffling: little-endian, channel-planar.
    #[cfg(feature = "xisf")]
    #[test]
    #[ignore = "maintainer-local: needs ASTROFRAME_VALIDATION_DIR, for tools/independent-decode.py"]
    fn xisf_units_for_the_independent_decoders() {
        use astroframe::{Codec, Compression, SampleRange, Subblocks};
        let Some(dir) = out("decoders") else {
            return;
        };
        let u16s = ImageSpec::new(64, 64, 3, SampleFormat::U16).expect("sizes");
        let mut f32s = ImageSpec::new(64, 32, 1, SampleFormat::F32).expect("sizes");
        f32s.bounds = SampleRange::new(0.0, 1.0);
        let codecs = [
            Compression::new(Codec::Zlib).with_level(1),
            Compression::new(Codec::Zlib).with_level(6),
            Compression::new(Codec::Zlib).with_level(9),
            Compression::new(Codec::Lz4),
        ];
        let mut index = String::new();
        let mut n = 0;
        for spec in [&u16s, &f32s] {
            let samples = ramp(spec);
            let raw: Vec<u8> = match &samples {
                Samples::U16(v) => v.iter().flat_map(|s| s.to_le_bytes()).collect(),
                Samples::F32(v) => v.iter().flat_map(|s| s.to_le_bytes()).collect(),
                other => panic!("no raw bytes for {other:?}"),
            };
            let document = Document::from(spec.clone());
            for compression in codecs {
                for shuffle in [false, true] {
                    for subblocks in [Subblocks::Auto, Subblocks::Bytes(4096)] {
                        let compression =
                            compression.with_shuffle(shuffle).with_subblocks(subblocks);
                        let options = options(Format::Xisf).with_compression(compression);
                        let what = format!(
                            "{:?} {} level {:?} shuffle {shuffle} {subblocks:?}",
                            spec.sample_format(),
                            compression.codec.as_str(),
                            compression.level,
                        );
                        let plan = options.plan(&document);
                        assert!(!plan.is_refused(), "{what}: {}", plan.report());
                        // The plan resolves `Auto` to a split, so the split is not compared.
                        let resolved = plan.report().images()[0]
                            .compression()
                            .map(|c| (c.codec, c.shuffle, c.level));
                        assert_eq!(
                            resolved,
                            Some((compression.codec, shuffle, compression.level)),
                            "{what}"
                        );
                        let bytes = unit(&options, &document, &what).expect("not refused");
                        std::fs::write(dir.join(format!("{n:03}.xisf")), &bytes)
                            .expect("writes a unit");
                        std::fs::write(dir.join(format!("{n:03}.raw")), &raw)
                            .expect("writes the input");
                        index.push_str(&format!("{n:03}.xisf {what}\n"));
                        n += 1;
                    }
                }
            }
        }
        std::fs::write(dir.join("index.txt"), index).expect("writes the index");
        println!("{n} units in {}", dir.display());
    }
}

// ------------------------------------------------------------------ XISF §7.1

/// XISF §7.1 defines a baseline encoder by eight abilities. Each test is one of them, under
/// `Strict`, with a stated creation time, and the report of every unit conforms. Expected bytes
/// are typed literals, and no test here calls the reader except where it says so.
#[cfg(feature = "xisf")]
mod baseline {
    use super::*;
    use astroframe::{ColorSpace, PixelStorage, Property, PropertyType};

    /// The unit `document` writes under the default options, its samples supplied as
    /// `samples`, one image after another: the unit and its header text.
    fn unit(document: &Document, samples: &[Samples]) -> Vec<u8> {
        let options = options(Format::Xisf);
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{}", plan.report());
        assert!(plan.report().is_conforming(), "{}", plan.report());
        assert!(
            conformance_findings(&plan).is_empty(),
            "a baseline ability needs no setting: {}",
            plan.report()
        );
        let planned = plan.document().clone();
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for s in samples {
            writer.write_image(s.as_slice()).expect("writes");
        }
        let bytes = writer.finish().expect("finishes").0;
        common::xml::assert_xisf_header_parses(&bytes, &planned, "a baseline unit");
        bytes
    }

    fn gray(samples: Vec<u16>) -> (Document, Vec<Samples>) {
        let spec = ImageSpec::new(samples.len() as u32, 1, 1, SampleFormat::U16).expect("sizes");
        (Document::from(spec), vec![Samples::U16(samples)])
    }

    /// The `attachment:position:size` of the `n`th image of a unit.
    fn attachment(header: &str, n: usize) -> (usize, usize) {
        let rest = header
            .split("location=\"attachment:")
            .nth(n + 1)
            .expect("an attached block");
        let value = &rest[..rest.find('"').expect("a closing quote")];
        let (position, size) = value.split_once(':').expect("position:size");
        (
            position.parse().expect("a position"),
            size.parse().expect("a size"),
        )
    }

    /// Ability 1, a monolithic file: the signature, the header length and the reserved bytes of
    /// §9.2, the header at byte 16, and every block of every image inside the one file, beyond
    /// the header, with no `url()` or `path()` location.
    #[test]
    fn a_monolithic_file() {
        let (mut document, mut samples) = gray(vec![1, 2, 3]);
        let (second, second_samples) = gray(vec![4, 5]);
        document.push(second.images()[0].clone());
        samples.extend(second_samples);
        let bytes = unit(&document, &samples);
        assert_eq!(&bytes[..8], b"XISF0100");
        assert_eq!(&bytes[12..16], &[0, 0, 0, 0]);
        let header = xisf_header(&bytes);
        assert!(header.starts_with("<?xml"), "{header}");
        assert!(header.ends_with("</xisf>"), "{header}");
        let end = 16 + header.len();
        assert!(!header.contains("url("));
        assert!(!header.contains("path("));
        assert_eq!(count(header.as_bytes(), b"location=\"attachment:"), 2);
        for (n, size) in [6, 4].into_iter().enumerate() {
            let (position, length) = attachment(header, n);
            assert_eq!(length, size);
            assert!(
                position >= end && position + length <= bytes.len(),
                "{position}"
            );
        }
    }

    /// Ability 2, the `Metadata` element with its mandatory properties: one `Metadata`, before
    /// the image, holding `XISF:CreationTime` as a `TimePoint` and `XISF:CreatorApplication` as
    /// a `String`, with the statements the caller made.
    #[test]
    fn the_metadata_element_with_its_mandatory_properties() {
        let (document, samples) = gray(vec![1]);
        let bytes = unit(&document, &samples);
        let header = xisf_header(&bytes);
        assert_eq!(count(header.as_bytes(), b"<Metadata>"), 1);
        let metadata = header.find("<Metadata>").expect("a Metadata");
        assert!(metadata < header.find("<Image ").expect("an Image"));
        let end = header.find("</Metadata>").expect("its end");
        let element = &header[metadata..end];
        assert!(
            element.contains(
                r#"<Property id="XISF:CreationTime" type="TimePoint" value="2023-11-14T22:13:20Z"/>"#
            ),
            "{element}"
        );
        assert!(
            element.contains(r#"<Property id="XISF:CreatorApplication" type="String">"#),
            "{element}"
        );
        // A statement of the caller's is the value.
        let options = options(Format::Xisf).with_creator_application("a tool 1.2");
        let plan = options.plan(&document);
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        writer.write_image(samples[0].as_slice()).expect("writes");
        let bytes = writer.finish().expect("finishes").0;
        assert!(
            xisf_header(&bytes).contains(
                r#"<Property id="XISF:CreatorApplication" type="String">a tool 1.2</Property>"#
            ),
            "{}",
            xisf_header(&bytes)
        );
    }

    /// Ability 3, properties of every 8-, 16-, 32- and 64-bit scalar type, graded as text in
    /// each type's §8.3 grammar: the text is the `value`, and rereads equal where the build
    /// reads, since the writer formats no property scalar. Each is written beside the image and
    /// in `Metadata`.
    #[test]
    fn properties_of_every_scalar_type() {
        use PropertyType as P;
        let scalars: [(P, &[&str]); 11] = [
            (P::Boolean, &["true", "false"]),
            (P::Int8, &["-128", "0", "127"]),
            (P::UInt8, &["0", "255"]),
            (P::Int16, &["-32768", "32767"]),
            (P::UInt16, &["0", "65535"]),
            (P::Int32, &["-2147483648", "2147483647"]),
            (P::UInt32, &["0", "4294967295"]),
            (P::Int64, &["-9223372036854775808", "9223372036854775807"]),
            (P::UInt64, &["0", "18446744073709551615"]),
            (P::Float32, &["0.5", "-3.4028235e38", "1.17549435E-38"]),
            (
                P::Float64,
                &["-0.0", "1.7976931348623157e308", "2.2250738585072014e-308"],
            ),
        ];
        // The image's properties take any identifier of the §8.4.1 pattern; `Metadata` holds the
        // `XISF:` namespace under `Strict`.
        let mut image_properties = Vec::new();
        let mut metadata_properties = Vec::new();
        for (ty, values) in &scalars {
            for (n, value) in values.iter().enumerate() {
                let tail = format!("{}:{}", ty.as_str(), ["A", "B", "C"][n]);
                image_properties.push(Property::new(&format!("Test:{tail}"), ty.clone(), value));
                metadata_properties.push(Property::new(&format!("XISF:{tail}"), ty.clone(), value));
            }
        }
        let (mut document, samples) = gray(vec![1]);
        document.images_mut()[0]
            .properties_mut()
            .extend(image_properties.iter().cloned());
        document
            .properties_mut()
            .extend(metadata_properties.iter().cloned());
        let bytes = unit(&document, &samples);
        let header = xisf_header(&bytes);
        for p in image_properties.iter().chain(&metadata_properties) {
            let text = p.value().as_str().expect("text");
            let stated = format!(
                r#"<Property id="{}" type="{}" value="{text}"/>"#,
                p.id(),
                p.property_type().as_str()
            );
            assert_eq!(count(header.as_bytes(), stated.as_bytes()), 1, "{stated}");
        }
        assert_rereads_equal(&bytes, &metadata_properties, &image_properties);
    }

    #[cfg(feature = "read")]
    fn assert_rereads_equal(bytes: &[u8], metadata: &[Property], image: &[Property]) {
        let (document, images) = common::xisf_units::reread_properties(bytes);
        for (scope, properties) in [(&document, metadata), (&images[0], image)] {
            for want in properties {
                let got = scope
                    .iter()
                    .find(|p| p.id() == want.id())
                    .unwrap_or_else(|| panic!("{} does not reread", want.id()));
                assert_eq!(got.property_type(), want.property_type(), "{}", want.id());
                assert_eq!(got.value().as_str(), want.value().as_str(), "{}", want.id());
            }
        }
    }

    #[cfg(not(feature = "read"))]
    fn assert_rereads_equal(_: &[u8], _: &[Property], _: &[Property]) {}

    /// Ability 4, a single `Image`: the unit holds one `Image` element, and under `read` the
    /// reader walks one position.
    #[test]
    fn a_single_image() {
        let (document, samples) = gray(vec![1, 2]);
        let bytes = unit(&document, &samples);
        let header = xisf_header(&bytes);
        assert_eq!(count(header.as_bytes(), b"<Image "), 1, "{header}");
        assert_eq!(
            count(header.as_bytes(), b"</Image>") + count(header.as_bytes(), b"/></xisf>"),
            1
        );
        assert_one_position(&bytes);
    }

    #[cfg(feature = "read")]
    fn assert_one_position(bytes: &[u8]) {
        let mut reader = astroframe::Reader::seekable(std::io::Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("walks"));
        assert!(!reader.next_image().expect("walks"));
    }

    #[cfg(not(feature = "read"))]
    fn assert_one_position(_: &[u8]) {}

    /// Ability 5, an attached pixel block: the `Image` states `location="attachment:p:n"` and
    /// those bytes are the samples, little-endian.
    #[test]
    fn an_attached_pixel_block() {
        let (document, samples) = gray(vec![0x0102, 0x0304]);
        let bytes = unit(&document, &samples);
        let (position, size) = attachment(xisf_header(&bytes), 0);
        assert_eq!(size, 4);
        assert_eq!(&bytes[position..position + size], &[0x02, 0x01, 0x04, 0x03]);
        assert_eq!(bytes.len(), position + size);
    }

    /// Ability 6, planar storage: three channels of two samples are stored one channel after
    /// another, whether the `Image` states `pixelStorage` as `Planar` or leaves it at its
    /// default, and never as `Normal`.
    #[test]
    fn planar_storage() {
        let samples = vec![Samples::U16(vec![10, 11, 20, 21, 30, 31])];
        let planar = [0x0a, 0, 0x0b, 0, 0x14, 0, 0x15, 0, 0x1e, 0, 0x1f, 0];
        for stated in [None, Some(PixelStorage::Planar)] {
            let mut spec = ImageSpec::new(2, 1, 3, SampleFormat::U16).expect("sizes");
            spec.pixel_storage = stated;
            let bytes = unit(&Document::from(spec), &samples);
            let header = xisf_header(&bytes);
            assert!(!header.contains(r#"pixelStorage="Normal""#), "{header}");
            let (position, size) = attachment(header, 0);
            assert_eq!(&bytes[position..position + size], &planar, "{stated:?}");
        }
    }

    /// Ability 7, `UInt16` samples: `sampleFormat="UInt16"` and each sample as two bytes, least
    /// significant first, at the extremes.
    #[test]
    fn uint16_samples() {
        let (document, samples) = gray(vec![0, 1, 255, 256, 32768, 65535]);
        let bytes = unit(&document, &samples);
        let header = xisf_header(&bytes);
        assert!(header.contains(r#"sampleFormat="UInt16""#), "{header}");
        let (position, size) = attachment(header, 0);
        assert_eq!(
            &bytes[position..position + size],
            &[0, 0, 1, 0, 255, 0, 0, 1, 0, 128, 255, 255]
        );
    }

    /// Ability 8, Gray and RGB: a one-channel image stated `Gray` and a three-channel one
    /// stated `RGB`, each with the colour space the `Image` names and the channels it holds.
    #[test]
    fn gray_and_rgb() {
        for (space, channels, name) in [(ColorSpace::Gray, 1, "Gray"), (ColorSpace::Rgb, 3, "RGB")]
        {
            let mut spec = ImageSpec::new(2, 1, channels, SampleFormat::U16).expect("sizes");
            spec.color_space = Some(space);
            let samples = vec![Samples::U16(vec![7; (2 * channels) as usize])];
            let bytes = unit(&Document::from(spec), &samples);
            let header = xisf_header(&bytes);
            assert!(
                header.contains(&format!(r#"geometry="2:1:{channels}""#)),
                "{header}"
            );
            // `Gray` is the default colour space, which a writer may state or leave out.
            let stated = header.contains(&format!(r#"colorSpace="{name}""#));
            assert!(stated || name == "Gray", "{header}");
            assert!(!header.contains(&format!(
                r#"colorSpace="{}""#,
                if name == "Gray" { "RGB" } else { "Gray" }
            )));
            assert_color_space(&bytes, space);
        }
    }

    #[cfg(feature = "read")]
    fn assert_color_space(bytes: &[u8], want: ColorSpace) {
        let mut reader = astroframe::Reader::seekable(std::io::Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("walks"));
        let header = reader.current_header().expect("a header");
        assert_eq!(header.color_space().unwrap_or_default(), want);
    }

    #[cfg(not(feature = "read"))]
    fn assert_color_space(_: &[u8], _: ColorSpace) {}
}

/// What the reader accepts of an XISF unit and the writer never needs it to: the output of the
/// writer is the strict form of each rule the reader relaxes, on its bytes. Each assertion is
/// named in the leniency table of `tests/COVERAGE.md`.
#[cfg(feature = "xisf")]
mod needs_no_relaxation {
    use super::*;
    use astroframe::BlockLocation;

    /// The reader strips whitespace before it decodes embedded data, and takes `inline` where
    /// §11.5 forbids it for an `Image`; the writer's embedded text is the encoding's alphabet
    /// alone, Base16 in lower case, Base64 padded, and an `Image` is never `inline`.
    #[test]
    fn embedded_data_is_the_alphabet_alone_and_no_image_is_inline() {
        for (location, encoding, allowed) in [
            (
                BlockLocation::EmbeddedBase64,
                "base64",
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=",
            ),
            (BlockLocation::EmbeddedBase16, "hex", "0123456789abcdef"),
        ] {
            let spec = ImageSpec::new(40, 2, 1, SampleFormat::U16).expect("sizes");
            let options = options(Format::Xisf).with_location(location);
            let mut writer = options
                .plan(&Document::from(spec))
                .sequential(Vec::new())
                .expect("opens");
            writer
                .write_image(Samples::U16(vec![0xabcd; 80]).as_slice())
                .expect("writes");
            let bytes = writer.finish().expect("finishes").0;
            let header = xisf_header(&bytes);
            let open = format!(r#"<Data encoding="{encoding}">"#);
            let start = header.find(&open).expect("embedded data") + open.len();
            let data = &header[start..start + header[start..].find("</Data>").expect("its end")];
            assert!(data.len() > 100, "{encoding}");
            assert!(
                data.chars().all(|c| allowed.contains(c)),
                "{encoding}: {data}"
            );
            if encoding == "base64" {
                assert_eq!(data.len() % 4, 0);
            }
            assert!(!header.contains(r#"location="inline"#), "{header}");
        }
    }
}
