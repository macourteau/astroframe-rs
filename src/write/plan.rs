//! Station 2 of the write validation order: [`WritePlan`], the one place that decides whether
//! something can be written.
//!
//! Every write rule, every finding and the order of station 2 live in this file. [`plan`]
//! destructures [`WriteOptions`] once, into one value per stage, and each step takes the values
//! it reads and nothing else: no step function takes the options whole, so a step that read
//! another stage's setting would show it in its signature.
//!
//! What a format or a capability this build lacks becomes is decided at item level, by a
//! function defined twice, the real one under its feature and the refusal under
//! `not(feature)`. No statement here carries a `cfg`.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::{
    BlockLocation, Checksum, Codec, Compression, Conformance, FitsLayout, FitsStringPadding,
    Subblocks, WriteOptions,
};
use crate::error::{Error, Result};
use crate::header::{ColorSpace, Format, Orientation, PixelStorage};
use crate::limits::Limits;
use crate::metadata::{ByteOrder, DisplayFunction, Keyword, Property, PropertyValue, Resolution};
use crate::normalize::{SampleRange, Scaling};
use crate::samples::SampleFormat;
use crate::spec::{Document, FeedOrder, ImageSpec};

// ------------------------------------------------------------------ conformance wording

/// The setting a `Strict` conformance finding names, as a caller types it.
macro_rules! conformance_setting {
    () => {
        "`WriteOptions::conformance`"
    };
}

/// The value that writes what a `Strict` conformance finding leaves out, as a caller types it.
macro_rules! lenient_value {
    () => {
        "`Conformance::Lenient`"
    };
}

/// The `detail` of a `NotWritten`, `Conformance` finding under `Strict`: what was found and the
/// section that forbids it, then the setting that writes it. A string literal, so the finding
/// allocates nothing.
#[cfg_attr(not(feature = "fits"), allow(unused_macros))]
macro_rules! strict_not_written {
    ($found:literal, $section:literal) => {
        concat!(
            $found,
            " (",
            $section,
            "); set ",
            conformance_setting!(),
            " to ",
            lenient_value!(),
            " to write it as given"
        )
    };
}

/// The `detail` of a `Refused`, `Conformance` finding under `Strict`: both corrections, the
/// caller's own and the setting's.
#[cfg_attr(not(test), allow(unused_macros))]
macro_rules! strict_refused {
    ($found:literal, $section:literal, $correction:literal, $lenient_writes:literal) => {
        concat!(
            $found,
            " (",
            $section,
            "); ",
            $correction,
            ", or set ",
            conformance_setting!(),
            " to ",
            lenient_value!(),
            " to write ",
            $lenient_writes
        )
    };
}

/// The `detail` of a `NonConforming` finding under `Lenient`.
#[cfg_attr(not(feature = "fits"), allow(unused_macros))]
macro_rules! lenient_written {
    ($found:literal, $section:literal) => {
        concat!(
            $found,
            " (",
            $section,
            "); written as given because ",
            conformance_setting!(),
            " is ",
            lenient_value!()
        )
    };
}

// ------------------------------------------------------------------ the plan

/// What writing a document under one [`WriteOptions`] value will do, decided before anything is
/// written.
///
/// A plan answers three questions: whether the write can happen ([`is_refused`](Self::is_refused)),
/// what a reread will report differently from the description (the findings of its
/// [`report`](Self::report)), and what memory the writer will hold
/// ([`residency`](Self::residency)). It holds its own copy of the document, so editing the
/// caller's document or options afterwards changes nothing here.
///
/// | Predicate | Holds when |
/// | --- | --- |
/// | `is_refused()` | Some finding is [`Effect::Refused`] |
/// | `samples_lossless()` | Not refused, and no finding is [`Effect::Converted`] with [`Subject::Samples`] |
/// | `metadata_lossless()` | Not refused, and no finding is [`Effect::NotWritten`] or [`Effect::Altered`] |
/// | `is_lossless()` | Both halves hold |
/// | `is_verbatim()` | `is_lossless()`, and no finding is [`Effect::Converted`] |
///
/// Every predicate is derived from the findings and from nothing else. Whether the output
/// conforms to its specification is the report's
/// [`is_conforming`](WriteReport::is_conforming).
#[derive(Debug)]
#[must_use]
pub struct WritePlan {
    document: Document,
    report: WriteReport,
    unit: Unit,
}

impl WritePlan {
    /// The findings, in validation order, and what the plan resolved for each image.
    pub fn report(&self) -> &WriteReport {
        &self.report
    }

    /// Whether some finding is [`Effect::Refused`]: no file can be written.
    pub fn is_refused(&self) -> bool {
        self.report.is_refused()
    }

    /// Whether a reread returns the samples supplied: the plan is not refused and no finding is
    /// [`Effect::Converted`] with [`Subject::Samples`].
    pub fn samples_lossless(&self) -> bool {
        self.report.samples_lossless()
    }

    /// Whether a reread reports the metadata [`document`](Self::document) states: the plan is
    /// not refused and no finding is [`Effect::NotWritten`] or [`Effect::Altered`].
    pub fn metadata_lossless(&self) -> bool {
        self.report.metadata_lossless()
    }

    /// Both [`samples_lossless`](Self::samples_lossless) and
    /// [`metadata_lossless`](Self::metadata_lossless).
    pub fn is_lossless(&self) -> bool {
        self.report.is_lossless()
    }

    /// [`is_lossless`](Self::is_lossless), and no finding is [`Effect::Converted`]: the plan's
    /// document is the caller's.
    pub fn is_verbatim(&self) -> bool {
        self.report.is_verbatim()
    }

    /// The document that is written: the caller's, as it was when the plan was made. Every
    /// [`Finding::position`] is an index into its lists.
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// How much the writer will hold on a `sink` of that kind when samples arrive as `supply`
    /// says, as a class and a bound in bytes, before anything is allocated.
    ///
    /// A document has one class, decided by what is held: [`Residency::Unit`] when any stored
    /// block is held until the write ends, else [`Residency::Image`] when an image-sized buffer
    /// is held while its image is written, else [`Residency::Streaming`]. The bound counts what
    /// the writer allocates. It counts neither the caller's sample buffers nor the description,
    /// property block bytes included, and it takes every held block at its uncompressed size.
    /// It saturates at `u64::MAX`, so the query cannot fail. A caller with a memory budget
    /// compares [`Residency::bytes`] with it and skips the frame.
    pub fn residency(&self, sink: SinkKind, supply: Supply) -> Residency {
        self.unit.residency(sink, supply)
    }

    /// The plan, when it is lossless; otherwise an error naming why.
    ///
    /// It consumes the plan: a caller that wants the report on failure reads
    /// [`report`](Self::report) first. It is the one strict form. A check of one half alone is
    /// the caller's, a test of [`samples_lossless`](Self::samples_lossless) or
    /// [`metadata_lossless`](Self::metadata_lossless). A finding written outside the
    /// specification under [`Conformance::Lenient`] is not a loss.
    ///
    /// # Errors
    ///
    /// For a refused plan, the class of its first [`Effect::Refused`] finding:
    /// [`Error::Unsupported`] for the causes [`Cause::TargetFormat`], [`Cause::Conformance`],
    /// [`Cause::Build`] and [`Cause::Declined`], [`Error::LimitExceeded`] for
    /// [`Cause::ReaderLimits`], and [`Error::InvalidRequest`] for [`Cause::Invalid`] and
    /// [`Cause::Converter`]. For a plan that is not refused and not lossless,
    /// [`Error::Unsupported`] naming the first finding that breaks either half.
    pub fn require_lossless(self) -> Result<WritePlan> {
        if let Some(error) = self.report.refusal() {
            return Err(error);
        }
        match self.report.loss() {
            Some(error) => Err(error),
            None => Ok(self),
        }
    }
}

// ------------------------------------------------------------------ the report

/// The findings of a plan, in validation order, and what it resolved for each image.
///
/// Its `Display` prints one line per finding, for a person: a tool prints a refused plan's
/// report as its skip message. The text is not an interface; the structure is read from
/// [`findings`](Self::findings).
#[derive(Clone, Debug, PartialEq)]
pub struct WriteReport {
    target: Format,
    findings: Vec<Finding>,
    images: Vec<ImageReport>,
    bytes_written: Option<u64>,
}

impl WriteReport {
    /// The target format.
    pub fn target(&self) -> Format {
        self.target
    }

    /// Whether some finding is [`Effect::Refused`].
    pub fn is_refused(&self) -> bool {
        self.any(|f| f.effect == Effect::Refused)
    }

    /// Not refused, and no finding is [`Effect::Converted`] with [`Subject::Samples`].
    pub fn samples_lossless(&self) -> bool {
        !self.is_refused() && !self.any(Finding::converts_samples)
    }

    /// Not refused, and no finding is [`Effect::NotWritten`] or [`Effect::Altered`].
    pub fn metadata_lossless(&self) -> bool {
        !self.is_refused() && !self.any(Finding::loses_metadata)
    }

    /// Both [`samples_lossless`](Self::samples_lossless) and
    /// [`metadata_lossless`](Self::metadata_lossless).
    pub fn is_lossless(&self) -> bool {
        self.samples_lossless() && self.metadata_lossless()
    }

    /// [`is_lossless`](Self::is_lossless), and no finding is [`Effect::Converted`].
    pub fn is_verbatim(&self) -> bool {
        self.is_lossless() && !self.any(|f| f.effect == Effect::Converted)
    }

    /// Whether no finding is [`Effect::NonConforming`]: always true under
    /// [`Conformance::Strict`]. It covers the rules [`WriteOptions::conformance`] moves and
    /// nothing wider.
    pub fn is_conforming(&self) -> bool {
        !self.any(|f| f.effect == Effect::NonConforming)
    }

    /// Every finding, in the order of the write validation order's steps.
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// One report per image, in document order.
    pub fn images(&self) -> &[ImageReport] {
        &self.images
    }

    /// The bytes the write handed its sink: `None` before the write.
    pub fn bytes_written(&self) -> Option<u64> {
        self.bytes_written
    }

    fn any(&self, test: impl Fn(&Finding) -> bool) -> bool {
        self.findings.iter().any(test)
    }

    /// The error of a refused plan, with the class of its first refusal; `None` when the plan
    /// is not refused.
    ///
    /// `cannot write <FORMAT>: <the first refusal>; <n> more refusals and <m> losses are in the
    /// report`, or, when the target's format is missing from this build, the reader's own
    /// wording for that.
    pub(crate) fn refusal(&self) -> Option<Error> {
        let first = self.findings.iter().find(|f| f.effect == Effect::Refused)?;
        let class = first.cause.and_then(Refusal::of).map_or(
            // `Finding::refused` takes a `Refusal`, so a refusal always has one of its causes.
            Class::Unsupported,
            Refusal::class,
        );
        if first.item == Item::Setting("format") {
            return Some(class.error(first.detail.clone().into_owned()));
        }
        let refusals = self
            .findings
            .iter()
            .filter(|f| f.effect == Effect::Refused)
            .count()
            - 1;
        // The quoted finding is a refusal, so every loss is one the text does not quote.
        let losses = self.findings.iter().filter(|f| f.is_loss()).count();
        Some(class.error(format!(
            "cannot write {}: {first}; {refusals} more {} and {losses} {} are in the report{}",
            self.target.as_str(),
            plural(refusals, "refusal", "refusals"),
            plural(losses, "loss", "losses"),
            Self::lenient_clause(self.findings.iter()),
        )))
    }

    /// The error `require_lossless` returns for a plan that is not refused, naming its first
    /// loss; `None` when the plan is lossless.
    fn loss(&self) -> Option<Error> {
        let (index, first) = self
            .findings
            .iter()
            .enumerate()
            .find(|(_, f)| f.is_loss())?;
        let unquoted = self.findings.iter().skip(index + 1);
        let more = unquoted.clone().filter(|f| f.is_loss()).count();
        Some(Error::Unsupported(format!(
            "writing {} is not lossless: {first}; {more} more {} {} in the report{}",
            self.target.as_str(),
            plural(more, "loss", "losses"),
            plural(more, "is", "are"),
            Self::lenient_clause(unquoted),
        )))
    }

    /// The clause naming how many of the losses an error does not quote the conformance setting
    /// lifts, or nothing when it lifts none of them. `unquoted` holds no quoted loss.
    fn lenient_clause<'a>(unquoted: impl Iterator<Item = &'a Finding>) -> String {
        let lifted = unquoted
            .filter(|f| f.is_loss() && f.cause == Some(Cause::Conformance))
            .count();
        if lifted == 0 {
            return String::new();
        }
        format!(
            ", {lifted} of which {} set to {} writes",
            conformance_setting!(),
            lenient_value!()
        )
    }
}

fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

/// One line per finding.
impl fmt::Display for WriteReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, finding) in self.findings.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{finding}")?;
        }
        Ok(())
    }
}

/// What the plan resolved for one image, where the target or a converter forces a choice.
///
/// The **supplied** format is the sample type the caller hands over, the **written** format the
/// type the description has after any conversion and the type a reread reports, and the
/// **stored** format the type on disk after the flip. Supplied and written differ exactly when a
/// conversion applies; written and stored differ exactly when
/// [`unsigned_offset`](Self::unsigned_offset) holds. At a refused image the report states what
/// was described.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageReport {
    supplied_format: SampleFormat,
    written_format: SampleFormat,
    stored_format: SampleFormat,
    scaling: Option<Scaling>,
    unsigned_offset: bool,
    compression: Option<Compression>,
    stored_bytes: Option<u64>,
}

impl ImageReport {
    /// The sample type the caller supplies: the format of the samples the writer accepts.
    pub fn supplied_format(&self) -> SampleFormat {
        self.supplied_format
    }

    /// The sample type after any conversion: what a reread reports.
    pub fn written_format(&self) -> SampleFormat {
        self.written_format
    }

    /// The sample type on disk: `I16` for a `U16` image going to FITS, `U16` for an `I16` image
    /// under its Table 11 pair going to XISF.
    pub fn stored_format(&self) -> SampleFormat {
        self.stored_format
    }

    /// The FITS `BSCALE`/`BZERO` pair that is written: the Table 11 pair the writer states for
    /// `U16`, `U32` and `U64`, the stated pair otherwise. `None` for XISF, which has no scaling.
    pub fn scaling(&self) -> Option<Scaling> {
        self.scaling
    }

    /// Whether the sign bit of every sample is flipped on its way to disk, the storage of FITS
    /// Table 11: a written and a stored format that differ only in signedness.
    pub fn unsigned_offset(&self) -> bool {
        self.unsigned_offset
    }

    /// The compression the plan resolved for this image's block: shuffling dropped for one-byte
    /// samples, the level in force (`None` for LZ4), and the subblocks as `Whole` or `Bytes(n)`,
    /// never `Auto`. `None` for FITS and for plain blocks.
    pub fn compression(&self) -> Option<Compression> {
        self.compression
    }

    /// The size of the image's data unit or block in bytes: a FITS data unit with its padding,
    /// an XISF block as stored. `None` for a compressed block before the write.
    pub fn stored_bytes(&self) -> Option<u64> {
        self.stored_bytes
    }
}

// ------------------------------------------------------------------ findings

/// One thing the write does differently from what the description states, or refuses, or
/// wants a caller to know.
///
/// A finding says which item ([`image`](Self::image), [`subject`](Self::subject),
/// [`position`](Self::position)), what happens to it ([`effect`](Self::effect)), why
/// ([`cause`](Self::cause)), and what a person should read ([`detail`](Self::detail), one
/// sentence naming what was expected and what was found). A [`Effect::Converted`] finding has a
/// [`converter`](Self::converter) and a [`change`](Self::change) and no cause; a refusal a
/// converter caused has a cause and a converter and no change; every other finding has a cause
/// and neither.
///
/// A finding holds its item by reference count, so a finding on a list many images share
/// allocates nothing per image.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    image: Option<usize>,
    item: Item,
    position: Option<usize>,
    effect: Effect,
    cause: Option<Cause>,
    change: Option<Change>,
    converter: Option<Arc<str>>,
    detail: Cow<'static, str>,
}

/// What a finding is about, held by the finding. [`Subject`] borrows from it.
///
/// One variant per variant of [`Subject`]. An attribute is the subject of steps 5.2 and 5.3,
/// and a whole list that of a metadata converter's reordering at step 3a.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
enum Item {
    Samples,
    Attribute(&'static str),
    Keyword(Keyword),
    Property(Property),
    Keywords,
    Properties,
    Setting(&'static str),
    Document,
}

impl Finding {
    /// The image the finding is about, as an index into [`Document::images`]; `None` for the
    /// document as a whole and for a setting.
    pub fn image(&self) -> Option<usize> {
        self.image
    }

    /// What the finding is about. The handle lasts as long as the finding.
    pub fn subject(&self) -> Subject<'_> {
        match &self.item {
            Item::Samples => Subject::Samples,
            Item::Attribute(name) => Subject::Attribute(name),
            Item::Keyword(keyword) => Subject::Keyword(keyword),
            Item::Property(property) => Subject::Property(property),
            Item::Keywords => Subject::Keywords,
            Item::Properties => Subject::Properties,
            Item::Setting(name) => Subject::Setting(name),
            Item::Document => Subject::Document,
        }
    }

    /// For a keyword or a property, its index in the list [`image`](Self::image) selects in
    /// [`WritePlan::document`]; `None` for every other subject, and for every
    /// [`Effect::Converted`] finding. It means something while the plan is held.
    pub fn position(&self) -> Option<usize> {
        self.position
    }

    /// What happens to the item.
    pub fn effect(&self) -> Effect {
        self.effect
    }

    /// Why; `None` for a [`Effect::Converted`] finding.
    pub fn cause(&self) -> Option<Cause> {
        self.cause
    }

    /// What a converter did to the item; `Some` for a [`Effect::Converted`] finding only.
    pub fn change(&self) -> Option<Change> {
        self.change
    }

    /// The name of the converter behind a [`Effect::Converted`] finding, or behind a refusal
    /// with [`Cause::Converter`] or [`Cause::Declined`].
    pub fn converter(&self) -> Option<&str> {
        self.converter.as_deref()
    }

    /// One sentence for a person, naming what was expected and what was found. Not an
    /// interface.
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// A finding that is not a refusal and not a conversion: it has a cause, and neither a
    /// converter nor a change.
    fn new(
        image: Option<usize>,
        item: Item,
        effect: Effect,
        cause: Cause,
        detail: impl Into<Cow<'static, str>>,
    ) -> Finding {
        Finding {
            image,
            item,
            position: None,
            effect,
            cause: Some(cause),
            change: None,
            converter: None,
            detail: detail.into(),
        }
    }

    /// A refusal: the cause is one of those that refuse.
    fn refused(
        image: Option<usize>,
        item: Item,
        refusal: Refusal,
        detail: impl Into<Cow<'static, str>>,
    ) -> Finding {
        Finding::new(image, item, Effect::Refused, refusal.cause(), detail)
    }

    /// A finding on the keyword at `position` of the list `image` selects (`None`: the
    /// document's). The keyword is held by reference count, removed or not.
    #[cfg_attr(not(feature = "fits"), allow(dead_code))]
    fn on_keyword(
        image: Option<usize>,
        position: usize,
        keyword: &Keyword,
        effect: Effect,
        cause: Cause,
        detail: &'static str,
    ) -> Finding {
        Finding {
            position: Some(position),
            ..Finding::new(image, Item::Keyword(keyword.clone()), effect, cause, detail)
        }
    }

    /// A finding on the property at `position` of the list `image` selects, held as
    /// [`on_keyword`](Self::on_keyword) holds a keyword.
    fn on_property(
        image: Option<usize>,
        position: usize,
        property: &Property,
        effect: Effect,
        cause: Cause,
        detail: &'static str,
    ) -> Finding {
        Finding {
            position: Some(position),
            ..Finding::new(
                image,
                Item::Property(property.clone()),
                effect,
                cause,
                detail,
            )
        }
    }

    fn converts_samples(&self) -> bool {
        self.effect == Effect::Converted && self.item == Item::Samples
    }

    fn loses_metadata(&self) -> bool {
        matches!(self.effect, Effect::NotWritten | Effect::Altered)
    }

    /// A finding that breaks one half of losslessness without refusing.
    fn is_loss(&self) -> bool {
        self.converts_samples() || self.loses_metadata()
    }
}

/// `image 0: samples: refused (target format): <detail>`. Names from a file are escaped and
/// cut at 64 characters.
impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(image) = self.image {
            write!(f, "image {image}: ")?;
        }
        match &self.item {
            Item::Samples => f.write_str("samples")?,
            Item::Attribute(name) => write!(f, "attribute {name}")?,
            Item::Keyword(keyword) => {
                f.write_str("keyword ")?;
                write_name(f, keyword.name())?;
            }
            Item::Property(property) => {
                f.write_str("property ")?;
                write_name(f, property.id())?;
            }
            Item::Keywords => f.write_str("keywords")?,
            Item::Properties => f.write_str("properties")?,
            Item::Setting(name) => write!(f, "setting {name}")?,
            Item::Document => f.write_str("document")?,
        }
        if let Some(position) = self.position {
            write!(f, " #{position}")?;
        }
        f.write_str(": ")?;
        f.write_str(match self.effect {
            Effect::Refused => "refused",
            Effect::NotWritten => "not written",
            Effect::Altered => "altered",
            Effect::Converted => "converted",
            Effect::NonConforming => "written, non-conforming",
            Effect::Note => "note",
        })?;
        if let Some(converter) = &self.converter {
            f.write_str(" by ")?;
            write_name(f, converter)?;
        }
        let why = match (self.cause, self.change) {
            (Some(cause), _) => Some(match cause {
                Cause::Invalid => "invalid",
                Cause::TargetFormat => "target format",
                Cause::Conformance => "conformance",
                Cause::WriterOwned => "writer-owned",
                Cause::Build => "build",
                Cause::ValueUnavailable => "value unavailable",
                Cause::ReaderLimits => "reader limits",
                Cause::Converter => "converter",
                Cause::Declined => "declined",
            }),
            (None, Some(change)) => Some(match change {
                Change::Removed => "removed",
                Change::Added => "added",
                Change::Replaced => "replaced",
                Change::Reordered => "reordered",
            }),
            (None, None) => None,
        };
        if let Some(why) = why {
            write!(f, " ({why})")?;
        }
        write!(f, ": {}", self.detail)
    }
}

