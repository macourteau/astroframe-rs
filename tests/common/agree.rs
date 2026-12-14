//! Criterion 27, *The query and the write agree*, and criterion 28, *No silent loss*, as one
//! check a test runs on a document and its options: the plan is pure and its verdict is the
//! outcome, the file it writes is reread and diffed against `WritePlan::document()` per
//! category of the losslessness table ([`diff_fits`]), and the findings and the predicates are
//! graded against that diff.
//!
//! | Row of criterion 27 | Asserted |
//! | --- | --- |
//! | Pure, and the verdict is the outcome | Two plans have equal reports and residencies; a plan not refused builds a writer on both sink kinds, which take the samples and finish, and write the same bytes, or, for an XISF header written last into a seekable sink's reservation, the same stored blocks |
//! | Lossless means round trip | `samples_lossless()` holds exactly when the plan is not refused and no `Converted` finding is on `Subject::Samples`, and then no Samples or Scaling difference exists; `metadata_lossless()` holds exactly when none is `NotWritten` or `Altered`, and then no value is lost |
//! | Complete | Every difference is named where the diff addresses it (image, subject, position): a value lost by `NotWritten` or `Altered`; a value restated by a `Note`, a copy of a card the writer owns among them, whose fact the diff holds against the reread image |
//! | Truthful | An item under `NotWritten` or `Altered` is lost on reread; one under `Note` is not; one under `NonConforming` rereads as stated; no `NotWritten` or `Altered` finding is on `Subject::Samples` |
//! | Converted | With no `Converted` finding, the plan's document is the caller's |
//! | The same list afterwards | `finish` returns the plan's findings, in order, then only `Note`s, with `bytes_written` the file's length, and every predicate answers as the plan's did |
//!
//! The diff knows each target's cells: [`diff_fits`] and [`diff_xisf`]. An XISF unit's header
//! is also graded by an independent XML parser.

use std::io::Cursor;

use astroframe::{
    BlockLocation, Document, Effect, Finding, Format, SinkKind, Subject, Supply, WriteOptions,
    WritePlan, WriteReport,
};

use super::roundtrip::{Address, Difference, Loss, Native, diff_fits, diff_xisf, tuples};

/// The check, on `document` under `options`, whose image `i` is supplied `samples[i]`. It
/// returns the bytes written.
#[track_caller]
pub fn assert_query_and_write_agree(
    options: &WriteOptions,
    document: &Document,
    samples: &[Native],
    what: &str,
) -> Vec<u8> {
    assert_query_and_write_agree_on(
        options,
        document,
        samples,
        &[SinkKind::Sequential, SinkKind::Seekable],
        what,
    )
}

/// [`assert_query_and_write_agree`] on the sink kinds `sinks` alone, for a set that writes each
/// unit on one kind. Every unit written is reread and graded, and two units of one plan must be
/// one unit ([`assert_same_unit`]).
#[track_caller]
pub fn assert_query_and_write_agree_on(
    options: &WriteOptions,
    document: &Document,
    samples: &[Native],
    sinks: &[SinkKind],
    what: &str,
) -> Vec<u8> {
    // Two writes are compared byte for byte, and the default reads the clock.
    assert!(
        options.creation_time.is_some(),
        "{what}: the byte comparison needs a stated creation_time"
    );
    let plan = options.plan(document);
    let again = options.plan(document);
    assert!(plan.report() == again.report(), "{what}: two plans differ");
    for sink in [SinkKind::Sequential, SinkKind::Seekable] {
        for supply in [Supply::Whole, Supply::Runs] {
            assert_eq!(
                plan.residency(sink, supply),
                again.residency(sink, supply),
                "{what}: two residencies differ"
            );
        }
    }
    if plan.is_refused() {
        assert!(
            plan.sequential(Vec::new()).is_err(),
            "{what}: a refused plan opens"
        );
        assert!(
            again.seekable(Cursor::new(Vec::new())).is_err(),
            "{what}: a refused plan opens"
        );
        return Vec::new();
    }
    assert_predicates(&plan, what);
    assert_converted(&plan, document, what);

    // The verdict is the outcome, on each sink kind, and the report afterwards is the plan's.
    let report = plan.report().clone();
    let mut written: Vec<(Vec<u8>, WriteReport)> = sinks
        .iter()
        .map(|&sink| {
            let seekable = sink == SinkKind::Seekable;
            write(options.plan(document), seekable, samples, what)
        })
        .collect();
    let (first, _) = &written[0];
    for (i, (bytes, after)) in written.iter().enumerate() {
        assert_same_unit(options, first, bytes, what);
        assert_same_list_afterwards(&report, after, bytes.len(), what);
        // A unit of the same bytes as the first rereads as the first did.
        if i == 0 || bytes != first {
            assert_reread_agrees(&plan, bytes, samples, what);
        }
    }
    written.swap_remove(0).0
}

