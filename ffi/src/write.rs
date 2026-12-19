//! Writing: options and converters, the plan and its report, sinks and the writer.

use crate::document::{af_document, af_image};
use crate::read::{io_result, no_item, seek_arguments, transferred};
use crate::types::*;
use astroframe::{
    self as core, Compression, Conversion, ConvertContext, Error, ImageSpec, Sample,
    SampleConverter, SampleObserver, SampleRun, Subject, WriteOptions, WritePlan, WriteReport,
    Writer,
};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::time::{Duration, UNIX_EPOCH};

// ---------------------------------------------------------------------------- settings

#[repr(u32)]
pub enum af_conformance {
    Strict = 1,
    Lenient = 2,
}
enum_map!(af_conformance, core::Conformance, [Strict, Lenient]);

#[repr(u32)]
pub enum af_codec {
    Zlib = 1,
    Lz4 = 2,
    Zstd = 3,
}
enum_map!(af_codec, core::Codec, [Zlib, Lz4, Zstd]);

#[repr(u32)]
pub enum af_checksum {
    Sha1 = 1,
    Sha256 = 2,
    Sha512 = 3,
    Sha3_256 = 4,
    Sha3_512 = 5,
}
enum_map!(
    af_checksum,
    core::Checksum,
    [Sha1, Sha256, Sha512, Sha3_256, Sha3_512]
);

#[repr(u32)]
pub enum af_block_location {
    Attachment = 1,
    EmbeddedBase64 = 2,
    EmbeddedBase16 = 3,
}
enum_map!(
    af_block_location,
    core::BlockLocation,
    [Attachment, EmbeddedBase64, EmbeddedBase16]
);

#[repr(u32)]
pub enum af_fits_layout {
    Derived = 1,
    PrimaryImage = 2,
    Extensions = 3,
}
enum_map!(
    af_fits_layout,
    core::FitsLayout,
    [Derived, PrimaryImage, Extensions]
);

#[repr(u32)]
pub enum af_fits_string_padding {
    Eight = 1,
    Natural = 2,
}
enum_map!(
    af_fits_string_padding,
    core::FitsStringPadding,
    [Eight, Natural]
);

/// How a compressed block is cut.
#[repr(u32)]
pub enum af_subblocks {
    Auto = 0,
    Whole = 1,
    /// `subblock_bytes` each.
    Bytes = 2,
}

/// How the pixel blocks of an XISF file are compressed.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct af_compression {
    /// `af_codec`, 0 for none.
    pub codec: u32,
    pub shuffle: bool,
    /// False for the codec's default level.
    pub has_level: bool,
    pub level: i32,
    /// `af_subblocks`.
    pub subblocks: u32,
    pub subblock_bytes: u32,
}

impl af_compression {
    fn new(c: Option<Compression>) -> af_compression {
        let (subblocks, subblock_bytes) = match c.map(|c| c.subblocks) {
            Some(core::Subblocks::Whole) => (af_subblocks::Whole as u32, 0),
            Some(core::Subblocks::Bytes(n)) => (af_subblocks::Bytes as u32, n),
            _ => (af_subblocks::Auto as u32, 0),
        };
        af_compression {
            codec: af_codec::opt(c.map(|c| c.codec)),
            shuffle: c.is_some_and(|c| c.shuffle),
            has_level: c.is_some_and(|c| c.level.is_some()),
            level: c.and_then(|c| c.level).unwrap_or(0),
            subblocks,
            subblock_bytes,
        }
    }

    fn core(&self) -> Result<Option<Compression>, Error> {
        let Some(codec) = af_codec::core_opt(self.codec)? else {
            return Ok(None);
        };
        let mut compression = Compression::new(codec)
            .with_shuffle(self.shuffle)
            .with_subblocks(match self.subblocks {
                n if n == af_subblocks::Auto as u32 => core::Subblocks::Auto,
                n if n == af_subblocks::Whole as u32 => core::Subblocks::Whole,
                n if n == af_subblocks::Bytes as u32 => core::Subblocks::Bytes(self.subblock_bytes),
                n => {
                    return Err(Error::InvalidRequest(format!(
                        "{n} is not a value of af_subblocks"
                    )));
                }
            });
        compression.level = self.has_level.then_some(self.level);
        Ok(Some(compression))
    }
}

