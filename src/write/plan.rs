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

use super::convert::{self, ConvertContext, MetadataConverter, ShapeFault};
use super::sample_convert::{Answer, Function, SampleConverter};
use super::writer::Settings;
use super::{
    BlockLocation, Checksum, Codec, Compression, Conformance, FitsLayout, FitsStringPadding,
    Subblocks, WriteOptions,
};
use crate::error::{Error, Result};
use crate::header::{ColorSpace, Format, Orientation, PixelStorage};
use crate::keyword_text::{lex_integer, lex_logical, lex_number};
use crate::limits::Limits;
use crate::metadata::{
    ByteOrder, DisplayFunction, Keyword, Property, PropertyValue, Resolution, ValueKind,
};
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
#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(unused_macros))]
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
#[cfg_attr(not(feature = "xisf"), allow(unused_macros))]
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
#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(unused_macros))]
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

/// The two details of a rule `Conformance` moves: the `Strict` one and the `Lenient` one.
#[derive(Clone, Copy)]
#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
struct Rule {
    strict: &'static str,
    lenient: &'static str,
}

#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(unused_macros))]
macro_rules! rule {
    ($found:literal, $section:literal) => {
        Rule {
            strict: strict_not_written!($found, $section),
            lenient: lenient_written!($found, $section),
        }
    };
}

/// The keyword a finding is on: its list, its index there, and the keyword.
#[derive(Clone, Copy)]
#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
struct On<'a> {
    scope: Option<usize>,
    at: usize,
    keyword: &'a Keyword,
}

#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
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
    pub(super) document: Document,
    pub(super) report: WriteReport,
    unit: Unit,
    /// Per image, the function its conversion runs, `None` for an image no conversion applies
    /// to: what the report states and what the writer runs are one object.
    pub(super) conversions: Vec<Option<Function>>,
    /// On a FITS target, every header as laid out, in file order; empty on XISF.
    pub(super) fits: Vec<FitsHeader>,
    /// On an XISF target the plan walked, its header as resolved; `None` otherwise.
    pub(super) xisf: Option<XisfHeader>,
    /// The options, as a failed internal check of the writer reports them.
    pub(super) settings: Settings,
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

    /// The document that is written: the caller's, as it was when the plan was made, as the
    /// metadata converters left it and with each converted image's sample format, scaling,
    /// `bounds` and keyword list as its conversion left them. It is the one place the
    /// converters' combined result can be read. Every [`Finding::position`] is an index into
    /// its lists.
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
    ///
    /// A shuffled XISF block compressed whole, which is what [`Subblocks::Auto`] does to one,
    /// exists beside an output buffer sized for the worst case: a 49 MB frame makes the writer
    /// hold about twice that. A caller who needs bounded memory with shuffled XISF states
    /// [`Subblocks::Bytes`], supplies the image whole to a seekable sink, and accepts subblocks
    /// that only a Revision 2 decoder reads (a subblock stored uncompressed is Revision 2's;
    /// earlier decoders read only compressed ones).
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
    /// `None` until `Writer::finish` fills it in.
    pub(super) bytes_written: Option<u64>,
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

/// The `Note` on an image whose unshuffled block did not shrink, stored as its plain bytes.
const STORED_PLAIN: &str = "no subblock of the block shrank under its codec, so the block is \
                            stored as its plain bytes, with no `compression` attribute";

/// The `Note` on an image whose shuffled block did not shrink: its subblocks are stored raw,
/// in shuffled order, under the `compression` attribute.
const STORED_RAW: &str = "no subblock of the shuffled block shrank under its codec, so every \
                          subblock is stored raw, in shuffled order, under its `compression` \
                          attribute";