/// The longest name `Display` writes, in characters after escaping.
const NAME_CHARS: usize = 64;

/// A name from a file, through `escape_debug`, cut at [`NAME_CHARS`] characters.
fn write_name(f: &mut fmt::Formatter<'_>, name: &str) -> fmt::Result {
    let mut escaped = name.escape_debug();
    for c in escaped.by_ref().take(NAME_CHARS) {
        fmt::Write::write_char(f, c)?;
    }
    if escaped.next().is_some() {
        f.write_str("…")?;
    }
    Ok(())
}

/// What a [`Finding`] is about. It borrows the finding it was read from.
///
/// Scope is [`Finding::image`]'s alone and is never in the subject. The names `Attribute` and
/// `Setting` carry are field names, of [`ImageSpec`] and of [`WriteOptions`], and are part of
/// the interface: a caller matches on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Subject<'a> {
    /// The image's samples: their format and scaling against the target, or their conversion.
    Samples,
    /// One of the eleven public [`ImageSpec`] fields, by its field name.
    Attribute(&'a str),
    /// The keyword itself, removed ones included.
    Keyword(&'a Keyword),
    /// The property itself, removed ones included.
    Property(&'a Property),
    /// A whole keyword list.
    Keywords,
    /// A whole property list, or the members of one namespace.
    Properties,
    /// One of the thirteen [`WriteOptions`] fields other than `conformance` and `limits`, by
    /// its field name.
    Setting(&'a str),
    /// The document as a whole: its shape, its FITS layout, its size against a cap.
    Document,
}

/// What happens to the item a [`Finding`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Effect {
    /// No file is written. Counts against every predicate.
    Refused,
    /// A metadata item, or the part the detail names, is absent from the output. Counts against
    /// `metadata_lossless()`.
    NotWritten,
    /// A metadata item rereads differently from what was stated. Counts against
    /// `metadata_lossless()`.
    Altered,
    /// A converter changed the description, or with [`Subject::Samples`] the samples. Counts
    /// against `is_verbatim()`, and with [`Subject::Samples`] against `samples_lossless()`.
    Converted,
    /// The item is written as stated in a form its specification does not allow, and rereads
    /// as stated; under [`Conformance::Lenient`] only. Counts against `is_conforming()` only.
    NonConforming,
    /// Nothing the caller stated is lost; the report says something the caller may want to
    /// know. Counts against no predicate.
    Note,
}

/// Why a [`Finding`] is raised. The error class of a refused plan follows from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Cause {
    /// The options, or a statement only the caller's code can make, are ill formed. No value a
    /// reader reports produces it.
    Invalid,
    /// The target has no form for the item that the reader reads back as stated. No setting
    /// and no build changes it.
    TargetFormat,
    /// The target's specification does not allow the item as stated, and the reader reads the
    /// stated form back. [`Conformance::Lenient`] writes it.
    Conformance,
    /// The item is structure the writer writes by its own rules.
    WriterOwned,
    /// This build lacks the feature the write needs.
    Build,
    /// The description names a value it does not hold.
    ValueUnavailable,
    /// The output exceeds [`WriteOptions::limits`].
    ReaderLimits,
    /// Attached code broke its contract.
    Converter,
    /// A sample converter declined the image.
    Declined,
}

/// What a converter did to an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Change {
    /// The item was removed.
    Removed,
    /// The item was added.
    Added,
    /// The item was replaced by another.
    Replaced,
    /// The list was reordered.
    Reordered,
}

/// The kind of sink a writer would write to, for [`WritePlan::residency`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SinkKind {
    /// A forward-only `std::io::Write`.
    Sequential,
    /// A `std::io::Write + std::io::Seek`, as a file is.
    Seekable,
}

/// How samples would reach the writer, for [`WritePlan::residency`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Supply {
    /// Each image whole, in one call.
    Whole,
    /// Each image in runs, in its feed order.
    Runs,
}

/// What the writer holds, as a class and a bound in bytes. See [`WritePlan::residency`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Residency {
    /// Nothing image-sized is held.
    #[non_exhaustive]
    Streaming {
        /// The bound on what the writer allocates.
        bytes: u64,
    },
    /// An image-sized buffer is held while its image is written.
    #[non_exhaustive]
    Image {
        /// The bound on what the writer allocates.
        bytes: u64,
    },
    /// Stored blocks are held until the write ends.
    #[non_exhaustive]
    Unit {
        /// The bound on what the writer allocates.
        bytes: u64,
    },
}

impl Residency {
    /// The bound, whichever the class.
    pub fn bytes(&self) -> u64 {
        match *self {
            Residency::Streaming { bytes }
            | Residency::Image { bytes }
            | Residency::Unit { bytes } => bytes,
        }
    }
}

// ------------------------------------------------------------------ refusal classes

/// The causes that refuse. [`Cause::WriterOwned`] and [`Cause::ValueUnavailable`] never do, and
/// a refusal is built from this type alone, so neither can.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Invalid,
    TargetFormat,
    Conformance,
    Build,
    ReaderLimits,
    Converter,
    Declined,
}

/// The error class of a refused plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Unsupported,
    LimitExceeded,
    InvalidRequest,
}

impl Class {
    fn error(self, reason: String) -> Error {
        match self {
            Class::Unsupported => Error::Unsupported(reason),
            Class::LimitExceeded => Error::LimitExceeded(reason),
            Class::InvalidRequest => Error::InvalidRequest(reason),
        }
    }
}

impl Refusal {
    fn cause(self) -> Cause {
        match self {
            Refusal::Invalid => Cause::Invalid,
            Refusal::TargetFormat => Cause::TargetFormat,
            Refusal::Conformance => Cause::Conformance,
            Refusal::Build => Cause::Build,
            Refusal::ReaderLimits => Cause::ReaderLimits,
            Refusal::Converter => Cause::Converter,
            Refusal::Declined => Cause::Declined,
        }
    }

    fn of(cause: Cause) -> Option<Refusal> {
        Some(match cause {
            Cause::Invalid => Refusal::Invalid,
            Cause::TargetFormat => Refusal::TargetFormat,
            Cause::Conformance => Refusal::Conformance,
            Cause::Build => Refusal::Build,
            Cause::ReaderLimits => Refusal::ReaderLimits,
            Cause::Converter => Refusal::Converter,
            Cause::Declined => Refusal::Declined,
            Cause::WriterOwned | Cause::ValueUnavailable => return None,
        })
    }

    /// A value a reader can report causes `TargetFormat` and `Conformance`, a frame with no
    /// usable range `Declined`, and this build `Build`: each a skip. A cap is `LimitExceeded`.
    /// `Invalid` and `Converter` are given only to what no header can state, so they are the
    /// caller's to fix.
    fn class(self) -> Class {
        match self {
            Refusal::TargetFormat | Refusal::Conformance | Refusal::Build | Refusal::Declined => {
                Class::Unsupported
            }
            Refusal::ReaderLimits => Class::LimitExceeded,
            Refusal::Invalid | Refusal::Converter => Class::InvalidRequest,
        }
    }
}

// ------------------------------------------------------------------ station 2

/// The settings the XISF placement stage reads.
#[derive(Clone, Copy)]
struct Place {
    location: BlockLocation,
    block_alignment: u16,
    max_inline_block_bytes: u16,
}

/// The settings of the generated XISF `Metadata` properties.
#[derive(Clone, Copy)]
struct Creator<'a> {
    application: Option<&'a str>,
    os: Option<&'a str>,
    time: Option<SystemTime>,
}

/// The settings of the FITS HDU sequence, its cards and its checksum cards.
#[derive(Clone, Copy)]
struct FitsUnit {
    layout: FitsLayout,
    string_padding: FitsStringPadding,
    checksum: bool,
}

/// The plan of writing `document` under `options`.
///
/// Station 2 runs its steps in this order, each to its end, appending findings: 1a, 1b, 2a,
/// 2b, 2c, 3a, 3b, 4a, 4b, 4c, 5.1 to 5.6 per image in document order, 6a, 6b, 6c. Only
/// step 1 stops the walk. The order of the findings is that order, and the class of a refused
/// plan is that of its first refusal.
pub(super) fn plan(options: &WriteOptions, document: &Document) -> WritePlan {
    // One destructuring, into one value per stage. Every field is named, so a field added to
    // `WriteOptions` does not compile until a stage takes it.
    let WriteOptions {
        format,
        conformance,
        limits,
        compression,
        checksum,
        byte_order,
        location,
        block_alignment,
        max_inline_block_bytes,
        creator_application,
        creator_os,
        creation_time,
        fits_layout,
        fits_string_padding,
        fits_checksum,
    } = options;
    let target = *format;
    // The rules on metadata (steps 4 and 5) read the conformance setting, and step 6c compares
    // the output with the limits.
    let rules: Conformance = *conformance;
    let reader: Limits = *limits;
    // The byte order and flip stage; the shuffle, split and compress stages; the digest; the
    // placement; the generated `Metadata` values; the FITS HDU sequence and cards.
    let order: ByteOrder = *byte_order;
    let coding: Option<Compression> = *compression;
    let digest: Option<Checksum> = *checksum;
    let place = Place {
        location: *location,
        block_alignment: *block_alignment,
        max_inline_block_bytes: *max_inline_block_bytes,
    };
    let creator = Creator {
        application: creator_application.as_deref(),
        os: creator_os.as_deref(),
        time: *creation_time,
    };
    let fits = FitsUnit {
        layout: *fits_layout,
        string_padding: *fits_string_padding,
        checksum: *fits_checksum,
    };

    let mut findings = Vec::new();
    let walked = step_1(target, document, &mut findings);
    // Step 5.1 judges each image on its format alone, so its reports are made first: the FITS
    // headers of steps 4a and 5.5 are laid out from them before any finding is listed.
    let mut images = Vec::with_capacity(document.images().len());
    let mut refusals = Vec::with_capacity(document.images().len());
    for (i, image) in document.images().iter().enumerate() {
        let (report, refusal) = if walked {
            step_5_1(target, coding, i, image)
        } else {
            (ImageReport::described(target, coding, image), None)
        };
        images.push(report);
        refusals.push(refusal);
    }
    let mut header = 0;
    if walked {
        step_2a(target, coding, digest, order, place, fits, &mut findings);
        step_2b(target, coding, digest, &mut findings);
        step_2c(target, coding, creator, HAS_CLOCK, &mut findings);
        step_4a(document, &mut findings);
        match target {
            Format::Fits => {
                header = steps_fits(
                    rules,
                    reader,
                    fits,
                    document,
                    &images,
                    refusals,
                    &mut findings,
                );
            }
            Format::Xisf => findings.extend(refusals.into_iter().flatten()),
        }
    }
    let mut unit = Unit::new(target, document, &images, coding, digest, place, fits);
    if target == Format::Fits {
        unit.block_text = header;
    }
    WritePlan {
        document: document.clone(),
        report: WriteReport {
            target,
            findings,
            images,
            bytes_written: None,
        },
        unit,
    }
}

/// Steps 1a and 1b, each of which stops the walk: whether there is anything to write, and
/// whether this build can write the target. `false` when the walk stops.
fn step_1(target: Format, document: &Document, findings: &mut Vec<Finding>) -> bool {
    if document.images().is_empty() {
        findings.push(Finding::refused(
            None,
            Item::Document,
            Refusal::Invalid,
            "the document holds no image; expected at least one, added with Document::push",
        ));
        return false;
    }
    let missing = match target {
        Format::Fits => fits_missing(),
        Format::Xisf => xisf_missing(),
    };
    match missing {
        Some(refusal) => {
            findings.push(refusal);
            false
        }
        None => true,
    }
}

/// Step 1b for a FITS target: `None`, since this build writes FITS.
#[cfg(feature = "fits")]
fn fits_missing() -> Option<Finding> {
    None
}

/// Step 1b for a FITS target: this build lacks the `fits` feature. The detail is the reader's
/// own wording for a FITS file in such a build.
#[cfg(not(feature = "fits"))]
fn fits_missing() -> Option<Finding> {
    Some(Finding::refused(
        None,
        Item::Setting("format"),
        Refusal::Build,
        "this build has the `fits` feature disabled",
    ))
}

/// Step 1b for an XISF target: `None`, since this build writes XISF.
#[cfg(feature = "xisf")]
fn xisf_missing() -> Option<Finding> {
    None
}

/// Step 1b for an XISF target: this build lacks the `xisf` feature, in the reader's wording.
#[cfg(not(feature = "xisf"))]
fn xisf_missing() -> Option<Finding> {
    Some(Finding::refused(
        None,
        Item::Setting("format"),
        Refusal::Build,
        "this build has the `xisf` feature disabled",
    ))
}

/// Step 2a: a setting of the format the options do not name, at any value but its default, in
/// field order. There is no judgement per setting: one options value names one target.
fn step_2a(
    target: Format,
    coding: Option<Compression>,
    digest: Option<Checksum>,
    order: ByteOrder,
    place: Place,
    fits: FitsUnit,
    findings: &mut Vec<Finding>,
) {
    let misplaced = |name: &'static str, found: String, default: &str| {
        let (setting_of, target) = match target {
            Format::Fits => ("XISF", "FITS"),
            Format::Xisf => ("FITS", "XISF"),
        };
        Finding::refused(
            None,
            Item::Setting(name),
            Refusal::Invalid,
            format!(
                "`WriteOptions::{name}` is {found}, a setting of {setting_of} output; a {target} \
                 write admits only its default, {default}"
            ),
        )
    };
    match target {
        Format::Fits => {
            if coding.is_some() {
                findings.push(misplaced("compression", format!("{coding:?}"), "None"));
            }
            if digest.is_some() {
                findings.push(misplaced("checksum", format!("{digest:?}"), "None"));
            }
            if order != ByteOrder::default() {
                findings.push(misplaced("byte_order", format!("{order:?}"), "Little"));
            }
            if place.location != BlockLocation::default() {
                findings.push(misplaced(
                    "location",
                    format!("{:?}", place.location),
                    "Attachment",
                ));
            }
            if place.block_alignment != 0 {
                findings.push(misplaced(
                    "block_alignment",
                    place.block_alignment.to_string(),
                    "0",
                ));
            }
            if place.max_inline_block_bytes != 0 {
                findings.push(misplaced(
                    "max_inline_block_bytes",
                    place.max_inline_block_bytes.to_string(),
                    "0",
                ));
            }
        }
        Format::Xisf => {
            if fits.layout != FitsLayout::default() {
                findings.push(misplaced(
                    "fits_layout",
                    format!("{:?}", fits.layout),
                    "Derived",
                ));
            }
            if fits.string_padding != FitsStringPadding::default() {
                findings.push(misplaced(
                    "fits_string_padding",
                    format!("{:?}", fits.string_padding),
                    "Eight",
                ));
            }
            if fits.checksum {
                findings.push(misplaced("fits_checksum", "true".to_owned(), "false"));
            }
        }
    }
}

/// Step 2b: a capability the XISF write needs and this build lacks, a digest and then the zstd
/// encoder. A FITS target needs neither, and step 2a has refused any such setting there.
fn step_2b(
    target: Format,
    coding: Option<Compression>,
    digest: Option<Checksum>,
    findings: &mut Vec<Finding>,
) {
    if target != Format::Xisf {
        return;
    }
    if let Some(checksum) = digest {
        findings.extend(digest_missing(checksum));
    }
    if let Some(Compression {
        codec: Codec::Zstd, ..
    }) = coding
    {
        findings.extend(zstd_missing());
    }
}

/// Step 2b for a digest: `None`, since this build computes every algorithm of Table 9.
#[cfg(feature = "checksum")]
fn digest_missing(_checksum: Checksum) -> Option<Finding> {
    None
}

/// Step 2b for a digest: this build lacks the `checksum` feature, so its reader could not read
/// the output back, and nothing is written without the digest asked for.
#[cfg(not(feature = "checksum"))]
fn digest_missing(checksum: Checksum) -> Option<Finding> {
    Some(Finding::refused(
        None,
        Item::Setting("checksum"),
        Refusal::Build,
        format!(
            "`WriteOptions::checksum` is {checksum:?}, and this build has the `checksum` feature \
             disabled; expected no checksum, or a build with the feature"
        ),
    ))
}

/// Step 2b for `Codec::Zstd`: this crate has no zstd encoder, so every build refuses it.
/// `ruzstd` decodes and is never called to encode.
fn zstd_missing() -> Option<Finding> {
    Some(Finding::refused(
        None,
        Item::Setting("compression"),
        Refusal::Build,
        "`Compression::codec` is `Codec::Zstd`, and this build has no zstd encoder; expected \
         `Codec::Zlib` or `Codec::Lz4`",
    ))
}

/// Whether this build target has a clock for an opener to read when no `creation_time` is
/// stated.
#[cfg(not(all(target_family = "wasm", any(target_os = "unknown", target_os = "none"))))]
const HAS_CLOCK: bool = true;

/// Whether this build target has a clock: a bare WebAssembly target has none.
#[cfg(all(target_family = "wasm", any(target_os = "unknown", target_os = "none")))]
const HAS_CLOCK: bool = false;

/// The largest subblock any setting admits, 2^30 bytes.
const MAX_SUBBLOCK: u32 = 1 << 30;