/// How a file is written. Start from `af_write_settings_default`.
#[repr(C)]
pub struct af_write_settings {
    /// `af_format`.
    pub format: u32,
    /// `af_conformance`.
    pub conformance: u32,
    pub limits: af_limits,
    pub compression: af_compression,
    /// `af_checksum`, 0 for none.
    pub checksum: u32,
    /// `af_byte_order`.
    pub byte_order: u32,
    /// `af_block_location`.
    pub location: u32,
    pub block_alignment: u16,
    pub max_inline_block_bytes: u16,
    /// Absent for the library's name.
    pub creator_application: af_str,
    pub creator_os: af_str,
    /// False has the writer read the clock.
    pub has_creation_time: bool,
    /// Seconds since 1970-01-01 UTC.
    pub creation_time_seconds: i64,
    pub creation_time_nanoseconds: u32,
    /// `af_fits_layout`.
    pub fits_layout: u32,
    /// `af_fits_string_padding`.
    pub fits_string_padding: u32,
    pub fits_checksum: bool,
}

/// The defaults of a write to an `af_format`.
#[unsafe(no_mangle)]
pub extern "C" fn af_write_settings_default(format: u32) -> af_write_settings {
    // An unknown format is kept, and `af_options_new` refuses it.
    let o = WriteOptions::new(af_format::core(format).unwrap_or(core::Format::Fits));
    af_write_settings {
        format,
        conformance: af_conformance::code(o.conformance),
        limits: af_limits::new(&o.limits),
        compression: af_compression::new(o.compression),
        checksum: af_checksum::opt(o.checksum),
        byte_order: af_byte_order::code(o.byte_order),
        location: af_block_location::code(o.location),
        block_alignment: o.block_alignment,
        max_inline_block_bytes: o.max_inline_block_bytes,
        creator_application: af_str::NONE,
        creator_os: af_str::NONE,
        has_creation_time: false,
        creation_time_seconds: 0,
        creation_time_nanoseconds: 0,
        fits_layout: af_fits_layout::code(o.fits_layout),
        fits_string_padding: af_fits_string_padding::code(o.fits_string_padding),
        fits_checksum: o.fits_checksum,
    }
}

/// Settings and converters, for any number of plans.
pub struct af_options;
handle!(af_options => WriteOptions);

/// Options with no converter. The strings of `settings` are copied.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_options_new(
    settings: *const af_write_settings,
    out: *mut *mut af_options,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let s = settings.as_ref().ok_or_else(null)?;
        let mut o = WriteOptions::new(af_format::core(s.format)?);
        o.conformance = af_conformance::core(s.conformance)?;
        o.limits = s.limits.core();
        o.compression = s.compression.core()?;
        o.checksum = af_checksum::core_opt(s.checksum)?;
        o.byte_order = af_byte_order::core(s.byte_order)?;
        o.location = af_block_location::core(s.location)?;
        o.block_alignment = s.block_alignment;
        o.max_inline_block_bytes = s.max_inline_block_bytes;
        o.creator_application = s.creator_application.text()?.map(str::to_owned);
        o.creator_os = s.creator_os.text()?.map(str::to_owned);
        if s.has_creation_time {
            let seconds = Duration::from_secs(s.creation_time_seconds.unsigned_abs());
            let whole = if s.creation_time_seconds < 0 {
                UNIX_EPOCH.checked_sub(seconds)
            } else {
                UNIX_EPOCH.checked_add(seconds)
            };
            let nanos = Duration::from_nanos(u64::from(s.creation_time_nanoseconds));
            let time = whole.and_then(|t| t.checked_add(nanos));
            o.creation_time = Some(time.ok_or_else(|| {
                Error::InvalidRequest("the creation time is out of range".to_owned())
            })?);
        }
        o.fits_layout = af_fits_layout::core(s.fits_layout)?;
        o.fits_string_padding = af_fits_string_padding::core(s.fits_string_padding)?;
        o.fits_checksum = s.fits_checksum;
        give(out, o)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_options_free(options: *mut af_options) {
    unsafe { free(options) }
}

/// Edits the plan's own copy of a document for a target `af_format`.
pub type af_convert_metadata =
    Option<unsafe extern "C" fn(context: *mut c_void, document: *mut af_document, target: u32)>;

/// Attach a metadata converter, whose changes are reported under `name`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_options_add_metadata_converter(
    options: *mut af_options,
    name: af_str,
    convert: af_convert_metadata,
    context: *mut c_void,
    destroy: Option<unsafe extern "C" fn(context: *mut c_void)>,
    error: *mut *mut af_error,
) -> af_status {
    let context = Context::new(context, destroy);
    guard(error, || {
        let options = unsafe { get_mut(options) }?;
        let name = unsafe { name.required() }?;
        let convert = convert.ok_or_else(null)?;
        *options = options
            .clone()
            .with_metadata_converter(name, move |document, at| unsafe {
                let document = borrow_mut(document);
                convert(context.get(), document, af_format::code(at.target()));
            });
        Ok(())
    })
}