/// Criteria 27 and 28 on one written unit: every difference its reread shows is named by a
/// finding, as the predicates allow, and every finding is truthful.
#[track_caller]
fn assert_reread_agrees(plan: &WritePlan, bytes: &[u8], samples: &[Native], what: &str) {
    let findings = plan.report().findings();
    let diff = match plan.report().target() {
        Format::Fits => diff_fits(plan.document(), plan.report().images(), bytes, samples),
        _ => {
            xml(bytes, plan.document(), what);
            diff_xisf(plan.document(), plan.report().images(), bytes, samples)
        }
    };
    for difference in &diff {
        assert!(
            findings.iter().any(|f| names(f, difference)),
            "{what}: no finding names a difference: {}\n{}",
            difference.what,
            plan.report()
        );
        if plan.samples_lossless() {
            assert!(
                !difference.category.is_samples(),
                "{what}: samples_lossless() and {}",
                difference.what
            );
        }
        if plan.metadata_lossless() {
            assert!(
                difference.loss != Loss::Lost || difference.category.is_samples(),
                "{what}: metadata_lossless() and {} is lost",
                difference.what
            );
        }
    }
    for finding in findings {
        assert_truthful(finding, findings, &diff, what);
    }
}

/// Two units one plan wrote, on two sink kinds, are one unit: the same bytes, or, when an XISF
/// header states what the attached stored bytes decide and a seekable sink wrote it last into
/// its reservation, the same stored blocks, in the same order (criterion *Supply does not change
/// bytes*): only the header's positions and the slack after it may differ. An embedded unit is
/// held on either sink, so it is the same bytes.
#[track_caller]
fn assert_same_unit(options: &WriteOptions, first: &[u8], other: &[u8], what: &str) {
    let header_last = options.format == Format::Xisf
        && options.location == BlockLocation::Attachment
        && (options.compression.is_some() || options.checksum.is_some());
    if !header_last {
        assert!(
            first == other,
            "{what}: the sink kinds write different bytes"
        );
        return;
    }
    let (ours, theirs) = (attachments(first), attachments(other));
    assert_eq!(
        ours.len(),
        theirs.len(),
        "{what}: the sink kinds store different blocks"
    );
    for (a, b) in ours.into_iter().zip(theirs) {
        assert!(
            first[a] == other[b],
            "{what}: the sink kinds store different blocks"
        );
    }
}

/// The byte range of each `attachment:position:size` an XISF unit's header states, in order.
fn attachments(bytes: &[u8]) -> Vec<std::ops::Range<usize>> {
    let length = u32::from_le_bytes(bytes[8..12].try_into().expect("a length")) as usize;
    let header = std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8");
    header
        .split("location=\"attachment:")
        .skip(1)
        .map(|rest| {
            let value = &rest[..rest.find('"').expect("a closing quote")];
            let (position, size) = value.split_once(':').expect("position:size");
            let position: usize = position.parse().expect("a position");
            position..position + size.parse::<usize>().expect("a size")
        })
        .collect()
}

#[cfg(feature = "xisf")]
fn xml(bytes: &[u8], planned: &Document, what: &str) {
    super::xml::assert_xisf_header_parses(bytes, planned, what);
}

#[cfg(not(feature = "xisf"))]
fn xml(_: &[u8], _: &Document, _: &str) {}

/// The differences of `diff` no finding of `plan` names: criterion 28's failures, for a caller
/// that must not print the report, whose details quote metadata (the corpus run).
pub fn unnamed<'a>(plan: &WritePlan, diff: &'a [Difference]) -> Vec<&'a Difference> {
    let findings = plan.report().findings();
    diff.iter()
        .filter(|d| !findings.iter().any(|f| names(f, d)))
        .collect()
}