/// Step 2c: an XISF setting ill formed in itself, in field order. A FITS target refuses the
/// block settings at step 2a and ignores the three `creat*` statements.
fn step_2c(
    target: Format,
    coding: Option<Compression>,
    creator: Creator<'_>,
    has_clock: bool,
    findings: &mut Vec<Finding>,
) {
    if target != Format::Xisf {
        return;
    }
    let setting = |name: &'static str, detail: String| {
        Finding::refused(None, Item::Setting(name), Refusal::Invalid, detail)
    };
    if let Some(compression) = coding {
        let range = match compression.codec {
            Codec::Zlib => Some(1..=9),
            Codec::Zstd => Some(1..=19),
            Codec::Lz4 => None,
        };
        match (compression.level, range) {
            (Some(level), Some(range)) if !range.contains(&level) => {
                findings.push(setting(
                    "compression",
                    format!(
                        "`Compression::level` {level} is outside {} to {} for `Codec::{:?}`",
                        range.start(),
                        range.end(),
                        compression.codec
                    ),
                ));
            }
            (Some(level), None) => findings.push(setting(
                "compression",
                format!(
                    "`Compression::level` {level} is stated for `Codec::{:?}`, which has no \
                     levels; expected None",
                    compression.codec
                ),
            )),
            _ => {}
        }
        if let Subblocks::Bytes(n) = compression.subblocks
            && !(1..=MAX_SUBBLOCK).contains(&n)
        {
            findings.push(setting(
                "compression",
                format!("`Subblocks::Bytes` {n} is outside 1 to {MAX_SUBBLOCK}"),
            ));
        }
    }
    for (name, text) in [
        ("creator_application", creator.application),
        ("creator_os", creator.os),
    ] {
        let Some(text) = text else { continue };
        if text.is_empty() {
            findings.push(setting(
                name,
                format!("`WriteOptions::{name}` is empty; expected non-empty text"),
            ));
        } else if let Some((at, c)) = text.chars().enumerate().find(|(_, c)| !is_xml_char(*c)) {
            findings.push(setting(
                name,
                format!(
                    "`WriteOptions::{name}` holds U+{:04X} at character {at}, outside XML Char; \
                     expected text of Char alone",
                    u32::from(c)
                ),
            ));
        }
    }
    match creator.time {
        Some(time) if !in_years_0000_to_9999(time) => findings.push(setting(
            "creation_time",
            "`WriteOptions::creation_time` is outside the years 0000 to 9999; expected a time \
             `XISF:CreationTime` can state (§11.4.2)"
                .to_owned(),
        )),
        None if !has_clock => findings.push(setting(
            "creation_time",
            "`WriteOptions::creation_time` is None, and this target has no clock for the writer \
             to read; expected a stated time"
                .to_owned(),
        )),
        _ => {}
    }
}

/// XML 1.0's `Char` production: a Rust `char` is never a surrogate, so what is left out is the
/// C0 controls but tab, line feed and carriage return, and U+FFFE and U+FFFF.
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{FFFD}' | '\u{10000}'..)
}

/// Seconds from 0000-01-01T00:00:00Z to the Unix epoch, in the proleptic Gregorian calendar.
const YEAR_0000_TO_EPOCH: u64 = 62_167_219_200;
/// Seconds from the Unix epoch to 10000-01-01T00:00:00Z.
const EPOCH_TO_YEAR_10000: u64 = 253_402_300_800;

/// Whether `time` falls in the years 0000 to 9999.
fn in_years_0000_to_9999(time: SystemTime) -> bool {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => after < Duration::from_secs(EPOCH_TO_YEAR_10000),
        Err(before) => before.duration() <= Duration::from_secs(YEAR_0000_TO_EPOCH),
    }
}

/// Step 4a's first note, on either target: a pushed header's array-describing primary list was
/// left out of the document keywords. One finding, however many headers made the record.
fn step_4a(document: &Document, findings: &mut Vec<Finding>) {
    if document.left_out_primary() {
        findings.push(Finding::new(
            None,
            Item::Document,
            Effect::Note,
            Cause::WriterOwned,
            "the source's primary HDU held an array, so its cards are not document keywords; \
             they are in this document only as the own keywords of the image pushed from that \
             primary, if it was pushed",
        ));
    }
}

/// The FITS Table 11 `BZERO` of an `n`-bit integer, 2^(n-1), for the three widths it governs.
fn table_11_bzero(format: SampleFormat) -> Option<f64> {
    match format {
        SampleFormat::U16 | SampleFormat::I16 => Some(32_768.0),
        SampleFormat::U32 | SampleFormat::I32 => Some(2_147_483_648.0),
        SampleFormat::U64 | SampleFormat::I64 => Some(9_223_372_036_854_775_808.0),
        _ => None,
    }
}

/// The same width with the other signedness: the stored format under the flip.
fn flipped(format: SampleFormat) -> SampleFormat {
    match format {
        SampleFormat::U16 => SampleFormat::I16,
        SampleFormat::U32 => SampleFormat::I32,
        SampleFormat::U64 => SampleFormat::I64,
        SampleFormat::I16 => SampleFormat::U16,
        SampleFormat::I32 => SampleFormat::U32,
        SampleFormat::I64 => SampleFormat::U64,
        other => other,
    }
}

/// The pair a description states, `None` standing for (1, 0): stating none and stating (1, 0)
/// say the same thing.
fn stated_pair(spec: &ImageSpec) -> Option<(f64, f64)> {
    match spec.scaling() {
        Some(Scaling::Fits { bscale, bzero }) if !(bscale == 1.0 && bzero == 0.0) => {
            Some((bscale, bzero))
        }
        _ => None,
    }
}

/// The XISF name of a sample format, for a detail.
fn xisf_name(format: SampleFormat) -> &'static str {
    match format {
        SampleFormat::U8 => "UInt8",
        SampleFormat::U16 => "UInt16",
        SampleFormat::U32 => "UInt32",
        SampleFormat::U64 => "UInt64",
        SampleFormat::I16 => "Int16",
        SampleFormat::I32 => "Int32",
        SampleFormat::I64 => "Int64",
        SampleFormat::F32 => "Float32",
        SampleFormat::F64 => "Float64",
    }
}

/// Step 5.1 for image `i`: the sample encoding of its written format against the target, judged
/// on the format and its scaling alone, and the report of what the plan resolved for it.
fn step_5_1(
    target: Format,
    coding: Option<Compression>,
    i: usize,
    image: &ImageSpec,
) -> (ImageReport, Option<Finding>) {
    use SampleFormat::{F32, F64, I16, I32, I64, U8, U16, U32, U64};
    let written = image.sample_format();
    let pair = stated_pair(image);
    let refused = |refusal: Refusal, detail: String| {
        Some(Finding::refused(Some(i), Item::Samples, refusal, detail))
    };
    let unsigned_beside_a_pair = |(bscale, bzero): (f64, f64)| {
        let library_writes = table_11_bzero(written).unwrap_or(0.0);
        refused(
            Refusal::Invalid,
            format!(
                "{written:?} samples carry no scaling, and the library states their Table 11 pair \
                 itself (BZERO = {library_writes} in FITS); found BSCALE = {bscale}, BZERO = \
                 {bzero}, expected none or (1, 0)"
            ),
        )
    };
    let (flip, scaling, refusal) = match target {
        Format::Fits => match written {
            U16 | U32 | U64 => match pair {
                None => {
                    let bzero = table_11_bzero(written).unwrap_or(0.0);
                    (true, Some(Scaling::Fits { bscale: 1.0, bzero }), None)
                }
                Some(pair) => (false, image.scaling(), unsigned_beside_a_pair(pair)),
            },
            U8 | I16 | I32 | I64 | F32 | F64 => (false, image.scaling(), None),
        },
        Format::Xisf => match written {
            U16 | U32 | U64 => match pair {
                None => (false, None, None),
                Some(pair) => (false, image.scaling(), unsigned_beside_a_pair(pair)),
            },
            I16 | I32 | I64 => {
                let table_11 = table_11_bzero(written);
                match image.scaling() {
                    Some(Scaling::Fits { bscale, bzero })
                        if bscale == 1.0 && Some(bzero) == table_11 =>
                    {
                        (true, None, None)
                    }
                    stated => {
                        let found = match stated {
                            Some(Scaling::Fits { bscale: 1.0, bzero }) => {
                                format!("BZERO = {bzero}")
                            }
                            Some(Scaling::Fits { bscale, bzero }) => {
                                format!("BSCALE = {bscale}, BZERO = {bzero}")
                            }
                            None => "no scaling".to_owned(),
                        };
                        (
                            false,
                            stated,
                            refused(
                                Refusal::TargetFormat,
                                format!(
                                    "{} with {found} has no XISF sample format; expected \
                                     BSCALE = 1, BZERO = {}, the Table 11 pair XISF stores as {}",
                                    xisf_name(written),
                                    table_11.unwrap_or(0.0),
                                    xisf_name(flipped(written)),
                                ),
                            ),
                        )
                    }
                }
            }
            U8 | F32 | F64 => match pair {
                None => (false, None, None),
                Some((bscale, bzero)) => (
                    false,
                    image.scaling(),
                    refused(
                        Refusal::TargetFormat,
                        format!(
                            "{} with BSCALE = {bscale}, BZERO = {bzero} has no XISF form: XISF \
                             has no scaling; expected none or (1, 0)",
                            xisf_name(written)
                        ),
                    ),
                ),
            },
        },
    };
    let stored = if flip { flipped(written) } else { written };
    let report = ImageReport {
        supplied_format: image.sample_format(),
        written_format: written,
        stored_format: stored,
        scaling,
        unsigned_offset: flip,
        compression: match target {
            Format::Fits => None,
            Format::Xisf if refusal.is_some() => coding,
            Format::Xisf => coding.map(|c| resolve(c, stored, block_bytes(image, stored))),
        },
        stored_bytes: stored_bytes(target, coding, image, stored),
    };
    (report, refusal)
}

impl ImageReport {
    /// What a description states, for an image the walk did not reach.
    fn described(target: Format, coding: Option<Compression>, image: &ImageSpec) -> ImageReport {
        let format = image.sample_format();
        ImageReport {
            supplied_format: format,
            written_format: format,
            stored_format: format,
            scaling: image.scaling(),
            unsigned_offset: false,
            compression: match target {
                Format::Fits => None,
                Format::Xisf => coding,
            },
            stored_bytes: stored_bytes(target, coding, image, format),
        }
    }
}

/// The FITS block every data unit is padded to.
const FITS_BLOCK: u64 = 2880;

/// The image's samples at the stored width, in bytes: `S`. Station 1 checked that it fits.
fn block_bytes(image: &ImageSpec, stored: SampleFormat) -> u64 {
    (image.sample_count() as u64).saturating_mul(u64::from(stored.bytes()))
}

/// The data unit's or block's size before the write: a FITS data unit with its padding, an
/// XISF block as stored, `None` for a compressed block.
fn stored_bytes(
    target: Format,
    coding: Option<Compression>,
    image: &ImageSpec,
    stored: SampleFormat,
) -> Option<u64> {
    let samples = block_bytes(image, stored);
    match target {
        Format::Fits => Some(fits_data_unit(samples)),
        Format::Xisf if coding.is_some() => None,
        Format::Xisf => Some(samples),
    }
}

/// A FITS data unit of `samples` bytes, padded to a whole number of 2880-byte blocks. A size
/// that does not round up inside a `u64` is step 6a's to refuse; the figure saturates.
fn fits_data_unit(samples: u64) -> u64 {
    samples
        .checked_next_multiple_of(FITS_BLOCK)
        .unwrap_or(u64::MAX)
}

/// The compression in force for a block of `bytes` bytes of `stored` samples: shuffling dropped
/// for one-byte samples, the codec's default level for `None`, and the subblock size resolved.
/// The one place `Subblocks::Auto` and the default level are resolved.
fn resolve(compression: Compression, stored: SampleFormat, bytes: u64) -> Compression {
    let shuffle = compression.shuffle && stored.bytes() > 1;
    Compression {
        codec: compression.codec,
        shuffle,
        level: match compression.codec {
            Codec::Zlib | Codec::Zstd => compression.level.or(Some(1)),
            Codec::Lz4 => compression.level,
        },
        subblocks: resolve_subblocks(compression.subblocks, shuffle, bytes),
    }
}

/// `Auto` leaves a shuffled block whole and splits an unshuffled one at 4 MiB, at 8 MiB past
/// 16 GiB of block. No subblock is larger than 2^30 bytes, so a whole block past that is cut
/// there.
fn resolve_subblocks(subblocks: Subblocks, shuffled: bool, bytes: u64) -> Subblocks {
    let whole = if bytes > u64::from(MAX_SUBBLOCK) {
        Subblocks::Bytes(MAX_SUBBLOCK)
    } else {
        Subblocks::Whole
    };
    match subblocks {
        Subblocks::Auto if shuffled => whole,
        Subblocks::Auto if bytes > 16 << 30 => Subblocks::Bytes(8 << 20),
        Subblocks::Auto => Subblocks::Bytes(4 << 20),
        Subblocks::Whole => whole,
        stated @ Subblocks::Bytes(_) => stated,
    }
}

// ------------------------------------------------------------------ residency

/// The run buffer, `R`: what the writer converts runs into on their way to the sink.
const RUN_BUFFER: u64 = 256 << 10;

/// What the writer's buffers are sized from, kept from planning for
/// [`WritePlan::residency`].
#[derive(Debug)]
struct Unit {
    target: Format,
    fits_checksum: bool,
    /// Whether the options compress, and whether they digest, the XISF blocks.
    compressed: bool,
    checksum: bool,
    location: BlockLocation,
    /// `H`: on XISF, as far as the description's blocks make it, the text of every inline and
    /// embedded block; on FITS, the largest header, which the writer lays out whole.
    block_text: u64,
    /// The attached property blocks: their total length, the largest one, and the compression
    /// it is stored under.
    attached_properties: u64,
    largest_property: u64,
    property_coding: Option<Compression>,
    images: Vec<Held>,
}

/// One image's share of what the writer holds.
#[derive(Debug)]
struct Held {
    /// `S`: the image in stored order.
    bytes: u64,
    /// The FITS data unit, padded.
    data_unit: u64,
    /// One row of every channel.
    row: u64,
    channels: u32,
    /// `Normal` pixel storage on an XISF target: the samples are interleaved on disk.
    interleaved: bool,
    feed: FeedOrder,
    /// The compression resolved for this image's block.
    compression: Option<Compression>,
    /// The setting asks for the block in one subblock: `Whole`, or `Auto` on a shuffled block.
    unsplit: bool,
}

impl Unit {
    fn new(
        target: Format,
        document: &Document,
        images: &[ImageReport],
        coding: Option<Compression>,
        digest: Option<Checksum>,
        place: Place,
        fits: FitsUnit,
    ) -> Unit {
        let held = document
            .images()
            .iter()
            .zip(images)
            .map(|(image, report)| {
                let bytes = block_bytes(image, report.stored_format);
                let compression = report.compression;
                Held {
                    bytes,
                    data_unit: fits_data_unit(bytes),
                    row: u64::from(image.width())
                        .saturating_mul(u64::from(image.channels()))
                        .saturating_mul(u64::from(report.stored_format.bytes())),
                    channels: image.channels(),
                    interleaved: target == Format::Xisf
                        && image.pixel_storage == Some(PixelStorage::Normal),
                    feed: image.feed_order(),
                    compression,
                    unsplit: coding.is_some_and(|c| match c.subblocks {
                        Subblocks::Whole => true,
                        Subblocks::Auto => compression.is_some_and(|r| r.shuffle),
                        _ => false,
                    }),
                }
            })
            .collect();
        let mut unit = Unit {
            target,
            fits_checksum: fits.checksum,
            compressed: coding.is_some(),
            checksum: digest.is_some(),
            location: place.location,
            block_text: 0,
            attached_properties: 0,
            largest_property: 0,
            property_coding: None,
            images: held,
        };
        if target == Format::Xisf {
            unit.count_blocks(document, coding, place);
        }
        unit
    }

    /// The XISF block terms: embedded pixel blocks and inline or embedded property blocks are
    /// text in the header; attached property blocks are stored by the opener. Every property
    /// whose value is bytes is counted, which bounds what the rules on properties write.
    fn count_blocks(&mut self, document: &Document, coding: Option<Compression>, place: Place) {
        let embedded = place.location != BlockLocation::Attachment;
        let hex = place.location == BlockLocation::EmbeddedBase16;
        let text = |bytes: u64| {
            if hex {
                bytes.saturating_mul(2)
            } else {
                bytes.div_ceil(3).saturating_mul(4)
            }
        };
        let mut header = 0u64;
        if embedded {
            for held in &self.images {
                header = header.saturating_add(text(held.bytes));
            }
        }
        let lists = std::iter::once(document.properties())
            .chain(document.images().iter().map(ImageSpec::properties));
        for property in lists.flatten() {
            let PropertyValue::Bytes(block) = property.value() else {
                continue;
            };
            let length = block.as_slice().len() as u64;
            if length <= u64::from(place.max_inline_block_bytes) || embedded {
                header = header.saturating_add(text(length));
                continue;
            }
            self.attached_properties = self.attached_properties.saturating_add(length);
            self.largest_property = self.largest_property.max(length);
        }
        // A property block is never shuffled: it is stored as an unshuffled pixel block under
        // the same options.
        self.property_coding = coding.map(|c| {
            resolve(
                Compression {
                    shuffle: false,
                    ..c
                },
                SampleFormat::U8,
                self.largest_property,
            )
        });
        self.block_text = header;
    }

    fn residency(&self, sink: SinkKind, supply: Supply) -> Residency {
        let runs = supply == Supply::Runs;
        let xisf = self.target == Format::Xisf;
        let embedded = xisf && self.location != BlockLocation::Attachment;
        // An embedded unit is held whatever the sink, and costs what the same configuration
        // costs on a sequential sink. A compressed or digested unit is held on one.
        let sequential = embedded || sink == SinkKind::Sequential;
        let keeps_blocks = xisf && sequential && (self.compressed || self.checksum);
        let mut holds_image = false;
        let mut working = 0u64;
        let mut kept = 0u64;
        for held in &self.images {
            let (bytes, image) = held.working(runs, keeps_blocks);
            holds_image |= image;
            working = working.max(bytes);
            kept = kept.saturating_add(held.bytes);
        }
        if self.target == Format::Fits && self.fits_checksum && sequential {
            // Each data unit is held while it is summed.
            let largest = self.images.iter().map(|h| h.data_unit).max().unwrap_or(0);
            holds_image = true;
            working = working.saturating_add(largest);
        }
        if let Some(coding) = self.property_coding
            && self.largest_property > 0
        {
            working = working.max(split_buffers(coding, self.largest_property));
        }
        let mut bytes = working.saturating_add(self.block_text);
        if keeps_blocks {
            if self.compressed {
                // The opener builds the stored forms of the attached property blocks, and a
                // held unit keeps them to the end.
                kept = kept.saturating_add(self.attached_properties);
            }
            bytes = bytes.saturating_add(kept);
        } else if xisf {
            // A unit that is not held stores its attached property blocks at the opener, one
            // at a time.
            bytes = bytes.saturating_add(self.largest_property);
        }
        if keeps_blocks || embedded {
            Residency::Unit { bytes }
        } else if holds_image {
            Residency::Image { bytes }
        } else {
            Residency::Streaming { bytes }
        }
    }
}

impl Held {
    /// What the writer holds while this image is written, beside the header and the blocks a
    /// held unit keeps, and whether that includes the image whole. `kept`: the unit keeps its
    /// stored blocks, which account for an unsplit block's input once it is released.
    fn working(&self, runs: bool, kept: bool) -> (u64, bool) {
        let s = self.bytes;
        let (mut bytes, mut holds_image) = match self.compression {
            None => (RUN_BUFFER, false),
            Some(c) => {
                let n = subblock(c.subblocks, s);
                let coder = output_buffer(c.codec, n).saturating_add(encoder_state(c));
                match (self.unsplit, c.shuffle) {
                    // One encoder call takes the whole block beside an output buffer for it.
                    (true, _) if kept => (coder, false),
                    (true, _) => (s.saturating_add(coder), true),
                    // A shuffled block strides a whole image supplied whole; runs are
                    // accumulated first. Runs go straight into the subblock buffer.
                    (false, true) if runs => (s.saturating_add(n).saturating_add(coder), true),
                    (false, _) => (n.saturating_add(coder), false),
                }
            }
        };
        let several = self.channels > 1;
        let reordered = match self.feed {
            FeedOrder::Planar => self.interleaved,
            FeedOrder::RowInterleaved => !self.interleaved,
        };
        if several && runs && reordered {
            // Runs in an order the storage does not have are accumulated.
            bytes = bytes.saturating_add(s);
            holds_image = true;
        }
        if several && self.interleaved && self.feed == FeedOrder::RowInterleaved {
            bytes = bytes.saturating_add(self.row);
        }
        (bytes, holds_image)
    }
}