/// The library's sample converters.
#[repr(u32)]
pub enum af_builtin_converter {
    /// Integers to `f32` in 0..1.
    Normalize = 1,
    PhysicalF32 = 2,
    PhysicalF64 = 3,
}

/// Attach one of the library's converters, `where_refused` limiting it to images the target
/// cannot hold otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_options_add_builtin_converter(
    options: *mut af_options,
    converter: u32,
    where_refused: bool,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        let converter = match converter {
            n if n == af_builtin_converter::Normalize as u32 => SampleConverter::normalize(),
            n if n == af_builtin_converter::PhysicalF32 as u32 => SampleConverter::physical_f32(),
            n if n == af_builtin_converter::PhysicalF64 as u32 => SampleConverter::physical_f64(),
            n => {
                return Err(Error::InvalidRequest(format!(
                    "{n} is not a value of af_builtin_converter"
                )));
            }
        };
        attach(unsafe { get_mut(options) }?, converter, where_refused);
        Ok(())
    })
}

fn attach(options: &mut WriteOptions, converter: SampleConverter, where_refused: bool) {
    let converter = if where_refused {
        converter.where_refused()
    } else {
        converter
    };
    *options = options.clone().with_sample_converter(converter);
}

/// What a sample converter answers for one image. Untouched, it means unchanged.
pub struct af_conversion;
handle!(af_conversion => Conversion);

/// Answers for one image, through the `af_conversion_` functions.
pub type af_prepare_conversion = Option<
    unsafe extern "C" fn(
        context: *mut c_void,
        image: *const af_image,
        target: u32,
        answer: *mut af_conversion,
    ),
>;

/// Attach a sample converter. `where_refused` has it asked only about images the target cannot hold
/// as they are.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_options_add_sample_converter(
    options: *mut af_options,
    name: af_str,
    prepare: af_prepare_conversion,
    context: *mut c_void,
    destroy: Option<unsafe extern "C" fn(context: *mut c_void)>,
    where_refused: bool,
    error: *mut *mut af_error,
) -> af_status {
    let context = Context::new(context, destroy);
    guard(error, || {
        let options = unsafe { get_mut(options) }?;
        let name = unsafe { name.required() }?;
        let prepare = prepare.ok_or_else(null)?;
        let converter =
            SampleConverter::new(name, move |image: &ImageSpec, at: &ConvertContext| {
                let mut answer = Conversion::unchanged();
                unsafe {
                    prepare(
                        context.get(),
                        borrow(image),
                        af_format::code(at.target()),
                        borrow_mut(&mut answer),
                    );
                }
                answer
            });
        attach(options, converter, where_refused);
        Ok(())
    })
}

/// Converts one sample. Called once per sample, from the writing thread.
pub type af_map_sample =
    Option<unsafe extern "C" fn(context: *mut c_void, input: *const c_void, output: *mut c_void)>;

/// Convert every sample from one `af_sample_format` to another with `map`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_conversion_map(
    answer: *mut af_conversion,
    input: u32,
    output: u32,
    map: af_map_sample,
    context: *mut c_void,
    destroy: Option<unsafe extern "C" fn(context: *mut c_void)>,
    error: *mut *mut af_error,
) -> af_status {
    fn typed<I: Sample, O: Sample>(
        map: unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void),
        context: Context,
    ) -> Conversion {
        Conversion::map(move |input: I| -> O {
            // SAFETY: every sample type is a plain number, for which zero is a value.
            let mut output: O = unsafe { std::mem::zeroed() };
            unsafe {
                map(
                    context.get(),
                    std::ptr::from_ref(&input).cast(),
                    std::ptr::from_mut(&mut output).cast(),
                );
            }
            output
        })
    }
    let context = Context::new(context, destroy);
    guard(error, || {
        let answer = unsafe { get_mut(answer) }?;
        let map = map.ok_or_else(null)?;
        *answer = by_format!(input, I => by_format!(output, O => typed::<I, O>(map, context)));
        Ok(())
    })
}