impl WriteReport {
    /// What `finish` learns of image `i`'s compressed block once it is stored: its size, and
    /// whether any subblock shrank. An unshuffled block that did not is stored plain, and its
    /// compression is `None`; either kind that did not gets a `Note`, `WriterOwned`, on the
    /// image's `compression` setting.
    pub(super) fn stored(&mut self, i: usize, bytes: u64, shrank: bool) {
        let Some(report) = self.images.get_mut(i) else {
            return;
        };
        let Some(compression) = report.compression else {
            return;
        };
        report.stored_bytes = Some(bytes);
        if shrank {
            return;
        }
        let detail = match compression.shuffle {
            true => STORED_RAW,
            false => {
                report.compression = None;
                STORED_PLAIN
            }
        };
        self.findings.push(Finding::new(
            Some(i),
            Item::Setting("compression"),
            Effect::Note,
            Cause::WriterOwned,
            detail,
        ));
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
pub(super) enum Item {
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
    #[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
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

    /// What a converter did to an item: no cause and no position, a change and the converter's
    /// name.
    fn converted(
        image: Option<usize>,
        item: Item,
        change: Change,
        converter: &Arc<str>,
        detail: &'static str,
    ) -> Finding {
        Finding {
            image,
            item,
            position: None,
            effect: Effect::Converted,
            cause: None,
            change: Some(change),
            converter: Some(Arc::clone(converter)),
            detail: Cow::Borrowed(detail),
        }
    }

    /// A refusal a converter caused, [`Cause::Converter`] or [`Cause::Declined`]: a cause and
    /// the converter's name, and no change.
    fn by_converter(
        image: Option<usize>,
        item: Item,
        refusal: Refusal,
        converter: &Arc<str>,
        detail: impl Into<Cow<'static, str>>,
    ) -> Finding {
        Finding {
            converter: Some(Arc::clone(converter)),
            ..Finding::refused(image, item, refusal, detail)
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
        metadata_converters,
        sample_converters,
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
    // What a failed internal check of the writer reports of the options: no text, no time.
    let settings = Settings {
        format: target,
        conformance: rules,
        limits_default: reader == Limits::default(),
        compression: coding,
        checksum: digest,
        byte_order: order,
        location: place.location,
        block_alignment: place.block_alignment,
        max_inline_block_bytes: place.max_inline_block_bytes,
        creator_application: creator.application.is_some(),
        creator_os: creator.os.is_some(),
        creation_time: creator.time.is_some(),
        fits_layout: fits.layout,
        fits_string_padding: fits.string_padding,
        fits_checksum: fits.checksum,
        metadata_converters: metadata_converters.len(),
        sample_converters: sample_converters.len(),
    };

    let mut findings = Vec::new();
    let walked = step_1(target, document, &mut findings);
    // The plan's own copy, which the converters edit: one reference count per list.
    let mut working = document.clone();
    let mut conversions: Vec<Option<Function>> = Vec::new();
    if walked {
        step_2a(target, coding, digest, order, place, fits, &mut findings);
        step_2b(target, coding, digest, &mut findings);
        step_2c(target, coding, creator, HAS_CLOCK, &mut findings);
        let context = ConvertContext::new(target);
        step_3a(metadata_converters, &context, &mut working, &mut findings);
        conversions = step_3b(
            target,
            coding,
            sample_converters,
            &context,
            &mut working,
            &mut findings,
        );
    }
    // Step 5.1 judges each image on its written format alone, so its reports are made first:
    // the FITS headers of steps 4a and 5.5 are laid out from them before any finding is listed.
    let mut images = Vec::with_capacity(working.images().len());
    let mut refusals = Vec::with_capacity(working.images().len());
    for (i, (image, supplied)) in working.images().iter().zip(document.images()).enumerate() {
        let (mut report, refusal) = if walked {
            step_5_1(target, coding, i, image)
        } else {
            (ImageReport::described(target, coding, image), None)
        };
        // Step 3a leaves every format as the caller described it, so the caller's image is the
        // supplied one at every index.
        report.supplied_format = supplied.sample_format();
        images.push(report);
        refusals.push(refusal);
    }
    let mut header = 0;
    let mut fits_headers = Vec::new();
    let mut xisf_header = None;
    if walked {
        // The record of a left-out primary list is read from the caller's document, so no
        // metadata converter clears it.
        step_4a(document, &mut findings);
        match target {
            Format::Fits => {
                (header, fits_headers) = steps_fits(
                    rules,
                    reader,
                    fits,
                    &working,
                    &images,
                    refusals,
                    &mut findings,
                );
            }
            Format::Xisf => {
                let unit = XisfUnit {
                    rules,
                    reader,
                    coding,
                    digest,
                    order,
                    place,
                    creator,
                };
                (header, xisf_header) =
                    steps_xisf(unit, &working, &images, refusals, &mut findings);
            }
        }
    }
    let mut unit = Unit::new(target, &working, &images, coding, digest, place, fits);
    unit.converted = conversions.iter().any(Option::is_some);
    if walked {
        unit.header = header;
    }
    WritePlan {
        document: working,
        report: WriteReport {
            target,
            findings,
            images,
            bytes_written: None,
        },
        unit,
        conversions,
        fits: fits_headers,
        xisf: xisf_header,
        settings,
    }
}

/// Steps 1a and 1b: whether there is anything to write, and whether this build can write the
/// target. Both run, as every step runs to its end, and either stops the walk after them.
/// `false` when the walk stops.
fn step_1(target: Format, document: &Document, findings: &mut Vec<Finding>) -> bool {
    let empty = document.images().is_empty();
    if empty {
        findings.push(Finding::refused(
            None,
            Item::Document,
            Refusal::Invalid,
            "the document holds no image; expected at least one, added with Document::push",
        ));
    }
    let missing = match target {
        Format::Fits => fits_missing(),
        Format::Xisf => xisf_missing(),
    };
    let unbuilt = missing.is_some();
    findings.extend(missing);
    !empty && !unbuilt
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

/// Step 2b for `Codec::Zstd`: `None`, since this build has the `libzstd` feature, whose
/// libzstd writes every admitted level.
#[cfg(feature = "libzstd")]
fn zstd_missing() -> Option<Finding> {
    None
}

/// Step 2b for `Codec::Zstd`: this build lacks the `libzstd` feature, which supplies the one
/// zstd encoder. `ruzstd` decodes and is never called to encode.
#[cfg(not(feature = "libzstd"))]
fn zstd_missing() -> Option<Finding> {
    Some(Finding::refused(
        None,
        Item::Setting("compression"),
        Refusal::Build,
        "`Compression::codec` is `Codec::Zstd`, and this build has the `libzstd` feature \
         disabled; expected `Codec::Zlib` or `Codec::Lz4`, or a build with the feature",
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

/// Step 3a: each metadata converter in attachment order, on the plan's copy of the document,
/// and every change it makes as a `Converted` finding under its name.
///
/// A converter that leaves another image count, or another geometry, sample format, scaling or
/// feed order at some index, is one refusal, `Converter`, on the document. Its edits are not
/// kept: the steps after it judge the document the converter was handed, so no finding of
/// theirs is about the shape the caller does not supply samples for.
fn step_3a(
    converters: &[MetadataConverter],
    context: &ConvertContext,
    working: &mut Document,
    findings: &mut Vec<Finding>,
) {
    for converter in converters {
        let before = working.clone();
        (converter.convert)(working, context);
        if let Some(fault) = convert::shape_fault(&before, working) {
            let detail = match fault {
                ShapeFault::Count { before, after } => format!(
                    "the metadata converter left {after} images where it was handed {before}; a \
                     metadata converter keeps the images the caller supplies samples for"
                ),
                ShapeFault::Fact { image, fact } => format!(
                    "the metadata converter changed the {fact} of image {image}, which states \
                     what the caller supplies samples for; a change of sample type belongs to a \
                     sample converter"
                ),
            };
            findings.push(Finding::by_converter(
                None,
                Item::Document,
                Refusal::Converter,
                &converter.name,
                detail,
            ));
            *working = before;
            continue;
        }
        for (image, item, change) in convert::changes(&before, working) {
            let detail = match (&item, change) {
                (_, Change::Removed) => "a metadata converter removed this item",
                (_, Change::Added) => "a metadata converter added this item",
                (_, Change::Reordered) => "a metadata converter reordered this list",
                (_, Change::Replaced) => "a metadata converter replaced this value",
            };
            findings.push(Finding::converted(
                image,
                item,
                change,
                &converter.name,
                detail,
            ));
        }
    }
}

/// Step 3b: each image, in document order, offered to the sample converters in attachment
/// order; the first answer other than `unchanged` decides. A conversion replaces the image in
/// the plan's document with the converted one, records it, and edits the image's keyword list.
/// Returns each image's function, `None` where no conversion applies.
fn step_3b(
    target: Format,
    coding: Option<Compression>,
    converters: &[SampleConverter],
    context: &ConvertContext,
    working: &mut Document,
    findings: &mut Vec<Finding>,
) -> Vec<Option<Function>> {
    let mut conversions = Vec::with_capacity(working.images().len());
    for (i, image) in working.images_mut().iter_mut().enumerate() {
        let decided = converters.iter().find_map(|converter| {
            // `where_refused` asks only what step 5.1 refuses as the target's: its verdict is
            // the plan's own, read from the same rule.
            if converter.where_refused {
                let (_, refusal) = step_5_1(target, coding, i, image);
                if refusal.and_then(|f| f.cause) != Some(Cause::TargetFormat) {
                    return None;
                }
            }
            match (converter.prepare)(image, context).answer {
                Answer::Unchanged => None,
                answer => Some((converter, answer)),
            }
        });
        let function = match decided {
            None => None,
            Some((converter, Answer::Decline(reason))) => {
                findings.push(Finding::by_converter(
                    Some(i),
                    Item::Samples,
                    Refusal::Declined,
                    &converter.name,
                    reason,
                ));
                None
            }
            Some((converter, Answer::Map(mapped))) => {
                convert_image(target, i, image, converter, mapped, findings)
            }
            Some((_, Answer::Unchanged)) => None,
        };
        conversions.push(function);
    }
    conversions
}

/// One image answered `map`: checked, replaced by the converted image and recorded, or refused.
fn convert_image(
    target: Format,
    i: usize,
    image: &mut ImageSpec,
    converter: &SampleConverter,
    mapped: super::sample_convert::Mapped,
    findings: &mut Vec<Finding>,
) -> Option<Function> {
    let (input, output) = (mapped.function.input(), mapped.function.output());
    if input != image.sample_format() {
        findings.push(Finding::by_converter(
            Some(i),
            Item::Samples,
            Refusal::Converter,
            &converter.name,
            format!(
                "the sample converter's function takes {input:?} samples, and the image's are \
                 {:?}; a converter for one type answers `unchanged` or `decline` for the rest",
                image.sample_format()
            ),
        ));
        return None;
    }
    let Ok(mut converted) = image.clone().with_sample_format(output) else {
        findings.push(Finding::refused(
            Some(i),
            Item::Samples,
            Refusal::TargetFormat,
            format!(
                "the converted image's samples at the width of {output:?} are more bytes than a \
                 64-bit size holds; expected a byte count that fits a u64"
            ),
        ));
        return None;
    };
    converted.bounds = mapped.bounds;
    let name = &converter.name;
    findings.push(Finding::converted(
        Some(i),
        Item::Samples,
        Change::Replaced,
        name,
        mapped.detail,
    ));
    let range = |r: Option<SampleRange>| r.map(|r| (r.lo().to_bits(), r.hi().to_bits()));
    if range(image.bounds) != range(converted.bounds) {
        findings.push(Finding::converted(
            Some(i),
            Item::Attribute("bounds"),
            Change::Replaced,
            name,
            match converted.bounds {
                Some(_) => "the conversion states the range of the samples it writes",
                None => {
                    "the conversion states no range for the samples it writes, so the range \
                     the image described is dropped"
                }
            },
        ));
    }
    match target {
        Format::Fits => describe_converted_fits(i, &mut converted, name, findings),
        Format::Xisf => describe_converted_xisf(i, &mut converted, name, findings),
    }
    *image = converted;
    Some(mapped.function)
}

/// The detail of a copy step 3b removes or replaces: it described the samples supplied, and
/// the output holds the converted ones.
const DESCRIBED_SUPPLIED: &str =
    "this card described the samples supplied, and the output holds the converted samples";

/// Step 3b's keyword edit on an XISF target: every copy of `BLANK`, `BSCALE` and `BZERO` in the
/// image's own list is removed. `BITPIX` is text there and is carried.
fn describe_converted_xisf(
    i: usize,
    image: &mut ImageSpec,
    converter: &Arc<str>,
    findings: &mut Vec<Finding>,
) {
    let stale = |k: &Keyword| {
        let name = k.name().trim_ascii();
        name == "BLANK"
            || matches!(
                owned_name(name, k.value_kind()),
                Some(Owned::Bscale | Owned::Bzero)
            )
    };
    if !image.keywords().iter().any(stale) {
        return;
    }
    image.keywords_mut().retain(|k| {
        let keep = !stale(k);
        if !keep {
            findings.push(Finding::converted(
                Some(i),
                Item::Keyword(k.clone()),
                Change::Removed,
                converter,
                DESCRIBED_SUPPLIED,
            ));
        }
        keep
    });
}

/// Step 3b's keyword edit on a FITS target: every `BLANK` is removed, and of `BITPIX`, `BSCALE`
/// and `BZERO` a copy that agrees with the converted image is kept, the first copy of a name
/// none agrees with is rewritten to the writer's value when the writer formats that card, and
/// every other copy is removed.
#[cfg(feature = "fits")]
fn describe_converted_fits(
    i: usize,
    image: &mut ImageSpec,
    converter: &Arc<str>,
    findings: &mut Vec<Finding>,
) {
    use crate::fits::encode::real;

    let stated = |k: &Keyword| match owned(k) {
        Some(o @ (Owned::Bitpix | Owned::Bscale | Owned::Bzero)) => Some(o),
        _ => None,
    };
    if !image
        .keywords()
        .iter()
        .any(|k| k.name() == "BLANK" || stated(k).is_some())
    {
        return;
    }
    // The facts § Sample encoding gives the converted image: its stored BITPIX and its pair.
    let (report, _) = step_5_1(Format::Fits, None, i, image);
    let pair = match report.scaling {
        Some(Scaling::Fits { bscale, bzero }) => (bscale, bzero),
        None => (1.0, 0.0),
    };
    let hdu = Hdu {
        primary: false,
        dataless: false,
        axes: Vec::new(),
        bitpix: fits_cards::bitpix(&report),
        pair,
        several: false,
    };
    let agreed: Vec<Owned> = image
        .keywords()
        .iter()
        .filter_map(|k| stated(k).filter(|&o| hdu.agrees(o, k, false)))
        .collect();
    let mut rewritten: Vec<Owned> = Vec::new();
    image.keywords_mut().retain_mut(|k| {
        let owned = stated(k);
        if k.name() != "BLANK" && owned.is_none_or(|o| hdu.agrees(o, k, false)) {
            return true;
        }
        let rewrite = owned
            .filter(|o| !agreed.contains(o) && !rewritten.contains(o) && hdu.writer_formats(*o));
        let Some(o) = rewrite else {
            findings.push(Finding::converted(
                Some(i),
                Item::Keyword(k.clone()),
                Change::Removed,
                converter,
                DESCRIBED_SUPPLIED,
            ));
            return false;
        };
        rewritten.push(o);
        findings.push(Finding::converted(
            Some(i),
            Item::Keyword(k.clone()),
            Change::Replaced,
            converter,
            DESCRIBED_SUPPLIED,
        ));
        let value = match o {
            Owned::Bscale => real(hdu.pair.0),
            Owned::Bzero => real(hdu.pair.1),
            _ => hdu.bitpix.to_string(),
        };
        *k = Keyword::new(k.name(), &value, k.comment(), k.origin(), ValueKind::Other);
        true
    });
}

/// A build without the `fits` feature refuses a FITS target at step 1b, so no step after it
/// runs.
#[cfg(not(feature = "fits"))]
fn describe_converted_fits(
    _i: usize,
    _image: &mut ImageSpec,
    _converter: &Arc<str>,
    _findings: &mut Vec<Finding>,
) {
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
pub(super) fn table_11_bzero(format: SampleFormat) -> Option<f64> {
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
/// say the same thing. Told apart by bits, because a reread reports the pair as the same two
/// `f64`s: (1, -0) is a pair, and one a reread can report only from its cards.
pub(super) fn stated_pair(spec: &ImageSpec) -> Option<(f64, f64)> {
    match spec.scaling() {
        Some(Scaling::Fits { bscale, bzero })
            if (bscale.to_bits(), bzero.to_bits()) != (1f64.to_bits(), 0f64.to_bits()) =>
        {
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
pub(super) const FITS_BLOCK: u64 = 2880;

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
/// The one place `Subblocks::Auto` is resolved, and with [`level`] the default level.
fn resolve(compression: Compression, stored: SampleFormat, bytes: u64) -> Compression {
    let shuffle = compression.shuffle && stored.bytes() > 1;
    Compression {
        codec: compression.codec,
        shuffle,
        level: level(compression),
        subblocks: resolve_subblocks(compression.subblocks, shuffle, bytes),
    }
}

/// The level in force under `compression`: the one stated, or the codec's default for `None`,
/// 1 for zlib and zstd; LZ4 has none. The only holder of the default: the header's
/// `XISF:CompressionLevel`, the zstd window and the encoder state take the level from here, so
/// that none states a level the blocks were not coded at.
pub(super) fn level(compression: Compression) -> Option<i32> {
    match compression.codec {
        Codec::Zlib | Codec::Zstd => compression.level.or(Some(1)),
        Codec::Lz4 => compression.level,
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
pub(super) const RUN_BUFFER: u64 = 256 << 10;

/// The signature, the header's length and the reserved bytes before an XISF header (§9.2).
const XISF_PREAMBLE: u64 = 16;

/// The conversion scratch, `K`: what a sample converter's output is written into, once per
/// writer.
pub(super) const CONVERSION_SCRATCH: u64 = 256 << 10;

/// The writer's own state beside the buffers § Streaming and memory names: its positions, the
/// text of the values it generates, a digest's state, and the card or element being rendered.
/// *Peak write memory meets the stated target* measured under 2 KiB of it for a unit of one
/// image, the most under an XISF digest on a seekable sink, and 9,321 bytes for 256 images,
/// whose positions are a list grown by doubling: [`WRITER_STATE_PER_IMAGE`] covers those.
const WRITER_STATE: u64 = 4 << 10;

/// What an XISF writer's state grows by for each image of the document.
const WRITER_STATE_PER_IMAGE: u64 = 64;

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
    /// `WriteOptions::block_alignment`.
    alignment: u16,
    /// `H`: on XISF the header's upper bound, `F + 20n`, which holds the text of every inline
    /// and embedded block; on FITS the largest header, which the writer lays out whole. Before
    /// the walk sets it, or when the walk stops at step 1, the XISF block text alone.
    header: u64,
    /// The attached property blocks' total length; the inline and embedded ones', whose text
    /// the header holds; the largest property block of any location; and the compression the
    /// largest is stored under.
    attached_properties: u64,
    carried_properties: u64,
    largest_property: u64,
    property_coding: Option<Compression>,
    images: Vec<Held>,
    /// A sample converter applies to some image.
    converted: bool,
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
            alignment: place.block_alignment,
            header: 0,
            attached_properties: 0,
            carried_properties: 0,
            largest_property: 0,
            property_coding: None,
            images: held,
            converted: false,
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
            self.largest_property = self.largest_property.max(length);
            if length <= u64::from(place.max_inline_block_bytes) || embedded {
                header = header.saturating_add(text(length));
                self.carried_properties = self.carried_properties.saturating_add(length);
                continue;
            }
            self.attached_properties = self.attached_properties.saturating_add(length);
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
        self.header = header;
    }

    fn residency(&self, sink: SinkKind, supply: Supply) -> Residency {
        // A converted image under a transform that spans its block is accumulated under either
        // supply, so a converted document costs what the `Runs` column says.
        let runs = supply == Supply::Runs || self.converted;
        let xisf = self.target == Format::Xisf;
        let embedded = xisf && self.location != BlockLocation::Attachment;
        // An embedded unit is held whatever the sink, and costs what the same configuration
        // costs on a sequential sink, every stored block kept to `finish`, when the header
        // that carries them as text is written. A compressed or digested unit is held on one.
        let sequential = embedded || sink == SinkKind::Sequential;
        let keeps_blocks = embedded || (xisf && sequential && (self.compressed || self.checksum));
        let mut holds_image = false;
        let mut working = 0u64;
        let mut kept = 0u64;
        for held in &self.images {
            let (bytes, image) = held.working(runs, supply == Supply::Whole, keeps_blocks);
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
            // The opener compresses each property block, one at a time, from the description
            // into one output buffer, released before the next: no copy of its input is made.
            let n = subblock(coding.subblocks, self.largest_property);
            let coder = output_buffer(coding.codec, n).saturating_add(encoder_state(coding));
            working = working.max(coder);
        }
        let mut bytes = working
            .saturating_add(self.header)
            .saturating_add(WRITER_STATE);
        if xisf {
            // An XISF header is allocated with the preamble before it, and the writer keeps
            // each image's positions to the header it writes.
            bytes = bytes
                .saturating_add(XISF_PREAMBLE)
                .saturating_add(WRITER_STATE_PER_IMAGE.saturating_mul(self.images.len() as u64));
        }
        if xisf && !sequential && (self.compressed || self.checksum) {
            // The reservation the opener writes in the header's place is one allocation, and
            // holds the zero bytes to the first block too, fewer than the alignment. Every other
            // gap goes out from no buffer of its size.
            bytes = bytes.saturating_add(u64::from(self.alignment).saturating_sub(1));
        }
        if self.converted {
            bytes = bytes.saturating_add(CONVERSION_SCRATCH);
        }
        if xisf && self.compressed {
            // Under a codec the opener builds the stored form of every property block. The
            // header that is written last encodes the inline and embedded ones as text, and a
            // held unit keeps the attached ones to the end; a unit that is not held writes each
            // attached one from the output buffer. Without a codec every property block is the
            // description's own bytes, which the writer reads where they lie.
            bytes = bytes.saturating_add(self.carried_properties);
            if keeps_blocks {
                kept = kept.saturating_add(self.attached_properties);
            }
        }
        if keeps_blocks {
            bytes = bytes.saturating_add(kept);
        }
        if keeps_blocks {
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
    /// stored blocks, which account for an unsplit block's input once it is released. `whole`:
    /// the image is supplied whole, so that a converter's pieces reach the writer a channel at a
    /// time whatever the feed order.
    fn working(&self, runs: bool, whole: bool, kept: bool) -> (u64, bool) {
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
            FeedOrder::RowInterleaved => !self.interleaved || whole,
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
pub(super) fn subblock(subblocks: Subblocks, bytes: u64) -> u64 {
    match subblocks {
        Subblocks::Bytes(n) => u64::from(n).min(bytes),
        Subblocks::Whole | Subblocks::Auto => bytes.min(u64::from(MAX_SUBBLOCK)),
    }
}

/// `B(n)`: the output buffer the writer hands an encoder for `n` bytes of input, sized by the
/// codec's own bound. zlib needs no more than `n`, since an output that fills it has not
/// shrunk the subblock.
pub(super) fn output_buffer(codec: Codec, n: u64) -> u64 {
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
/// Each entry is `E_bare`, the peak of one bare encoder call into a supplied output buffer on
/// an incompressible subblock of 8 MiB, no smaller than the largest zstd window, rounded up by
/// an eighth to a multiple of 64 KiB. *Peak write memory meets the stated target* measures
/// `E_bare` and holds every entry between it and twice it.
fn encoder_state(compression: Compression) -> u64 {
    const KIB: u64 = 1 << 10;
    match (compression.codec, level(compression)) {
        // miniz_oxide's compressor, the same at every level: 319,326 bytes.
        (Codec::Zlib, _) => 384 * KIB,
        // lz4_flex: the table of 32-bit entries, 16 KiB, and the one of 16-bit entries a
        // subblock shorter than 64 KiB uses, 8 KiB, which one unit can hold both of.
        (Codec::Lz4, _) => 24 * KIB,
        // libzstd's context and workspace: the window and the match finder's tables, whose
        // sizes follow the strategy of the level rather than the level's order.
        (Codec::Zstd, level) => match level.unwrap_or(1) {
            ..=1 => 704 * KIB,
            2 => 896 * KIB,
            3 => 1472 * KIB,
            4 => 2880 * KIB,
            5 | 6 => 3456 * KIB,
            7 | 8 => 6336 * KIB,
            9 => 12096 * KIB,
            10 | 11 => 23616 * KIB,
            12 => 46656 * KIB,
            13 => 37440 * KIB,
            14 => 55872 * KIB,
            15 => 74304 * KIB,
            16 => 37632 * KIB,
            17 => 56064 * KIB,
            18 => 56768 * KIB,
            _ => 93632 * KIB,
        },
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
pub(super) fn display_bits(function: &DisplayFunction) -> [u64; 20] {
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
    /// Each HDU's cards as laid out, in file order: what the writer renders.
    cards: Vec<FitsHeader>,
}

/// One FITS header as the plan laid it out: the cards in the order they are written, and the
/// records the plan counted for it. The writer renders it with the layout function the plan
/// judged each card with, and decides nothing.
#[derive(Debug)]
#[cfg_attr(not(feature = "fits"), allow(dead_code))]
pub(super) struct FitsHeader {
    /// The image whose data unit follows the header; `None` for a data-less primary.
    pub(super) image: Option<usize>,
    /// Header steps 1 to 3, in order. Step 5, `END` and the fill, is the renderer's.
    pub(super) cards: Vec<FitsCard>,
    /// The records the plan counted, `END` included.
    pub(super) records: u64,
    /// Header step 4 under `fits_checksum`: the writer appends `DATASUM` and `CHECKSUM`, whose
    /// values depend on the bytes, after the cards above. The plan counted their two records.
    pub(super) sums: bool,
    /// `FitsStringPadding::Eight`, which `DATASUM` follows like any string card.
    pub(super) pad: bool,
}

/// One card as the plan resolved it: the text it carries, and every input of the layout
/// function.
#[derive(Clone, Debug)]
#[cfg_attr(not(feature = "fits"), allow(dead_code))]
pub(super) struct FitsCard {
    pub(super) text: CardText,
    pub(super) form: CardForm,
    /// The name is written in a `HIERARCH` record.
    pub(super) hierarch: bool,
    /// The comment is in the records.
    pub(super) comment: bool,
    pub(super) mandatory: bool,
    pub(super) pad: bool,
    pub(super) spans: bool,
}

/// Where a card's name, value and comment come from.
#[derive(Clone, Debug)]
#[cfg_attr(not(feature = "fits"), allow(dead_code))]
pub(super) enum CardText {
    /// The caller's keyword, as given.
    Keyword(Keyword),
    /// A card the writer formats (a mandatory card, `EXTEND`, a scaling card, or an agreeing
    /// copy in the writer's spelling): an owned name and a value the writer spells, with the
    /// comment of `copy` when there is one. Numbers, not text, so a plan of a large image holds
    /// what a plan of a small one does.
    Formatted {
        name: Owned,
        value: Formatted,
        copy: Option<Keyword>,
    },
}

/// A value the writer spells itself (§ Writer-owned keywords).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(feature = "fits"), allow(dead_code))]
pub(super) enum Formatted {
    /// `T` or `F`.
    Logical(bool),
    /// Decimal, without sign or leading zeros.
    Count(u64),
    /// Decimal, a minus sign when negative.
    Integer(i64),
    /// A scaling value, spelled by `fits::encode::real`.
    Real(f64),
    /// `XTENSION`'s string, `IMAGE`.
    Image,
}

impl Owned {
    /// The keyword's name, as the card spells it.
    #[cfg_attr(not(feature = "fits"), allow(dead_code))]
    pub(super) fn name(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Owned::Simple => "SIMPLE",
            Owned::Xtension => "XTENSION",
            Owned::Bitpix => "BITPIX",
            Owned::Naxis => "NAXIS",
            Owned::NaxisN(n) => return Cow::Owned(format!("NAXIS{n}")),
            Owned::Pcount => "PCOUNT",
            Owned::Gcount => "GCOUNT",
            Owned::Extend => "EXTEND",
            Owned::Bscale => "BSCALE",
            Owned::Bzero => "BZERO",
            Owned::Inherit => "INHERIT",
            Owned::Sum => "CHECKSUM",
            Owned::End => "END",
            Owned::Continue => "CONTINUE",
        })
    }
}

/// The layout a card's value takes, which its kind chose when the plan judged it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "fits"), allow(dead_code))]
pub(super) enum CardForm {
    /// A quoted string: the keyword's value.
    String,
    /// A value as given: the keyword's value.
    Bare,
    /// No value field: the keyword's comment is the text.
    Commentary,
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
) -> (u64, Vec<FitsHeader>) {
    step_4a_fits(document, fits, findings);
    let Headers {
        document: keywords,
        images,
        hdus,
        cards,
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
    let largest = hdus
        .iter()
        .map(|h| header_bytes(h.records))
        .max()
        .unwrap_or(0);
    (largest, cards)
}

// ------------------------------------------------------------------ XISF: steps 4 to 6

/// The settings the XISF steps after 2c read.
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "xisf"), allow(dead_code))]
struct XisfUnit<'a> {
    rules: Conformance,
    reader: Limits,
    coding: Option<Compression>,
    digest: Option<Checksum>,
    order: ByteOrder,
    place: Place,
    creator: Creator<'a>,
}

/// The XISF steps after the first note of 4a, in station order: the rest of 4a, 4b, 4c, then
/// 5.1 to 5.6 per image, 6a, 6b and 6c. Returns the header's upper bound, and the header as
/// resolved.
#[cfg(feature = "xisf")]
fn steps_xisf(
    unit: XisfUnit<'_>,
    document: &Document,
    reports: &[ImageReport],
    refusals: Vec<Option<Finding>>,
    findings: &mut Vec<Finding>,
) -> (u64, Option<XisfHeader>) {
    let (bound, header) = xisf_items::steps(unit, document, reports, refusals, findings);
    (bound, Some(header))
}

/// A build without the `xisf` feature refuses an XISF target at step 1b, so no step after it
/// runs.
#[cfg(not(feature = "xisf"))]
fn steps_xisf(
    _unit: XisfUnit<'_>,
    _document: &Document,
    _reports: &[ImageReport],
    _refusals: Vec<Option<Finding>>,
    _findings: &mut Vec<Finding>,
) -> (u64, Option<XisfHeader>) {
    (0, None)
}

/// On an XISF target, the header as the plan resolved it, which the writer renders.
#[cfg(feature = "xisf")]
pub(super) use crate::xisf::encode::Header as XisfHeader;

/// A build without the `xisf` feature refuses every XISF plan at step 1b, so it resolves no
/// header: the type has no value.
#[cfg(not(feature = "xisf"))]
#[derive(Debug)]
pub(super) enum XisfHeader {}

/// The `Note`, `ReaderLimits` of step 6c for one cap the output exceeds.
fn limit_note(cap: &str, limit: u64, found: u64) -> Finding {
    Finding::new(
        None,
        Item::Document,
        Effect::Note,
        Cause::ReaderLimits,
        format!(
            "`Limits::{cap}` is {limit}, and the output reaches {found}: a reader at these \
             limits refuses it; raise the limit on the reading side to read it"
        ),
    )
}

/// Step 6c's caps both targets measure alike: the image count, and each image's samples and
/// its sample bytes at the written width, which is what `read_samples` fills.
fn notes_on_images(
    limits: Limits,
    document: &Document,
    reports: &[ImageReport],
    findings: &mut Vec<Finding>,
) {
    let count = document.images().len() as u64;
    if count > u64::from(limits.images_per_source) {
        findings.push(limit_note(
            "images_per_source",
            limits.images_per_source.into(),
            count,
        ));
    }
    let samples = document
        .images()
        .iter()
        .map(|image| image.sample_count() as u64)
        .max()
        .unwrap_or(0);
    if samples > limits.total_samples {
        findings.push(limit_note("total_samples", limits.total_samples, samples));
    }
    let decoded = document
        .images()
        .iter()
        .zip(reports)
        .map(|(image, report)| {
            (image.sample_count() as u64).saturating_mul(u64::from(report.written_format.bytes()))
        })
        .max()
        .unwrap_or(0);
    if decoded > limits.decoded_output_bytes {
        findings.push(limit_note(
            "decoded_output_bytes",
            limits.decoded_output_bytes,
            decoded,
        ));
    }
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
    notes_on_images(limits, document, reports, findings);
    let mut note = |cap: &str, limit: u64, found: u64| findings.push(limit_note(cap, limit, found));
    let largest = |measure: &dyn Fn(&ImageSpec, &ImageReport) -> u64| {
        document
            .images()
            .iter()
            .zip(reports)
            .map(|(image, report)| measure(image, report))
            .max()
            .unwrap_or(0)
    };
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

/// Every byte in 0x20 to 0x7E, the character set of a FITS header (FITS 4.0 §3.2), which XISF
/// §11.6 holds a `FITSKeyword` to.
#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
fn printable(text: &str) -> bool {
    text.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// The facts of one HDU that its owned keywords state.
#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
struct Hdu {
    #[cfg_attr(not(feature = "fits"), allow(dead_code))]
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
pub(super) enum Owned {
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
#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
const TABLE_8: [i64; 6] = [8, 16, 32, 64, -32, -64];

#[cfg_attr(not(feature = "fits"), allow(dead_code))]
fn owned(keyword: &Keyword) -> Option<Owned> {
    owned_name(keyword.name(), keyword.value_kind())
}

/// [`owned`] on a name and a kind: an XISF target reads the name as its reader reports it,
/// trimmed.
fn owned_name(name: &str, kind: ValueKind) -> Option<Owned> {
    Some(match name {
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
        "CONTINUE" if kind != ValueKind::Commentary => Owned::Continue,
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
#[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
fn lexed(keyword: &Keyword) -> Option<&str> {
    (keyword.value_kind() != ValueKind::CharacterString).then(|| keyword.value().trim_ascii())
}
impl Hdu {
    #[cfg_attr(not(feature = "fits"), allow(dead_code))]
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

    #[cfg_attr(not(feature = "fits"), allow(dead_code))]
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
    #[cfg_attr(not(feature = "fits"), allow(dead_code))]
    fn writer_formats(&self, owned: Owned) -> bool {
        match owned {
            Owned::Extend => self.primary && self.several,
            // By bits: `BZERO = -0` is a pair a reread reports as stated only from its card.
            Owned::Bscale | Owned::Bzero => {
                (self.pair.0.to_bits(), self.pair.1.to_bits())
                    != (1.0f64.to_bits(), 0.0f64.to_bits())
            }
            Owned::Inherit | Owned::Sum | Owned::End | Owned::Continue => false,
            other => Hdu::mandatory(other) && self.may_appear(other, false),
        }
    }

    /// Whether a copy agrees: a value of the type §4.4 gives the keyword, equal to the fact.
    #[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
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
            // By bits, as the reread compares the pair: `0` does not agree with a `-0`.
            Owned::Bscale => lex_number(text).map(f64::to_bits) == Some(self.pair.0.to_bits()),
            Owned::Bzero => lex_number(text).map(f64::to_bits) == Some(self.pair.1.to_bits()),
            Owned::Inherit => lex_logical(text) == Some(inherit),
            Owned::Xtension | Owned::Sum | Owned::End | Owned::Continue => false,
        }
    }
}

/// The rules of an XISF target: steps 4 to 6 after the left-out-list note, the rule tiers every
/// keyword and property passes through, the image attributes, the block settings as they fall
/// on each image, and the header's upper bound, through the one length function
/// `xisf/encode.rs` holds.
#[cfg(feature = "xisf")]
mod xisf_items {
    use std::borrow::Cow;
    use std::collections::HashSet;

    use super::{
        BlockLocation, ByteOrder, Cause, Checksum, Codec, ColorSpace, Compression, Conformance,
        DisplayFunction, Document, Effect, Finding, GENERATED, Hdu, ImageReport, ImageSpec, Item,
        Keyword, MAX_SUBBLOCK, On, Orientation, Owned, PixelStorage, Property, PropertyValue,
        Refusal, Resolution, Rule, SampleFormat, Subblocks, ValueKind, XisfUnit, display_bits,
        is_xml_char, limit_note, notes_on_images, owned_name, printable, resolve, subblock,
        table_11_bzero, xisf_name,
    };
    use crate::header::ImageType;
    use crate::keyword_text::{
        hierarch, is_commentary_name, is_name, is_value, quoted_content, zero_led,
    };
    use crate::metadata::{BlockBytes, BlockDimensions, PropertyType, ResolutionUnit};
    use crate::xisf::encode::{
        self, COMPRESSION_CODECS, COMPRESSION_LEVEL, Dimensions, DisplayParameters, Encoding,
        Generated, GeneratedValue, Header, ImageItem, ImageText, ItemValue, KeywordItem, Location,
        PropertyItem, Stored, keyword_value,
    };
    use crate::xisf::scalars;
    use crate::xisf::wire;

    /// The text `XISF:CreatorApplication` and `XISF:CreatorModule` state when nothing else does.
    const CREATOR: &str = concat!("astroframe ", env!("CARGO_PKG_VERSION"));

    // ---------------------------------------------------------------- details

    // Tier 1: writer-owned.
    const SUMS: &str = "CHECKSUM and DATASUM describe the bytes of a FITS HDU this unit does not \
         have; not written";
    const CONTINUE: &str = "a valued CONTINUE would append to the string before it; not written";
    const GUEST_AGREES: &str = "a document keyword under a name the FITS writer owns states a \
         fact about a data-less primary HDU, which an XISF unit does not have; it agrees with one, \
         and is not written under any image";
    const GUEST_DISAGREES: &str = "a document keyword under a name the FITS writer owns states a \
         fact about a data-less primary HDU, which an XISF unit does not have; it disagrees with \
         one, and is not written under any image";
    const FLIP_AGREES: &str = "beside unsigned samples the stored format states what this card \
         stated, and a FITS-aware consumer would apply the offset a second time; not written";
    const FLIP_DISAGREES: &str = "beside unsigned samples this card states another scaling than \
         the image's, and a FITS-aware consumer would apply it; not written";
    const FLIP_BLANK: &str = "BLANK names a value of the signed FITS array, and the block stores \
         the unsigned one; XISF has no element that marks an undefined sample; not written";
    const GENERATED_COPY: &str = "a copy of a property the writer generates, which describes the \
         source's header and encoder; not written, and the writer's own is";

    // Tier 2: no form the reader reads back.
    const KEYWORD_CHAR: &str = "the keyword holds a character outside the XML 1.0 `Char` \
         production, which no XML document holds; not written";
    const FOLDED: &str = "the reader folds this name and value into another keyword name \
         (`HIERARCH`); not written";
    const READ_AS_STRING: &str = "the reader reads this value, which opens with a quoted string, \
         as a character string; not written";
    const COMMENT_CHAR: &str = "the comment holds a character outside the XML 1.0 `Char` \
         production, which no XML document holds; the comment is not written";
    const PROPERTY_CHAR: &str = "the property's identifier, type name, value or format holds a \
         character outside the XML 1.0 `Char` production, which no XML document holds; not \
         written";
    const PROPERTY_COMMENT_CHAR: &str = "the property's comment holds a character outside the XML \
         1.0 `Char` production, which no XML document holds; the comment is not written";
    const UNFETCHED: &str = "the block's bytes were never fetched, so there is nothing to write; \
         fetch them with `Reader::read_property_blocks` or `Reader::read_property_block` and \
         attach them with `Property::with_bytes` before planning";
    const UNAVAILABLE: &str = "the reader could not hand the block's bytes over, so there is \
         nothing to write";
    const CONTRADICTS: &str = "the bytes contradict the type and dimensions they are stated \
         with, and the reader's fetch refuses such a block; expected a vector type's `Vector`, a \
         matrix type's `Matrix` or `Unspecified` otherwise, of dimensions × item size bytes";

    // Tier 3: what a specification alone forbids.
    const NAME: Rule = rule!(
        "a keyword name outside `[A-Z0-9_-]{1,8}`",
        "XISF 1.0 §11.6.1"
    );
    const BLANK_COMMENTARY: Rule = rule!("blank-named commentary", "XISF 1.0 §11.6.1");
    const ZERO_LED: Rule = rule!(
        "a reserved indexed root with a zero or zero-led counter",
        "XISF 1.0 §11.6.1, FITS 4.0 §4.1.2.1, §8.2"
    );
    const CHARSET: Rule = rule!(
        "a character outside 0x20 to 0x7E in the keyword's name or value",
        "XISF 1.0 §11.6, FITS 4.0 §3.2"
    );
    const COMMENTARY_CHARSET: Rule = rule!(
        "a character outside 0x20 to 0x7E in commentary text",
        "XISF 1.0 §11.6, FITS 4.0 §3.2"
    );
    const COMMENT_CHARSET: Rule = rule!(
        "a character outside 0x20 to 0x7E in the comment, which alone is left out",
        "XISF 1.0 §11.6, FITS 4.0 §3.2"
    );
    const NOT_A_VALUE: Rule = rule!(
        "a value that is not a FITS value",
        "XISF 1.0 §11.6, FITS 4.0 §4.2"
    );
    const VALUED_COMMENTARY: Rule = rule!("COMMENT or HISTORY with a value", "XISF 1.0 §11.6.1");
    const ORPHAN: Rule = rule!(
        "commentary named CONTINUE, which continues nothing",
        "FITS 4.0 §4.2.1.2"
    );
    const NOT_XISF: Rule = rule!(
        "a `Metadata` property outside the `XISF:` namespace",
        "XISF 1.0 §11.4"
    );
    const METADATA_TYPE: Rule = rule!(
        "an identifier §11.4.2 defines, stated with another type",
        "XISF 1.0 §11.4.2"
    );
    const IMAGE_TYPE: Rule = rule!(
        "an identifier §11.5.3 defines, stated with another type",
        "XISF 1.0 §11.5.3"
    );
    const IDENTIFIER: Rule = rule!(
        "an identifier outside the §8.4.1 pattern",
        "XISF 1.0 §8.4.1"
    );
    const REPEATED: Rule = rule!("an identifier repeated on one object", "XISF 1.0 §8.4.1");
    const SCALAR_TEXT: Rule = rule!(
        "value text outside the grammar or the range of its type",
        "XISF 1.0 §11.1.4, §11.1.5"
    );
    const VECTOR_TEXT: Rule = rule!(
        "a vector or matrix type with a text value",
        "XISF 1.0 §11.1.8, §11.1.9"
    );
    const BYTES_UNDER_SCALAR: Rule = rule!(
        "raw bytes under a scalar, complex or `TimePoint` type",
        "XISF 1.0 §11.1.4, §11.1.5, §11.1.7"
    );
    const STRING_BLOCK: Rule = rule!(
        "a `String` block that is not UTF-8, or holds the byte 0x00",
        "XISF 1.0 §8.4.4.3"
    );
    const ZERO_LENGTH: Rule = rule!(
        "a zero-length block under a type that is not a vector or matrix",
        "XISF 1.0 §10"
    );
    const OTHER_TYPE: Rule = rule!(
        "a type name the specification does not define",
        "XISF 1.0 §8.4.4"
    );
    const SOLUTION: Rule = rule!(
        "the members of an `AstrometricSolution:` namespace where another member is not written",
        "XISF 1.0 §11.5.3.7.8"
    );

    // Tier 6: written, and a reread differs.
    const COMMENTARY_RENAMED: &str = "commentary under a name other than COMMENT, HISTORY or \
         CONTINUE, which the reader reports as a keyword of kind `Other` with an empty value";
    const BLANK_VALUE: &str = "a keyword of kind `Other` under a commentary name with an empty \
         or blank value, which the reader reports as commentary";
    const NAME_BLANKS: &str = "blanks around the name, which the reader trims";
    const VALUE_BLANKS: &str = "blanks around the value, which the reader trims";
    const STRING_BLANKS: &str = "blanks at the end of the string, which the reader trims";

    // Notes of step 4a.
    const DOCUMENT_KEYWORDS: &str = "XISF has no document-scope keyword surface: the document \
         keywords are written under every image, after its own, and a reread reports them there";
    const NO_COMMENT: &str = "a `FITSKeyword` always carries a comment (XISF 1.0 §11.6.1): a \
         keyword with none is written with an empty one, and a reread reports it";
    const BOTH_SCOPES: &str = "the document properties and the image properties are merged \
         into one view on a reread, the document's first";
    const NO_COLOR_SPACE: &str = "no colour space on several channels is written as none, which \
         a reader takes as Gray, the later channels alpha; none is inferred from the channel count";

    // Image attributes, step 5.3.
    macro_rules! attribute_rule {
        ($found:literal, $section:literal, $correction:literal, $lenient_writes:literal) => {
            Rule {
                strict: strict_refused!($found, $section, $correction, $lenient_writes),
                lenient: lenient_written!($found, $section),
            }
        };
    }
    const BOUNDS: Rule = attribute_rule!(
        "a float image with no `bounds`",
        "XISF 1.0 §11.5.1, §8.5.5",
        "state a range in `ImageSpec::bounds`",
        "the image without one"
    );
    const RGB_FEW: Rule = attribute_rule!(
        "`colorSpace=\"RGB\"` on fewer than three channels",
        "XISF 1.0 §8.5.1, §11.5.2",
        "state `ColorSpace::Gray` or none",
        "the attribute"
    );
    const IMAGE_TYPE_SPELLING: Rule = attribute_rule!(
        "an `imageType` outside Table 12",
        "XISF 1.0 §11.5.1",
        "state one of Table 12's spellings or none",
        "the text"
    );
    const ORIENTATION_SPELLING: Rule = attribute_rule!(
        "an `orientation` outside its eight spellings",
        "XISF 1.0 §11.5.2",
        "state one of the eight or none",
        "the text"
    );
    const ID_PATTERN: Rule = attribute_rule!(
        "an image `id` outside `[_a-zA-Z][_a-zA-Z0-9]*`",
        "XISF 1.0 §11.5.2",
        "state an identifier of that pattern or none",
        "the text"
    );
    const ID_REPEATED: Rule = attribute_rule!(
        "an image `id` repeated within the unit",
        "XISF 1.0 §11.5.2",
        "clear or rename it on the later images",
        "every occurrence"
    );
    const UUID: Rule = attribute_rule!(
        "a `uuid` that is not a canonical version 4 UUID in lower case",
        "XISF 1.0 §11.5.2",
        "state one or none",
        "the text"
    );
    const CFA: Rule = attribute_rule!(
        "a `ColorFilterArray` whose pattern is not its width times its height, holds a \
         character outside `0RGBWCMY`, or has a zero dimension",
        "XISF 1.0 §11.10.1",
        "state a pattern that meets the rule or none",
        "the element as stated"
    );
    const RESOLUTION_UNIT: Rule = attribute_rule!(
        "a `Resolution` unit that is neither `inch` nor `cm`",
        "XISF 1.0 §11.11.2",
        "state `ResolutionUnit::Inch` or `ResolutionUnit::Centimetre`",
        "the text"
    );
    const OFFSET_INFINITE: Rule = attribute_rule!(
        "an infinite `offset`",
        "XISF 1.0 §8.3.3; the schema's float pattern has no such spelling",
        "state a finite one",
        "`+Inf`"
    );
    const RESOLUTION_INFINITE: Rule = attribute_rule!(
        "an infinite `Resolution` value",
        "XISF 1.0 §8.3.3; the schema's float pattern has no such spelling",
        "state finite ones",
        "`+Inf`"
    );
    const DISPLAY_NON_FINITE: Rule = attribute_rule!(
        "a non-finite `DisplayFunction` value",
        "XISF 1.0 §8.3.3; the schema's float pattern has no such spelling",
        "state finite ones",
        "`+Inf`, `-Inf`, `NaN` or `-nan`"
    );
    const CIELAB: &str = "`ColorSpace::CieLab` has no XISF form this reader returns: it declines \
         the position; expected Gray or RGB";
    const OFFSET: &str = "a negative or NaN `offset` makes the reader decline the position; \
         expected zero or above";
    const RESOLUTION_VALUE: &str = "a `Resolution` value that is zero, negative or NaN makes the \
         reader decline the position; expected values above zero";
    const NAN_BITS: &str = "a NaN whose bits neither `NaN` nor `-nan` returns through the \
         reader's parser, so no text carries it; expected one of those two";
    const ATTRIBUTE_CHAR: &str = "the attribute holds a character outside the XML 1.0 `Char` \
         production, which no XML document holds; expected text of Char alone";

    // Step 5.4 and step 6.
    const SHUFFLE_ONE_BYTE: &str = "shuffling one-byte samples is the identity, so the plain \
         codec name is written";
    const SHUFFLE_CUT: &str = "a shuffled block past 2^30 bytes is cut into subblocks of 2^30 \
         under `Subblocks::Auto`, which no subblock exceeds";
    const PROPERTY_BLOCK_CAP: &str = "the block is larger than `Limits::property_block_bytes`: a \
         reader at these limits refuses to fetch it; raise the limit on the reading side to read \
         it";
    const SIZES: &str = "the unit's size, its header bound, blocks, Base64 or Base16 text and \
         alignment gaps, does not compute in 64 bits; expected a unit whose size does";
    const HEADER_BOUND: &str = "the header's upper bound is above the 2^32 - 1 bytes the \
         preamble can state (XISF 1.0 §9.2); expected less header text";

    // ---------------------------------------------------------------- the station

    /// Who a keyword list belongs to, for the writer-owned names of tier 1.
    enum Owner {
        /// The document's: a FITS-owned name states a fact about a data-less primary.
        Document(Hdu),
        /// An image's, with the scaling pair its `BSCALE` and `BZERO` copies would state when
        /// its samples are flipped.
        Image(Option<Hdu>),
    }

    /// How an item is written: not at all, whole, or without its comment.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kept {
        No,
        Whole,
        Bare,
    }

    /// What judging one keyword list found: its findings, the keywords written, and whether
    /// any is written with no comment.
    #[derive(Default)]
    struct Keywords {
        findings: Vec<Finding>,
        kept: Vec<KeywordItem>,
        uncommented: bool,
    }

    /// What judging one property list found: its findings, and the written ones, each with
    /// whether its comment is kept.
    #[derive(Default)]
    struct Properties<'a> {
        findings: Vec<Finding>,
        written: Vec<(&'a Property, bool)>,
    }

    /// The block text one object adds to the header: inline blocks, and embedded ones.
    #[derive(Clone, Copy, Default)]
    struct Text {
        inline: u64,
        embedded: u64,
    }

    /// Steps 4a (after its first note), 4b, 4c, 5.1 to 5.6 per image, 6a, 6b and 6c. Returns
    /// the header's upper bound, `F + 20n`, saturated where it does not compute, and the header
    /// as resolved, which the writer renders.
    pub(super) fn steps(
        unit: XisfUnit<'_>,
        document: &Document,
        reports: &[ImageReport],
        refusals: Vec<Option<Finding>>,
        findings: &mut Vec<Finding>,
    ) -> (u64, Header) {
        let lenient = unit.rules == Conformance::Lenient;
        let dataless = Hdu {
            primary: true,
            dataless: true,
            axes: Vec::new(),
            bitpix: 8,
            pair: (1.0, 0.0),
            several: true,
        };
        let document_keywords = keywords(
            None,
            document.keywords(),
            lenient,
            &Owner::Document(dataless),
        );
        let mut image_keywords: Vec<Keywords> = document
            .images()
            .iter()
            .zip(reports)
            .enumerate()
            .map(|(i, (image, report))| {
                let flip = report.unsigned_offset.then(|| Hdu {
                    primary: false,
                    dataless: false,
                    axes: Vec::new(),
                    bitpix: 0,
                    pair: (1.0, table_11_bzero(report.written_format).unwrap_or(0.0)),
                    several: false,
                });
                keywords(Some(i), image.keywords(), lenient, &Owner::Image(flip))
            })
            .collect();
        let mut document_properties = properties(None, document.properties(), lenient);
        let mut image_properties: Vec<Properties<'_>> = document
            .images()
            .iter()
            .enumerate()
            .map(|(i, image)| properties(Some(i), image.properties(), lenient))
            .collect();

        // Step 4a: the notes, then the document keywords.
        let generated = generated(unit);
        if !document_keywords.kept.is_empty() {
            findings.push(note(Cause::TargetFormat, DOCUMENT_KEYWORDS));
        }
        if document_keywords.uncommented || image_keywords.iter().any(|k| k.uncommented) {
            findings.push(note(Cause::TargetFormat, NO_COMMENT));
        }
        if !document_properties.written.is_empty()
            && image_properties.iter().any(|p| !p.written.is_empty())
        {
            findings.push(note(Cause::TargetFormat, BOTH_SCOPES));
        }
        for Generated { id, .. } in &generated {
            if !document.properties().iter().any(|p| p.id() == *id) {
                findings.push(Finding::new(
                    None,
                    Item::Document,
                    Effect::Note,
                    Cause::WriterOwned,
                    format!(
                        "the writer generates `{id}`, which the document does not state; a \
                         reread reports it"
                    ),
                ));
            }
        }
        findings.extend(document_keywords.findings);
        // Step 4b.
        findings.append(&mut document_properties.findings);
        // Step 4c.
        let mut ids = HashSet::new();
        for (i, image) in document.images().iter().enumerate() {
            if let Some(id) = image.id.as_deref()
                && !ids.insert(id)
            {
                findings.push(conformance_attribute(i, "id", ID_REPEATED, lenient));
            }
        }

        // The header, item by item as written, and what each object adds of block text.
        let images: Vec<ImageItem> = document
            .images()
            .iter()
            .zip(reports)
            .zip(image_keywords.iter_mut().zip(&image_properties))
            .map(|((image, report), (keywords, properties))| {
                let (resolution, display_function) = children(image);
                ImageItem {
                    attributes: image_text(unit, image, report),
                    block: pixel_block(unit, image, report),
                    keywords: std::mem::take(&mut keywords.kept),
                    properties: property_items(&properties.written, unit),
                    cfa: image.cfa.clone(),
                    resolution,
                    display_function,
                }
            })
            .collect();
        let mut header = Header {
            time: unit.creator.time,
            generated,
            metadata: property_items(&document_properties.written, unit),
            document_keywords: document_keywords.kept,
            images,
            counted: 0,
        };
        let length = header.length();
        header.counted = length.bytes;
        let metadata_text = text_of(&header.metadata);
        let texts: Vec<Text> = header
            .images
            .iter()
            .map(|image| {
                let mut text = text_of(&image.properties);
                if let Location::Embedded(encoding) = image.block.location {
                    text.embedded = text
                        .embedded
                        .saturating_add(encoding.text(image.block.bytes).unwrap_or(u64::MAX));
                }
                text
            })
            .collect();
        let stored: Vec<Stored> = header.images.iter().map(|image| image.block).collect();
        let blocks: Vec<Stored> = header.property_blocks().map(|(b, _, _)| *b).collect();
        let bound = length.bound();

        // Step 5.4's header bound, against the cap: the first object whose block text carries
        // a header that metadata alone keeps under the cap past it. A bound that does not
        // compute is past every cap, and the markup alone still computes when only a block's
        // text does not, so the object whose text carries it there is still found.
        let cap = unit.reader.xml_header_bytes;
        let past = bound.is_none_or(|b| b > cap);
        let crossing = length.markup_bound().filter(|_| past).and_then(|mut acc| {
            if acc > cap {
                return None;
            }
            let objects = std::iter::once((0, &metadata_text)).chain(texts.iter().enumerate());
            for (i, text) in objects {
                for (bytes, setting) in [
                    (text.inline, "max_inline_block_bytes"),
                    (text.embedded, "location"),
                ] {
                    acc = acc.saturating_add(bytes);
                    if acc > cap {
                        return Some((i, setting, acc));
                    }
                }
            }
            None
        });

        let mut refused_counts = vec![false; reports.len()];
        let each = document.images().iter().zip(reports).zip(refusals);
        for (i, ((image, report), refusal)) in each.enumerate() {
            findings.extend(refusal);
            findings.extend(bounds(i, image, report, lenient));
            attributes(i, image, lenient, findings);
            // Step 5.4.
            if let Some(c) = unit.coding {
                if c.shuffle && report.stored_format.bytes() == 1 {
                    findings.push(setting_note(i, SHUFFLE_ONE_BYTE));
                }
                let s = stored[i].bytes;
                let shuffled = report.compression.is_some_and(|r| r.shuffle);
                if c.subblocks == Subblocks::Auto && shuffled && s > u64::from(MAX_SUBBLOCK) {
                    findings.push(setting_note(i, SHUFFLE_CUT));
                }
            }
            if let Some((at, setting, found)) = crossing
                && at == i
            {
                findings.push(Finding::refused(
                    Some(i),
                    Item::Setting(setting),
                    Refusal::ReaderLimits,
                    format!(
                        "`WriteOptions::{setting}` puts block text in the header, whose bound \
                         reaches {found} bytes, above `Limits::xml_header_bytes` of {cap}; \
                         attach the blocks, or raise the limit"
                    ),
                ));
            }
            if let Some(Compression {
                subblocks: Subblocks::Bytes(n),
                ..
            }) = unit.coding
            {
                let count = stored[i].bytes.div_ceil(u64::from(n.max(1)));
                if count > u64::from(unit.reader.subblock_count) {
                    refused_counts[i] = true;
                    findings.push(Finding::refused(
                        Some(i),
                        Item::Setting("compression"),
                        Refusal::ReaderLimits,
                        format!(
                            "`Subblocks::Bytes` {n} cuts image {i} into {count} subblocks, above \
                             `Limits::subblock_count` of {}; state a larger size, or raise the \
                             limit",
                            unit.reader.subblock_count
                        ),
                    ));
                }
            }
            findings.append(&mut image_keywords[i].findings);
            findings.append(&mut image_properties[i].findings);
        }

        // Step 6a: every size in checked arithmetic, blocks in file order.
        let layout = bound.and_then(|b| walk(b, header.attachments().into_iter(), unit));
        if layout.is_none() {
            findings.push(Finding::refused(
                None,
                Item::Document,
                Refusal::TargetFormat,
                SIZES,
            ));
        }
        // Step 6b.
        if let Some(b) = bound
            && b > u64::from(u32::MAX)
        {
            findings.push(Finding::refused(
                None,
                Item::Document,
                Refusal::TargetFormat,
                HEADER_BOUND,
            ));
        }
        // Step 6c.
        let limits = unit.reader;
        notes_on_images(limits, document, reports, findings);
        let over = |cap: &str, limit: u64, found: u64| {
            (found > limit).then(|| limit_note(cap, limit, found))
        };
        let materialized = document
            .images()
            .iter()
            .zip(reports)
            .zip(&stored)
            .map(|((image, report), block)| materialized(unit, image, report, block))
            .max()
            .unwrap_or(0);
        findings.extend(over(
            "materialized_bytes",
            limits.materialized_bytes,
            materialized,
        ));
        if let Some(skipped) = layout {
            findings.extend(over(
                "skipped_block_bytes",
                limits.skipped_block_bytes,
                skipped,
            ));
        }
        if crossing.is_none() {
            findings.extend(over(
                "xml_header_bytes",
                limits.xml_header_bytes,
                bound.unwrap_or(u64::MAX),
            ));
        }
        findings.extend(over("xml_elements", limits.xml_elements, length.elements));
        findings.extend(over(
            "xml_depth",
            limits.xml_depth.into(),
            encode::DEPTH.into(),
        ));
        findings.extend(over(
            "attributes_per_element",
            limits.attributes_per_element.into(),
            encode::WIDEST.into(),
        ));
        findings.extend(over(
            "attribute_value_bytes",
            limits.attribute_value_bytes,
            length.widest_value,
        ));
        let counts = stored
            .iter()
            .zip(&refused_counts)
            .filter(|(_, refused)| !**refused)
            .map(|(block, _)| block)
            .chain(&blocks)
            .map(subblock_count)
            .max()
            .unwrap_or(0);
        findings.extend(over("subblock_count", limits.subblock_count.into(), counts));
        // The reader's cap on a stored block, against the block's upper bound, its
        // uncompressed size.
        if let Some(s) = stored.iter().chain(&blocks).map(|b| b.bytes).find(|&s| {
            s > s
                .saturating_mul(limits.stored_block_multiple)
                .max(limits.stored_block_floor_bytes)
        }) {
            findings.push(Finding::new(
                None,
                Item::Document,
                Effect::Note,
                Cause::ReaderLimits,
                format!(
                    "`Limits::stored_block_multiple` is {} and `Limits::stored_block_floor_bytes` \
                     {}, and a block of the output stores up to {s} bytes: a reader at these \
                     limits refuses it; raise the limits on the reading side to read it",
                    limits.stored_block_multiple, limits.stored_block_floor_bytes
                ),
            ));
        }
        if let Some(c) = unit.coding.filter(|c| c.codec == Codec::Zstd)
            && let Some(level) = super::level(c)
        {
            findings.extend(over(
                "zstd_window_bytes",
                limits.zstd_window_bytes,
                zstd_window(level),
            ));
        }
        let lists = std::iter::once((None, &document_properties)).chain(
            image_properties
                .iter()
                .enumerate()
                .map(|(i, p)| (Some(i), p)),
        );
        let mut total = 0u64;
        for (scope, list) in lists {
            let owner = match scope {
                None => document.properties(),
                Some(i) => document.images()[i].properties(),
            };
            for (at, property) in owner.iter().enumerate() {
                let written = list.written.iter().any(|(p, _)| std::ptr::eq(*p, property));
                let Some(bytes) = written.then(|| property.value().as_bytes()).flatten() else {
                    continue;
                };
                let len = bytes.as_slice().len() as u64;
                total = total.saturating_add(len);
                if len > limits.property_block_bytes {
                    findings.push(Finding::on_property(
                        scope,
                        at,
                        property,
                        Effect::Note,
                        Cause::ReaderLimits,
                        PROPERTY_BLOCK_CAP,
                    ));
                }
            }
        }
        if total > limits.property_blocks_total_bytes {
            findings.push(limit_note(
                "property_blocks_total_bytes",
                limits.property_blocks_total_bytes,
                total,
            ));
        }
        (bound.unwrap_or(u64::MAX), header)
    }

    fn note(cause: Cause, detail: &'static str) -> Finding {
        Finding::new(None, Item::Document, Effect::Note, cause, detail)
    }

    fn setting_note(i: usize, detail: &'static str) -> Finding {
        Finding::new(
            Some(i),
            Item::Setting("compression"),
            Effect::Note,
            Cause::WriterOwned,
            detail,
        )
    }

    /// An attribute outside a rule `Conformance` moves: refused under `Strict`, written under
    /// `Lenient`.
    fn conformance_attribute(i: usize, name: &'static str, rule: Rule, lenient: bool) -> Finding {
        if lenient {
            Finding::new(
                Some(i),
                Item::Attribute(name),
                Effect::NonConforming,
                Cause::Conformance,
                rule.lenient,
            )
        } else {
            Finding::refused(
                Some(i),
                Item::Attribute(name),
                Refusal::Conformance,
                rule.strict,
            )
        }
    }

    fn is_char(text: &str) -> bool {
        text.chars().all(is_xml_char)
    }

    // ---------------------------------------------------------------- keywords

    fn keywords(scope: Option<usize>, list: &[Keyword], lenient: bool, owner: &Owner) -> Keywords {
        let mut out = Keywords::default();
        for (at, keyword) in list.iter().enumerate() {
            let on = On { scope, at, keyword };
            let (findings, kept) = keyword_rules(on, lenient, owner);
            out.findings.extend(findings);
            if kept == Kept::No {
                continue;
            }
            out.uncommented |= keyword.comment().is_none();
            out.kept.push(KeywordItem {
                keyword: keyword.clone(),
                comment: kept == Kept::Whole,
            });
        }
        out
    }

    /// One keyword through the tiers: its findings, and how it is written.
    fn keyword_rules(on: On<'_>, lenient: bool, owner: &Owner) -> (Vec<Finding>, Kept) {
        let k = on.keyword;
        // The name as the reader reports it.
        let name = k.name().trim_ascii();
        let kind = k.value_kind();
        let commentary = kind == ValueKind::Commentary;
        let text = k.comment().unwrap_or("");
        let lost = |cause, detail| (on.lost(cause, detail), Kept::No);
        let noted = |detail| {
            (
                vec![on.finding(Effect::Note, Cause::WriterOwned, detail)],
                Kept::No,
            )
        };

        // Tier 1: writer-owned. `END` is text on this target.
        match (owned_name(name, kind), owner) {
            (Some(Owned::Sum), _) => return noted(SUMS),
            (Some(Owned::Continue), _) => return lost(Cause::WriterOwned, CONTINUE),
            (Some(Owned::End), _) => {}
            (Some(o), Owner::Document(hdu)) => {
                return match hdu.agrees(o, k, false) {
                    true => noted(GUEST_AGREES),
                    false => lost(Cause::WriterOwned, GUEST_DISAGREES),
                };
            }
            (Some(o @ (Owned::Bscale | Owned::Bzero)), Owner::Image(Some(hdu))) => {
                return match hdu.agrees(o, k, false) {
                    true => noted(FLIP_AGREES),
                    false => lost(Cause::WriterOwned, FLIP_DISAGREES),
                };
            }
            _ => {}
        }
        if matches!(owner, Owner::Image(Some(_))) && name == "BLANK" {
            return lost(Cause::WriterOwned, FLIP_BLANK);
        }

        // Tier 2: no form the reader reads back as stated.
        let value = keyword_value(k);
        if !is_char(k.name()) || !is_char(k.value()) || commentary && !is_char(text) {
            return lost(Cause::TargetFormat, KEYWORD_CHAR);
        }
        if hierarch(name, &value).0 != name {
            return lost(Cause::TargetFormat, FOLDED);
        }
        if kind == ValueKind::Other && quoted_content(k.value()).is_some() {
            return lost(Cause::TargetFormat, READ_AS_STRING);
        }

        // Tier 3: the whole keyword outside a rule `Conformance` moves.
        let broken = keyword_rule(k, name, &value);
        if let Some(rule) = broken
            && !lenient
        {
            return lost(Cause::Conformance, rule.strict);
        }
        let mut nonconforming = broken.map(|r| r.lenient);
        // Tiers 4 and 5: the comment of a valued keyword, a part.
        let mut difference = None;
        let mut kept = Kept::Whole;
        if !commentary && !is_char(text) {
            difference = Some((Effect::NotWritten, Cause::TargetFormat, COMMENT_CHAR));
            kept = Kept::Bare;
        } else if !commentary && !printable(text) {
            if lenient {
                nonconforming = nonconforming.or(Some(COMMENT_CHARSET.lenient));
            } else {
                difference = Some((
                    Effect::NotWritten,
                    Cause::Conformance,
                    COMMENT_CHARSET.strict,
                ));
                kept = Kept::Bare;
            }
        }
        // Tier 6: written, and a reread differs.
        if difference.is_none() {
            difference = altered(k, name).map(|d| (Effect::Altered, Cause::TargetFormat, d));
        }
        (on.outcome(difference, nonconforming), kept)
    }

    /// The first rule of the XISF keyword table of § Conformance the keyword breaks.
    fn keyword_rule(k: &Keyword, name: &str, value: &str) -> Option<Rule> {
        let kind = k.value_kind();
        let commentary = kind == ValueKind::Commentary;
        let text = k.comment().unwrap_or("");
        Some(if !is_name(name) {
            match name.is_empty() && commentary {
                true => BLANK_COMMENTARY,
                false => NAME,
            }
        } else if zero_led(name) {
            ZERO_LED
        } else if !printable(k.name()) || !printable(k.value()) {
            CHARSET
        } else if commentary && !printable(text) {
            COMMENTARY_CHARSET
        } else if kind == ValueKind::Other && !is_value(k.value().trim_ascii()) {
            NOT_A_VALUE
        } else if matches!(name, "COMMENT" | "HISTORY")
            && !commentary
            && !value.bytes().all(|b| b == b' ')
        {
            VALUED_COMMENTARY
        } else if commentary && name == "CONTINUE" {
            ORPHAN
        } else {
            return None;
        })
    }

    /// What the reader reports differently from a written keyword, the first that applies.
    fn altered(k: &Keyword, name: &str) -> Option<&'static str> {
        let value = k.value();
        match k.value_kind() {
            ValueKind::Commentary if !is_commentary_name(name) && name != "CONTINUE" => {
                Some(COMMENTARY_RENAMED)
            }
            // The reader's test of an empty value: ASCII blanks only, the space alone.
            ValueKind::Other if is_commentary_name(name) && value.bytes().all(|b| b == b' ') => {
                Some(BLANK_VALUE)
            }
            _ if k.name() != name => Some(NAME_BLANKS),
            ValueKind::Other if value != value.trim_ascii() => Some(VALUE_BLANKS),
            ValueKind::CharacterString if value != value.trim_ascii_end() => Some(STRING_BLANKS),
            _ => None,
        }
    }

    // ---------------------------------------------------------------- properties

    /// What a property's value is, by its type as judged.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Shape {
        Scalar,
        Complex,
        TimePoint,
        String,
        Vector(u8),
        Matrix(u8),
        Other,
    }

    fn shape(ty: &PropertyType) -> Shape {
        use PropertyType as P;
        match ty {
            P::Other(_) => Shape::Other,
            P::String => Shape::String,
            P::TimePoint => Shape::TimePoint,
            P::Complex32 | P::Complex64 | P::Complex128 => Shape::Complex,
            _ => match ty.item_size() {
                Some(item) if ty.as_str().ends_with("Vector") => Shape::Vector(item),
                Some(item) => Shape::Matrix(item),
                None => Shape::Scalar,
            },
        }
    }

    fn properties(scope: Option<usize>, list: &[Property], lenient: bool) -> Properties<'_> {
        let mut out = Properties::default();
        let mut ids = HashSet::new();
        // Per property: whether it is written, and whether it has a finding of its own.
        let mut judged = Vec::with_capacity(list.len());
        for (at, property) in list.iter().enumerate() {
            let repeated = !ids.insert(property.id());
            let (findings, kept) = property_rules(scope, at, property, lenient, repeated);
            judged.push((kept, !findings.is_empty()));
            out.findings.extend(findings);
        }
        // §11.5.3.7.8: a solution is preserved whole.
        let member = |p: &Property| p.id().starts_with("AstrometricSolution:");
        let broken = list
            .iter()
            .zip(&judged)
            .any(|(p, (kept, _))| member(p) && *kept == Kept::No);
        let covered = list
            .iter()
            .zip(&judged)
            .any(|(p, (_, own))| member(p) && !own);
        if broken && covered {
            out.findings.push(Finding::new(
                scope,
                Item::Properties,
                if lenient {
                    Effect::NonConforming
                } else {
                    Effect::NotWritten
                },
                Cause::Conformance,
                if lenient {
                    SOLUTION.lenient
                } else {
                    SOLUTION.strict
                },
            ));
            if !lenient {
                for (p, (kept, own)) in list.iter().zip(judged.iter_mut()) {
                    if member(p) && !*own {
                        *kept = Kept::No;
                    }
                }
            }
        }
        out.written = list
            .iter()
            .zip(&judged)
            .filter(|(_, (kept, _))| *kept != Kept::No)
            .map(|(p, (kept, _))| (p, *kept == Kept::Whole))
            .collect();
        out
    }

    /// One property through the tiers: its findings, and how it is written.
    fn property_rules(
        scope: Option<usize>,
        at: usize,
        p: &Property,
        lenient: bool,
        repeated: bool,
    ) -> (Vec<Finding>, Kept) {
        let finding =
            |effect, cause, detail| Finding::on_property(scope, at, p, effect, cause, detail);
        let lost = |cause, detail| (vec![finding(Effect::NotWritten, cause, detail)], Kept::No);
        let ty = PropertyType::classify(p.property_type().as_str());

        // Tier 1: a copy of a generated `Metadata` property.
        if scope.is_none() && GENERATED.contains(&p.id()) {
            return (
                vec![finding(Effect::Note, Cause::WriterOwned, GENERATED_COPY)],
                Kept::No,
            );
        }
        // Tier 2.
        match p.value() {
            PropertyValue::Block(_) => return lost(Cause::ValueUnavailable, UNFETCHED),
            PropertyValue::Unavailable(_) => return lost(Cause::ValueUnavailable, UNAVAILABLE),
            PropertyValue::Bytes(bytes) if !fits_dimensions(&ty, bytes) => {
                return lost(Cause::Invalid, CONTRADICTS);
            }
            _ => {}
        }
        if !is_char(p.id())
            || !is_char(p.property_type().as_str())
            || !p.value().as_str().is_none_or(is_char)
            || !p.format().is_none_or(is_char)
        {
            return lost(Cause::TargetFormat, PROPERTY_CHAR);
        }
        // Tier 3.
        let broken = property_rule(scope.is_none(), p, &ty, repeated);
        if let Some(rule) = broken
            && !lenient
        {
            return lost(Cause::Conformance, rule.strict);
        }
        // Tier 4: the comment, a part.
        let (difference, kept) = match p.comment().is_none_or(is_char) {
            true => (None, Kept::Whole),
            false => (
                Some(finding(
                    Effect::NotWritten,
                    Cause::TargetFormat,
                    PROPERTY_COMMENT_CHAR,
                )),
                Kept::Bare,
            ),
        };
        let nonconforming =
            broken.map(|rule| finding(Effect::NonConforming, Cause::Conformance, rule.lenient));
        (difference.into_iter().chain(nonconforming).collect(), kept)
    }

    /// Whether raw bytes fit their type and dimensions as the reader's fetch requires.
    fn fits_dimensions(ty: &PropertyType, bytes: &BlockBytes) -> bool {
        let len = bytes.as_slice().len() as u64;
        match (shape(ty), bytes.dimensions()) {
            (Shape::Vector(item), BlockDimensions::Vector { length }) => {
                length.checked_mul(item.into()) == Some(len)
            }
            (Shape::Matrix(item), BlockDimensions::Matrix { rows, columns }) => {
                rows.checked_mul(columns)
                    .and_then(|n| n.checked_mul(item.into()))
                    == Some(len)
            }
            (Shape::Vector(_) | Shape::Matrix(_), _) => false,
            (Shape::Other, _) => true,
            (_, dimensions) => dimensions == BlockDimensions::Unspecified,
        }
    }

    /// The first rule of the XISF property table of § Conformance the property breaks.
    fn property_rule(
        document: bool,
        p: &Property,
        ty: &PropertyType,
        repeated: bool,
    ) -> Option<Rule> {
        let id = p.id();
        let shape = shape(ty);
        if document && !id.starts_with("XISF:") {
            return Some(NOT_XISF);
        }
        if metadata_type(id).is_some_and(|want| want != *ty) {
            return Some(METADATA_TYPE);
        }
        if image_property_type(id).is_some_and(|want| want != *ty) {
            return Some(IMAGE_TYPE);
        }
        if !is_identifier(id) {
            return Some(IDENTIFIER);
        }
        if repeated {
            return Some(REPEATED);
        }
        let block = p.value().as_bytes().map(BlockBytes::as_slice);
        match (shape, p.value().as_str(), block) {
            (Shape::Scalar | Shape::Complex, Some(text), _) if !scalar_text(ty, text) => {
                Some(SCALAR_TEXT)
            }
            (Shape::Vector(_) | Shape::Matrix(_), Some(_), _) => Some(VECTOR_TEXT),
            (Shape::Scalar | Shape::Complex | Shape::TimePoint, _, Some(_)) => {
                Some(BYTES_UNDER_SCALAR)
            }
            (Shape::String, _, Some(b)) if std::str::from_utf8(b).is_err() || b.contains(&0) => {
                Some(STRING_BLOCK)
            }
            (Shape::String | Shape::Other, _, Some([])) => Some(ZERO_LENGTH),
            (Shape::Other, ..) => Some(OTHER_TYPE),
            _ => None,
        }
    }

    /// Scalar and complex text as `Strict` accepts it (§8.3): the strict integer predicate,
    /// `parse_float`, and pairs of it.
    fn scalar_text(ty: &PropertyType, text: &str) -> bool {
        use PropertyType as P;
        let integer = |bits, signed| scalars::is_integer_of(text, bits, signed);
        match ty {
            P::Boolean => scalars::is_boolean(text),
            P::Int8 => integer(8, true),
            P::UInt8 => integer(8, false),
            P::Int16 => integer(16, true),
            P::UInt16 => integer(16, false),
            P::Int32 => integer(32, true),
            P::UInt32 => integer(32, false),
            P::Int64 => integer(64, true),
            P::UInt64 => integer(64, false),
            P::Int128 => integer(128, true),
            P::UInt128 => integer(128, false),
            P::Float32 | P::Float64 | P::Float128 => scalars::parse_float(text).is_some(),
            P::Complex32 | P::Complex64 | P::Complex128 => scalars::is_complex(text),
            _ => true,
        }
    }

    /// The type §11.4.2 gives a `Metadata` identifier.
    fn metadata_type(id: &str) -> Option<PropertyType> {
        use PropertyType as P;
        Some(match id.strip_prefix("XISF:")? {
            "CreationTime" | "OriginalCreationTime" => P::TimePoint,
            "BlockAlignmentSize" | "MaxInlineBlockSize" => P::UInt16,
            "CompressionLevel" => P::Int32,
            "CreatorApplication"
            | "Abstract"
            | "AccessRights"
            | "Authors"
            | "BibliographicReferences"
            | "BriefDescription"
            | "ChecksumAlgorithms"
            | "CompressionCodecs"
            | "Contributors"
            | "Copyright"
            | "CreatorModule"
            | "CreatorOS"
            | "Description"
            | "Keywords"
            | "Languages"
            | "License"
            | "OutputHints"
            | "RelatedResources"
            | "Title" => P::String,
            _ => return None,
        })
    }

    /// The type §11.5.3 gives an image property identifier.
    fn image_property_type(id: &str) -> Option<PropertyType> {
        use PropertyType as P;
        if let Some(rest) = id.strip_prefix("AstrometricSolution:") {
            return solution_type(rest);
        }
        Some(match id {
            "Observer:EmailAddress"
            | "Observer:Name"
            | "Observer:PostalAddress"
            | "Observer:Website"
            | "Organization:EmailAddress"
            | "Organization:Name"
            | "Organization:PostalAddress"
            | "Organization:Website"
            | "Observation:BibliographicReferences"
            | "Observation:CelestialReferenceSystem"
            | "Observation:Description"
            | "Observation:GeodeticReferenceSystem"
            | "Observation:Location:Name"
            | "Observation:Object:Name"
            | "Observation:RelatedResources"
            | "Observation:Title"
            | "Instrument:Camera:Name"
            | "Instrument:Filter:Name"
            | "Instrument:Telescope:Name"
            | "Image:GroupId"
            | "Image:SubgroupId"
            | "Processing:Description"
            | "Processing:History" => P::String,
            "Observation:Center:Dec"
            | "Observation:Center:RA"
            | "Observation:Center:X"
            | "Observation:Center:Y"
            | "Observation:Equinox"
            | "Observation:Location:Elevation"
            | "Observation:Location:Latitude"
            | "Observation:Location:Longitude"
            | "Observation:Object:Dec"
            | "Observation:Object:RA" => P::Float64,
            "Observation:Meteorology:AmbientTemperature"
            | "Observation:Meteorology:AtmosphericPressure"
            | "Observation:Meteorology:RelativeHumidity"
            | "Observation:Meteorology:WindDirection"
            | "Observation:Meteorology:WindGust"
            | "Observation:Meteorology:WindSpeed"
            | "Instrument:Camera:Gain"
            | "Instrument:Camera:ReadoutNoise"
            | "Instrument:Camera:Rotation"
            | "Instrument:ExposureTime"
            | "Instrument:Focuser:Position"
            | "Instrument:Sensor:TargetTemperature"
            | "Instrument:Sensor:Temperature"
            | "Instrument:Sensor:XPixelSize"
            | "Instrument:Sensor:YPixelSize"
            | "Instrument:Telescope:Aperture"
            | "Instrument:Telescope:CollectingArea"
            | "Instrument:Telescope:FocalLength" => P::Float32,
            "Instrument:Camera:ISOSpeed"
            | "Instrument:Camera:XBinning"
            | "Instrument:Camera:YBinning" => P::Int32,
            "Observation:Time:End" | "Observation:Time:Start" => P::TimePoint,
            "Image:FrameNumber" => P::UInt32,
            _ => return None,
        })
    }

    /// The types of §11.5.3.7, the `AstrometricSolution:` namespace.
    fn solution_type(rest: &str) -> Option<PropertyType> {
        use PropertyType as P;
        if let Some(model) = rest
            .strip_prefix("DistortionModel:ImageToProjection:")
            .or_else(|| rest.strip_prefix("DistortionModel:ProjectionToImage:"))
        {
            return distortion_type(model);
        }
        Some(match rest {
            "Version"
            | "ProjectionSystem"
            | "CelestialReferenceSystem"
            | "Catalog"
            | "CreatorApplication"
            | "CreatorModule"
            | "CreatorOS" => P::String,
            "ReferenceCelestialCoordinates"
            | "ReferenceImageCoordinates"
            | "ReferenceNativeCoordinates"
            | "CelestialPoleNativeCoordinates"
            | "ControlPoints:Weights" => P::F64Vector,
            "LinearTransformationMatrix"
            | "ProjectiveTransformation:ImageToProjection"
            | "ProjectiveTransformation:ProjectionToImage"
            | "ControlPoints:Celestial"
            | "ControlPoints:Image" => P::F64Matrix,
            "ControlPoints:Rejected" => P::I32Vector,
            "CreationTime" => P::TimePoint,
            _ => return None,
        })
    }

    /// The types of a distortion model's members, under either direction.
    fn distortion_type(member: &str) -> Option<PropertyType> {
        use PropertyType as P;
        let surface = |rest: &str, local: bool| {
            Some(match rest {
                "X:Normalization" | "Y:Normalization" if local => P::F64Matrix,
                "X:Normalization" | "Y:Normalization" => P::F64Vector,
                "X:NodeOffsets" | "Y:NodeOffsets" if local => P::I32Vector,
                "X:Nodes" | "Y:Nodes" => P::F64Matrix,
                "X:Coefficients" | "Y:Coefficients" => P::F64Vector,
                "X:ShapeParameter" | "Y:ShapeParameter" if local => P::F64Vector,
                "X:ShapeParameter" | "Y:ShapeParameter" => P::Float64,
                _ => return None,
            })
        };
        match member {
            "BasisFunction" | "Terms" => Some(P::String),
            "Order" => Some(P::Int32),
            "Polynomial" => Some(P::Boolean),
            "Local:Center" => Some(P::F64Matrix),
            "Local:Radius" => Some(P::F64Vector),
            "Fallback:Threshold" => Some(P::Float64),
            _ => {
                if let Some(rest) = member.strip_prefix("Global:") {
                    surface(rest, false)
                } else if let Some(rest) = member.strip_prefix("Local:") {
                    surface(rest, true)
                } else {
                    surface(member.strip_prefix("Fallback:")?, false)
                }
            }
        }
    }

    /// `[_a-zA-Z][_a-zA-Z0-9]*`, the identifier of §11.5.2 and each segment of §8.4.1.
    fn is_image_id(text: &str) -> bool {
        let mut bytes = text.bytes();
        bytes
            .next()
            .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
            && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
    }

    /// §8.4.1: `[_a-zA-Z][_a-zA-Z0-9]*(:[_a-zA-Z][_a-zA-Z0-9]*)*`.
    fn is_identifier(text: &str) -> bool {
        text.split(':').all(is_image_id)
    }

    /// A canonical version 4 UUID in lower case (§11.5.2): 8-4-4-4-12 lowercase hexadecimal
    /// digits, version digit 4, variant digit 8, 9, a or b.
    fn is_uuid(text: &str) -> bool {
        let bytes = text.as_bytes();
        bytes.len() == 36
            && bytes.iter().enumerate().all(|(at, &b)| match at {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
            })
            && bytes[14] == b'4'
            && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
    }

    // ---------------------------------------------------------------- the header

    /// The generated `Metadata` properties the write writes, in table order. Every value but the
    /// creation time is known here; the opener fixes that one.
    fn generated(unit: XisfUnit<'_>) -> Vec<Generated> {
        let text = |id, type_name, value: Cow<'static, str>| Generated {
            id,
            type_name,
            value: GeneratedValue::Text(value),
        };
        let mut out = vec![
            Generated {
                id: "XISF:CreationTime",
                type_name: "TimePoint",
                value: GeneratedValue::CreationTime,
            },
            text(
                "XISF:CreatorApplication",
                "String",
                Cow::Owned(unit.creator.application.unwrap_or(CREATOR).to_owned()),
            ),
            text("XISF:CreatorModule", "String", Cow::Borrowed(CREATOR)),
        ];
        if let Some(os) = unit.creator.os {
            out.push(text("XISF:CreatorOS", "String", Cow::Owned(os.to_owned())));
        }
        if let Some(c) = unit.coding {
            // Every spelling the unit can use: a block of one-byte samples, or a property
            // block, is stored under the plain name beside shuffled ones.
            let name = codec_name(c.codec);
            let codecs = match c.shuffle {
                true => format!("{name},{name}{}", wire::codec::SHUFFLED),
                false => name.to_owned(),
            };
            out.push(text(COMPRESSION_CODECS, "String", Cow::Owned(codecs)));
            // The level the blocks are coded at, as the plan resolves it.
            let scaled = match (c.codec, super::level(c)) {
                (Codec::Zlib, Some(level)) => Some(1 + 11 * level),
                (Codec::Zstd, Some(level)) => {
                    Some((1.0 + 99.0 * f64::from(level - 1) / 21.0).round() as i32)
                }
                (Codec::Lz4, _) | (_, None) => None,
            };
            if let Some(scaled) = scaled {
                out.push(text(
                    COMPRESSION_LEVEL,
                    "Int32",
                    Cow::Owned(scaled.to_string()),
                ));
            }
        }
        if let Some(digest) = unit.digest {
            out.push(text(
                "XISF:ChecksumAlgorithms",
                "String",
                Cow::Borrowed(checksum_name(digest)),
            ));
        }
        let attached = unit.place.location == BlockLocation::Attachment;
        if unit.place.block_alignment >= 2 && attached {
            out.push(text(
                "XISF:BlockAlignmentSize",
                "UInt16",
                Cow::Owned(unit.place.block_alignment.to_string()),
            ));
        }
        if unit.place.max_inline_block_bytes > 0 && attached {
            out.push(text(
                "XISF:MaxInlineBlockSize",
                "UInt16",
                Cow::Owned(unit.place.max_inline_block_bytes.to_string()),
            ));
        }
        out
    }

    /// The codec's name in a `compression` attribute, before any `+sh`.
    fn codec_name(codec: Codec) -> &'static str {
        match codec {
            Codec::Zlib => wire::codec::ZLIB,
            Codec::Lz4 => wire::codec::LZ4,
            Codec::Zstd => wire::codec::ZSTD,
        }
    }

    /// The digest's algorithm name in a `checksum` attribute.
    fn checksum_name(checksum: Checksum) -> &'static str {
        match checksum {
            Checksum::Sha1 => wire::checksum::SHA1,
            Checksum::Sha256 => wire::checksum::SHA256,
            Checksum::Sha512 => wire::checksum::SHA512,
            Checksum::Sha3_256 => wire::checksum::SHA3_256,
            Checksum::Sha3_512 => wire::checksum::SHA3_512,
        }
    }

    /// The length of a digest's lowercase Base16 text (§10.5).
    fn digest_hex(checksum: Checksum) -> u64 {
        match checksum {
            Checksum::Sha1 => 40,
            Checksum::Sha256 | Checksum::Sha3_256 => 64,
            Checksum::Sha512 | Checksum::Sha3_512 => 128,
        }
    }

    fn encoding(unit: XisfUnit<'_>) -> Encoding {
        match unit.place.location {
            BlockLocation::EmbeddedBase16 => Encoding::Base16,
            _ => Encoding::Base64,
        }
    }

    /// The written properties of one list, each with its value as written.
    fn property_items(written: &[(&Property, bool)], unit: XisfUnit<'_>) -> Vec<PropertyItem> {
        written
            .iter()
            .map(|&(p, comment)| {
                let value = match p.value() {
                    PropertyValue::Bytes(bytes) => {
                        let (stored, coding) = property_block(unit, bytes.as_slice().len() as u64);
                        ItemValue::Block {
                            stored,
                            coding,
                            bytes: bytes.clone(),
                            dimensions: match bytes.dimensions() {
                                BlockDimensions::Vector { length } => Dimensions::Vector(length),
                                BlockDimensions::Matrix { rows, columns } => {
                                    Dimensions::Matrix(rows, columns)
                                }
                                BlockDimensions::Unspecified => Dimensions::None,
                            },
                            big_endian: bytes.byte_order() == ByteOrder::Big,
                        }
                    }
                    _ => ItemValue::Text,
                };
                PropertyItem {
                    property: p.clone(),
                    comment,
                    value,
                }
            })
            .collect()
    }

    /// The block text one list of properties adds to the header.
    fn text_of(items: &[PropertyItem]) -> Text {
        let mut text = Text::default();
        for item in items {
            if let ItemValue::Block { stored, .. } = &item.value {
                let encoded = |e: Encoding| e.text(stored.bytes).unwrap_or(u64::MAX);
                match stored.location {
                    Location::Attachment => {}
                    Location::Inline(e) => text.inline = text.inline.saturating_add(encoded(e)),
                    Location::Embedded(e) => {
                        text.embedded = text.embedded.saturating_add(encoded(e))
                    }
                }
            }
        }
        text
    }

    /// A property block's stored form, and the compression it is stored under: inline when it
    /// is empty or within the threshold, otherwise where `location` puts a pixel block, under
    /// the unshuffled compression of a pixel block.
    fn property_block(unit: XisfUnit<'_>, len: u64) -> (Stored, Option<Compression>) {
        let inline = len == 0 || len <= u64::from(unit.place.max_inline_block_bytes);
        let location = match (inline, unit.place.location) {
            (true, _) => Location::Inline(encoding(unit)),
            (false, BlockLocation::Attachment) => Location::Attachment,
            (false, _) => Location::Embedded(encoding(unit)),
        };
        let coding = unit.coding.filter(|_| len > 0).map(|c| {
            resolve(
                Compression {
                    shuffle: false,
                    ..c
                },
                SampleFormat::U8,
                len,
            )
        });
        (stored(unit, location, len, coding, None), coding)
    }

    fn stored(
        unit: XisfUnit<'_>,
        location: Location,
        bytes: u64,
        coding: Option<Compression>,
        item: Option<u8>,
    ) -> Stored {
        Stored {
            location,
            bytes,
            codec: coding.map(|c| (codec_name(c.codec), c.shuffle, item.filter(|_| c.shuffle))),
            subblock: coding
                .map(|c| subblock(c.subblocks, bytes))
                .filter(|&n| n > 0 && n < bytes),
            checksum: unit.digest.map(|d| (checksum_name(d), digest_hex(d))),
        }
    }

    /// An image's pixel block: attached or embedded, never inline (§11.5).
    fn pixel_block(unit: XisfUnit<'_>, image: &ImageSpec, report: &ImageReport) -> Stored {
        let location = match unit.place.location {
            BlockLocation::Attachment => Location::Attachment,
            _ => Location::Embedded(encoding(unit)),
        };
        let bytes = super::block_bytes(image, report.stored_format);
        let item = report.stored_format.bytes();
        stored(unit, location, bytes, report.compression, Some(item as u8))
    }

    fn image_text(unit: XisfUnit<'_>, image: &ImageSpec, report: &ImageReport) -> ImageText {
        ImageText {
            geometry: (image.width(), image.height(), image.channels()),
            sample_format: wire::spelling(wire::SAMPLE_FORMATS, report.stored_format)
                .unwrap_or_else(|| xisf_name(report.stored_format)),
            bounds: image.bounds.map(|r| (r.lo(), r.hi())),
            color_space: match image.color_space {
                Some(ColorSpace::Gray) | None => None,
                Some(other) => wire::spelling(wire::COLOR_SPACES, other),
            },
            pixel_storage: (image.pixel_storage == Some(PixelStorage::Normal))
                .then(|| wire::spelling(wire::PIXEL_STORAGES, PixelStorage::Normal))
                .flatten(),
            image_type: image.image_type.clone(),
            offset: image.offset.filter(|o| o.to_bits() != 0f64.to_bits()),
            orientation: image
                .orientation
                .clone()
                .filter(|o| *o != Orientation::Identity),
            id: image.id.clone(),
            uuid: image.uuid.clone(),
            big_endian: unit.order == ByteOrder::Big && report.stored_format.bytes() > 1,
        }
    }

    /// `Resolution` and `DisplayFunction`, each where it differs, bit for bit, from the
    /// specification's default.
    fn children(image: &ImageSpec) -> (Option<Resolution>, Option<Box<DisplayParameters>>) {
        let default = Resolution::default();
        let resolution = image.resolution.clone().filter(|r| {
            r.horizontal.to_bits() != default.horizontal.to_bits()
                || r.vertical.to_bits() != default.vertical.to_bits()
                || r.unit != default.unit
        });
        let display = image
            .display_function
            .as_ref()
            .map(display_bits)
            .filter(|bits| *bits != display_bits(&DisplayFunction::default()))
            .map(|bits| {
                let mut parameters = Box::new([[0.0; 4]; 5]);
                for (k, channel) in parameters.iter_mut().enumerate() {
                    for (j, value) in channel.iter_mut().enumerate() {
                        *value = f64::from_bits(bits[4 * k + j]);
                    }
                }
                parameters
            });
        (resolution, display)
    }

    // ---------------------------------------------------------------- steps 5.2, 5.3

    /// Step 5.2 on an XISF target, cases 1 and 2 of its first match.
    fn bounds(i: usize, image: &ImageSpec, report: &ImageReport, lenient: bool) -> Option<Finding> {
        let float = matches!(report.written_format, SampleFormat::F32 | SampleFormat::F64);
        match image.bounds {
            None if float => Some(conformance_attribute(i, "bounds", BOUNDS, lenient)),
            None if image.unusable_source_bounds() => Some(Finding::new(
                Some(i),
                Item::Attribute("bounds"),
                Effect::NotWritten,
                Cause::ValueUnavailable,
                "the source declared a range the reader could not use, and none is stated \
                 since; a reread reports the format's default",
            )),
            _ => None,
        }
    }

    /// Step 5.3 on an XISF target: the other attributes, in declaration order. Text no XML
    /// document holds and a value the reader declines are `Refused`, `TargetFormat`; a value a
    /// specification alone forbids is by `Conformance`.
    fn attributes(i: usize, image: &ImageSpec, lenient: bool, findings: &mut Vec<Finding>) {
        let refused = |name: &'static str, detail: &'static str| {
            Finding::refused(
                Some(i),
                Item::Attribute(name),
                Refusal::TargetFormat,
                detail,
            )
        };
        let rule = |name, rule| conformance_attribute(i, name, rule, lenient);
        let mut push = |finding: Option<Finding>| findings.extend(finding);
        push(match image.color_space {
            Some(ColorSpace::CieLab) => Some(refused("color_space", CIELAB)),
            Some(ColorSpace::Rgb) if image.channels() < 3 => Some(rule("color_space", RGB_FEW)),
            None if image.channels() > 1 => Some(Finding::new(
                Some(i),
                Item::Attribute("color_space"),
                Effect::Note,
                Cause::TargetFormat,
                NO_COLOR_SPACE,
            )),
            _ => None,
        });
        push(image.offset.and_then(|x| {
            if x.is_nan() || x < 0.0 {
                Some(refused("offset", OFFSET))
            } else {
                x.is_infinite().then(|| rule("offset", OFFSET_INFINITE))
            }
        }));
        push(image.orientation.as_ref().and_then(|o| {
            let text = o.as_str();
            if !is_char(text) {
                Some(refused("orientation", ATTRIBUTE_CHAR))
            } else {
                matches!(Orientation::classify(text), Orientation::Other(_))
                    .then(|| rule("orientation", ORIENTATION_SPELLING))
            }
        }));
        push(image.image_type.as_ref().and_then(|t| {
            let text = t.as_str();
            if !is_char(text) {
                Some(refused("image_type", ATTRIBUTE_CHAR))
            } else {
                matches!(ImageType::classify(text), ImageType::Other(_))
                    .then(|| rule("image_type", IMAGE_TYPE_SPELLING))
            }
        }));
        push(image.id.as_deref().and_then(|id| {
            if !is_char(id) {
                Some(refused("id", ATTRIBUTE_CHAR))
            } else {
                (!is_image_id(id)).then(|| rule("id", ID_PATTERN))
            }
        }));
        push(image.uuid.as_deref().and_then(|uuid| {
            if !is_char(uuid) {
                Some(refused("uuid", ATTRIBUTE_CHAR))
            } else {
                (!is_uuid(uuid)).then(|| rule("uuid", UUID))
            }
        }));
        push(image.cfa.as_ref().and_then(|cfa| {
            let pattern = cfa.pattern();
            if !is_char(pattern) || !cfa.name().is_none_or(is_char) {
                return Some(refused("cfa", ATTRIBUTE_CHAR));
            }
            let cells = u64::from(cfa.width()) * u64::from(cfa.height());
            let conforms = cells > 0
                && pattern.len() as u64 == cells
                && pattern.bytes().all(|b| b"0RGBWCMY".contains(&b));
            (!conforms).then(|| rule("cfa", CFA))
        }));
        push(image.resolution.as_ref().and_then(|r| {
            let declined = |v: f64| v.is_nan() || v <= 0.0;
            if declined(r.horizontal) || declined(r.vertical) {
                Some(refused("resolution", RESOLUTION_VALUE))
            } else if !is_char(r.unit.as_str()) {
                Some(refused("resolution", ATTRIBUTE_CHAR))
            } else if matches!(r.unit, ResolutionUnit::Other(_)) {
                Some(rule("resolution", RESOLUTION_UNIT))
            } else {
                (r.horizontal.is_infinite() || r.vertical.is_infinite())
                    .then(|| rule("resolution", RESOLUTION_INFINITE))
            }
        }));
        push(image.display_function.as_ref().and_then(|d| {
            let values = display_bits(d).map(f64::from_bits);
            let spelled = |v: &f64| {
                !v.is_nan()
                    || v.to_bits() == f64::NAN.to_bits()
                    || v.to_bits() == (-f64::NAN).to_bits()
            };
            if !values.iter().all(spelled) {
                Some(refused("display_function", NAN_BITS))
            } else {
                (!values.iter().all(|v| v.is_finite()))
                    .then(|| rule("display_function", DISPLAY_NON_FINITE))
            }
        }));
    }

    // ---------------------------------------------------------------- step 6

    /// The blocks laid out after a header of `bound` bytes, each aligned, in file order: the
    /// distance from the end of the header to the start of the last one, or `None` when a
    /// position or the unit's total does not compute.
    fn walk(bound: u64, sizes: impl Iterator<Item = u64>, unit: XisfUnit<'_>) -> Option<u64> {
        let a = u64::from(unit.place.block_alignment.max(1));
        let end = bound.checked_add(16)?;
        let mut next = end.checked_next_multiple_of(a)?;
        let mut last = next;
        for size in sizes {
            last = next;
            next = next.checked_add(size)?.checked_next_multiple_of(a)?;
        }
        Some(last - end)
    }

    /// What the own reader materializes of one image: a staging row, the whole block when it
    /// holds it whole, one subblock under LZ4.
    fn materialized(
        unit: XisfUnit<'_>,
        image: &ImageSpec,
        report: &ImageReport,
        block: &Stored,
    ) -> u64 {
        let width = u64::from(image.width()) * u64::from(report.stored_format.bytes());
        let row = match image.pixel_storage == Some(PixelStorage::Normal) {
            true => width.saturating_mul(image.channels().into()),
            false => width,
        };
        let s = block.bytes;
        let lz4 = report.compression.filter(|c| c.codec == Codec::Lz4);
        let whole = matches!(block.location, Location::Embedded(_))
            || unit.digest.is_some()
            || report.compression.is_some_and(|c| c.shuffle)
            || lz4.is_some_and(|_| block.subblock.is_none());
        let held = match (whole, lz4) {
            (true, _) => s,
            (false, Some(_)) => block.subblock.unwrap_or(s),
            (false, None) => 0,
        };
        row.max(held)
    }

    fn subblock_count(block: &Stored) -> u64 {
        match (block.codec, block.subblock) {
            (Some(_), Some(n)) => block.bytes.div_ceil(n),
            _ => 1,
        }
    }

    /// The window libzstd 1.6.0 declares for inputs above 256 KiB, by level.
    fn zstd_window(level: i32) -> u64 {
        match level {
            ..=1 => 1 << 19,
            2 => 1 << 20,
            3..=8 => 1 << 21,
            9..=16 => 1 << 22,
            _ => 1 << 23,
        }
    }

    /// The names are literals here: the tables hold the spellings, and this holds the mapping
    /// from each option value to its entry.
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn each_codec_and_digest_is_written_under_its_own_name() {
            for (codec, name) in [
                (Codec::Zlib, "zlib"),
                (Codec::Lz4, "lz4"),
                (Codec::Zstd, "zstd"),
            ] {
                assert_eq!(codec_name(codec), name);
            }
            for (digest, name) in [
                (Checksum::Sha1, "sha-1"),
                (Checksum::Sha256, "sha-256"),
                (Checksum::Sha512, "sha-512"),
                (Checksum::Sha3_256, "sha3-256"),
                (Checksum::Sha3_512, "sha3-512"),
            ] {
                assert_eq!(checksum_name(digest), name);
            }
        }
    }
}

/// The keyword rules of a FITS target: the owned cards, the rule tiers of steps 4a and 5.5,
/// and the layout of every header, through the one layout function `fits/encode.rs` holds.
#[cfg(feature = "fits")]
mod fits_cards {
    use std::collections::HashSet;

    use super::{
        CardForm, CardText, Cause, Conformance, Document, Effect, Finding, FitsCard, FitsHeader,
        FitsLayout, FitsStringPadding, FitsUnit, Formatted, Hdu, HduSize, Headers, ImageReport, On,
        Owned, Rule, Scaling, TABLE_8, dataless_primary, lexed, owned, printable,
    };
    use crate::fits::encode::{COMMENTARY, Card, Layout, Name, Value, is_trimmed, lay_out, real};
    use crate::keyword_text::{
        Declared, Family, comment_text, declared_type, holds_hierarch, is_commentary_name, is_name,
        is_standard, is_value, lex_integer, lex_logical, lex_number, never_written, quoted_content,
        split_value_comment, zero_led,
    };
    use crate::metadata::{Keyword, ValueKind};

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
    const BLANK_UNREAD: &str = "the first BLANK of the header, the one the reader consults, \
         is not an integer it lexes, for which it declines the image (FITS 4.0 §4.4.2.5); not \
         written";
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
        /// The card written at the keyword's place, when `records` is not zero.
        card: Option<FitsCard>,
    }

    impl Judged {
        fn lost(findings: Vec<Finding>) -> Judged {
            Judged {
                findings,
                ..Judged::default()
            }
        }
    }

    /// The name-field fallback of `Lenient`: the reader checks the name field for 0x20 to 0x7E,
    /// trims it and reports it verbatim.
    fn name_field_holds(name: &str) -> bool {
        (1..=8).contains(&name.len())
            && !name.starts_with(' ')
            && !name.ends_with(' ')
            && !matches!(name, "END" | "CONTINUE")
    }

    /// Whether `INHERIT` is the logical `T`, the reader's test.
    fn inherit_t(keyword: &Keyword) -> bool {
        lexed(keyword).and_then(lex_logical) == Some(true)
    }

    impl Hdu {
        /// The mandatory keywords of header step 1, in their mandated order.
        fn mandatory_names(&self) -> Vec<Owned> {
            let mut names = vec![
                if self.primary {
                    Owned::Simple
                } else {
                    Owned::Xtension
                },
                Owned::Bitpix,
                Owned::Naxis,
            ];
            names.extend(
                (1..=self.axes.len()).filter_map(|n| u16::try_from(n).ok().map(Owned::NaxisN)),
            );
            if !self.primary {
                names.extend([Owned::Pcount, Owned::Gcount]);
            }
            names
        }

        /// The card the writer formats itself for `owned`, with no comment (§ Writer-owned
        /// keywords). `None` for a name the writer never formats.
        fn writer_card(&self, owned: Owned, pad: bool) -> Option<FitsCard> {
            let value = match owned {
                Owned::Simple | Owned::Extend => Formatted::Logical(true),
                Owned::Xtension => Formatted::Image,
                Owned::Bitpix => Formatted::Integer(self.bitpix),
                Owned::Naxis => Formatted::Count(self.axes.len() as u64),
                Owned::NaxisN(n) => Formatted::Count(
                    self.axes
                        .get(usize::from(n).saturating_sub(1))
                        .copied()
                        .unwrap_or(1),
                ),
                Owned::Pcount => Formatted::Count(0),
                Owned::Gcount => Formatted::Count(1),
                Owned::Bscale => Formatted::Real(self.pair.0),
                Owned::Bzero => Formatted::Real(self.pair.1),
                Owned::Inherit | Owned::Sum | Owned::End | Owned::Continue => return None,
            };
            Some(FitsCard {
                text: CardText::Formatted {
                    name: owned,
                    value,
                    copy: None,
                },
                form: if owned == Owned::Xtension {
                    CardForm::String
                } else {
                    CardForm::Bare
                },
                hierarch: false,
                comment: false,
                mandatory: Hdu::mandatory(owned),
                pad,
                spans: false,
            })
        }

        /// The fact an agreeing copy states, as the writer spells it: what
        /// [`rendering`](Self::rendering) gives as text.
        fn formatted(&self, owned: Owned, keyword: &Keyword) -> Formatted {
            let text = keyword.value().trim_ascii();
            match owned {
                Owned::Bscale => Formatted::Real(self.pair.0),
                Owned::Bzero => Formatted::Real(self.pair.1),
                Owned::Extend | Owned::Simple | Owned::Inherit => {
                    Formatted::Logical(lex_logical(text) != Some(false))
                }
                _ => Formatted::Integer(lex_integer(text).unwrap_or_default()),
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
        /// The cards in the order they are written.
        cards: Vec<FitsCard>,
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
            out.cards.push(FitsHeader {
                image: None,
                cards: laid.cards,
                records: laid.size.records,
                sums: fits.checksum,
                pad,
            });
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
            out.cards.push(FitsHeader {
                image: Some(i),
                cards: laid.cards,
                records: laid.size.records,
                sums: fits.checksum,
                pad,
            });
        }
        out
    }

    /// The BITPIX of an image's stored format.
    pub(super) fn bitpix(report: &ImageReport) -> i64 {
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
        // The agreeing copies that go to a mandated position, and the cards of header step 3.
        let mut placed: Vec<(Owned, FitsCard)> = Vec::new();
        let mut listed: Vec<FitsCard> = Vec::new();
        let mut judged: Vec<Option<Vec<Finding>>> = Vec::with_capacity(own.len());
        // Whether a `BLANK` is written yet, across the image's keywords and then its guests.
        let mut blank = false;
        for (at, keyword) in own.iter().enumerate() {
            let on = On { scope, at, keyword };
            match owned(keyword) {
                Some(Owned::Inherit) => judged.push(None),
                Some(o) => {
                    let has_card = cards.contains(&o) || hdu.writer_formats(o);
                    let findings = if card_at[at] {
                        let (findings, card) = owned_card(on, o, hdu, lenient, pad);
                        if Hdu::mandatory(o) {
                            placed.push((o, card));
                        } else {
                            // `EXTEND`, `BSCALE` and `BZERO` stay where the list has them.
                            records += 1;
                            open = false;
                            listed.push(card);
                        }
                        findings
                    } else {
                        owned_copy(on, o, hdu.agrees(o, keyword, false), has_card)
                    };
                    judged.push(Some(findings));
                }
                None => {
                    let verdict = judge(on, hdu, lenient, pad, open, blank);
                    if verdict.records > 0 {
                        records += verdict.records;
                        open = verdict.open;
                        blank |= keyword.name() == "BLANK";
                        roworder |= keyword.name() == "ROWORDER";
                    }
                    listed.extend(verdict.card);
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
                    let verdict = judge(on, hdu, lenient, pad, open, blank);
                    if verdict.records > 0 {
                        records += verdict.records;
                        open = verdict.open;
                        blank |= keyword.name() == "BLANK";
                        // The primary's header holds the guests: a `ROWORDER` among them
                        // reaches an extension as the first image's own would.
                        roworder |= keyword.name() == "ROWORDER";
                    }
                    listed.extend(verdict.card);
                    chain_bytes = chain_bytes.max(verdict.chain_bytes);
                    guest_findings.extend(verdict.findings);
                }
            }
        }
        // Header step 2: the cards the writer formats because no copy agrees.
        let mut formatted = Vec::new();
        for o in [Owned::Extend, Owned::Bscale, Owned::Bzero] {
            if hdu.writer_formats(o) && !cards.contains(&o) {
                records += 1;
                formatted.extend(hdu.writer_card(o, pad));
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
            cards: Vec::new(),
        };
        let carry = decide(&laid);
        let mut first = true;
        let mut inherit = None;
        for (at, keyword) in own.iter().enumerate() {
            if owned(keyword) != Some(Owned::Inherit) {
                continue;
            }
            let on = On { scope, at, keyword };
            judged[at] = Some(match carry {
                Carry::Yes if first => {
                    // Directly after the mandatory cards.
                    laid.size.records += 1;
                    let (findings, card) = owned_card(on, Owned::Inherit, hdu, lenient, pad);
                    inherit = Some(card);
                    findings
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
        // Header steps 1 to 3 in order: the mandatory cards, each the agreeing copy where one
        // is the card and the writer's own otherwise; a carried `INHERIT`; the writer's
        // `EXTEND`, `BSCALE` and `BZERO`; the keywords in list order.
        let mut ordered = Vec::new();
        for o in hdu.mandatory_names() {
            match placed.iter().position(|(name, _)| *name == o) {
                Some(at) => ordered.push(placed.swap_remove(at).1),
                None => ordered.extend(hdu.writer_card(o, pad)),
            }
        }
        ordered.extend(inherit);
        ordered.extend(formatted);
        ordered.extend(listed);
        laid.cards = ordered;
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
    fn owned_card(
        on: On<'_>,
        owned: Owned,
        hdu: &Hdu,
        lenient: bool,
        pad: bool,
    ) -> (Vec<Finding>, FitsCard) {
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
        let kept =
            keyword.comment().is_some() && !matches!(comment, Some((Effect::NotWritten, ..)));
        let (form, text) = match owned {
            Owned::Xtension => (
                CardForm::String,
                CardText::Formatted {
                    name: owned,
                    value: Formatted::Image,
                    copy: Some(keyword.clone()),
                },
            ),
            _ if respelled => (
                CardForm::Bare,
                CardText::Formatted {
                    name: owned,
                    value: hdu.formatted(owned, keyword),
                    copy: Some(keyword.clone()),
                },
            ),
            _ => (CardForm::Bare, CardText::Keyword(keyword.clone())),
        };
        let card = FitsCard {
            text,
            form,
            hierarch: false,
            comment: kept,
            mandatory,
            pad,
            spans: false,
        };
        let difference =
            comment.or(respelled.then_some((Effect::Note, Cause::WriterOwned, OWNED_RESPELLED)));
        (on.outcome(difference, nonconforming), card)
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

    /// Whether the `HIERARCH` record of `keyword`'s name cannot hold its value or its comment
    /// where the name-field form holds it.
    fn hierarch_loses(keyword: &Keyword, pad: bool) -> bool {
        let value = if keyword.value_kind() == ValueKind::CharacterString {
            Value::String(keyword.value())
        } else {
            Value::Bare(keyword.value())
        };
        let holds = |name: Name<'_>| {
            let card = |comment| Card {
                name,
                value,
                comment,
                mandatory: false,
                pad,
                spans: true,
            };
            let value = lay_out(&card(None)).is_ok();
            let comment = keyword
                .comment()
                .is_none_or(|text| lay_out(&card(Some(text))).is_ok_and(|l| l.comment));
            (value, comment)
        };
        let (hierarch_value, hierarch_comment) = holds(Name::Hierarch(keyword.name()));
        let (field_value, field_comment) = holds(Name::Field(keyword.name()));
        (field_value && !hierarch_value) || (field_comment && !hierarch_comment)
    }

    /// The rule tiers of a keyword the writer does not own, going to FITS. `blank` says
    /// whether the HDU already writes a `BLANK`: the reader consults the first alone.
    fn judge(on: On<'_>, hdu: &Hdu, lenient: bool, pad: bool, open: bool, blank: bool) -> Judged {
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
        if name == "BLANK" && !blank && lexed(keyword).is_some_and(|v| lex_integer(v).is_none()) {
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

        // The name's form: the field, a `HIERARCH` record, or the name-field fallback, which
        // `Lenient` also takes where the `HIERARCH` record would lose what the field keeps.
        let field = is_name(name);
        let hierarch = !field
            && holds_hierarch(name)
            && !(lenient && name_field_holds(name) && hierarch_loses(keyword, pad));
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
            card: Some(FitsCard {
                text: CardText::Keyword(keyword.clone()),
                form: if string {
                    CardForm::String
                } else {
                    CardForm::Bare
                },
                hierarch,
                comment: layout.comment,
                mandatory: false,
                pad,
                // The layout kept is the one laid out under these spans.
                spans: lenient || strict_spans,
            }),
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
            let kept =
                keyword.comment().is_some() && !matches!(comment, Some((Effect::NotWritten, ..)));
            let difference = match comment {
                Some(lost @ (Effect::NotWritten, ..)) => lost,
                _ => (Effect::Altered, Cause::TargetFormat, VALUED_COMMENTARY),
            };
            return Judged {
                findings: on.outcome(Some(difference), nonconforming),
                records: 1,
                card: Some(FitsCard {
                    text: CardText::Keyword(keyword.clone()),
                    form: if keyword.value_kind() == ValueKind::CharacterString {
                        CardForm::String
                    } else {
                        CardForm::Bare
                    },
                    hierarch: false,
                    comment: kept,
                    mandatory: false,
                    pad,
                    spans: false,
                }),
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
            card: Some(FitsCard {
                text: CardText::Keyword(keyword.clone()),
                form: CardForm::Commentary,
                hierarch: false,
                comment: false,
                mandatory: false,
                pad,
                spans: true,
            }),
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
            card: Some(FitsCard {
                text: CardText::Keyword(on.keyword.clone()),
                form: CardForm::Commentary,
                hierarch: false,
                comment: false,
                mandatory: false,
                pad: false,
                spans: false,
            }),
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
                    conversions: Vec::new(),
                    fits: Vec::new(),
                    xisf: None,
                    settings: plan_of(Vec::new()).settings,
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

    /// The plan owns, per image, the function its conversion runs, and that function's output is
    /// the written format the report states: what the plan states and what runs are one object.
    #[test]
    #[cfg(any(feature = "fits", feature = "xisf"))]
    fn the_plan_owns_each_images_conversion_function() {
        use crate::samples::{SampleSlice, Samples};
        use crate::write::{Conversion, SampleConverter};
        let mut document =
            Document::from(ImageSpec::new(2, 1, 1, SampleFormat::U8).expect("sizes"));
        document.push(ImageSpec::new(2, 1, 1, SampleFormat::U16).expect("sizes"));
        let target = if cfg!(feature = "fits") {
            Format::Fits
        } else {
            Format::Xisf
        };
        let options = WriteOptions::new(target).with_sample_converter(SampleConverter::new(
            "double",
            |image, _| match image.sample_format() {
                SampleFormat::U8 => Conversion::map(|v: u8| f64::from(v) * 2.0),
                _ => Conversion::unchanged(),
            },
        ));
        let plan = options.plan(&document);
        assert_eq!(plan.conversions.len(), 2);
        let function = plan.conversions[0].as_ref().expect("converted");
        assert!(plan.conversions[1].is_none());
        assert_eq!(function.input(), plan.report.images[0].supplied_format);
        assert_eq!(function.output(), plan.report.images[0].written_format);
        let mut out = Samples::F64(Vec::new());
        assert!(function.convert(SampleSlice::U8(&[1, 255]), &mut out));
        assert_eq!(out, Samples::F64(vec![2.0, 510.0]));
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

    /// Where `Auto` picks the subblock size and count, it picks values the default `Limits`
    /// admit: through 32 GiB of block, shuffled or not, every subblock is within 2^30 bytes,
    /// the count within `subblock_count`, and the `subblocks` text at its widest within
    /// `attribute_value_bytes`. Past 32 GiB the count is the data's doing.
    #[test]
    fn auto_picks_a_split_the_default_limits_admit() {
        let limits = Limits::default();
        let edges = [1, 4 << 20, (4 << 20) + 1, 1 << 30, (1 << 30) + 1];
        let past_16 = [16 << 30, (16 << 30) + 1, (24 << 30) + 7, 32 << 30];
        for shuffled in [false, true] {
            for bytes in edges.into_iter().chain(past_16) {
                let what = format!("{bytes} bytes, shuffled {shuffled}");
                let n = subblock(resolve_subblocks(Subblocks::Auto, shuffled, bytes), bytes);
                let count = bytes.div_ceil(n);
                assert!(n <= u64::from(MAX_SUBBLOCK), "{what}: {n}");
                assert!(count <= u64::from(limits.subblock_count), "{what}: {count}");
                // `c,u` pairs at their widest, `c` as wide as `u`, joined by colons.
                let text = count * (2 * n.to_string().len() as u64 + 2) - 1;
                assert!(text <= limits.attribute_value_bytes, "{what}: {text}");
            }
        }
    }

    /// No subblock is larger than 2^30 bytes: the plan records a block of 2^30 bytes whole,
    /// and under `Whole`, shuffled or not, a block two bytes longer cut at 2^30.
    #[cfg(feature = "xisf")]
    #[test]
    fn a_block_past_2_30_bytes_is_cut_at_2_30() {
        for shuffle in [false, true] {
            for (width, want) in [(1u32 << 29, None), ((1 << 29) + 1, Some(1u64 << 30))] {
                let spec = ImageSpec::new(width, 1, 1, SampleFormat::U16).expect("sizes");
                let compression = Compression::new(Codec::Zlib)
                    .with_shuffle(shuffle)
                    .with_subblocks(Subblocks::Whole);
                let plan = WriteOptions::new(Format::Xisf)
                    .with_compression(compression)
                    .plan(&Document::from(spec));
                let header = plan.xisf.as_ref().expect("an XISF header");
                let block = &header.images[0].block;
                assert_eq!(block.subblock, want, "{width} samples, shuffle {shuffle}");
            }
        }
    }

    // ---------------------------------------------------------------- residency

    #[cfg(any(feature = "fits", feature = "xisf"))]
    const R: u64 = RUN_BUFFER;
    /// A FITS header of these documents, under 36 records, one block held while it is laid out,
    /// and the writer's state beside it.
    #[cfg(feature = "fits")]
    const H: u64 = FITS_BLOCK + WRITER_STATE;
    #[cfg(any(feature = "fits", feature = "xisf"))]
    const SINKS: [SinkKind; 2] = [SinkKind::Seekable, SinkKind::Sequential];
    #[cfg(any(feature = "fits", feature = "xisf"))]
    const SUPPLIES: [Supply; 2] = [Supply::Whole, Supply::Runs];

    fn spec(width: u32, height: u32, channels: u32) -> ImageSpec {
        ImageSpec::new(width, height, channels, SampleFormat::U16).expect("sizes")
    }

    /// Two images, of `S` 30 and 96 bytes: `ΣS` is 126.
    #[cfg(any(feature = "fits", feature = "xisf"))]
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

    /// `H` of an XISF plan: the header's upper bound, `F + 20n`, which § Streaming and memory
    /// counts whole, the preamble it is allocated with, and the writer's state beside it.
    #[cfg(feature = "xisf")]
    fn h(options: &WriteOptions, document: &Document) -> u64 {
        let plan = super::plan(options, document);
        assert!(plan.unit.header > 0);
        plan.unit.header
            + XISF_PREAMBLE
            + WRITER_STATE
            + WRITER_STATE_PER_IMAGE * document.images().len() as u64
    }

    #[cfg(any(feature = "fits", feature = "xisf"))]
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

    #[cfg(feature = "xisf")]
    fn e(codec: Codec) -> u64 {
        encoder_state(resolve(Compression::new(codec), SampleFormat::U16, 1))
    }

    #[cfg(feature = "fits")]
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

    #[cfg(feature = "xisf")]
    #[test]
    fn plain_and_checksummed_xisf() {
        let document = two_images();
        let plain = WriteOptions::new(Format::Xisf);
        let hp = h(&plain, &document);
        every(&plain, &document, Residency::Streaming { bytes: R + hp });
        let summed = plain.clone().with_checksum(Checksum::Sha1);
        let hs = h(&summed, &document);
        for supply in SUPPLIES {
            assert_eq!(
                residency(&summed, &document, SinkKind::Seekable, supply),
                Residency::Streaming { bytes: R + hs }
            );
            assert_eq!(
                residency(&summed, &document, SinkKind::Sequential, supply),
                Residency::Unit {
                    bytes: R + 126 + hs
                }
            );
        }
    }

    /// The header reservation of a unit whose header is written last on a seekable sink holds
    /// the zero bytes to the first block, and those are counted at their longest, one fewer
    /// than the alignment; no other configuration allocates a gap. Aligned at 65,535 a plan
    /// costs what it costs unaligned, its header's own growth aside, and 65,534 bytes more
    /// exactly when it reserves.
    #[cfg(feature = "xisf")]
    #[test]
    fn an_aligned_reservation_counts_its_gap() {
        let document = two_images();
        let plain = WriteOptions::new(Format::Xisf);
        let lz4 = plain.clone().with_compression(Compression::new(Codec::Lz4));
        let summed = plain.clone().with_checksum(Checksum::Sha1);
        for (what, options, reserves) in [
            ("plain", plain, false),
            ("lz4", lz4, true),
            ("checksum", summed, true),
        ] {
            let aligned = options.clone().with_block_alignment(u16::MAX);
            let grown = h(&aligned, &document) - h(&options, &document);
            for sink in SINKS {
                for supply in SUPPLIES {
                    let gap = match reserves && sink == SinkKind::Seekable {
                        true => u64::from(u16::MAX) - 1,
                        false => 0,
                    };
                    assert_eq!(
                        residency(&aligned, &document, sink, supply).bytes(),
                        residency(&options, &document, sink, supply).bytes() + grown + gap,
                        "{what} {sink:?} {supply:?}"
                    );
                }
            }
        }
    }

    #[cfg(feature = "xisf")]
    fn compressed(compression: Compression) -> WriteOptions {
        WriteOptions::new(Format::Xisf).with_compression(compression)
    }

    /// The shuffle's item size is the stored sample's width, 2, 4 or 8, under `Planar` and
    /// `Normal` storage alike, and no shuffle at all for a one-byte sample: the item size the
    /// `compression` attribute is rendered from.
    #[cfg(feature = "xisf")]
    #[test]
    fn the_shuffle_item_is_the_sample_width_in_either_storage() {
        let options = compressed(Compression::new(Codec::Lz4).with_shuffle(true));
        let formats = [
            (SampleFormat::U8, None),
            (SampleFormat::U16, Some(2)),
            (SampleFormat::I16, Some(2)),
            (SampleFormat::U32, Some(4)),
            (SampleFormat::F32, Some(4)),
            (SampleFormat::U64, Some(8)),
            (SampleFormat::F64, Some(8)),
        ];
        for storage in [PixelStorage::Planar, PixelStorage::Normal] {
            for (format, item) in formats {
                let mut spec = ImageSpec::new(3, 2, 3, format).expect("sizes");
                spec.pixel_storage = Some(storage);
                spec.bounds = SampleRange::new(0.0, 1.0);
                if format == SampleFormat::I16 {
                    spec = spec.with_fits_scaling(1.0, 32768.0).expect("the pair");
                }
                let plan = options
                    .clone()
                    .with_conformance(Conformance::Lenient)
                    .plan(&Document::from(spec));
                assert!(!plan.is_refused(), "{}", plan.report());
                let header = plan.xisf.as_ref().expect("an XISF header");
                let block = &header.images[0].block;
                let want = item.map(|i| (crate::xisf::wire::codec::LZ4, true, Some(i)));
                let want = want.unwrap_or((crate::xisf::wire::codec::LZ4, false, None));
                assert_eq!(block.codec, Some(want), "{format:?} under {storage:?}");
            }
        }
    }

    #[cfg(feature = "xisf")]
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
            let h = h(&options, &document);
            for supply in SUPPLIES {
                assert_eq!(
                    residency(&options, &document, SinkKind::Seekable, supply),
                    Residency::Image {
                        bytes: 96 + 96 + ez + h
                    },
                    "{subblocks:?} {supply:?}"
                );
                assert_eq!(
                    residency(&options, &document, SinkKind::Sequential, supply),
                    Residency::Unit {
                        bytes: 126 + 96 + ez + h
                    },
                    "{subblocks:?} {supply:?}"
                );
            }
        }
    }

    /// `B(n)` for zstd is libzstd's own bound, `ZSTD_COMPRESSBOUND`, about `n + n/256`: the
    /// figures are those `zstd_safe::compress_bound` returns for libzstd 1.6.0, below and above
    /// the 128 KiB at which its small-input margin ends, and at the sizes a subblock takes.
    #[test]
    fn the_zstd_output_buffer_is_libzstds_bound() {
        for (n, bound) in [
            (0u64, 64u64),
            (1, 64),
            (7, 70),
            (1000, 1066),
            (131_071, 131_582),
            (131_072, 131_584),
            (1 << 20, 1_052_672),
            (4 << 20, 4_210_688),
            (9 << 20, 9_474_048),
        ] {
            assert_eq!(output_buffer(Codec::Zstd, n), bound, "{n}");
        }
    }

    #[cfg(feature = "xisf")]
    #[test]
    fn shuffled_split_streams_a_whole_image_to_a_seekable_sink() {
        let document = two_images();
        let options = compressed(
            Compression::new(Codec::Lz4)
                .with_shuffle(true)
                .with_subblocks(Subblocks::Bytes(8)),
        );
        let coder = 8 + output_buffer(Codec::Lz4, 8) + e(Codec::Lz4) + h(&options, &document);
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

    #[cfg(feature = "xisf")]
    #[test]
    fn unshuffled_blocks() {
        let document = two_images();
        let ez = e(Codec::Zlib);
        for subblocks in [Subblocks::Auto, Subblocks::Bytes(8)] {
            let options = compressed(Compression::new(Codec::Zlib).with_subblocks(subblocks));
            // `Auto` splits at 4 MiB, so these images are one subblock each: `n` is `S`.
            let n = if subblocks == Subblocks::Auto { 96 } else { 8 };
            let h = h(&options, &document);
            for supply in SUPPLIES {
                assert_eq!(
                    residency(&options, &document, SinkKind::Seekable, supply),
                    Residency::Streaming {
                        bytes: n + n + ez + h
                    },
                    "{subblocks:?}"
                );
                assert_eq!(
                    residency(&options, &document, SinkKind::Sequential, supply),
                    Residency::Unit {
                        bytes: 126 + n + n + ez + h
                    },
                    "{subblocks:?}"
                );
            }
        }
        let whole = compressed(Compression::new(Codec::Zlib).with_subblocks(Subblocks::Whole));
        let h = h(&whole, &document);
        for supply in SUPPLIES {
            assert_eq!(
                residency(&whole, &document, SinkKind::Seekable, supply),
                Residency::Image {
                    bytes: 96 + 96 + ez + h
                }
            );
            assert_eq!(
                residency(&whole, &document, SinkKind::Sequential, supply),
                Residency::Unit {
                    bytes: 126 + 96 + ez + h
                }
            );
        }
    }

    /// An embedded unit is held on every sink and costs the `Sequential` column of a held
    /// unit, every stored block kept to `finish` and also in the header as text: `4 ⌈S/3⌉` in
    /// Base64, `2 S` in Base16.
    #[cfg(feature = "xisf")]
    #[test]
    fn embedded_blocks_are_header_text_in_a_held_unit() {
        let document = two_images();
        let base64 = 4 * 10 + 4 * 32;
        let base16 = 2 * 126;
        let plain = WriteOptions::new(Format::Xisf);
        // `H` is the whole header's bound, so it holds each block's text beside the markup an
        // attached unit has.
        let held = |options: &WriteOptions, document: &Document, text: u64, kept: u64| {
            let header = h(options, document);
            assert!(header >= h(&plain, document) + text, "{header}");
            every(
                options,
                document,
                Residency::Unit {
                    bytes: R + kept + header,
                },
            );
        };
        let base64_unit = plain.clone().with_location(BlockLocation::EmbeddedBase64);
        held(&base64_unit, &document, base64, 126);
        let base16_unit = plain.clone().with_location(BlockLocation::EmbeddedBase16);
        held(&base16_unit, &document, base16, 126);
        let summed = base64_unit.clone().with_checksum(Checksum::Sha256);
        held(&summed, &document, base64, 126);
        // Base64 rounds up to whole groups of three bytes: 14 bytes are 20 characters.
        let odd = Document::from(spec(7, 1, 1));
        held(&base64_unit, &odd, 20, 14);
    }

    /// FITS stores channels as planes; one channel has one order.
    #[cfg(feature = "fits")]
    #[test]
    fn fits_runs_in_an_order_the_storage_does_not_have_are_accumulated() {
        let s = 96;
        let fits = WriteOptions::new(Format::Fits);
        let interleaved = Document::from(spec(4, 4, 3).with_feed_order(FeedOrder::RowInterleaved));
        assert_eq!(
            residency(&fits, &interleaved, SinkKind::Seekable, Supply::Runs),
            Residency::Image { bytes: R + s + H },
            "a planar target fed rows"
        );
        assert_eq!(
            residency(&fits, &interleaved, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming { bytes: R + H }
        );
        let gray = Document::from(spec(4, 4, 1).with_feed_order(FeedOrder::RowInterleaved));
        assert_eq!(
            residency(&fits, &gray, SinkKind::Seekable, Supply::Runs),
            Residency::Streaming { bytes: R + H }
        );
    }

    /// XISF stores `Normal` channels interleaved.
    #[cfg(feature = "xisf")]
    #[test]
    fn xisf_runs_in_an_order_the_storage_does_not_have_are_accumulated() {
        let s = 96;
        let xisf = WriteOptions::new(Format::Xisf);
        let mut normal = spec(4, 4, 3);
        normal.pixel_storage = Some(PixelStorage::Normal);
        let planar_feed = Document::from(normal.clone());
        assert_eq!(
            residency(&xisf, &planar_feed, SinkKind::Seekable, Supply::Runs),
            Residency::Image {
                bytes: R + s + h(&xisf, &planar_feed)
            },
            "Normal storage fed planes"
        );
        let row_feed = Document::from(normal.with_feed_order(FeedOrder::RowInterleaved));
        for supply in SUPPLIES {
            assert_eq!(
                residency(&xisf, &row_feed, SinkKind::Seekable, supply),
                Residency::Streaming {
                    bytes: R + 4 * 3 * 2 + h(&xisf, &row_feed)
                },
                "Normal storage fed rows holds one row of every channel"
            );
        }
    }

    /// A converter's pieces arrive a channel at a time, so a converted image in `Normal` storage
    /// supplied whole is accumulated though its rows arrive in the storage's order under runs,
    /// where a row of every channel is all that is held.
    #[cfg(feature = "xisf")]
    #[test]
    fn xisf_a_converted_normal_image_supplied_whole_is_accumulated_whatever_its_feed() {
        let s = 96;
        let set = SampleConverter::new("set", |_, _| crate::Conversion::map(|v: u16| v | 1));
        let xisf = WriteOptions::new(Format::Xisf).with_sample_converter(set);
        let mut normal = spec(4, 4, 3).with_feed_order(FeedOrder::RowInterleaved);
        normal.pixel_storage = Some(PixelStorage::Normal);
        let document = Document::from(normal);
        let base = R + CONVERSION_SCRATCH + h(&xisf, &document);
        for sink in SINKS {
            assert_eq!(
                residency(&xisf, &document, sink, Supply::Whole),
                Residency::Image {
                    bytes: base + 4 * 3 * 2 + s
                },
                "{sink:?}, supplied whole"
            );
        }
    }

    #[cfg(feature = "xisf")]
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

    /// Property blocks: under a codec each is compressed from the description into one output
    /// buffer, `B(n)` of the largest, and its stored form is kept, an attached one by a held unit
    /// and an inline one for the header written last; without one every block is the
    /// description's own bytes, and is not counted. An inline one is header text.
    #[cfg(feature = "xisf")]
    #[test]
    fn property_blocks_in_the_residency() {
        let mut document = two_images();
        with_block(&mut document, 1000);
        let ez = e(Codec::Zlib);
        let zlib = compressed(Compression::new(Codec::Zlib));
        assert_eq!(
            residency(&zlib, &document, SinkKind::Sequential, Supply::Whole),
            Residency::Unit {
                bytes: 126 + 1000 + (1000 + ez) + h(&zlib, &document)
            },
            "the property block is held, and its output buffer is the largest"
        );
        assert_eq!(
            residency(&zlib, &document, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming {
                bytes: (1000 + ez) + h(&zlib, &document)
            },
            "a unit not held writes the stored form from the output buffer"
        );
        let inline = zlib.clone().with_max_inline_block_bytes(1000);
        assert_eq!(
            residency(&inline, &document, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming {
                bytes: 1000 + (1000 + ez) + h(&inline, &document)
            },
            "an inline block's stored form waits for the header"
        );
        let summed = WriteOptions::new(Format::Xisf).with_checksum(Checksum::Sha1);
        assert_eq!(
            residency(&summed, &document, SinkKind::Sequential, Supply::Whole),
            Residency::Unit {
                bytes: R + 126 + h(&summed, &document)
            },
            "without a codec a held property block is the description's bytes"
        );
        let plain = WriteOptions::new(Format::Xisf);
        let hp = h(&plain, &document);
        assert_eq!(
            residency(&plain, &document, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming { bytes: R + hp },
            "an attached block is written from the description"
        );
        let inline = plain.with_max_inline_block_bytes(1000);
        let hi = h(&inline, &document);
        assert!(
            hi >= hp + 4 * 334,
            "the inline block's text is in the header"
        );
        assert_eq!(
            residency(&inline, &document, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming { bytes: R + hi }
        );
    }

    /// An empty property block is inline and empty whatever `location` says: it adds no
    /// attachment, so the header bound grows by its element alone (no `20` for a position), and
    /// the opener stores no block for it.
    #[cfg(feature = "xisf")]
    #[test]
    fn an_empty_property_block_is_never_an_attachment_in_the_residency() {
        let without = two_images();
        let mut with = two_images();
        with_block(&mut with, 0);
        let options = WriteOptions::new(Format::Xisf).with_max_inline_block_bytes(0);
        let grown = h(&options, &with) - h(&options, &without);
        // The same property with one byte, inline by the threshold: the empty form is its text
        // less the one byte's Base64.
        let mut one = two_images();
        with_block(&mut one, 1);
        let threshold = options.clone().with_max_inline_block_bytes(1);
        let noted = h(&threshold, &without);
        assert_eq!(
            grown + 4,
            h(&threshold, &one) - noted,
            "no position, no attachment"
        );
        assert_eq!(
            residency(&options, &with, SinkKind::Seekable, Supply::Whole),
            Residency::Streaming {
                bytes: residency(&options, &without, SinkKind::Seekable, Supply::Whole).bytes()
                    + grown
            }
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