/// The size of the subblocks a resolved setting cuts a block of `bytes` bytes into: the largest
/// one, `n`.
fn subblock(subblocks: Subblocks, bytes: u64) -> u64 {
    match subblocks {
        Subblocks::Bytes(n) => u64::from(n).min(bytes),
        Subblocks::Whole | Subblocks::Auto => bytes.min(u64::from(MAX_SUBBLOCK)),
    }
}

/// `n + B(n) + E` for a block of `bytes` bytes under a resolved unshuffled compression.
fn split_buffers(compression: Compression, bytes: u64) -> u64 {
    let n = subblock(compression.subblocks, bytes);
    n.saturating_add(output_buffer(compression.codec, n))
        .saturating_add(encoder_state(compression))
}

/// `B(n)`: the output buffer the writer hands an encoder for `n` bytes of input, sized by the
/// codec's own bound. zlib needs no more than `n`, since an output that fills it has not
/// shrunk the subblock.
fn output_buffer(codec: Codec, n: u64) -> u64 {
    match codec {
        Codec::Zlib => n,
        // `ZSTD_COMPRESSBOUND`.
        Codec::Zstd => n
            .saturating_add(n >> 8)
            .saturating_add((128u64 << 10).saturating_sub(n) >> 11),
        // `lz4_flex`'s bound, 1.1 n + 20, rounded up.
        Codec::Lz4 => n.saturating_add(n.div_ceil(10)).saturating_add(20),
    }
}

/// `E`: what the encoder allocates beyond its output buffer, for the codec and level in force.
///
/// Provisional, as § Streaming and memory allows until *Peak write memory meets the stated
/// target* grades each entry: estimates from each encoder's documented state, rounded up, not
/// measurements of this writer.
fn encoder_state(compression: Compression) -> u64 {
    match (compression.codec, compression.level.unwrap_or(1)) {
        // miniz_oxide: a 32 KiB window, two 32 Ki-entry hash chains and the code buffer.
        (Codec::Zlib, _) => 512 << 10,
        // lz4_flex: a 4096-entry hash table.
        (Codec::Lz4, _) => 64 << 10,
        // libzstd: the window and the match-finder tables of the level's strategy.
        (Codec::Zstd, ..=2) => 16 << 20,
        (Codec::Zstd, 3..=8) => 64 << 20,
        (Codec::Zstd, 9..=16) => 192 << 20,
        (Codec::Zstd, _) => 256 << 20,
    }
}

// ------------------------------------------------------------------ FITS: steps 4 to 6

/// The ten `XISF:` properties a writer generates (§11.4, the table of § Writing XISF → The
/// `Metadata` element). A copy of one in `Document::properties` describes another unit's header
/// and encoder: on either target it is not written as stated and is a `Note`, not a loss.
const GENERATED: [&str; 10] = [
    "XISF:CreationTime",
    "XISF:CreatorApplication",
    "XISF:CreatorModule",
    "XISF:CreatorOS",
    "XISF:CompressionCodecs",
    "XISF:CompressionLevel",
    "XISF:ChecksumAlgorithms",
    "XISF:BlockAlignmentSize",
    "XISF:MaxInlineBlockSize",
    "XISF:OutputHints",
];

/// Whether the FITS layout writes a primary HDU with no data: `Extensions` always, `Derived`
/// when the document has keywords of its own, `PrimaryImage` never.
fn dataless_primary(layout: FitsLayout, document: &Document) -> bool {
    match layout {
        FitsLayout::Derived => !document.keywords().is_empty(),
        FitsLayout::PrimaryImage => false,
        FitsLayout::Extensions => true,
    }
}

/// Step 4a on a FITS target, after the left-out-list note: the one note of § Writing FITS →
/// HDU layout that applies, then the `fits_checksum` note.
fn step_4a_fits(document: &Document, fits: FitsUnit, findings: &mut Vec<Finding>) {
    let keywords = !document.keywords().is_empty();
    let several = document.images().len() > 1;
    let layout = match fits.layout {
        FitsLayout::PrimaryImage if keywords => Some((
            Cause::TargetFormat,
            "under `FitsLayout::PrimaryImage` the document keywords are written in the primary \
             header, after the first image's own: a reread reports them as the first image's own \
             keywords and behind every extension, the reading an XISF target gives them",
        )),
        FitsLayout::Derived | FitsLayout::PrimaryImage if several && !keywords => Some((
            Cause::TargetFormat,
            "the first image is the primary HDU of a file of several images: a reread reports its \
             keywords again behind every extension, tagged `PrimaryHeader`",
        )),
        FitsLayout::Extensions if !keywords => Some((
            Cause::WriterOwned,
            "`FitsLayout::Extensions` writes a primary HDU with no data that the document does not \
             state: a reread reports its mandatory cards behind every image",
        )),
        _ => None,
    };
    if let Some((cause, detail)) = layout {
        findings.push(Finding::new(
            None,
            Item::Document,
            Effect::Note,
            cause,
            detail,
        ));
    }
    if fits.checksum {
        findings.push(Finding::new(
            None,
            Item::Setting("fits_checksum"),
            Effect::Note,
            Cause::WriterOwned,
            "every HDU is written with CHECKSUM and DATASUM cards, valid for the bytes written \
             (FITS 4.0 §4.4.2.7), which the document does not hold",
        ));
    }
}

/// Steps 4b and 5.6 on a FITS target: FITS has no home for a property. Each is `NotWritten`,
/// once, except a copy of a generated `XISF:` property in the document's list, which is a
/// `Note`.
fn fits_properties(image: Option<usize>, properties: &[Property], findings: &mut Vec<Finding>) {
    for (at, property) in properties.iter().enumerate() {
        findings.push(if image.is_none() && GENERATED.contains(&property.id()) {
            Finding::on_property(
                None,
                at,
                property,
                Effect::Note,
                Cause::WriterOwned,
                "a copy of a property an XISF writer generates, which describes the source's \
                 header and encoder; not written",
            )
        } else {
            Finding::on_property(
                image,
                at,
                property,
                Effect::NotWritten,
                Cause::TargetFormat,
                "FITS has no form for a property; not written",
            )
        });
    }
}

/// The range a FITS reread reports when the file states none: the reader's own default, for an
/// integer stored format under `BSCALE = 1` and the `BZERO` that makes it unsigned.
fn fits_reread_bounds(report: &ImageReport) -> Option<SampleRange> {
    let (bscale, bzero) = match report.scaling {
        Some(Scaling::Fits { bscale, bzero }) => (bscale, bzero),
        _ => (1.0, 0.0),
    };
    let unsigned = match report.stored_format {
        SampleFormat::U8 => 0.0,
        SampleFormat::I16 | SampleFormat::I32 | SampleFormat::I64 => {
            table_11_bzero(report.stored_format)?
        }
        _ => return None,
    };
    if bscale != 1.0 || bzero != unsigned {
        return None;
    }
    SampleRange::unsigned_default(report.stored_format.bytes() * 8)
}

/// Step 5.2 on a FITS target, cases 2 and 3 of its first match: a source range the reader
/// could not use with none stated since, then a stated range, which FITS 4.0 has no home for.
fn step_5_2_fits(i: usize, image: &ImageSpec, report: &ImageReport) -> Option<Finding> {
    let finding = |effect, cause, detail: &'static str| {
        Some(Finding::new(
            Some(i),
            Item::Attribute("bounds"),
            effect,
            cause,
            detail,
        ))
    };
    match image.bounds {
        None if image.unusable_source_bounds() => finding(
            Effect::NotWritten,
            Cause::ValueUnavailable,
            "the source declared a range the reader could not use, and none is stated since; \
             a reread reports the format's default, or none",
        ),
        None => None,
        Some(range) => {
            let default = fits_reread_bounds(report).is_some_and(|d| {
                d.lo().to_bits() == range.lo().to_bits() && d.hi().to_bits() == range.hi().to_bits()
            });
            if default {
                finding(
                    Effect::Note,
                    Cause::TargetFormat,
                    "FITS 4.0 has no home for a range; the one stated is the default a reread \
                     reports",
                )
            } else {
                finding(
                    Effect::NotWritten,
                    Cause::TargetFormat,
                    "FITS 4.0 has no home for a range; a reread reports the format's default, or \
                     none",
                )
            }
        }
    }
}

/// The twenty values of a display function, by bit pattern.
fn display_bits(function: &DisplayFunction) -> [u64; 20] {
    let mut out = [0; 20];
    let channels = [
        &function.midtones,
        &function.shadows,
        &function.highlights,
        &function.low_range,
        &function.high_range,
    ];
    for (k, c) in channels.iter().enumerate() {
        for (j, v) in [c.red_gray, c.green, c.blue, c.lightness]
            .iter()
            .enumerate()
        {
            out[4 * k + j] = v.to_bits();
        }
    }
    out
}

/// Step 5.3 on a FITS target: each other attribute, in declaration order, with no FITS home. A
/// value equal bit for bit to the XISF default is no finding; any other is `NotWritten`.
fn step_5_3_fits(i: usize, image: &ImageSpec, findings: &mut Vec<Finding>) {
    let mut lost = |name: &'static str, detail: &'static str| {
        findings.push(Finding::new(
            Some(i),
            Item::Attribute(name),
            Effect::NotWritten,
            Cause::TargetFormat,
            detail,
        ));
    };
    match image.color_space {
        Some(ColorSpace::Rgb | ColorSpace::CieLab) => lost(
            "color_space",
            "FITS 4.0 has no statement that axis 3 is colour; no card is invented to carry one",
        ),
        Some(ColorSpace::Gray) if image.channels() > 1 => lost(
            "color_space",
            "Gray on several channels designates the later ones as alpha, which FITS 4.0 has no \
             statement of",
        ),
        _ => {}
    }
    if image.pixel_storage == Some(PixelStorage::Normal) {
        lost(
            "pixel_storage",
            "FITS has one layout, the channels as planes; the samples are written in it",
        );
    }
    if image.offset.is_some_and(|o| o.to_bits() != 0f64.to_bits()) {
        lost("offset", "FITS 4.0 has no home for a pedestal");
    }
    if image
        .orientation
        .as_ref()
        .is_some_and(|o| *o != Orientation::Identity)
    {
        lost(
            "orientation",
            "FITS 4.0 has no home for an orientation, and none is derived into a ROWORDER card",
        );
    }
    if image.image_type.is_some() {
        lost("image_type", "FITS 4.0 has no home for an image type");
    }
    if image.id.is_some() {
        lost("id", "FITS 4.0 has no home for an image identifier");
    }
    if image.uuid.is_some() {
        lost("uuid", "FITS 4.0 has no home for a UUID");
    }
    if image.cfa.is_some() {
        lost("cfa", "FITS 4.0 has no home for a colour filter array");
    }
    if image.resolution.as_ref().is_some_and(|r| {
        let default = Resolution::default();
        r.horizontal.to_bits() != default.horizontal.to_bits()
            || r.vertical.to_bits() != default.vertical.to_bits()
            || r.unit != default.unit
    }) {
        lost("resolution", "FITS 4.0 has no home for a resolution");
    }
    if image
        .display_function
        .as_ref()
        .is_some_and(|d| display_bits(d) != display_bits(&DisplayFunction::default()))
    {
        lost(
            "display_function",
            "FITS 4.0 has no home for a display function",
        );
    }
}

/// What laying out the FITS headers found: the findings on keywords, at the steps that list
/// them, and the size of each header.
#[derive(Debug, Default)]
struct Headers {
    /// Step 4a: the document keywords, in list order.
    document: Vec<Finding>,
    /// Step 5.5: each image's keywords, in list order.
    images: Vec<Vec<Finding>>,
    /// Each HDU, in file order.
    hdus: Vec<HduSize>,
}

/// One header's size, as the reader will measure it.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(feature = "fits"), allow(dead_code))]
struct HduSize {
    /// The records, `END` included: the cards the reader counts.
    records: u64,
    /// The longest value the reader assembles from a `CONTINUE` chain here, as it measures it.
    chain_bytes: u64,
}

/// The FITS steps after the first note of 4a, in station order: the rest of 4a, 4b, then 5.1
/// to 5.6 per image, 6a and 6c (6b is XISF's). Returns the largest header's length, which the
/// writer holds while it lays one out.
fn steps_fits(
    rules: Conformance,
    reader: Limits,
    fits: FitsUnit,
    document: &Document,
    reports: &[ImageReport],
    refusals: Vec<Option<Finding>>,
    findings: &mut Vec<Finding>,
) -> u64 {
    step_4a_fits(document, fits, findings);
    let Headers {
        document: keywords,
        images,
        hdus,
    } = fits_headers(rules, fits, document, reports);
    findings.extend(keywords);
    fits_properties(None, document.properties(), findings);
    let each = document
        .images()
        .iter()
        .zip(reports)
        .zip(refusals)
        .zip(images);
    for (i, (((image, report), refusal), keywords)) in each.enumerate() {
        findings.extend(refusal);
        findings.extend(step_5_2_fits(i, image, report));
        step_5_3_fits(i, image, findings);
        findings.extend(keywords);
        fits_properties(Some(i), image.properties(), findings);
    }
    findings.extend(step_6a_fits(document, reports, &hdus));
    let dataless = dataless_primary(fits.layout, document);
    step_6c_fits(reader, document, reports, &hdus, dataless, findings);
    hdus.iter()
        .map(|h| header_bytes(h.records))
        .max()
        .unwrap_or(0)
}

/// A header of `records` records, padded to whole 2880-byte blocks. A length that does not
/// compute is step 6a's to refuse; the figure saturates.
fn header_bytes(records: u64) -> u64 {
    records
        .saturating_mul(RECORD_BYTES)
        .div_ceil(FITS_BLOCK)
        .saturating_mul(FITS_BLOCK)
}

/// Steps 4a and 5.5 on a FITS target: every header laid out, before any finding is listed.
#[cfg(feature = "fits")]
fn fits_headers(
    rules: Conformance,
    fits: FitsUnit,
    document: &Document,
    reports: &[ImageReport],
) -> Headers {
    fits_cards::headers(rules, fits, document, reports)
}

/// A build without the `fits` feature refuses a FITS target at step 1b, so no header is laid
/// out.
#[cfg(not(feature = "fits"))]
fn fits_headers(
    _rules: Conformance,
    _fits: FitsUnit,
    _document: &Document,
    reports: &[ImageReport],
) -> Headers {
    Headers {
        images: vec![Vec::new(); reports.len()],
        ..Headers::default()
    }
}

/// Step 6a on a FITS target: every size in checked `u64`, each header and data unit padded to
/// its 2880-byte blocks, and the file's total. A size that does not compute refuses the plan.
fn step_6a_fits(document: &Document, reports: &[ImageReport], hdus: &[HduSize]) -> Option<Finding> {
    let pad = |bytes: u64| bytes.checked_next_multiple_of(FITS_BLOCK);
    let headers = hdus
        .iter()
        .map(|h| h.records.checked_mul(RECORD_BYTES).and_then(pad));
    let units = document
        .images()
        .iter()
        .zip(reports)
        .map(|(image, report)| {
            (image.sample_count() as u64)
                .checked_mul(u64::from(report.stored_format.bytes()))
                .and_then(pad)
        });
    let total = headers
        .chain(units)
        .try_fold(0u64, |total, part| total.checked_add(part?));
    total.is_none().then(|| {
        Finding::refused(
            None,
            Item::Document,
            Refusal::TargetFormat,
            "the file's size, its headers and data units each padded to 2880 bytes, does not \
             compute in 64 bits; expected a file whose size does",
        )
    })
}

/// One FITS header record.
const RECORD_BYTES: u64 = 80;

/// Step 6c on a FITS target: the output against the reader's limits, one `Note` per cap
/// exceeded, each measured as the reader measures it.
fn step_6c_fits(
    limits: Limits,
    document: &Document,
    reports: &[ImageReport],
    hdus: &[HduSize],
    dataless: bool,
    findings: &mut Vec<Finding>,
) {
    let mut note = |cap: &str, limit: u64, found: u64| {
        findings.push(Finding::new(
            None,
            Item::Document,
            Effect::Note,
            Cause::ReaderLimits,
            format!(
                "`Limits::{cap}` is {limit}, and the output reaches {found}: a reader at these \
                 limits refuses it; raise the limit on the reading side to read it"
            ),
        ));
    };
    let largest = |measure: &dyn Fn(&ImageSpec, &ImageReport) -> u64| {
        document
            .images()
            .iter()
            .zip(reports)
            .map(|(image, report)| measure(image, report))
            .max()
            .unwrap_or(0)
    };
    let count = document.images().len() as u64;
    if count > u64::from(limits.images_per_source) {
        note("images_per_source", limits.images_per_source.into(), count);
    }
    let samples = largest(&|image, _| image.sample_count() as u64);
    if samples > limits.total_samples {
        note("total_samples", limits.total_samples, samples);
    }
    // What `read_samples` fills: the written format at its native width.
    let decoded = largest(&|image, report| {
        (image.sample_count() as u64).saturating_mul(u64::from(report.written_format.bytes()))
    });
    if decoded > limits.decoded_output_bytes {
        note("decoded_output_bytes", limits.decoded_output_bytes, decoded);
    }
    // One staging row: a row of one plane at the stored width.
    let row = largest(&|image, report| {
        u64::from(image.width()) * u64::from(report.stored_format.bytes())
    });
    if row > limits.materialized_bytes {
        note("materialized_bytes", limits.materialized_bytes, row);
    }
    let unit = largest(&|image, report| fits_data_unit(block_bytes(image, report.stored_format)));
    if unit > limits.skipped_block_bytes {
        note("skipped_block_bytes", limits.skipped_block_bytes, unit);
    }
    let cards = hdus.iter().map(|h| h.records).max().unwrap_or(0);
    if cards > u64::from(limits.fits_header_cards) {
        note("fits_header_cards", limits.fits_header_cards.into(), cards);
    }
    // The reader reads a header's first block whatever the cap, and refuses at the first block
    // past it.
    let header = hdus
        .iter()
        .map(|h| header_bytes(h.records))
        .max()
        .unwrap_or(0);
    if header > FITS_BLOCK && header > limits.fits_header_bytes {
        note("fits_header_bytes", limits.fits_header_bytes, header);
    }
    let traversed = u64::from(dataless);
    if traversed > u64::from(limits.hdus_per_advance) {
        note(
            "hdus_per_advance",
            limits.hdus_per_advance.into(),
            traversed,
        );
    }
    let chain = hdus.iter().map(|h| h.chain_bytes).max().unwrap_or(0);
    if chain > limits.keyword_value_bytes {
        note("keyword_value_bytes", limits.keyword_value_bytes, chain);
    }
}

/// The keyword rules of a FITS target: the owned cards, the rule tiers of steps 4a and 5.5,
/// and the layout of every header, through the one layout function `fits/encode.rs` holds.
#[cfg(feature = "fits")]
mod fits_cards {
    use std::collections::HashSet;

    use super::{
        Cause, Conformance, Document, Effect, Finding, FitsLayout, FitsStringPadding, FitsUnit,
        HduSize, Headers, ImageReport, Scaling, dataless_primary,
    };
    use crate::fits::encode::{COMMENTARY, Card, Layout, Name, Value, is_trimmed, lay_out, real};
    use crate::keyword_text::{
        Declared, Family, comment_text, declared_type, holds_hierarch, is_commentary_name, is_name,
        is_standard, is_value, lex_integer, lex_logical, lex_number, never_written, quoted_content,
        split_value_comment, zero_led,
    };
    use crate::metadata::{Keyword, ValueKind};