/// Convert every sample by looking it up in `table`, which is copied: its format is the written
/// one, and it holds an entry for each value of `input`, from the least to the greatest. `input`
/// is `U8` (256 entries), `U16` or `I16` (65536 entries).
///
/// The form for a caller whose functions are slow to call: no call is made while writing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_conversion_map_table(
    answer: *mut af_conversion,
    input: u32,
    table: af_samples,
    error: *mut *mut af_error,
) -> af_status {
    // `N` is the number of values `index` can give, so that the lookup needs no bounds check.
    fn typed<I: Sample, O: Sample + Send + Sync, const N: usize>(
        table: &[O],
        index: impl Fn(I) -> usize + Send + Sync + 'static,
    ) -> Result<Conversion, Error> {
        let table: Box<[O; N]> = table.to_vec().into_boxed_slice().try_into().map_err(|_| {
            Error::InvalidRequest(format!(
                "the table holds {} entries and its input type has {N} values",
                table.len()
            ))
        })?;
        Ok(Conversion::map(move |input: I| table[index(input)]))
    }
    guard(error, || {
        let answer = unsafe { get_mut(answer) }?;
        let input = af_sample_format::core(input)?;
        *answer = over_slice!(unsafe { table.slice() }?, table => match input {
            core::SampleFormat::U8 => typed::<u8, _, 256>(table, usize::from),
            core::SampleFormat::U16 => typed::<u16, _, 65536>(table, usize::from),
            core::SampleFormat::I16 => {
                // Flipping the sign bit puts the least value at entry 0.
                typed::<i16, _, 65536>(table, |v| usize::from(v.cast_unsigned() ^ 0x8000))
            }
            _ => Err(Error::InvalidRequest(
                "a table converts U8, U16 or I16 samples".to_owned(),
            )),
        })?;
        Ok(())
    })
}

/// State the range of the converted samples, after `af_conversion_map` or
/// `af_conversion_map_table`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_conversion_set_bounds(
    answer: *mut af_conversion,
    lo: f64,
    hi: f64,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        let answer = unsafe { get_mut(answer) }?;
        let range = range(lo, hi)?;
        *answer = std::mem::replace(answer, Conversion::unchanged()).with_bounds(range);
        Ok(())
    })
}

/// Refuse the image, for a reason the report gives.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_conversion_decline(
    answer: *mut af_conversion,
    reason: af_str,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        *unsafe { get_mut(answer) }? = Conversion::decline(unsafe { reason.required() }?);
        Ok(())
    })
}

// ---------------------------------------------------------------------------- plans

/// What a write will do, decided before anything is written. Spent by `af_plan_open_file`,
/// `af_plan_open_sink` and a failed `af_plan_require_lossless`.
pub struct af_plan;
handle!(af_plan => Option<WritePlan>);

fn spent() -> Error {
    Error::InvalidRequest("the plan is spent".to_owned())
}

/// Plan a write. Never refused here: a document these options cannot write gives a plan whose
/// report says so.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_options_plan(
    options: *const af_options,
    document: *const af_document,
    out: *mut *mut af_plan,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let plan = get(options)?.plan(get(document)?);
        give(out, Some(plan))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_plan_free(plan: *mut af_plan) {
    unsafe { free(plan) }
}

/// The plan's report, borrowed, or null when the plan is spent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_plan_report(plan: *const af_plan) -> *const af_report {
    let plan = unsafe { get_or_abort(plan) };
    plan.as_ref()
        .map_or(std::ptr::null(), |p| borrow(p.report()))
}

/// The document as the converters left it, borrowed, or null when the plan is spent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_plan_document(plan: *const af_plan) -> *const af_document {
    let plan = unsafe { get_or_abort(plan) };
    plan.as_ref()
        .map_or(std::ptr::null(), |p| borrow(p.document()))
}

/// Fail unless the write is lossless, with the first loss as the error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_plan_require_lossless(
    plan: *mut af_plan,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        let plan = unsafe { get_mut(plan) }?;
        *plan = Some(plan.take().ok_or_else(spent)?.require_lossless()?);
        Ok(())
    })
}

#[repr(u32)]
pub enum af_sink_kind {
    Sequential = 1,
    Seekable = 2,
}
enum_map!(af_sink_kind, core::SinkKind, [Sequential, Seekable]);

#[repr(u32)]
pub enum af_supply {
    /// A whole image per call.
    Whole = 1,
    Runs = 2,
}
enum_map!(af_supply, core::Supply, [Whole, Runs]);

/// What the writer holds in memory at most.
#[repr(u32)]
pub enum af_residency_kind {
    Streaming = 1,
    Image = 2,
    Unit = 3,
}