/// Whether `finding` names `difference`: it stands at its address, and says of the item what
/// the difference shows.
fn names(finding: &Finding, difference: &Difference) -> bool {
    let effect = match difference.loss {
        // A sample converter's output is not the samples supplied: the `Converted` finding on
        // them is what names that (criterion 27's Converted row).
        Loss::Lost if difference.category.is_samples() && finding.effect() == Effect::Converted => {
            true
        }
        Loss::Lost => matches!(finding.effect(), Effect::NotWritten | Effect::Altered),
        Loss::Restated => finding.effect() == Effect::Note,
    };
    let at = match (&difference.address, finding.subject()) {
        (Address::Samples(i), Subject::Samples) => finding.image() == Some(*i),
        (Address::Attribute(i, name), Subject::Attribute(a)) => {
            finding.image() == Some(*i) && a == *name
        }
        (Address::Keyword(scope, position), Subject::Keyword(_)) => {
            finding.image() == *scope && finding.position() == Some(*position)
        }
        // A document keyword an XISF unit writes under every image rereads there, so one
        // altered, or written without a part of it, is an unplanned keyword of each image as
        // well as its own difference.
        (Address::Extra(scope), Subject::Keyword(_)) => {
            finding.image() == *scope || finding.image().is_none()
        }
        (Address::Property(scope, position), Subject::Property(_)) => {
            finding.image() == *scope && finding.position() == Some(*position)
        }
        (Address::ExtraProperties(scope), Subject::Property(_)) => finding.image() == *scope,
        // A finding on the members of a namespace, an astrometric solution not written whole,
        // names each member of its list.
        (Address::Property(scope, _), Subject::Properties) => finding.image() == *scope,
        (Address::Document, Subject::Document) => finding.image().is_none(),
        // A generated property has no subject of its own: the plan's `Note` on the document
        // names it by its identifier.
        (Address::Generated(id), Subject::Document) => {
            finding.image().is_none() && finding.detail().contains(&format!("`{id}`"))
        }
        (Address::Setting(name), Subject::Setting(s)) => s == *name,
        _ => false,
    };
    effect && at
}

/// The Truthful row: what a finding says of its item is what the reread shows.
fn assert_truthful(finding: &Finding, findings: &[Finding], diff: &[Difference], what: &str) {
    let address = match finding.subject() {
        Subject::Keyword(_) => finding
            .position()
            .map(|p| Address::Keyword(finding.image(), p)),
        Subject::Property(_) => finding
            .position()
            .map(|p| Address::Property(finding.image(), p)),
        Subject::Attribute(name) => finding.image().and_then(|i| {
            ATTRIBUTES
                .iter()
                .find(|a| **a == name)
                .map(|a| Address::Attribute(i, a))
        }),
        Subject::Samples => {
            assert!(
                !matches!(finding.effect(), Effect::NotWritten | Effect::Altered),
                "{what}: a loss on the samples: {finding:?}"
            );
            None
        }
        _ => None,
    };
    let Some(address) = address else {
        return;
    };
    let at = |loss: Option<Loss>| {
        diff.iter()
            .any(|d| d.address == address && loss.is_none_or(|l| d.loss == l))
    };
    // A source's range the reader could not use is a declaration `WritePlan::document()` does
    // not hold, its `bounds` being `None`: it is absent on reread when the reread shows what
    // the document states there.
    if finding.effect() == Effect::NotWritten
        && finding.cause() == Some(astroframe::Cause::ValueUnavailable)
        && address == Address::Attribute(finding.image().unwrap_or_default(), "bounds")
    {
        assert!(
            !at(None),
            "{what}: an unusable range rereads as other than unstated: {finding:?}"
        );
        return;
    }
    // An item another finding reports a part of lost, a comment outside `Char` say, rereads as
    // stated but for that part, which is that finding's to grade.
    let part_lost = findings.iter().any(|f| {
        matches!(f.effect(), Effect::NotWritten | Effect::Altered)
            && (f.image(), f.subject(), f.position())
                == (finding.image(), finding.subject(), finding.position())
    });
    match finding.effect() {
        Effect::NotWritten | Effect::Altered => assert!(
            at(Some(Loss::Lost)),
            "{what}: an item reported {:?} is not lost on reread: {finding:?}",
            finding.effect()
        ),
        Effect::NonConforming if part_lost => {}
        Effect::NonConforming => assert!(
            !at(None),
            "{what}: a NonConforming item does not reread as stated: {finding:?}"
        ),
        // A `Note`, `WriterOwned` on a keyword whose card is absent states a fact the diff
        // has held against the reread image: restated, never lost.
        Effect::Note => assert!(
            !at(Some(Loss::Lost)),
            "{what}: an item reported Note is lost on reread: {finding:?}"
        ),
        _ => {}
    }
}