    /// The two details of a rule `Conformance` moves: the `Strict` one and the `Lenient` one.
    #[derive(Clone, Copy)]
    struct Rule {
        strict: &'static str,
        lenient: &'static str,
    }

    macro_rules! rule {
        ($found:literal, $section:literal) => {
            Rule {
                strict: strict_not_written!($found, $section),
                lenient: lenient_written!($found, $section),
            }
        };
    }

    const ZERO_LED: Rule = rule!(
        "a reserved indexed root with a zero or zero-led counter",
        "FITS 4.0 §4.1.2.1, §8.2"
    );
    const BLOCKED: Rule = rule!("BLOCKED in an extension", "FITS 4.0 §7.1.2");
    const GROUPS: Rule = rule!(
        "GROUPS with a value other than the logical T, in an image HDU",
        "FITS 4.0 §6"
    );
    const RANDOM_GROUPS: Rule = rule!("a random-groups keyword in an image HDU", "FITS 4.0 §6");
    const TABLE: Rule = rule!(
        "a keyword that defines the structure of a table, in an image HDU",
        "FITS 4.0 §7.2, §7.3"
    );
    const TILE: Rule = rule!(
        "a tile-compression keyword in an HDU that is not tile-compressed",
        "FITS 4.0 §10"
    );
    const TIME: Rule = rule!(
        "a time keyword that must not be used in images",
        "FITS 4.0 §9.4.1, §9.4.2"
    );
    const BLANK_FLOAT: Rule = rule!(
        "BLANK beside floating-point samples",
        "FITS 4.0 §4.4.2.5, §5.3"
    );
    const TYPE: Rule = rule!(
        "a reserved keyword whose kind or text is not of the type its definition gives",
        "FITS 4.0 §4.4.2, §7.1.2"
    );
    const NAME_FIELD: Rule = rule!(
        "a name outside the keyword alphabet that no HIERARCH record gives back, in the name \
         field",
        "FITS 4.0 §4.1.2.1"
    );
    const NOT_A_VALUE: Rule = rule!(
        "a non-string value that is not a FITS value",
        "FITS 4.0 §4.2"
    );
    const COMMENT_CHARSET: Rule = rule!(
        "a byte outside 0x20 to 0x7E in the comment",
        "FITS 4.0 §3.2, §4.1.2.3"
    );
    const COMMENTARY_CHARSET: Rule = rule!(
        "a byte outside 0x20 to 0x7E in commentary text",
        "FITS 4.0 §3.2, §4.1.2.3"
    );
    const CHAIN: Rule = rule!(
        "a string under a keyword the standard defines that needs a CONTINUE chain",
        "FITS 4.0 §4.2.1.2"
    );
    const CHAIN_COMMENT: Rule = rule!(
        "the comment of a string under a keyword the standard defines, which only a CONTINUE \
         chain carries",
        "FITS 4.0 §4.2.1.2"
    );
    const HIERARCH_CHAIN: Rule = rule!(
        "a string too long for its one HIERARCH record",
        "FITS 4.0 §4.2.1.2"
    );
    const ORPHAN: Rule = rule!(
        "a CONTINUE record that continues nothing",
        "FITS 4.0 §4.2.1.2"
    );
    const INHERIT_STRICT: &str = strict_not_written!(
        "INHERIT = T, by which an extension takes the primary's BSCALE, BZERO and ROWORDER under \
         a convention outside the standard",
        "FITS 4.0 §4.4.2.6, Appendix K"
    );

    // Tier 1: what the writer owns.
    const OWNED_ONCE: &str = "a copy of a keyword the writer owns that agrees with the HDU; the \
         output states the fact once, in the card of that name or in none where an absent card \
         means it, so this copy is not written";
    const OWNED_RESPELLED: &str = "a copy of a keyword the writer owns that agrees with the HDU, \
         spelled other than as the fixed-format FITS value the card takes; written in the \
         writer's spelling, with its comment";
    const OWNED_ALTERED: &str = "a copy of a keyword the writer owns that disagrees with the HDU \
         as described; the card of that name states the HDU's own value, and this copy is not \
         written";
    const OWNED_LOST: &str = "a copy of a keyword the writer owns that disagrees with the HDU as \
         described, which has no card of that name; not written";
    const SUMS: &str = "CHECKSUM and DATASUM describe the source's bytes, which the output does \
         not have; not written (the writer's own cards are `WriteOptions::fits_checksum`'s)";
    const END: &str = "END ends the header, so a keyword of that name is not written";
    const CONTINUE: &str = "a valued CONTINUE would append to the string before it; not written";
    const GUEST_AGREES: &str = "a document keyword under a name the writer owns states a fact \
         about a data-less primary HDU, which `FitsLayout::PrimaryImage` does not write; it \
         agreed with one, and is not written";
    const GUEST_DISAGREES: &str = "a document keyword under a name the writer owns states a fact \
         about a data-less primary HDU, which `FitsLayout::PrimaryImage` does not write; it \
         disagreed with one, and is not written";
    const INHERIT_PRIMARY: &str = "INHERIT = T in a primary header, where it gates nothing \
         (FITS 4.0 §4.4.2.6): not written, and a reread applies nothing through it";
    const INHERIT_UNASKED: &str = "INHERIT = T after a first INHERIT keyword that is not the \
         logical T, which is the copy a reader consults; not written";
    const INHERIT_BSCALE: &str = "INHERIT = T behind the first image, whose BSCALE card would \
         reach this extension through it and state another number than this image's pair; not \
         written, so a reread does not apply the primary's ROWORDER to the extension, and the \
         extension writes the pair `Header::scaling()` reported";
    const INHERIT_BZERO: &str = "INHERIT = T behind the first image, whose BZERO card would \
         reach this extension through it and state another number than this image's pair; not \
         written, so a reread does not apply the primary's ROWORDER to the extension, and the \
         extension writes the pair `Header::scaling()` reported";
    const INHERIT_ROWORDER: &str = "INHERIT = T behind the first image, whose ROWORDER card \
         would reach this extension through it, which writes none of its own; not written, so a \
         reread does not apply the primary's ROWORDER to the extension, and the extension writes \
         the pair `Header::scaling()` reported";

    // Tier 2: no form the reader reads back.
    const NAME_CHARSET: &str = "a byte outside 0x20 to 0x7E in the name, for which the reader \
         refuses the whole header; not written";
    const VALUE_CHARSET: &str = "a byte outside 0x20 to 0x7E in the value, for which the reader \
         refuses the whole header; not written";
    const GROUPS_T: &str = "GROUPS = T makes the data unit random groups (FITS 4.0 §6), and the \
         reader declines such an image; not written";
    const BLANK_UNREAD: &str = "a BLANK that is not an integer the reader lexes, for which it \
         declines the image (FITS 4.0 §4.4.2.5); not written";
    const NO_NAME_FORM: &str = "a name outside FITS 4.0 §4.1.2.1 that no HIERARCH record gives \
         back and that the name field does not hold (at most eight characters, non-blank at both \
         ends, not END or CONTINUE); not written";
    const HIERARCH_EQUALS: &str = "commentary named HIERARCH with `=` after a character other \
         than the space, which the reader folds into a keyword of another name or refuses; not \
         written";
    const COMMENTARY_LONG: &str = "commentary over 72 bytes under a name other than COMMENT, \
         HISTORY or blank, where a later record could open with `= `; not written";
    const COMMENTARY_INDICATOR: &str = "commentary opening with `= ` under a name that is not \
         commentary by name, which makes the record a valued card; not written";
    const ORPHAN_CONTINUES: &str = "a CONTINUE commentary record opening with a quoted string, \
         directly after a string the reader leaves open with `&`, which it would continue; not \
         written";
    const NO_RECORD: &str = "a value no record holds: a non-string value over 70 bytes, or a \
         string no record or chain of this name holds; not written";
    const SPLIT_CUTS: &str = "a non-string value the reader's split would cut at a slash or read \
         as a string; not written";

    // Tier 4: a comment with no form.
    const COMMENT_NO_ROOM: &str =
        "a comment no record holds beside its value; the keyword is written without it";
    const COMMENT_SPLIT: &str = "a comment beside which the reader's split of the record reads \
         another value; the keyword is written without it";

    // Tier 6: written, and a reread differs.
    const STRING_BLANKS: &str = "a string ending in a blank the reader trims; written as given, \
         and a reread reports it without";
    const VALUE_BLANKS: &str = "a non-string value with a blank the reader trims at either end; \
         written as given, and a reread reports it without";
    const COMMENTARY_BLANKS: &str = "commentary ending in a blank the reader trims; written as \
         given, and a reread reports it without";
    const COMMENT_BLANKS: &str = "a comment with a blank the reader trims at either end; written \
         as given, and a reread reports it without";
    const BLANK_RECORD: &str = "a blank record, which a reread does not report; written as given";
    const SPLIT: &str = "commentary over 72 bytes, split across records of the same name: it \
         rereads as several keywords, whose texts concatenate to the text";
    const SPLIT_LOST: &str = "commentary over 72 bytes, split across records of the same name: \
         it rereads as several keywords, and concatenating them does not give the text back, \
         since the reader trims blanks no cut could avoid";
    const VALUED_COMMENTARY: &str = "a value under COMMENT, HISTORY or the blank name, written \
         in the valued layout, which a reread reports as commentary opening with `= `";
    const COMMENTARY_KIND: &str = "a keyword of a commentary name with an empty value, written as \
         a commentary record of its comment, which a reread reports as commentary";

    // Tier 7: written, and a reread is equal.
    const CHAINED: &str =
        "a string written as a CONTINUE chain (FITS 4.0 §4.2.1.2); it rereads as stated";
    const HIERARCH: &str = "a name outside FITS 4.0 §4.1.2.1, written in the HIERARCH form, a \
         convention outside the standard that its grammar reads as commentary; it rereads as \
         stated";