/// How much memory the writer would hold, as an `af_residency_kind` and a bound in bytes, for an
/// `af_sink_kind` and an `af_supply`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_plan_residency(
    plan: *const af_plan,
    sink: u32,
    supply: u32,
    kind: *mut u32,
    bytes: *mut u64,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let plan = get(plan)?.as_ref().ok_or_else(spent)?;
        let residency = plan.residency(af_sink_kind::core(sink)?, af_supply::core(supply)?);
        check_out(kind)?;
        put(bytes, residency.bytes())?;
        put(
            kind,
            match residency {
                core::Residency::Streaming { .. } => af_residency_kind::Streaming as u32,
                core::Residency::Image { .. } => af_residency_kind::Image as u32,
                core::Residency::Unit { .. } => af_residency_kind::Unit as u32,
                _ => 0,
            },
        )
    })
}

// ---------------------------------------------------------------------------- reports

/// What a write does, or did, to a document.
pub struct af_report;
handle!(af_report => WriteReport);

/// What a report says as a whole.
#[repr(C)]
pub struct af_report_info {
    /// `af_format`.
    pub target: u32,
    pub is_refused: bool,
    pub samples_lossless: bool,
    pub metadata_lossless: bool,
    pub is_lossless: bool,
    pub is_verbatim: bool,
    pub is_conforming: bool,
    /// Once the writer has finished.
    pub has_bytes_written: bool,
    pub bytes_written: u64,
    pub finding_count: usize,
    pub image_count: usize,
}

/// `bytes_written` is set in the report `af_writer_finish` gives.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_report_get_info(report: *const af_report) -> af_report_info {
    let r = unsafe { get_or_abort(report) };
    af_report_info {
        target: af_format::code(r.target()),
        is_refused: r.is_refused(),
        samples_lossless: r.samples_lossless(),
        metadata_lossless: r.metadata_lossless(),
        is_lossless: r.is_lossless(),
        is_verbatim: r.is_verbatim(),
        is_conforming: r.is_conforming(),
        has_bytes_written: r.bytes_written().is_some(),
        bytes_written: r.bytes_written().unwrap_or(0),
        finding_count: r.findings().len(),
        image_count: r.images().len(),
    }
}

/// A copy, which the caller owns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_report_clone(report: *const af_report) -> *mut af_report {
    own(unsafe { get_or_abort(report) }.clone())
}

/// Free a report the caller owns: one from `af_writer_finish` or `af_report_clone`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_report_free(report: *mut af_report) {
    unsafe { free(report) }
}

/// What a write does to the subject of a finding.
#[repr(u32)]
pub enum af_effect {
    Refused = 1,
    NotWritten = 2,
    Altered = 3,
    Converted = 4,
    NonConforming = 5,
    Note = 6,
}
enum_map!(
    af_effect,
    core::Effect,
    [Refused, NotWritten, Altered, Converted, NonConforming, Note]
);

/// Why a write has that effect.
#[repr(u32)]
pub enum af_cause {
    Invalid = 1,
    TargetFormat = 2,
    Conformance = 3,
    WriterOwned = 4,
    Build = 5,
    ValueUnavailable = 6,
    ReaderLimits = 7,
    Converter = 8,
    Declined = 9,
}
enum_map!(
    af_cause,
    core::Cause,
    [
        Invalid,
        TargetFormat,
        Conformance,
        WriterOwned,
        Build,
        ValueUnavailable,
        ReaderLimits,
        Converter,
        Declined
    ]
);

/// How a converter changed the subject.
#[repr(u32)]
pub enum af_change {
    Removed = 1,
    Added = 2,
    Replaced = 3,
    Reordered = 4,
}
enum_map!(
    af_change,
    core::Change,
    [Removed, Added, Replaced, Reordered]
);

/// What a finding is about.
#[repr(u32)]
pub enum af_subject {
    Samples = 1,
    /// Named by `subject_name`.
    Attribute = 2,
    /// Held in `keyword`.
    Keyword = 3,
    /// Held in `property`.
    Property = 4,
    Keywords = 5,
    Properties = 6,
    /// Named by `subject_name`.
    Setting = 7,
    Document = 8,
}

#[repr(C)]
pub struct af_finding {
    /// False for a finding on the document.
    pub has_image: bool,
    pub image: usize,
    /// `af_subject`.
    pub subject: u32,
    pub subject_name: af_str,
    pub keyword: af_keyword,
    pub property: af_property,
    /// The item's index in its list.
    pub has_position: bool,
    pub position: usize,
    /// `af_effect`.
    pub effect: u32,
    /// `af_cause`, 0 for none.
    pub cause: u32,
    /// `af_change`, 0 for none.
    pub change: u32,
    pub converter: af_str,
    pub detail: af_str,
}