/// The eleven `ImageSpec` attributes, by field name.
const ATTRIBUTES: [&str; 11] = [
    "bounds",
    "color_space",
    "pixel_storage",
    "offset",
    "orientation",
    "image_type",
    "id",
    "uuid",
    "cfa",
    "resolution",
    "display_function",
];

/// The predicates of § What lossless means, per category, from the findings alone.
fn assert_predicates(plan: &WritePlan, what: &str) {
    let findings = plan.report().findings();
    let converted = findings
        .iter()
        .any(|f| f.effect() == Effect::Converted && f.subject() == Subject::Samples);
    let lost = findings
        .iter()
        .any(|f| matches!(f.effect(), Effect::NotWritten | Effect::Altered));
    assert_eq!(
        plan.samples_lossless(),
        !converted,
        "{what}: samples_lossless()"
    );
    assert_eq!(
        plan.metadata_lossless(),
        !lost,
        "{what}: metadata_lossless()"
    );
}

/// The Converted row, for a plan with no `Converted` finding: the plan's document is the
/// caller's, scope by scope.
fn assert_converted(plan: &WritePlan, document: &Document, what: &str) {
    let findings = plan.report().findings();
    if findings.iter().any(|f| f.effect() == Effect::Converted) {
        return;
    }
    let planned = plan.document();
    assert_eq!(
        tuples(planned.keywords()),
        tuples(document.keywords()),
        "{what}: the plan's document keywords are not the caller's"
    );
    assert_eq!(planned.images().len(), document.images().len(), "{what}");
    for (i, (p, c)) in planned.images().iter().zip(document.images()).enumerate() {
        assert_eq!(
            tuples(p.keywords()),
            tuples(c.keywords()),
            "{what}: image {i}'s keywords are not the caller's"
        );
        assert_eq!(
            p.properties().len(),
            c.properties().len(),
            "{what}: image {i}'s properties are not the caller's"
        );
    }
}

/// The same list afterwards: the plan's findings, then only `Note`s, and the same answers.
fn assert_same_list_afterwards(plan: &WriteReport, after: &WriteReport, len: usize, what: &str) {
    let (before, later) = (plan.findings(), after.findings());
    assert!(later.len() >= before.len(), "{what}: findings were dropped");
    assert!(
        later[..before.len()] == *before,
        "{what}: finish reports other findings"
    );
    assert!(
        later[before.len()..]
            .iter()
            .all(|f| f.effect() == Effect::Note),
        "{what}: finish adds a finding that is not a Note"
    );
    assert_eq!(after.bytes_written(), Some(len as u64), "{what}");
    let answers = |r: &WriteReport| {
        [
            r.is_refused(),
            r.samples_lossless(),
            r.metadata_lossless(),
            r.is_lossless(),
            r.is_verbatim(),
            r.is_conforming(),
        ]
    };
    assert_eq!(
        answers(after),
        answers(plan),
        "{what}: the predicates moved"
    );
}

/// The bytes `plan` writes, every image supplied whole, and the final report.
fn write(
    plan: WritePlan,
    seekable: bool,
    samples: &[Native],
    what: &str,
) -> (Vec<u8>, WriteReport) {
    fn feed<W: std::io::Write>(
        mut writer: astroframe::Writer<W>,
        samples: &[Native],
        what: &str,
    ) -> (W, WriteReport) {
        for (i, image) in samples.iter().enumerate() {
            writer
                .write_image(image.to_samples().as_slice())
                .unwrap_or_else(|e| panic!("{what}: image {i} is refused: {e}"));
        }
        writer
            .finish()
            .unwrap_or_else(|e| panic!("{what}: finish fails: {e}"))
    }
    if seekable {
        let writer = plan
            .seekable(Cursor::new(Vec::new()))
            .unwrap_or_else(|e| panic!("{what}: a plan not refused does not open: {e}"));
        let (sink, report) = feed(writer, samples, what);
        (sink.into_inner(), report)
    } else {
        let writer = plan
            .sequential(Vec::new())
            .unwrap_or_else(|e| panic!("{what}: a plan not refused does not open: {e}"));
        feed(writer, samples, what)
    }
}