    /// The keyword a finding is on: its list, its index there, and the keyword.
    #[derive(Clone, Copy)]
    struct On<'a> {
        scope: Option<usize>,
        at: usize,
        keyword: &'a Keyword,
    }

    impl On<'_> {
        fn finding(&self, effect: Effect, cause: Cause, detail: &'static str) -> Finding {
            Finding::on_keyword(self.scope, self.at, self.keyword, effect, cause, detail)
        }

        /// An item's findings: its one difference finding, then, under `Lenient`, its one
        /// `NonConforming` finding.
        fn outcome(
            &self,
            difference: Option<(Effect, Cause, &'static str)>,
            nonconforming: Option<&'static str>,
        ) -> Vec<Finding> {
            let mut out: Vec<Finding> = difference
                .map(|(effect, cause, detail)| self.finding(effect, cause, detail))
                .into_iter()
                .collect();
            out.extend(
                nonconforming
                    .map(|detail| self.finding(Effect::NonConforming, Cause::Conformance, detail)),
            );
            out
        }

        fn lost(&self, cause: Cause, detail: &'static str) -> Vec<Finding> {
            self.outcome(Some((Effect::NotWritten, cause, detail)), None)
        }
    }

    /// What judging one keyword decided for its header.
    #[derive(Default)]
    struct Judged {
        findings: Vec<Finding>,
        /// The records written at the keyword's place in the list.
        records: u64,
        /// The assembled value the reader measures, for a chain.
        chain_bytes: u64,
        /// Whether the last record leaves a string the reader continues with a `CONTINUE`.
        open: bool,
    }

    impl Judged {
        fn lost(findings: Vec<Finding>) -> Judged {
            Judged {
                findings,
                ..Judged::default()
            }
        }
    }

    /// Every byte in 0x20 to 0x7E.
    fn printable(text: &str) -> bool {
        text.bytes().all(|b| (0x20..=0x7e).contains(&b))
    }

    /// The name-field fallback of `Lenient`: the reader checks the name field for 0x20 to 0x7E,
    /// trims it and reports it verbatim.
    fn name_field_holds(name: &str) -> bool {
        (1..=8).contains(&name.len())
            && !name.starts_with(' ')
            && !name.ends_with(' ')
            && !matches!(name, "END" | "CONTINUE")
    }

    /// The facts of one HDU that its owned keywords state.
    struct Hdu {
        primary: bool,
        dataless: bool,
        /// `NAXIS1` … `NAXISn`.
        axes: Vec<u64>,
        bitpix: i64,
        pair: (f64, f64),
        /// The file has more than one HDU.
        several: bool,
    }

    /// A keyword the writer owns on a FITS target, by exact name.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Owned {
        Simple,
        Xtension,
        Bitpix,
        Naxis,
        NaxisN(u16),
        Pcount,
        Gcount,
        Extend,
        Bscale,
        Bzero,
        Inherit,
        Sum,
        End,
        Continue,
    }

    /// The BITPIX values of FITS 4.0 Table 8.
    const TABLE_8: [i64; 6] = [8, 16, 32, 64, -32, -64];

    fn owned(keyword: &Keyword) -> Option<Owned> {
        Some(match keyword.name() {
            "SIMPLE" => Owned::Simple,
            "XTENSION" => Owned::Xtension,
            "BITPIX" => Owned::Bitpix,
            "NAXIS" => Owned::Naxis,
            "PCOUNT" => Owned::Pcount,
            "GCOUNT" => Owned::Gcount,
            "EXTEND" => Owned::Extend,
            "BSCALE" => Owned::Bscale,
            "BZERO" => Owned::Bzero,
            "INHERIT" => Owned::Inherit,
            "CHECKSUM" | "DATASUM" => Owned::Sum,
            "END" => Owned::End,
            "CONTINUE" if keyword.value_kind() != ValueKind::Commentary => Owned::Continue,
            name => {
                // `NAXISn` by exact name: a positive counter of up to three digits, no leading
                // zero. `NAXIS01` and `NAXIS0` are not `NAXISn`.
                let digits = name.strip_prefix("NAXIS")?;
                let counter = (1..=3).contains(&digits.len())
                    && digits.bytes().all(|b| b.is_ascii_digit())
                    && !digits.starts_with('0');
                return counter
                    .then(|| digits.parse().ok().map(Owned::NaxisN))
                    .flatten();
            }
        })
    }

    /// The copy's value as the reader lexes a structural card: never a string.
    fn lexed(keyword: &Keyword) -> Option<&str> {
        (keyword.value_kind() != ValueKind::CharacterString).then(|| keyword.value().trim_ascii())
    }

    /// Whether `INHERIT` is the logical `T`, the reader's test.
    fn inherit_t(keyword: &Keyword) -> bool {
        lexed(keyword).and_then(lex_logical) == Some(true)
    }

    impl Hdu {
        fn mandatory(owned: Owned) -> bool {
            matches!(
                owned,
                Owned::Simple
                    | Owned::Xtension
                    | Owned::Bitpix
                    | Owned::Naxis
                    | Owned::NaxisN(_)
                    | Owned::Pcount
                    | Owned::Gcount
            )
        }

        fn may_appear(&self, owned: Owned, carried: bool) -> bool {
            match owned {
                Owned::Simple | Owned::Extend => self.primary,
                Owned::Xtension | Owned::Pcount | Owned::Gcount => !self.primary,
                Owned::Bitpix | Owned::Naxis | Owned::Bscale | Owned::Bzero => true,
                Owned::NaxisN(n) => usize::from(n) <= self.axes.len(),
                Owned::Inherit => carried,
                Owned::Sum | Owned::End | Owned::Continue => false,
            }
        }

        /// Whether the writer formats a card of this name when no copy agrees.
        fn writer_formats(&self, owned: Owned) -> bool {
            match owned {
                Owned::Extend => self.primary && self.several,
                Owned::Bscale | Owned::Bzero => self.pair != (1.0, 0.0),
                Owned::Inherit | Owned::Sum | Owned::End | Owned::Continue => false,
                other => Hdu::mandatory(other) && self.may_appear(other, false),
            }
        }

        /// Whether a copy agrees: a value of the type §4.4 gives the keyword, equal to the fact.
        fn agrees(&self, owned: Owned, keyword: &Keyword, inherit: bool) -> bool {
            if owned == Owned::Xtension {
                return keyword.value_kind() == ValueKind::CharacterString
                    && keyword.value().trim_ascii_end() == "IMAGE";
            }
            let Some(text) = lexed(keyword) else {
                return false;
            };
            let integer = lex_integer(text);
            let fact = |n: u64| integer.is_some_and(|v| u64::try_from(v) == Ok(n));
            match owned {
                Owned::Simple => lex_logical(text) == Some(true),
                Owned::Bitpix if self.dataless => integer.is_some_and(|v| TABLE_8.contains(&v)),
                Owned::Bitpix => integer == Some(self.bitpix),
                Owned::Naxis => fact(self.axes.len() as u64),
                Owned::NaxisN(n) => fact(self.axes.get(usize::from(n) - 1).copied().unwrap_or(1)),
                Owned::Pcount => fact(0),
                Owned::Gcount => fact(1),
                Owned::Extend if self.several => lex_logical(text) == Some(true),
                Owned::Extend => lex_logical(text).is_some(),
                Owned::Bscale => lex_number(text) == Some(self.pair.0),
                Owned::Bzero => lex_number(text) == Some(self.pair.1),
                Owned::Inherit => lex_logical(text) == Some(inherit),
                Owned::Xtension | Owned::Sum | Owned::End | Owned::Continue => false,
            }
        }

        /// The writer's spelling of the value an agreeing copy states.
        fn rendering(&self, owned: Owned, keyword: &Keyword) -> String {
            let text = keyword.value().trim_ascii();
            match owned {
                Owned::Bscale => real(self.pair.0),
                Owned::Bzero => real(self.pair.1),
                Owned::Extend | Owned::Simple | Owned::Inherit => {
                    if lex_logical(text) == Some(false) {
                        "F"
                    } else {
                        "T"
                    }
                    .to_owned()
                }
                _ => lex_integer(text).map(|v| v.to_string()).unwrap_or_default(),
            }
        }
    }

    /// The INHERIT decision for one HDU.
    #[derive(Clone, Copy)]
    enum Carry {
        /// The image's first copy is the card.
        Yes,
        /// `Lenient` carries it; this plan is `Strict`.
        Strict,
        /// Not carried, for the reason the detail gives.
        No(&'static str),
    }

    /// What the first image's header puts where an extension's `INHERIT` reaches it.
    #[derive(Clone, Copy)]
    struct Reached {
        bscale: Option<f64>,
        bzero: Option<f64>,
        roworder: bool,
    }

    /// Where an image's HDU stands, for its `INHERIT`.
    #[derive(Clone, Copy)]
    enum Behind {
        /// The image is the primary HDU.
        Nothing,
        /// An extension behind a data-less primary.
        Dataless,
        /// An extension behind the first image.
        Image(Reached),
    }

    /// One header as laid out: what the plan reads of it after its keywords are judged.
    struct Laid {
        size: HduSize,
        bscale_card: bool,
        bzero_card: bool,
        roworder: bool,
    }

    /// Every header of the file, laid out in file order.
    pub(super) fn headers(
        rules: Conformance,
        fits: FitsUnit,
        document: &Document,
        reports: &[ImageReport],
    ) -> Headers {
        let pad = fits.string_padding == FitsStringPadding::Eight;
        let lenient = rules == Conformance::Lenient;
        let dataless = dataless_primary(fits.layout, document);
        let several = document.images().len() + usize::from(dataless) > 1;
        let doc = document.keywords();
        let mut out = Headers {
            images: vec![Vec::new(); document.images().len()],
            ..Headers::default()
        };
        let mut reached = Behind::Nothing;
        if dataless {
            let bitpix = doc
                .iter()
                .filter(|k| k.name() == "BITPIX")
                .filter_map(|k| lexed(k).and_then(lex_integer))
                .find(|v| TABLE_8.contains(v))
                .unwrap_or(8);
            let hdu = Hdu {
                primary: true,
                dataless: true,
                axes: Vec::new(),
                bitpix,
                pair: (1.0, 0.0),
                several,
            };
            let (laid, own, _) =
                header(&hdu, lenient, pad, fits.checksum, (None, doc), &[], |_| {
                    Carry::No(INHERIT_PRIMARY)
                });
            out.document = own;
            out.hdus.push(laid.size);
            reached = Behind::Dataless;
        }
        let guests = if fits.layout == FitsLayout::PrimaryImage {
            doc
        } else {
            &[]
        };
        for (i, (image, report)) in document.images().iter().zip(reports).enumerate() {
            let primary = i == 0 && !dataless;
            let mut axes = vec![u64::from(image.width()), u64::from(image.height())];
            if image.channels() > 1 {
                axes.push(u64::from(image.channels()));
            }
            let pair = match report.scaling {
                Some(Scaling::Fits { bscale, bzero }) => (bscale, bzero),
                _ => (1.0, 0.0),
            };
            let hdu = Hdu {
                primary,
                dataless: false,
                axes,
                bitpix: bitpix(report),
                pair,
                several,
            };
            let behind = reached;
            let asks = image
                .keywords()
                .iter()
                .find(|k| k.name() == "INHERIT")
                .is_some_and(inherit_t);
            let decide = |laid: &Laid| -> Carry {
                let yes = if lenient { Carry::Yes } else { Carry::Strict };
                match behind {
                    Behind::Nothing => Carry::No(INHERIT_PRIMARY),
                    _ if !asks => Carry::No(INHERIT_UNASKED),
                    Behind::Dataless => yes,
                    Behind::Image(first) => {
                        let holds = |card: bool, primary: Option<f64>, own: f64| {
                            card || primary.is_none_or(|v| v == own)
                        };
                        if !holds(laid.bscale_card, first.bscale, pair.0) {
                            Carry::No(INHERIT_BSCALE)
                        } else if !holds(laid.bzero_card, first.bzero, pair.1) {
                            Carry::No(INHERIT_BZERO)
                        } else if !laid.roworder && first.roworder {
                            Carry::No(INHERIT_ROWORDER)
                        } else {
                            yes
                        }
                    }
                }
            };
            let (laid, own, guest) = header(
                &hdu,
                lenient,
                pad,
                fits.checksum,
                (Some(i), image.keywords()),
                if primary { guests } else { &[] },
                decide,
            );
            out.images[i] = own;
            if primary {
                out.document = guest;
                reached = Behind::Image(Reached {
                    bscale: laid.bscale_card.then_some(pair.0),
                    bzero: laid.bzero_card.then_some(pair.1),
                    roworder: laid.roworder,
                });
            }
            out.hdus.push(laid.size);
        }
        out
    }

    /// The BITPIX of an image's stored format.
    fn bitpix(report: &ImageReport) -> i64 {
        use crate::samples::SampleFormat::{F32, F64, I16, I32, I64, U8, U16, U32, U64};
        match report.stored_format {
            U8 => 8,
            I16 | U16 => 16,
            I32 | U32 => 32,
            I64 | U64 => 64,
            F32 => -32,
            F64 => -64,
        }
    }

    /// One header: its own keywords, then the document keywords `PrimaryImage` puts after them
    /// (`guests`), each judged in list order, with the cards the writer adds counted around
    /// them. `decide` answers for `INHERIT` once the rest of the header is laid out.
    fn header(
        hdu: &Hdu,
        lenient: bool,
        pad: bool,
        checksum: bool,
        (scope, own): (Option<usize>, &[Keyword]),
        guests: &[Keyword],
        decide: impl FnOnce(&Laid) -> Carry,
    ) -> (Laid, Vec<Finding>, Vec<Finding>) {
        // The card of each owned name: the first agreeing copy that may appear here.
        let mut cards: HashSet<Owned> = HashSet::new();
        let mut card_at = vec![false; own.len()];
        for (at, keyword) in own.iter().enumerate() {
            let Some(o) = owned(keyword) else { continue };
            if o != Owned::Inherit
                && hdu.may_appear(o, false)
                && hdu.agrees(o, keyword, false)
                && cards.insert(o)
            {
                card_at[at] = true;
            }
        }
        let mandatory = 3 + hdu.axes.len() as u64 + if hdu.primary { 0 } else { 2 };
        let mut records = mandatory;
        let mut chain_bytes = 0;
        let mut open = false;
        let mut roworder = false;
        let mut judged: Vec<Option<Vec<Finding>>> = Vec::with_capacity(own.len());
        for (at, keyword) in own.iter().enumerate() {
            let on = On { scope, at, keyword };
            match owned(keyword) {
                Some(Owned::Inherit) => judged.push(None),
                Some(o) => {
                    let has_card = cards.contains(&o) || hdu.writer_formats(o);
                    let findings = if card_at[at] {
                        if !Hdu::mandatory(o) {
                            // `EXTEND`, `BSCALE` and `BZERO` stay where the list has them.
                            records += 1;
                            open = false;
                        }
                        owned_card(on, o, hdu, lenient, pad)
                    } else {
                        owned_copy(on, o, hdu.agrees(o, keyword, false), has_card)
                    };
                    judged.push(Some(findings));
                }
                None => {
                    let verdict = judge(on, hdu, lenient, pad, open);
                    if verdict.records > 0 {
                        records += verdict.records;
                        open = verdict.open;
                        roworder |= keyword.name() == "ROWORDER";
                    }
                    chain_bytes = chain_bytes.max(verdict.chain_bytes);
                    judged.push(Some(verdict.findings));
                }
            }
        }
        // A data-less primary's facts, for the owned copies among `PrimaryImage`'s guests.
        let dataless = Hdu {
            primary: true,
            dataless: true,
            axes: Vec::new(),
            bitpix: 8,
            pair: (1.0, 0.0),
            several: hdu.several,
        };
        let mut guest_findings = Vec::new();
        for (at, keyword) in guests.iter().enumerate() {
            let on = On {
                scope: None,
                at,
                keyword,
            };
            match owned(keyword) {
                Some(Owned::Sum) => {
                    guest_findings.push(on.finding(Effect::Note, Cause::WriterOwned, SUMS))
                }
                Some(o @ (Owned::End | Owned::Continue)) => {
                    guest_findings.extend(owned_copy(on, o, false, false))
                }
                Some(o) if dataless.agrees(o, keyword, false) => {
                    guest_findings.push(on.finding(Effect::Note, Cause::WriterOwned, GUEST_AGREES))
                }
                Some(_) => guest_findings.push(on.finding(
                    Effect::NotWritten,
                    Cause::WriterOwned,
                    GUEST_DISAGREES,
                )),
                None => {
                    let verdict = judge(on, hdu, lenient, pad, open);
                    if verdict.records > 0 {
                        records += verdict.records;
                        open = verdict.open;
                        // The primary's header holds the guests: a `ROWORDER` among them
                        // reaches an extension as the first image's own would.
                        roworder |= keyword.name() == "ROWORDER";
                    }
                    chain_bytes = chain_bytes.max(verdict.chain_bytes);
                    guest_findings.extend(verdict.findings);
                }
            }
        }
        // Header step 2: the cards the writer formats because no copy agrees.
        for o in [Owned::Extend, Owned::Bscale, Owned::Bzero] {
            if hdu.writer_formats(o) && !cards.contains(&o) {
                records += 1;
            }
        }
        let bscale_card = cards.contains(&Owned::Bscale) || hdu.writer_formats(Owned::Bscale);
        let bzero_card = cards.contains(&Owned::Bzero) || hdu.writer_formats(Owned::Bzero);
        let mut laid = Laid {
            size: HduSize {
                records,
                chain_bytes,
            },
            bscale_card,
            bzero_card,
            roworder,
        };
        let carry = decide(&laid);
        let mut first = true;
        for (at, keyword) in own.iter().enumerate() {
            if owned(keyword) != Some(Owned::Inherit) {
                continue;
            }
            let on = On { scope, at, keyword };
            judged[at] = Some(match carry {
                Carry::Yes if first => {
                    // Directly after the mandatory cards.
                    laid.size.records += 1;
                    owned_card(on, Owned::Inherit, hdu, lenient, pad)
                }
                Carry::Yes => owned_copy(on, Owned::Inherit, inherit_t(keyword), true),
                Carry::Strict if inherit_t(keyword) => on.lost(Cause::Conformance, INHERIT_STRICT),
                Carry::No(reason) if inherit_t(keyword) => on.lost(Cause::WriterOwned, reason),
                Carry::Strict | Carry::No(_) => owned_copy(
                    on,
                    Owned::Inherit,
                    hdu.agrees(Owned::Inherit, keyword, false),
                    false,
                ),
            });
            first = false;
        }
        laid.size.records += if checksum { 2 } else { 0 } + 1;
        let own_findings = judged.into_iter().flatten().flatten().collect();
        (laid, own_findings, guest_findings)
    }

    /// A copy of an owned name that is not the card, by the per-copy table.
    fn owned_copy(on: On<'_>, owned: Owned, agrees: bool, has_card: bool) -> Vec<Finding> {
        let (effect, detail) = match owned {
            Owned::Sum => (Effect::Note, SUMS),
            Owned::End => (Effect::NotWritten, END),
            Owned::Continue => (Effect::NotWritten, CONTINUE),
            _ if agrees => (Effect::Note, OWNED_ONCE),
            _ if has_card => (Effect::Altered, OWNED_ALTERED),
            _ => (Effect::NotWritten, OWNED_LOST),
        };
        vec![on.finding(effect, Cause::WriterOwned, detail)]
    }

    /// The first agreeing copy, which is the card: its value as given, or in the writer's
    /// spelling where the copy's is not the fixed-format value the card takes; its comment
    /// judged as any comment is.
    fn owned_card(on: On<'_>, owned: Owned, hdu: &Hdu, lenient: bool, pad: bool) -> Vec<Finding> {
        let keyword = on.keyword;
        let mandatory = Hdu::mandatory(owned);
        let given = keyword.value();
        let respelled = if owned == Owned::Xtension {
            given != "IMAGE"
        } else {
            (mandatory && given.len() > 20) || given.len() > 70 || !is_value(given)
        };
        let rendering = if respelled {
            hdu.rendering(owned, keyword)
        } else {
            given.to_owned()
        };
        let value = if owned == Owned::Xtension {
            Value::String("IMAGE")
        } else {
            Value::Bare(&rendering)
        };
        let (comment, nonconforming) = judge_comment(
            keyword.comment(),
            Card {
                name: Name::Field(keyword.name()),
                value,
                comment: None,
                mandatory,
                pad,
                spans: false,
            },
            lenient,
        );
        let difference =
            comment.or(respelled.then_some((Effect::Note, Cause::WriterOwned, OWNED_RESPELLED)));
        on.outcome(difference, nonconforming)
    }

    /// The comment of a single-record card at tiers 4, 5 and 6: whether a record holds it,
    /// whether it conforms, and whether the reader trims it.
    fn judge_comment(
        comment: Option<&str>,
        card: Card<'_>,
        lenient: bool,
    ) -> (Option<(Effect, Cause, &'static str)>, Option<&'static str>) {
        let Some(comment) = comment else {
            return (None, None);
        };
        let held = lay_out(&Card {
            comment: Some(comment),
            ..card
        })
        .is_ok_and(|l| l.comment);
        if !held {
            return (
                Some((Effect::NotWritten, Cause::TargetFormat, COMMENT_NO_ROOM)),
                None,
            );
        }
        let mut nonconforming = None;
        if !printable(comment) {
            if !lenient {
                return (
                    Some((
                        Effect::NotWritten,
                        Cause::Conformance,
                        COMMENT_CHARSET.strict,
                    )),
                    None,
                );
            }
            nonconforming = Some(COMMENT_CHARSET.lenient);
        }
        let difference = (comment != comment.trim()).then_some((
            Effect::Altered,
            Cause::TargetFormat,
            COMMENT_BLANKS,
        ));
        (difference, nonconforming)
    }

    /// The reader's split of a laid-out record gives back `value` and, when one was laid
    /// out, `comment`: a `Lenient` bare value must survive it whole (§ Hardening).
    fn survives_split(layout: &Layout, value: &str, comment: Option<&str>) -> bool {
        let Some(first) = layout.records.first() else {
            return false;
        };
        let body = first.get(layout.value_at..).unwrap_or_default();
        let (value_part, comment_part) = split_value_comment(body);
        let as_value = value_part.trim_ascii_start().first() != Some(&b'\'')
            && value_part.trim_ascii() == value.trim_ascii().as_bytes();
        let as_comment = match comment.filter(|_| layout.comment) {
            Some(comment) => comment_text(comment_part).as_deref() == Some(comment.trim()),
            None => comment_part.is_none(),
        };
        as_value && as_comment
    }

    /// What the reader assembles from a string laid out in `layout`: the largest value it
    /// measures against `keyword_value_bytes` on the way, and whether the value leaves the chain
    /// open for a `CONTINUE` after it (`continuable`). Each piece's trailing blanks are trimmed
    /// on reread, and only the last piece can have any.
    fn reread(layout: &Layout, value: &str) -> (u64, bool) {
        let (length, before, open) = if layout.comment_record {
            (value.len(), value.len(), value.ends_with('&'))
        } else {
            let tail = layout.tail.min(value.len());
            let head = value.get(..tail).unwrap_or_default();
            let last = value.get(tail..).unwrap_or_default().trim_ascii_end();
            let open = if last.is_empty() {
                head.ends_with('&')
            } else {
                last.ends_with('&')
            };
            (tail + last.len(), tail, open)
        };
        // The reader measures a value only as a continuation arrives; with a record between the
        // first and the last, it has held every piece but the last with its `&`.
        let measured = match layout.records.len() {
            0 | 1 => 0,
            2 => length as u64,
            _ => (length as u64).max(before as u64 + 1),
        };
        (measured, open)
    }

    /// The rule tiers of a keyword the writer does not own, going to FITS.
    fn judge(on: On<'_>, hdu: &Hdu, lenient: bool, pad: bool, open: bool) -> Judged {
        let keyword = on.keyword;
        let name = keyword.name();
        let kind = keyword.value_kind();
        let value = keyword.value();
        let comment = keyword.comment();

        // Tier 2, both values: what the reader refuses or reads as another keyword.
        if !printable(name) {
            return Judged::lost(on.lost(Cause::TargetFormat, NAME_CHARSET));
        }
        if !printable(value) {
            return Judged::lost(on.lost(Cause::TargetFormat, VALUE_CHARSET));
        }
        if name == "GROUPS" && lexed(keyword).and_then(lex_logical) == Some(true) {
            return Judged::lost(on.lost(Cause::TargetFormat, GROUPS_T));
        }
        if name == "BLANK" && lexed(keyword).is_some_and(|v| lex_integer(v).is_none()) {
            return Judged::lost(on.lost(Cause::TargetFormat, BLANK_UNREAD));
        }
        if is_commentary_name(name) {
            return by_commentary_name(on, lenient, pad);
        }
        // Tier 3, by name, whatever the kind.
        let by_name = reserved(name, keyword, hdu);
        if kind == ValueKind::Commentary {
            return commentary(on, lenient, open, by_name);
        }

        // The name's form: the field, a `HIERARCH` record, or the name-field fallback.
        let field = is_name(name);
        let hierarch = !field && holds_hierarch(name);
        let fallback = !field && !hierarch;
        if fallback && !name_field_holds(name) {
            return Judged::lost(on.lost(Cause::TargetFormat, NO_NAME_FORM));
        }
        let standard = field && is_standard(name);
        let string = kind == ValueKind::CharacterString;
        // `Lenient` continues any string; `Strict` only one the standard does not define, and
        // never after a `HIERARCH` record.
        let strict_spans = field && !standard;
        let card = |spans: bool| Card {
            name: if hierarch {
                Name::Hierarch(name)
            } else {
                Name::Field(name)
            },
            value: if string {
                Value::String(value)
            } else {
                Value::Bare(value)
            },
            comment: None,
            mandatory: false,
            pad,
            spans,
        };
        let with_comment = |spans: bool, text| {
            lay_out(&Card {
                comment: Some(text),
                ..card(spans)
            })
            .ok()
            .filter(|l| l.comment)
        };

        // Tier 2: the value alone has no record, or the reader's split does not give it back.
        let Ok(alone) = lay_out(&card(true)) else {
            return Judged::lost(on.lost(Cause::TargetFormat, NO_RECORD));
        };
        if !string && !survives_split(&alone, value, None) {
            return Judged::lost(on.lost(Cause::TargetFormat, SPLIT_CUTS));
        }

        // Tier 3, the whole item, in rule order.
        let strict_alone = lay_out(&card(strict_spans)).ok();
        let whole: Option<Rule> = by_name
            .or(fallback.then_some(NAME_FIELD))
            .or((!string && !is_value(value.trim_ascii())).then_some(NOT_A_VALUE));
        if !lenient {
            let chain =
                strict_alone
                    .is_none()
                    .then_some(if hierarch { HIERARCH_CHAIN } else { CHAIN });
            if let Some(rule) = whole.or(chain) {
                return Judged::lost(on.lost(Cause::Conformance, rule.strict));
            }
        }
        let mut layout = if lenient {
            alone
        } else {
            strict_alone.unwrap_or(alone)
        };

        // Tiers 4 and 5: the comment.
        let mut difference = None;
        let mut comment_rule = None;
        if let Some(text) = comment {
            match with_comment(true, text) {
                None => {
                    difference = Some((Effect::NotWritten, Cause::TargetFormat, COMMENT_NO_ROOM));
                }
                Some(with) if !string && !survives_split(&with, value, Some(text)) => {
                    difference = Some((Effect::NotWritten, Cause::TargetFormat, COMMENT_SPLIT));
                }
                Some(with) if lenient => {
                    comment_rule = (!printable(text)).then_some(COMMENT_CHARSET);
                    layout = with;
                }
                Some(_) if !printable(text) => {
                    difference = Some((
                        Effect::NotWritten,
                        Cause::Conformance,
                        COMMENT_CHARSET.strict,
                    ));
                }
                Some(_) => match with_comment(strict_spans, text) {
                    Some(strict) => layout = strict,
                    None => {
                        difference =
                            Some((Effect::NotWritten, Cause::Conformance, CHAIN_COMMENT.strict));
                    }
                },
            }
        }

        // `Lenient`'s rules on a chain, judged on the layout written.
        let chain_rule = (lenient && layout.chained)
            .then(|| {
                if hierarch {
                    Some(HIERARCH_CHAIN)
                } else if standard {
                    // The string alone needed no chain: its comment did.
                    Some(if lay_out(&card(false)).is_ok() {
                        CHAIN_COMMENT
                    } else {
                        CHAIN
                    })
                } else {
                    None
                }
            })
            .flatten();

        // Tier 6, then tier 7.
        let blanks = if string {
            value.bytes().last().is_some_and(is_trimmed) && !layout.comment_record
        } else {
            value.trim_ascii() != value
        };
        let comment_blanks = layout.comment && comment.is_some_and(|c| c != c.trim());
        let difference = difference.or(if blanks {
            Some((
                Effect::Altered,
                Cause::TargetFormat,
                if string { STRING_BLANKS } else { VALUE_BLANKS },
            ))
        } else if comment_blanks {
            Some((Effect::Altered, Cause::TargetFormat, COMMENT_BLANKS))
        } else if layout.chained {
            Some((Effect::Note, Cause::TargetFormat, CHAINED))
        } else if hierarch {
            Some((Effect::Note, Cause::TargetFormat, HIERARCH))
        } else {
            None
        });
        let nonconforming = lenient
            .then(|| whole.or(comment_rule).or(chain_rule).map(|r| r.lenient))
            .flatten();
        let (chain_bytes, open) = if string {
            reread(&layout, value)
        } else {
            (0, false)
        };
        Judged {
            findings: on.outcome(difference, nonconforming),
            records: layout.records.len() as u64,
            chain_bytes,
            open,
        }
    }

    /// The rule of § Keywords never written, or of a reserved keyword's type, that a name
    /// breaks in this HDU, in rule order.
    fn reserved(name: &str, keyword: &Keyword, hdu: &Hdu) -> Option<Rule> {
        if zero_led(name) {
            return Some(ZERO_LED);
        }
        match name {
            "BLOCKED" if !hdu.primary => return Some(BLOCKED),
            "GROUPS" => return Some(GROUPS),
            "BLANK" if hdu.bitpix < 0 && lexed(keyword).and_then(lex_integer).is_some() => {
                return Some(BLANK_FLOAT);
            }
            _ => {}
        }
        if let Some(family) = never_written(name) {
            return Some(match family {
                Family::RandomGroups => RANDOM_GROUPS,
                Family::Table => TABLE,
                Family::TileCompression => TILE,
                Family::TimeInImages => TIME,
            });
        }
        let declared = declared_type(name)?;
        let text = keyword.value().trim_ascii();
        let fits = match keyword.value_kind() {
            ValueKind::Commentary => false,
            ValueKind::CharacterString => declared == Declared::String,
            ValueKind::Other => {
                // The undefined value has every type.
                text.is_empty()
                    || match declared {
                        Declared::String => false,
                        Declared::Logical => lex_logical(text).is_some(),
                        Declared::Integer => lex_integer(text).is_some(),
                        Declared::Real => lex_integer(text).is_some() || lex_number(text).is_some(),
                    }
            }
        };
        (!fits).then_some(TYPE)
    }

    /// A keyword named `COMMENT`, `HISTORY` or blank: commentary whatever follows the name.
    fn by_commentary_name(on: On<'_>, lenient: bool, pad: bool) -> Judged {
        let keyword = on.keyword;
        let name = keyword.name();
        let value = keyword.value();
        let text = keyword.comment().unwrap_or("");
        if keyword.value_kind() != ValueKind::Commentary && !value.is_empty() {
            // The valued layout, one record, never continued or split.
            let card = Card {
                name: Name::Field(name),
                value: if keyword.value_kind() == ValueKind::CharacterString {
                    Value::String(value)
                } else {
                    Value::Bare(value)
                },
                comment: None,
                mandatory: false,
                pad,
                spans: false,
            };
            if lay_out(&card).is_err() {
                return Judged::lost(on.lost(Cause::TargetFormat, NO_RECORD));
            }
            let (comment, nonconforming) = judge_comment(keyword.comment(), card, lenient);
            let difference = match comment {
                Some(lost @ (Effect::NotWritten, ..)) => lost,
                _ => (Effect::Altered, Cause::TargetFormat, VALUED_COMMENTARY),
            };
            return Judged {
                findings: on.outcome(Some(difference), nonconforming),
                records: 1,
                ..Judged::default()
            };
        }
        let mut nonconforming = None;
        if !printable(text) {
            if !lenient {
                return Judged::lost(on.lost(Cause::Conformance, COMMENTARY_CHARSET.strict));
            }
            nonconforming = Some(COMMENTARY_CHARSET.lenient);
        }
        let Ok(layout) = lay_out(&Card {
            name: Name::Field(name),
            value: Value::Commentary(text),
            comment: None,
            mandatory: false,
            pad,
            spans: true,
        }) else {
            return Judged::lost(on.lost(Cause::TargetFormat, NO_RECORD));
        };
        let difference = if keyword.value_kind() != ValueKind::Commentary {
            Some(COMMENTARY_KIND)
        } else if name.is_empty() && text.is_empty() {
            Some(BLANK_RECORD)
        } else if layout.records.len() > 1 {
            Some(if layout.recoverable {
                SPLIT
            } else {
                SPLIT_LOST
            })
        } else if text.bytes().last().is_some_and(is_trimmed) {
            Some(COMMENTARY_BLANKS)
        } else {
            None
        };
        Judged {
            findings: on.outcome(
                difference.map(|d| (Effect::Altered, Cause::TargetFormat, d)),
                nonconforming,
            ),
            records: layout.records.len() as u64,
            ..Judged::default()
        }
    }

    /// A commentary keyword under a name that is not commentary by name.
    fn commentary(on: On<'_>, lenient: bool, open: bool, by_name: Option<Rule>) -> Judged {
        let name = on.keyword.name();
        let text = on.keyword.comment().unwrap_or("");
        let field = is_name(name);
        if !field && !name_field_holds(name) {
            return Judged::lost(on.lost(Cause::TargetFormat, NO_NAME_FORM));
        }
        if name == "HIERARCH"
            && text
                .split_once('=')
                .is_some_and(|(before, _)| before.bytes().any(|b| b != b' '))
        {
            return Judged::lost(on.lost(Cause::TargetFormat, HIERARCH_EQUALS));
        }
        if text.len() > COMMENTARY {
            return Judged::lost(on.lost(Cause::TargetFormat, COMMENTARY_LONG));
        }
        // Bytes 9 and 10 `= `: the text opens with it, or is a lone `=` the blank fill follows.
        if text.starts_with("= ") || text == "=" {
            return Judged::lost(on.lost(Cause::TargetFormat, COMMENTARY_INDICATOR));
        }
        let orphan = name == "CONTINUE";
        if orphan && open && quoted_content(text).is_some() {
            return Judged::lost(on.lost(Cause::TargetFormat, ORPHAN_CONTINUES));
        }
        let mut broken: Vec<Rule> = by_name.into_iter().collect();
        if !field {
            broken.push(NAME_FIELD);
        }
        if !printable(text) {
            broken.push(COMMENTARY_CHARSET);
        }
        if orphan {
            broken.push(ORPHAN);
        }
        if !lenient && let Some(rule) = broken.first() {
            return Judged::lost(on.lost(Cause::Conformance, rule.strict));
        }
        let difference = text.bytes().last().is_some_and(is_trimmed).then_some((
            Effect::Altered,
            Cause::TargetFormat,
            COMMENTARY_BLANKS,
        ));
        Judged {
            findings: on.outcome(difference, broken.first().map(|r| r.lenient)),
            records: 1,
            ..Judged::default()
        }
    }
}

/// The shape of the plan and its report, graded from outside the crate. Each block fails to
/// compile for the one reason it names.
///
/// `WritePlan` is not `Clone`: an opener consumes it.
///
/// ```compile_fail
/// fn f<T: Clone>() {}
/// fn g() { f::<astroframe::WritePlan>(); }
/// ```
///
/// `is_conforming` is on the report alone.
///
/// ```compile_fail
/// fn f(p: &astroframe::WritePlan) { let _ = p.is_conforming(); }
/// ```
///
/// `require_lossless` is the one strict form.
///
/// ```compile_fail
/// fn f(p: astroframe::WritePlan) { let _ = p.require_samples_lossless(); }
/// ```
///
/// ```compile_fail
/// fn f(p: astroframe::WritePlan) { let _ = p.require_metadata_lossless(); }
/// ```
///
/// ```compile_fail
/// fn f(p: astroframe::WritePlan) { let _ = p.require_verbatim(); }
/// ```
///
/// The state is private.
///
/// ```compile_fail
/// fn f(p: &astroframe::WritePlan) { let _ = &p.report; }
/// ```
///
/// ```compile_fail
/// fn f(r: &astroframe::WriteReport) { let _ = &r.findings; }
/// ```
///
/// ```compile_fail
/// fn f(r: &astroframe::ImageReport) { let _ = r.unsigned_offset; }
/// ```
///
/// ```compile_fail
/// fn f(r: &astroframe::Finding) { let _ = &r.detail; }
/// ```
///
/// `Subject` derives no `Hash`.
///
/// ```compile_fail
/// fn f<T: std::hash::Hash>() {}
/// fn g() { f::<astroframe::Subject<'static>>(); }
/// ```
///
/// A residency figure is the crate's to state: a variant cannot be built outside it.
///
/// ```compile_fail
/// let _ = astroframe::Residency::Streaming { bytes: 0 };
/// ```
///
/// The enums are `#[non_exhaustive]`: a match naming every variant still needs a wildcard arm.
///
/// ```compile_fail
/// fn f(e: astroframe::Effect) -> u8 {
///     use astroframe::Effect::*;
///     match e { Refused | NotWritten | Altered | Converted | NonConforming | Note => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(c: astroframe::Change) -> u8 {
///     use astroframe::Change::*;
///     match c { Removed | Added | Replaced | Reordered => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(s: astroframe::SinkKind) -> u8 {
///     match s { astroframe::SinkKind::Sequential | astroframe::SinkKind::Seekable => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(s: astroframe::Supply) -> u8 {
///     match s { astroframe::Supply::Whole | astroframe::Supply::Runs => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(s: astroframe::Subject<'_>) -> u8 {
///     use astroframe::Subject::*;
///     match s {
///         Samples | Attribute(_) | Keyword(_) | Property(_) | Keywords | Properties
///         | Setting(_) | Document => 0,
///     }
/// }
/// ```
///
/// A dropped plan is a missing call.
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// fn f(o: &astroframe::WriteOptions, d: &astroframe::Document) { o.plan(d); }
/// ```
#[cfg(doctest)]
struct PlanShape;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{BlockBytes, BlockDimensions, PropertyType};

    fn finding(effect: Effect, cause: Option<Cause>, item: Item) -> Finding {
        Finding {
            image: Some(0),
            item,
            position: None,
            effect,
            cause,
            change: (effect == Effect::Converted).then_some(Change::Replaced),
            converter: (effect == Effect::Converted).then(|| Arc::from("c")),
            detail: Cow::Borrowed("d"),
        }
    }

    fn report(findings: Vec<Finding>) -> WriteReport {
        WriteReport {
            target: Format::Xisf,
            findings,
            images: Vec::new(),
            bytes_written: None,
        }
    }

    /// The kinds of finding the predicates tell apart, each under every cause it can have.
    fn kinds() -> Vec<(&'static str, Vec<Finding>)> {
        let causes = [
            Cause::Invalid,
            Cause::TargetFormat,
            Cause::Conformance,
            Cause::WriterOwned,
            Cause::Build,
            Cause::ValueUnavailable,
            Cause::ReaderLimits,
            Cause::Converter,
            Cause::Declined,
        ];
        let under_every_cause = |effect| {
            causes
                .iter()
                .map(|cause| finding(effect, Some(*cause), Item::Setting("compression")))
                .collect::<Vec<_>>()
        };
        vec![
            ("refused", under_every_cause(Effect::Refused)),
            ("not written", under_every_cause(Effect::NotWritten)),
            ("altered", under_every_cause(Effect::Altered)),
            (
                "converted samples",
                vec![finding(Effect::Converted, None, Item::Samples)],
            ),
            (
                "converted item",
                vec![
                    finding(Effect::Converted, None, Item::Attribute("bounds")),
                    finding(Effect::Converted, None, Item::Keywords),
                ],
            ),
            ("non-conforming", under_every_cause(Effect::NonConforming)),
            ("note", under_every_cause(Effect::Note)),
        ]
    }

    /// Criterion 30, *The predicates follow the table*: every subset of the kinds of finding,
    /// each kind under every cause and subject it can take, against the table. The predicates
    /// read the findings and nothing else.
    #[test]
    fn the_predicates_follow_the_table() {
        let kinds = kinds();
        for mask in 0..1u32 << kinds.len() {
            let has = |name: &str| {
                kinds
                    .iter()
                    .position(|(n, _)| *n == name)
                    .is_some_and(|i| mask >> i & 1 == 1)
            };
            let refused = has("refused");
            let samples = !refused && !has("converted samples");
            let metadata = !refused && !has("not written") && !has("altered");
            let lossless = samples && metadata;
            let verbatim = lossless && !has("converted samples") && !has("converted item");
            let conforming = !has("non-conforming");
            // Each kind is graded under each of its causes in turn.
            let widest = kinds.iter().map(|(_, f)| f.len()).max().unwrap_or(1);
            for variant in 0..widest {
                let findings = kinds
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask >> i & 1 == 1)
                    .map(|(_, (_, f))| f[variant % f.len()].clone())
                    .collect();
                let report = report(findings);
                let case = format!("mask {mask:#09b}, variant {variant}");
                assert_eq!(report.is_refused(), refused, "{case}");
                assert_eq!(report.samples_lossless(), samples, "{case}");
                assert_eq!(report.metadata_lossless(), metadata, "{case}");
                assert_eq!(report.is_lossless(), lossless, "{case}");
                assert_eq!(report.is_verbatim(), verbatim, "{case}");
                assert_eq!(report.is_conforming(), conforming, "{case}");
                let plan = WritePlan {
                    document: Document::new(),
                    report: report.clone(),
                    unit: Unit::new(
                        Format::Xisf,
                        &Document::new(),
                        &[],
                        None,
                        None,
                        Place {
                            location: BlockLocation::Attachment,
                            block_alignment: 0,
                            max_inline_block_bytes: 0,
                        },
                        FitsUnit {
                            layout: FitsLayout::Derived,
                            string_padding: FitsStringPadding::Eight,
                            checksum: false,
                        },
                    ),
                };
                assert_eq!(plan.is_refused(), refused, "{case}");
                assert_eq!(plan.samples_lossless(), samples, "{case}");
                assert_eq!(plan.metadata_lossless(), metadata, "{case}");
                assert_eq!(plan.is_lossless(), lossless, "{case}");
                assert_eq!(plan.is_verbatim(), verbatim, "{case}");
                match plan.require_lossless() {
                    Ok(_) => assert!(lossless, "{case}"),
                    Err(e) if refused => assert!(
                        report
                            .refusal()
                            .is_some_and(|r| r.to_string() == e.to_string()),
                        "{case}: the refused plan's own error"
                    ),
                    Err(e) => {
                        assert!(!lossless, "{case}");
                        assert!(matches!(e, Error::Unsupported(_)), "{case}: {e:?}");
                    }
                }
            }
        }
    }

    fn plan_of(findings: Vec<Finding>) -> WritePlan {
        let options = WriteOptions::new(Format::Xisf);
        let mut plan = super::plan(&options, &Document::new());
        plan.report.findings = findings;
        plan
    }

    /// The class of a refused plan is the class of its first refusal's cause, and of nothing
    /// else: a later refusal of another class does not move it.
    #[test]
    fn the_class_of_a_refused_plan_is_its_first_refusals() {
        let classes = [
            (Refusal::Invalid, "InvalidRequest"),
            (Refusal::TargetFormat, "Unsupported"),
            (Refusal::Conformance, "Unsupported"),
            (Refusal::Build, "Unsupported"),
            (Refusal::ReaderLimits, "LimitExceeded"),
            (Refusal::Converter, "InvalidRequest"),
            (Refusal::Declined, "Unsupported"),
        ];
        let class = |e: &Error| match e {
            Error::Unsupported(_) => "Unsupported",
            Error::LimitExceeded(_) => "LimitExceeded",
            Error::InvalidRequest(_) => "InvalidRequest",
            _ => "other",
        };
        for (first, want) in classes {
            for (second, _) in classes {
                let findings = vec![
                    Finding::new(None, Item::Document, Effect::Note, Cause::WriterOwned, "n"),
                    Finding::refused(Some(0), Item::Samples, first, "first"),
                    Finding::refused(Some(1), Item::Samples, second, "second"),
                ];
                let error = plan_of(findings).require_lossless().expect_err("refused");
                assert_eq!(class(&error), want, "{first:?} then {second:?}");
                assert!(error.to_string().contains("first"), "{error}");
            }
        }
    }

    /// `WriterOwned` and `ValueUnavailable` never refuse: a refusal is built from a `Refusal`,
    /// which has neither.
    #[test]
    fn two_causes_never_refuse() {
        for cause in [Cause::WriterOwned, Cause::ValueUnavailable] {
            assert_eq!(Refusal::of(cause), None);
        }
        for refusal in [
            Refusal::Invalid,
            Refusal::TargetFormat,
            Refusal::Conformance,
            Refusal::Build,
            Refusal::ReaderLimits,
            Refusal::Converter,
            Refusal::Declined,
        ] {
            assert_eq!(Refusal::of(refusal.cause()), Some(refusal));
        }
    }

    const STRICT_NOT_WRITTEN: &str = strict_not_written!("a lower-case name", "FITS 4.0 §4.1.2.1");
    const STRICT_REFUSED: &str = strict_refused!(
        "a float image with no bounds",
        "XISF 1.0 §11.5.1",
        "state a range",
        "the image without one"
    );
    const LENIENT_WRITTEN: &str = lenient_written!("a lower-case name", "FITS 4.0 §4.1.2.1");

    /// The three shapes of a conformance detail, built at compile time from the two constants.
    #[test]
    fn the_conformance_details_have_their_shapes() {
        assert_eq!(
            STRICT_NOT_WRITTEN,
            "a lower-case name (FITS 4.0 §4.1.2.1); set `WriteOptions::conformance` to \
             `Conformance::Lenient` to write it as given"
        );
        assert_eq!(
            STRICT_REFUSED,
            "a float image with no bounds (XISF 1.0 §11.5.1); state a range, or set \
             `WriteOptions::conformance` to `Conformance::Lenient` to write the image without one"
        );
        assert_eq!(
            LENIENT_WRITTEN,
            "a lower-case name (FITS 4.0 §4.1.2.1); written as given because \
             `WriteOptions::conformance` is `Conformance::Lenient`"
        );
        // A detail is a literal: the finding borrows it and allocates nothing.
        let f = Finding::new(
            None,
            Item::Document,
            Effect::NotWritten,
            Cause::Conformance,
            STRICT_NOT_WRITTEN,
        );
        assert!(matches!(f.detail, Cow::Borrowed(_)));
    }

    fn loss(cause: Cause, item: Item) -> Finding {
        Finding::new(Some(0), item, Effect::NotWritten, cause, STRICT_NOT_WRITTEN)
    }

    /// The text of a refused plan's error: the first refusal as it displays, then the counts of
    /// what it does not quote, then the clause for the losses the setting lifts.
    #[test]
    fn a_refused_plans_error_counts_what_it_does_not_quote() {
        let first = Finding::refused(
            Some(0),
            Item::Samples,
            Refusal::TargetFormat,
            "Int16 with BZERO = 0 has no XISF sample format",
        );
        let findings = vec![
            loss(Cause::TargetFormat, Item::Attribute("cfa")),
            first.clone(),
            Finding::refused(Some(1), Item::Samples, Refusal::TargetFormat, "again"),
            loss(Cause::Conformance, Item::Attribute("image_type")),
            loss(Cause::Conformance, Item::Attribute("orientation")),
        ];
        let error = plan_of(findings).require_lossless().expect_err("refused");
        assert_eq!(
            error.to_string(),
            format!(
                "unsupported: cannot write XISF: {first}; 1 more refusal and 3 losses are in the \
                 report, 2 of which `WriteOptions::conformance` set to `Conformance::Lenient` \
                 writes"
            )
        );
        assert!(error.to_string().contains(first.detail()));
        let alone = plan_of(vec![first.clone()]).require_lossless();
        assert_eq!(
            alone.expect_err("refused").to_string(),
            format!(
                "unsupported: cannot write XISF: {first}; 0 more refusals and 0 losses are in \
                 the report"
            )
        );
    }

    /// The text of `require_lossless`'s error: the first loss, the count of the others, and the
    /// clause, which names the setting even when the first loss is one it does not lift.
    #[test]
    fn a_lossy_plans_error_names_its_first_loss() {
        let first = loss(Cause::TargetFormat, Item::Attribute("cfa"));
        let findings = vec![
            Finding::new(None, Item::Document, Effect::Note, Cause::WriterOwned, "n"),
            first.clone(),
            loss(Cause::Conformance, Item::Attribute("image_type")),
            Finding::new(
                Some(0),
                Item::Samples,
                Effect::NonConforming,
                Cause::Conformance,
                "x",
            ),
        ];
        let error = plan_of(findings).require_lossless().expect_err("lossy");
        assert!(matches!(error, Error::Unsupported(_)));
        assert_eq!(
            error.to_string(),
            format!(
                "unsupported: writing XISF is not lossless: {first}; 1 more loss is in the \
                 report, 1 of which `WriteOptions::conformance` set to `Conformance::Lenient` \
                 writes"
            )
        );
        let no_clause = plan_of(vec![
            first.clone(),
            loss(Cause::TargetFormat, Item::Samples),
        ]);
        assert_eq!(
            no_clause.require_lossless().expect_err("lossy").to_string(),
            format!(
                "unsupported: writing XISF is not lossless: {first}; 1 more loss is in the report"
            )
        );
        // A non-conforming finding is not a loss.
        let lenient = plan_of(vec![Finding::new(
            Some(0),
            Item::Attribute("image_type"),
            Effect::NonConforming,
            Cause::Conformance,
            LENIENT_WRITTEN,
        )]);
        assert!(lenient.require_lossless().is_ok());
    }

    #[test]
    fn a_finding_displays_on_one_line() {
        let cases = [
            (
                Finding::refused(Some(0), Item::Samples, Refusal::TargetFormat, "d"),
                "image 0: samples: refused (target format): d",
            ),
            (
                Finding::new(
                    Some(2),
                    Item::Attribute("bounds"),
                    Effect::NonConforming,
                    Cause::Conformance,
                    "d",
                ),
                "image 2: attribute bounds: written, non-conforming (conformance): d",
            ),
            (
                Finding::refused(None, Item::Setting("format"), Refusal::Build, "d"),
                "setting format: refused (build): d",
            ),
            (
                Finding {
                    converter: Some(Arc::from("normalize")),
                    change: Some(Change::Removed),
                    cause: None,
                    ..Finding::new(
                        Some(1),
                        Item::Samples,
                        Effect::Converted,
                        Cause::Invalid,
                        "d",
                    )
                },
                "image 1: samples: converted by normalize (removed): d",
            ),
        ];
        for (finding, want) in cases {
            assert_eq!(finding.to_string(), want);
        }
        let report = report(vec![
            Finding::new(None, Item::Document, Effect::Note, Cause::WriterOwned, "a"),
            Finding::new(
                None,
                Item::Keywords,
                Effect::Altered,
                Cause::TargetFormat,
                "b",
            ),
            Finding::new(
                Some(0),
                Item::Properties,
                Effect::NotWritten,
                Cause::Invalid,
                "c",
            ),
        ]);
        assert_eq!(
            report.to_string(),
            "document: note (writer-owned): a\nkeywords: altered (target format): b\n\
             image 0: properties: not written (invalid): c"
        );
    }

    /// A name from a file goes through `escape_debug` and is cut at 64 characters.
    #[test]
    fn a_name_is_escaped_and_cut() {
        let long = "K".repeat(70);
        let keyword = Keyword::string(&long, "v");
        let f = Finding::on_keyword(None, 3, &keyword, Effect::Note, Cause::TargetFormat, "d");
        assert_eq!(
            f.to_string(),
            format!("keyword {}… #3: note (target format): d", "K".repeat(64))
        );
        let hostile = Property::new("A\u{1b}[2J\nB", PropertyType::String, "v");
        let f = Finding::on_property(
            Some(1),
            0,
            &hostile,
            Effect::NotWritten,
            Cause::TargetFormat,
            "d",
        );
        assert_eq!(
            f.to_string(),
            "image 1: property A\\u{1b}[2J\\nB #0: not written (target format): d"
        );
    }

    /// A finding on a keyword or a property holds the item itself by reference count, and has
    /// its position; every other finding has none.
    #[test]
    fn an_item_finding_holds_its_item_and_its_position() {
        let keyword = Keyword::string("OBSERVER", "x").with_comment("c");
        let f = Finding::on_keyword(Some(4), 7, &keyword, Effect::Note, Cause::TargetFormat, "d");
        assert_eq!(f.position(), Some(7));
        assert_eq!(f.image(), Some(4));
        let Subject::Keyword(held) = f.subject() else {
            panic!("a keyword subject");
        };
        assert_eq!(held, &keyword);
        assert!(Arc::ptr_eq(&held.buf, &keyword.buf), "one reference count");

        let block = BlockBytes::new(vec![1, 2], BlockDimensions::Unspecified, ByteOrder::Little);
        let property = Property::block("A:B", PropertyType::UI8Vector, block);
        let f = Finding::on_property(None, 0, &property, Effect::NotWritten, Cause::Invalid, "d");
        assert_eq!(f.position(), Some(0));
        let Subject::Property(held) = f.subject() else {
            panic!("a property subject");
        };
        assert!(Arc::ptr_eq(&held.id, &property.id));
        for f in [
            Finding::refused(Some(0), Item::Samples, Refusal::Invalid, "d"),
            Finding::new(None, Item::Document, Effect::Note, Cause::WriterOwned, "d"),
            Finding::refused(None, Item::Setting("checksum"), Refusal::Build, "d"),
        ] {
            assert_eq!(f.position(), None);
            assert_eq!((f.converter(), f.change()), (None, None));
            assert!(f.cause().is_some());
        }
    }

    fn creator(time: Option<SystemTime>) -> Creator<'static> {
        Creator {
            application: None,
            os: None,
            time,
        }
    }

    /// Step 2c on a target without a clock: an unstated creation time refuses the plan, and a
    /// stated one does not.
    #[test]
    fn no_clock_and_no_creation_time_refuses() {
        let mut findings = Vec::new();
        step_2c(Format::Xisf, None, creator(None), false, &mut findings);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].subject(), Subject::Setting("creation_time"));
        assert_eq!(findings[0].cause(), Some(Cause::Invalid));
        findings.clear();
        let stated = Some(SystemTime::UNIX_EPOCH);
        step_2c(Format::Xisf, None, creator(stated), false, &mut findings);
        step_2c(Format::Xisf, None, creator(None), true, &mut findings);
        step_2c(Format::Fits, None, creator(None), false, &mut findings);
        assert!(findings.is_empty(), "{findings:?}");
    }

    /// The years 0000 to 9999, to the second at both ends.
    #[test]
    fn the_creation_time_range_is_years_0000_to_9999() {
        let epoch = SystemTime::UNIX_EPOCH;
        let first = epoch - Duration::from_secs(YEAR_0000_TO_EPOCH);
        let end = epoch + Duration::from_secs(EPOCH_TO_YEAR_10000);
        let nano = Duration::from_nanos(1);
        assert!(in_years_0000_to_9999(first));
        assert!(!in_years_0000_to_9999(first - nano));
        assert!(in_years_0000_to_9999(end - nano));
        assert!(!in_years_0000_to_9999(end));
        assert!(in_years_0000_to_9999(epoch));
    }

    /// `Auto` at its thresholds, with no buffer existing: whole when shuffled, 4 MiB and then
    /// 8 MiB past 16 GiB when not, and 2^30 the largest subblock any setting gives.
    #[test]
    fn the_subblock_size_is_resolved_at_its_thresholds() {
        let max = u64::from(MAX_SUBBLOCK);
        for (setting, shuffled, bytes, want) in [
            (Subblocks::Auto, true, max, Subblocks::Whole),
            (
                Subblocks::Auto,
                true,
                max + 1,
                Subblocks::Bytes(MAX_SUBBLOCK),
            ),
            (Subblocks::Auto, false, 1, Subblocks::Bytes(4 << 20)),
            (Subblocks::Auto, false, 16 << 30, Subblocks::Bytes(4 << 20)),
            (
                Subblocks::Auto,
                false,
                (16 << 30) + 1,
                Subblocks::Bytes(8 << 20),
            ),
            (Subblocks::Whole, false, max, Subblocks::Whole),
            (
                Subblocks::Whole,
                true,
                max + 1,
                Subblocks::Bytes(MAX_SUBBLOCK),
            ),
            (Subblocks::Bytes(7), true, 528, Subblocks::Bytes(7)),
        ] {
            assert_eq!(
                resolve_subblocks(setting, shuffled, bytes),
                want,
                "{setting:?} {shuffled} {bytes}"
            );
        }
        let zlib = resolve(
            Compression::new(Codec::Zlib).with_shuffle(true),
            SampleFormat::U8,
            1,
        );
        assert_eq!((zlib.shuffle, zlib.level), (false, Some(1)));
        let lz4 = resolve(Compression::new(Codec::Lz4), SampleFormat::U16, 1);
        assert_eq!(lz4.level, None);
    }

    // ---------------------------------------------------------------- residency

    const R: u64 = RUN_BUFFER;
    /// A FITS header of these documents: under 36 records, one block, held while it is laid out.
    const H: u64 = FITS_BLOCK;
    const SINKS: [SinkKind; 2] = [SinkKind::Seekable, SinkKind::Sequential];
    const SUPPLIES: [Supply; 2] = [Supply::Whole, Supply::Runs];

    fn spec(width: u32, height: u32, channels: u32) -> ImageSpec {
        ImageSpec::new(width, height, channels, SampleFormat::U16).expect("sizes")
    }

    /// Two images, of `S` 30 and 96 bytes: `ΣS` is 126.
    fn two_images() -> Document {
        let mut document = Document::from(spec(5, 3, 1));
        document.push(spec(4, 4, 3));
        document
    }

    fn residency(
        options: &WriteOptions,
        document: &Document,
        sink: SinkKind,
        supply: Supply,
    ) -> Residency {
        super::plan(options, document).residency(sink, supply)
    }

    fn every(options: &WriteOptions, document: &Document, want: Residency) {
        for sink in SINKS {
            for supply in SUPPLIES {
                assert_eq!(
                    residency(options, document, sink, supply),
                    want,
                    "{sink:?} {supply:?}"
                );
            }
        }
    }

    fn e(codec: Codec) -> u64 {
        encoder_state(resolve(Compression::new(codec), SampleFormat::U16, 1))
    }

    #[test]
    fn fits_streams_except_a_summed_unit_on_a_pipe() {
        let document = two_images();
        let fits = WriteOptions::new(Format::Fits);
        every(&fits, &document, Residency::Streaming { bytes: R + H });
        let summed = fits.clone().with_fits_checksum(true);
        for supply in SUPPLIES {
            assert_eq!(
                residency(&summed, &document, SinkKind::Seekable, supply),
                Residency::Streaming { bytes: R + H }
            );
            assert_eq!(
                residency(&summed, &document, SinkKind::Sequential, supply),
                Residency::Image {
                    bytes: R + 2880 + H
                },
                "the largest data unit is held while it is summed"
            );
        }
    }

    #[test]
    fn plain_and_checksummed_xisf() {
        let document = two_images();
        let plain = WriteOptions::new(Format::Xisf);
        every(&plain, &document, Residency::Streaming { bytes: R });
        let summed = plain.clone().with_checksum(Checksum::Sha1);
        for supply in SUPPLIES {
            assert_eq!(
                residency(&summed, &document, SinkKind::Seekable, supply),
                Residency::Streaming { bytes: R }
            );
            assert_eq!(
                residency(&summed, &document, SinkKind::Sequential, supply),
                Residency::Unit { bytes: R + 126 }
            );
        }
    }

    fn compressed(compression: Compression) -> WriteOptions {
        WriteOptions::new(Format::Xisf).with_compression(compression)
    }

    #[test]
    fn shuffled_whole_holds_the_image_and_a_buffer_its_size() {
        let document = two_images();
        let ez = e(Codec::Zlib);
        for subblocks in [Subblocks::Auto, Subblocks::Whole] {
            let options = compressed(
                Compression::new(Codec::Zlib)
                    .with_shuffle(true)
                    .with_subblocks(subblocks),
            );
            for supply in SUPPLIES {
                assert_eq!(
                    residency(&options, &document, SinkKind::Seekable, supply),
                    Residency::Image {
                        bytes: 96 + 96 + ez
                    },
                    "{subblocks:?} {supply:?}"
                );
                assert_eq!(
                    residency(&options, &document, SinkKind::Sequential, supply),
                    Residency::Unit {
                        bytes: 126 + 96 + ez
                    },
                    "{subblocks:?} {supply:?}"
                );
            }
        }
    }

    #[test]
    fn shuffled_split_streams_a_whole_image_to_a_seekable_sink() {
        let document = two_images();
        let options = compressed(
            Compression::new(Codec::Lz4)
                .with_shuffle(true)
                .with_subblocks(Subblocks::Bytes(8)),
        );
        let coder = 8 + output_buffer(Codec::Lz4, 8) + e(Codec::Lz4);
        assert_eq!(output_buffer(Codec::Lz4, 8), 8 + 1 + 20);
        let seekable = |supply| residency(&options, &document, SinkKind::Seekable, supply);
        let sequential = |supply| residency(&options, &document, SinkKind::Sequential, supply);
        assert_eq!(
            seekable(Supply::Whole),
            Residency::Streaming { bytes: coder }
        );
        assert_eq!(
            seekable(Supply::Runs),
            Residency::Image { bytes: 96 + coder }
        );
        assert_eq!(
            sequential(Supply::Whole),
            Residency::Unit { bytes: 126 + coder }
        );
        assert_eq!(
            sequential(Supply::Runs),
            Residency::Unit {
                bytes: 126 + 96 + coder
            }
        );
    }

    #[test]
    fn unshuffled_blocks() {
        let document = two_images();
        let ez = e(Codec::Zlib);
        for subblocks in [Subblocks::Auto, Subblocks::Bytes(8)] {
            let options = compressed(Compression::new(Codec::Zlib).with_subblocks(subblocks));
            // `Auto` splits at 4 MiB, so these images are one subblock each: `n` is `S`.
            let n = if subblocks == Subblocks::Auto { 96 } else { 8 };
            for supply in SUPPLIES {
                assert_eq!(
                    residency(&options, &document, SinkKind::Seekable, supply),
                    Residency::Streaming { bytes: n + n + ez },
                    "{subblocks:?}"
                );
                assert_eq!(
                    residency(&options, &document, SinkKind::Sequential, supply),
                    Residency::Unit {
                        bytes: 126 + n + n + ez
                    },
                    "{subblocks:?}"
                );
            }
        }
        let whole = compressed(Compression::new(Codec::Zlib).with_subblocks(Subblocks::Whole));
        for supply in SUPPLIES {
            assert_eq!(
                residency(&whole, &document, SinkKind::Seekable, supply),
                Residency::Image {
                    bytes: 96 + 96 + ez
                }
            );
            assert_eq!(
                residency(&whole, &document, SinkKind::Sequential, supply),
                Residency::Unit {
                    bytes: 126 + 96 + ez
                }
            );
        }
    }

    /// An embedded unit is held on every sink and costs the `Sequential` column, with every
    /// block also in the header as text: `4 ⌈S/3⌉` in Base64, `2 S` in Base16.
    #[test]
    fn embedded_blocks_are_header_text_in_a_held_unit() {
        let document = two_images();
        let base64 = 4 * 10 + 4 * 32;
        let base16 = 2 * 126;
        let plain = WriteOptions::new(Format::Xisf);
        every(
            &plain.clone().with_location(BlockLocation::EmbeddedBase64),
            &document,
            Residency::Unit { bytes: R + base64 },
        );
        every(
            &plain.clone().with_location(BlockLocation::EmbeddedBase16),
            &document,
            Residency::Unit { bytes: R + base16 },
        );
        every(
            &plain
                .clone()
                .with_location(BlockLocation::EmbeddedBase64)
                .with_checksum(Checksum::Sha256),
            &document,
            Residency::Unit {
                bytes: R + 126 + base64,
            },
        );
        // Base64 rounds up to whole groups of three bytes: 14 bytes are 20 characters.
        let odd = Document::from(spec(7, 1, 1));
        every(
            &plain.with_location(BlockLocation::EmbeddedBase64),
            &odd,
            Residency::Unit { bytes: R + 20 },
        );
    }

    #[test]
    fn runs_in_an_order_the_storage_does_not_have_are_accumulated() {
        let rgb = spec(4, 4, 3);
        let s = 96;
        let fits = WriteOptions::new(Format::Fits);
        let interleaved = Document::from(rgb.clone().with_feed_order(FeedOrder::RowInterleaved));
        assert_eq!(
            residency(&fits, &interleaved, SinkKind::Seekable, Supply::Runs),
            Residency::Image { bytes: R + s + H },
            "a planar target fed rows"
        );
        assert_eq!(
            residency(&fits, &interleaved, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming { bytes: R + H }
        );
        let xisf = WriteOptions::new(Format::Xisf);
        let mut normal = rgb.clone();
        normal.pixel_storage = Some(PixelStorage::Normal);
        let planar_feed = Document::from(normal.clone());
        assert_eq!(
            residency(&xisf, &planar_feed, SinkKind::Seekable, Supply::Runs),
            Residency::Image { bytes: R + s },
            "Normal storage fed planes"
        );
        let row_feed = Document::from(normal.with_feed_order(FeedOrder::RowInterleaved));
        for supply in SUPPLIES {
            assert_eq!(
                residency(&xisf, &row_feed, SinkKind::Seekable, supply),
                Residency::Streaming {
                    bytes: R + 4 * 3 * 2
                },
                "Normal storage fed rows holds one row of every channel"
            );
        }
        // One channel has one order.
        let gray = Document::from(spec(4, 4, 1).with_feed_order(FeedOrder::RowInterleaved));
        assert_eq!(
            residency(&fits, &gray, SinkKind::Seekable, Supply::Runs),
            Residency::Streaming { bytes: R + H }
        );
    }

    fn with_block(document: &mut Document, length: usize) {
        let block = BlockBytes::new(
            vec![0; length],
            BlockDimensions::Vector {
                length: length as u64,
            },
            ByteOrder::Little,
        );
        document.images_mut()[0]
            .properties_mut()
            .push(Property::block(
                "Pipeline:State",
                PropertyType::UI8Vector,
                block,
            ));
    }

    /// Attached property blocks: held under a codec in a held unit, where their subblocks count
    /// toward `n`; the description's own bytes without one; and in a unit that is not held, the
    /// largest one while the opener stores it. An inline one is header text.
    #[test]
    fn property_blocks_in_the_residency() {
        let mut document = two_images();
        with_block(&mut document, 100);
        let ez = e(Codec::Zlib);
        let zlib = compressed(Compression::new(Codec::Zlib));
        assert_eq!(
            residency(&zlib, &document, SinkKind::Sequential, Supply::Whole),
            Residency::Unit {
                bytes: 126 + 100 + (100 + 100 + ez)
            },
            "the property block is held, and its subblock is the largest"
        );
        let summed = WriteOptions::new(Format::Xisf).with_checksum(Checksum::Sha1);
        assert_eq!(
            residency(&summed, &document, SinkKind::Sequential, Supply::Whole),
            Residency::Unit { bytes: R + 126 },
            "without a codec a held property block is the description's bytes"
        );
        let plain = WriteOptions::new(Format::Xisf);
        assert_eq!(
            residency(&plain, &document, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming { bytes: R + 100 }
        );
        let inline = plain.with_max_inline_block_bytes(100);
        assert_eq!(
            residency(&inline, &document, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming { bytes: R + 4 * 34 }
        );
    }

    /// Step 6a sums every header with its blocks as well as every data unit: a header whose
    /// length does not compute refuses the plan as a data unit does.
    #[test]
    fn step_6a_counts_the_headers_in_checked_arithmetic() {
        let document = Document::from(spec(4, 3, 1));
        let plan = super::plan(&WriteOptions::new(Format::Fits), &document);
        let reports = &plan.report.images;
        let size = |records| HduSize {
            records,
            chain_bytes: 0,
        };
        assert_eq!(step_6a_fits(&document, reports, &[size(8)]), None);
        for records in [u64::MAX / RECORD_BYTES + 1, u64::MAX / RECORD_BYTES] {
            let refusal = step_6a_fits(&document, reports, &[size(records)]).expect("refused");
            assert_eq!(
                (refusal.effect(), refusal.cause(), refusal.subject()),
                (
                    Effect::Refused,
                    Some(Cause::TargetFormat),
                    Subject::Document
                )
            );
        }
    }

    #[test]
    fn the_residency_bound_saturates() {
        let huge = ImageSpec::new(u32::MAX, 1 << 31, 1, SampleFormat::U16).expect("sizes");
        let mut document = Document::from(huge.clone());
        document.push(huge);
        let summed = WriteOptions::new(Format::Xisf).with_checksum(Checksum::Sha1);
        assert_eq!(
            residency(&summed, &document, SinkKind::Sequential, Supply::Whole).bytes(),
            u64::MAX
        );
    }
}