/// Finding `index`, or false past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_report_finding(
    report: *const af_report,
    index: usize,
    out: *mut af_finding,
) -> bool {
    let Some(f) = unsafe { get_or_abort(report) }.findings().get(index) else {
        return false;
    };
    let mut finding = af_finding {
        has_image: f.image().is_some(),
        image: f.image().unwrap_or(0),
        subject: 0,
        subject_name: af_str::NONE,
        keyword: af_keyword::NONE,
        property: af_property::NONE,
        has_position: f.position().is_some(),
        position: f.position().unwrap_or(0),
        effect: af_effect::code(f.effect()),
        cause: af_cause::opt(f.cause()),
        change: af_change::opt(f.change()),
        converter: af_str::opt(f.converter()),
        detail: af_str::new(f.detail()),
    };
    finding.subject = match f.subject() {
        Subject::Samples => af_subject::Samples as u32,
        Subject::Attribute(name) => {
            finding.subject_name = af_str::new(name);
            af_subject::Attribute as u32
        }
        Subject::Keyword(keyword) => {
            finding.keyword = af_keyword::new(keyword);
            af_subject::Keyword as u32
        }
        Subject::Property(property) => {
            finding.property = af_property::new(property);
            af_subject::Property as u32
        }
        Subject::Keywords => af_subject::Keywords as u32,
        Subject::Properties => af_subject::Properties as u32,
        Subject::Setting(name) => {
            finding.subject_name = af_str::new(name);
            af_subject::Setting as u32
        }
        Subject::Document => af_subject::Document as u32,
        _ => 0,
    };
    unsafe { put(out, finding) }.is_ok()
}

/// Finding `index` as the one line the library prints for it. The caller frees it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_report_finding_text(
    report: *const af_report,
    index: usize,
    out: *mut *mut af_string,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let finding = get(report)?.findings().get(index).ok_or_else(no_item)?;
        give(out, finding.to_string())
    })
}

#[repr(C)]
pub struct af_image_report {
    /// `af_sample_format`, as are the next two.
    pub supplied_format: u32,
    pub written_format: u32,
    pub stored_format: u32,
    pub scaling: af_scaling,
    pub unsigned_offset: bool,
    pub compression: af_compression,
    pub has_stored_bytes: bool,
    pub stored_bytes: u64,
}

/// Image `index` of the report, or false past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_report_image(
    report: *const af_report,
    index: usize,
    out: *mut af_image_report,
) -> bool {
    let Some(i) = unsafe { get_or_abort(report) }.images().get(index) else {
        return false;
    };
    let image = af_image_report {
        supplied_format: af_sample_format::code(i.supplied_format()),
        written_format: af_sample_format::code(i.written_format()),
        stored_format: af_sample_format::code(i.stored_format()),
        scaling: af_scaling::new(i.scaling()),
        unsigned_offset: i.unsigned_offset(),
        compression: af_compression::new(i.compression()),
        has_stored_bytes: i.stored_bytes().is_some(),
        stored_bytes: i.stored_bytes().unwrap_or(0),
    };
    unsafe { put(out, image) }.is_ok()
}

// ---------------------------------------------------------------------------- sinks

/// A byte sink. Every function returns a negated `errno` on failure.
#[repr(C)]
pub struct af_sink {
    pub context: *mut c_void,
    /// Write up to `len` bytes and return how many, at least 1.
    pub write:
        Option<unsafe extern "C" fn(context: *mut c_void, buffer: *const u8, len: usize) -> i64>,
    /// Return 0. May be null.
    pub flush: Option<unsafe extern "C" fn(context: *mut c_void) -> i64>,
    /// As in `af_source`. Null for a forward-only sink.
    pub seek: Option<unsafe extern "C" fn(context: *mut c_void, offset: i64, whence: i32) -> i64>,
    /// May be null.
    pub destroy: Option<unsafe extern "C" fn(context: *mut c_void)>,
}

pub(crate) struct CallbackSink {
    context: Context,
    write: unsafe extern "C" fn(*mut c_void, *const u8, usize) -> i64,
    flush: Option<unsafe extern "C" fn(*mut c_void) -> i64>,
    seek: Option<unsafe extern "C" fn(*mut c_void, i64, i32) -> i64>,
}

impl Write for CallbackSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = unsafe { (self.write)(self.context.get(), buf.as_ptr(), buf.len()) };
        transferred(n, buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.flush {
            Some(flush) => io_result(unsafe { flush(self.context.get()) }).map(|_| ()),
            None => Ok(()),
        }
    }
}

impl Seek for CallbackSink {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let seek = self.seek.ok_or(io::ErrorKind::Unsupported)?;
        let (offset, whence) = seek_arguments(to)?;
        io_result(unsafe { seek(self.context.get(), offset, whence) })
    }
}

pub(crate) enum Sink {
    File { file: File, sync: bool },
    Callback(CallbackSink),
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Sink::File { file, .. } => file.write(buf),
            Sink::Callback(sink) => sink.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Sink::File { file, .. } => file.flush(),
            Sink::Callback(sink) => sink.flush(),
        }
    }
}

impl Seek for Sink {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Sink::File { file, .. } => file.seek(to),
            Sink::Callback(sink) => sink.seek(to),
        }
    }
}

// ---------------------------------------------------------------------------- the writer

/// A run of samples on its way to the file.
#[repr(C)]
pub struct af_run {
    pub image: usize,
    pub channel: u32,
    /// Where the run starts in the whole image.
    pub offset: usize,
    /// Valid during the call.
    pub samples: af_samples,
}

/// Shown every run as supplied and as converted. Either function may be null.
#[repr(C)]
pub struct af_observer {
    pub context: *mut c_void,
    pub before_conversion: Option<unsafe extern "C" fn(context: *mut c_void, run: *const af_run)>,
    pub after_conversion: Option<unsafe extern "C" fn(context: *mut c_void, run: *const af_run)>,
    /// May be null.
    pub destroy: Option<unsafe extern "C" fn(context: *mut c_void)>,
}

pub(crate) struct Observer {
    context: Context,
    before: Option<unsafe extern "C" fn(*mut c_void, *const af_run)>,
    after: Option<unsafe extern "C" fn(*mut c_void, *const af_run)>,
}

impl Observer {
    fn show(
        &self,
        to: Option<unsafe extern "C" fn(*mut c_void, *const af_run)>,
        run: &SampleRun<'_>,
    ) {
        if let Some(to) = to {
            let run = af_run {
                image: run.image(),
                channel: run.channel(),
                offset: run.range().start,
                samples: af_samples::new(run.samples()),
            };
            unsafe { to(self.context.get(), &run) }
        }
    }
}

impl SampleObserver for Observer {
    fn before_conversion(&mut self, run: SampleRun<'_>) {
        self.show(self.before, &run);
    }

    fn after_conversion(&mut self, run: SampleRun<'_>) {
        self.show(self.after, &run);
    }
}

pub(crate) enum AnyWriter {
    Plain(Writer<Sink>),
    Observed(Writer<Sink, Observer>),
}

macro_rules! with_writer {
    ($writer:expr, $w:ident => $body:expr) => {
        match $writer {
            AnyWriter::Plain($w) => $body,
            AnyWriter::Observed($w) => $body,
        }
    };
}

/// Writes one file. Spent by `af_writer_finish`.
pub struct af_writer;
handle!(af_writer => Option<AnyWriter>);

fn finished() -> Error {
    Error::InvalidRequest("the writer is finished".to_owned())
}

unsafe fn take_plan(plan: *mut af_plan) -> Result<WritePlan, Error> {
    let plan = unsafe { get_mut(plan) }?.take().ok_or_else(spent)?;
    if plan.is_refused() {
        // Only an opening gives the refusal its error, and this one touches no sink.
        return Err(plan.sequential(io::sink()).err().unwrap_or_else(spent));
    }
    Ok(plan)
}

unsafe fn open(
    writer: Writer<Sink>,
    observer: Option<Observer>,
    out: *mut *mut af_writer,
) -> Result<(), Error> {
    let writer = match observer {
        Some(observer) => AnyWriter::Observed(writer.with_observer(observer)),
        None => AnyWriter::Plain(writer),
    };
    unsafe { give(out, Some(writer)) }
}

unsafe fn observer(observer: *const af_observer) -> Option<Observer> {
    unsafe { observer.as_ref() }.map(|o| Observer {
        context: Context::new(o.context, o.destroy),
        before: o.before_conversion,
        after: o.after_conversion,
    })
}

/// How `af_plan_open_file` opens the file.
#[repr(u32)]
pub enum af_open_flags {
    /// Fail when the file exists, where 0 replaces it.
    CreateNew = 1,
    /// `af_writer_finish` returns once the file is on the disk.
    Sync = 2,
}

/// Open a file for the plan, which is spent. `flags` combines `af_open_flags`, `observer` may be
/// null. A refused plan creates nothing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_plan_open_file(
    plan: *mut af_plan,
    path: af_str,
    flags: u32,
    observer: *const af_observer,
    out: *mut *mut af_writer,
    error: *mut *mut af_error,
) -> af_status {
    let observer = unsafe { self::observer(observer) };
    guard(error, || unsafe {
        check_out(out)?;
        let path = path.path()?;
        let (create_new, sync) = (af_open_flags::CreateNew as u32, af_open_flags::Sync as u32);
        // A flag of a later header would otherwise be dropped in silence.
        if flags & !(create_new | sync) != 0 {
            return Err(Error::InvalidRequest(format!(
                "{flags:#x} holds an unknown open flag"
            )));
        }
        let plan = take_plan(plan)?;
        let mut how = OpenOptions::new();
        how.write(true);
        if flags & create_new != 0 {
            how.create_new(true);
        } else {
            how.create(true).truncate(true);
        }
        let file = how.open(path)?;
        let sync = flags & sync != 0;
        open(plan.seekable(Sink::File { file, sync })?, observer, out)
    })
}

/// Write the plan to a caller's sink, whose fields are copied. The plan is spent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_plan_open_sink(
    plan: *mut af_plan,
    sink: *const af_sink,
    observer: *const af_observer,
    out: *mut *mut af_writer,
    error: *mut *mut af_error,
) -> af_status {
    let observer = unsafe { self::observer(observer) };
    guard(error, || unsafe {
        let sink = sink.as_ref().ok_or_else(null)?;
        let context = Context::new(sink.context, sink.destroy);
        let sink = CallbackSink {
            context,
            write: sink.write.ok_or_else(null)?,
            flush: sink.flush,
            seek: sink.seek,
        };
        check_out(out)?;
        let plan = take_plan(plan)?;
        let writer = match sink.seek {
            Some(_) => plan.seekable(Sink::Callback(sink))?,
            None => plan.sequential(Sink::Callback(sink))?,
        };
        open(writer, observer, out)
    })
}

/// Write the current image whole.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_writer_write_image(
    writer: *mut af_writer,
    samples: af_samples,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let samples = samples.slice()?;
        let writer = get_mut(writer)?.as_mut().ok_or_else(finished)?;
        with_writer!(writer, w => w.write_image(samples))
    })
}

/// Write the current image's next run, which must start at `offset`. The last run completes the
/// image and the next begins.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_writer_write_at(
    writer: *mut af_writer,
    offset: usize,
    samples: af_samples,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let samples = samples.slice()?;
        let writer = get_mut(writer)?.as_mut().ok_or_else(finished)?;
        with_writer!(writer, w => w.write_at(offset, samples))
    })
}

/// The current image's index, or false when every image is complete or the writer is finished.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_writer_image_index(
    writer: *const af_writer,
    index: *mut usize,
) -> bool {
    let writer = unsafe { get_or_abort(writer) }.as_ref();
    let at = writer.and_then(|writer| with_writer!(writer, w => w.image_index()));
    at.is_some_and(|at| unsafe { put(index, at) }.is_ok())
}

/// How many samples the current image still needs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_writer_remaining(writer: *const af_writer) -> usize {
    let writer = unsafe { get_or_abort(writer) }.as_ref();
    writer.map_or(0, |writer| with_writer!(writer, w => w.remaining()))
}

/// The report so far, borrowed, or null when the writer is finished.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_writer_report(writer: *const af_writer) -> *const af_report {
    let writer = unsafe { get_or_abort(writer) }.as_ref();
    writer.map_or(
        std::ptr::null(),
        |writer| with_writer!(writer, w => borrow(w.report())),
    )
}

/// Complete the file. The writer is spent whether this succeeds or not. `report` may be null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_writer_finish(
    writer: *mut af_writer,
    report: *mut *mut af_report,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let writer = get_mut(writer)?.take().ok_or_else(finished)?;
        let (sink, done) = with_writer!(writer, w => w.finish())?;
        if let Sink::File { file, sync: true } = &sink {
            file.sync_all()?;
        }
        if !report.is_null() {
            give(report, done)?;
        }
        Ok(())
    })
}

/// Free the writer. Unfinished, it leaves an incomplete file behind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_writer_free(writer: *mut af_writer) {
    unsafe { free(writer) }
}
