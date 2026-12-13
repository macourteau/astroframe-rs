//! Sample converters: [`SampleConverter`], the hook a caller attaches to have an image's samples
//! converted on their way to the file, the [`Conversion`] it answers with, and the three
//! converters the crate ships.
//!
//! This is the one write file that names the normalizer. The built-in converters take their
//! arithmetic from `normalize.rs`: [`Normalizer::normalize`] for `normalize`, and the step 1
//! function it calls for the two physical-value converters. No write code restates it.

use std::any::Any;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use super::convert::ConvertContext;
use super::plan::{stated_pair, table_11_bzero};
use crate::header::Format;
use crate::normalize::sealed::Sealed;
use crate::normalize::{Normalizer, Sample, SampleRange, physical};
use crate::samples::{SampleFormat, SampleSlice, Samples};
use crate::spec::ImageSpec;

/// The closure a sample converter is: asked once per image, inside the plan.
type Prepare = dyn Fn(&ImageSpec, &ConvertContext) -> Conversion + Send + Sync;

/// What happens to an image's samples on their way to the file: a named closure, asked once per
/// image when the plan is made, that answers with a [`Conversion`].
///
/// Attached with [`WriteOptions::with_sample_converter`](super::WriteOptions::with_sample_converter).
/// The converters attached to one options value are asked in attachment order, and the first
/// answer other than [`Conversion::unchanged`] decides, so at most one conversion applies to an
/// image. Every finding a converter causes carries its name, which is a label and not a key.
///
/// The closure is handed the image as the metadata converters left it and the write's
/// [`ConvertContext`]. It sees no sample and opens nothing, and it is called by the plan alone,
/// at most once per image per plan. The function inside the `Conversion` it returns is what runs
/// on every sample.
///
/// The crate ships three converters, constructors on this type: [`normalize`](Self::normalize),
/// [`physical_f32`](Self::physical_f32) and [`physical_f64`](Self::physical_f64).
///
/// ```
/// use astroframe::{Conversion, SampleConverter, SampleFormat};
///
/// let high_byte = SampleConverter::new("high-byte", |image, _context| match image.sample_format() {
///     SampleFormat::U8 => Conversion::unchanged(),
///     SampleFormat::U16 => Conversion::map(|v: u16| (v >> 8) as u8),
///     other => Conversion::decline(format!("{other:?} samples have no high byte to keep")),
/// });
/// assert_eq!(format!("{high_byte:?}"), r#"SampleConverter("high-byte")"#);
/// ```
#[derive(Clone)]
#[must_use]
pub struct SampleConverter {
    pub(super) name: Arc<str>,
    pub(super) prepare: Arc<Prepare>,
    /// Asked only for the images the plan's sample-encoding step refuses with
    /// [`Cause::TargetFormat`](super::Cause::TargetFormat).
    pub(super) where_refused: bool,
}

impl SampleConverter {
    /// A converter named `name` whose `prepare` answers, for each image, what happens to its
    /// samples.
    pub fn new(
        name: impl Into<String>,
        prepare: impl Fn(&ImageSpec, &ConvertContext) -> Conversion + Send + Sync + 'static,
    ) -> SampleConverter {
        SampleConverter {
            name: Arc::from(name.into()),
            prepare: Arc::new(prepare),
            where_refused: false,
        }
    }

    /// The crate's normalized `f32`, the reader's own normalization: reported under the name
    /// `normalize`.
    ///
    /// Each sample becomes what [`Normalizer::normalize`] gives it, the normalizer built once per
    /// image from the image's scaling and its range. The range is the stated
    /// [`bounds`](ImageSpec::bounds), or with none stated `0` to `2ⁿ − 1` for an image that
    /// denotes unsigned integers: `U8`, `U16`, `U32` or `U64` with no scaling or (1, 0), or
    /// `I16`, `I32` or `I64` under exactly its Table 11 pair. The image written is `F32` with no
    /// scaling, with `bounds` of `0:1` going to XISF and none going to FITS.
    ///
    /// | The image | The answer |
    /// | --- | --- |
    /// | `U16`, `U32` or `U64` beside a scaling other than (1, 0) | unchanged: the plan refuses it as the caller's contradiction |
    /// | No range in force: none stated, and the type and scaling give none, or the source declared one the reader could not use | declined |
    /// | Any other | converted |
    pub fn normalize() -> SampleConverter {
        SampleConverter::new("normalize", normalize)
    }

    /// Each sample's physical value as an `f32`: reported under the name `physical-f32`.
    ///
    /// The physical value is step 1 of the crate's normalization, the sample under the image's
    /// FITS scaling, then one cast to `f32` rounding to nearest even. Nothing is clamped: NaN
    /// stays NaN and an infinity stays one. The image written is `F32` with no scaling. Its
    /// `bounds` is the stated range; with none stated, an integer image going to XISF states the
    /// physical values of its type's least and greatest values, when they form a range, and any
    /// other image states none.
    ///
    /// | The image | The answer |
    /// | --- | --- |
    /// | `U16`, `U32` or `U64` beside a scaling other than (1, 0) | unchanged: the plan refuses it as the caller's contradiction |
    /// | `F32` with no scaling or (1, 0) | unchanged: it is already the type written |
    /// | Any other | converted, exactly for `U8`, `U16` and `I16` with no scaling, (1, 0) or a signed type's Table 11 pair |
    pub fn physical_f32() -> SampleConverter {
        SampleConverter::new("physical-f32", |image, context| {
            physical_value(image, context, Float::F32)
        })
    }

    /// Each sample's physical value as an `f64`: reported under the name `physical-f64`.
    ///
    /// As [`physical_f32`](Self::physical_f32), without the cast: the value step 1 computes is
    /// the value written.
    ///
    /// | The image | The answer |
    /// | --- | --- |
    /// | `U16`, `U32` or `U64` beside a scaling other than (1, 0) | unchanged: the plan refuses it as the caller's contradiction |
    /// | `F64` with no scaling or (1, 0) | unchanged: it is already the type written |
    /// | Any other | converted, exactly for `U8`, `U16`, `I16`, `U32`, `I32` and `F32` with no scaling, (1, 0) or a signed type's Table 11 pair |
    pub fn physical_f64() -> SampleConverter {
        SampleConverter::new("physical-f64", |image, context| {
            physical_value(image, context, Float::F64)
        })
    }

    /// This converter, asked only for the images the target cannot hold as described: those
    /// the plan's sample-encoding step refuses with
    /// [`Cause::TargetFormat`](super::Cause::TargetFormat). Every other image is unchanged and
    /// the closure is not called for it.
    ///
    /// It is the form for "store natively where the target can, convert where it cannot". The
    /// verdict is the plan's own, so no converter restates the sample-encoding table. An image the
    /// plan refuses as the caller's contradiction, `U16`, `U32` or `U64` beside a scaling other
    /// than (1, 0), is not among those asked, and stays refused.
    pub fn where_refused(self) -> SampleConverter {
        SampleConverter {
            where_refused: true,
            ..self
        }
    }
}

/// Prints the converter's name.
impl fmt::Debug for SampleConverter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SampleConverter")
            .field(&&*self.name)
            .finish()
    }
}

/// A sample converter's answer for one image: a type and a range, and nothing else.
///
/// | Answer | Meaning |
/// | --- | --- |
/// | [`map::<I, O>(f)`](Self::map) | Every sample of the image is replaced by `f` of it. `I` is the image's sample format and `O` the written one |
/// | [`unchanged()`](Self::unchanged) | This converter does not apply to the image; the next one is asked |
/// | [`decline(reason)`](Self::decline) | This converter applies to the image and cannot convert it: the plan is refused, and no later converter is asked |
///
/// Geometry, channel count and feed order are arguments of nothing here: a conversion changes
/// samples, one at a time, and nothing else.
#[must_use]
pub struct Conversion {
    pub(super) answer: Answer,
}

/// The three answers, as the plan reads them.
pub(super) enum Answer {
    Map(Mapped),
    Unchanged,
    Decline(String),
}

/// A `map` answer: the function, the range it states, and what the plan says of it.
pub(super) struct Mapped {
    pub(super) function: Function,
    pub(super) bounds: Option<SampleRange>,
    /// The detail of the plan's `Converted` finding on the samples.
    pub(super) detail: &'static str,
}

/// The `detail` of a conversion by a caller's function.
const MAPPED: &str = "every sample is replaced by what the converter's function returns for it";

impl Conversion {
    /// Every sample of the image is replaced by `convert` of it, `I` being the image's sample
    /// format and `O` the format written.
    ///
    /// `convert` receives the sample as supplied, the stored value of the described type before
    /// any `BSCALE` or `BZERO`. It is total: a value it cannot represent is mapped to something
    /// it chooses, a saturated bound or NaN. It depends on that one sample and on what the
    /// converter captured, never on position, earlier samples or how often it has been called,
    /// and it is called once per supplied sample, in no promised order.
    ///
    /// The image written states no FITS scaling, and no `bounds` unless
    /// [`with_bounds`](Self::with_bounds) states one. A `map` whose `I` is not the image's
    /// format is a converter that broke its contract, and the plan is refused.
    pub fn map<I: Sample, O: Sample>(
        convert: impl Fn(I) -> O + Send + Sync + 'static,
    ) -> Conversion {
        Conversion {
            answer: Answer::Map(Mapped {
                function: Function(Box::new(Elementwise {
                    convert,
                    types: PhantomData,
                })),
                bounds: None,
                detail: MAPPED,
            }),
        }
    }

    /// This converter does not apply to the image. When no converter applies, the image is
    /// written as described.
    pub fn unchanged() -> Conversion {
        Conversion {
            answer: Answer::Unchanged,
        }
    }

    /// This converter applies to the image and cannot convert it. The plan is refused for the
    /// image, with `reason` as the finding's detail, and the image is never written
    /// unconverted.
    pub fn decline(reason: impl Into<String>) -> Conversion {
        Conversion {
            answer: Answer::Decline(reason.into()),
        }
    }

    /// The representable range of the converted image, written as its `bounds`. It has no
    /// effect on [`unchanged`](Self::unchanged) or [`decline`](Self::decline).
    ///
    /// The range is judged like any stated range: FITS has no home for one, so a converter that
    /// wants no finding for it states it for an XISF target only.
    pub fn with_bounds(mut self, range: SampleRange) -> Conversion {
        if let Answer::Map(mapped) = &mut self.answer {
            mapped.bounds = Some(range);
        }
        self
    }

    /// The same conversion, reported with `detail`.
    fn described(mut self, detail: &'static str) -> Conversion {
        if let Answer::Map(mapped) = &mut self.answer {
            mapped.detail = detail;
        }
        self
    }
}

/// Prints the answer, and for a `map` the two formats and the range.
impl fmt::Debug for Conversion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.answer {
            Answer::Map(mapped) => f
                .debug_struct("Conversion::map")
                .field("input", &mapped.function.input())
                .field("output", &mapped.function.output())
                .field("bounds", &mapped.bounds)
                .finish(),
            Answer::Unchanged => f.write_str("Conversion::unchanged"),
            Answer::Decline(reason) => f.debug_tuple("Conversion::decline").field(reason).finish(),
        }
    }
}

/// The run-time half of a conversion: the caller's function, monomorphized around its two
/// sample types and owned by the plan, so that what the plan states and what runs are one
/// object.
pub(crate) struct Function(Box<dyn Stage>);

impl Function {
    /// The format of the samples the function takes.
    pub(crate) fn input(&self) -> SampleFormat {
        self.0.input()
    }

    /// The format of the samples it returns: the written format.
    pub(crate) fn output(&self) -> SampleFormat {
        self.0.output()
    }

    /// Replaces the contents of `out` with the function of each sample of `run`, in order.
    /// `false`, with `out` untouched, when `run` is not of the input format or `out` not of the
    /// output format.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn convert(&self, run: SampleSlice<'_>, out: &mut Samples) -> bool {
        self.0.convert(run, out)
    }
}

impl fmt::Debug for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Function")
            .field("input", &self.input())
            .field("output", &self.output())
            .finish()
    }
}

/// A function of one sample, erased to the formats it converts between.
trait Stage: Send + Sync {
    fn input(&self) -> SampleFormat;
    fn output(&self) -> SampleFormat;
    #[cfg_attr(not(test), allow(dead_code))]
    fn convert(&self, run: SampleSlice<'_>, out: &mut Samples) -> bool;
}

/// `convert`, from `I` to `O`. The loop over a run is here, monomorphized around the function,
/// and the function sees one sample at a time.
struct Elementwise<I, O, F> {
    #[cfg_attr(not(test), allow(dead_code))]
    convert: F,
    types: PhantomData<fn(I) -> O>,
}

impl<I: Sample, O: Sample, F: Fn(I) -> O + Send + Sync> Stage for Elementwise<I, O, F> {
    fn input(&self) -> SampleFormat {
        <I as Sealed>::FORMAT
    }

    fn output(&self) -> SampleFormat {
        <O as Sealed>::FORMAT
    }

    fn convert(&self, run: SampleSlice<'_>, out: &mut Samples) -> bool {
        let (Some(run), Some(out)) = (run.try_as::<I>(), buffer::<O>(out)) else {
            return false;
        };
        out.clear();
        out.extend(run.iter().map(|&v| (self.convert)(v)));
        true
    }
}

/// The buffer inside `samples`, when it holds samples of `O`.
#[cfg_attr(not(test), allow(dead_code))]
fn buffer<O: Sample>(samples: &mut Samples) -> Option<&mut Vec<O>> {
    let any: &mut dyn Any = match samples {
        Samples::U8(v) => v,
        Samples::U16(v) => v,
        Samples::U32(v) => v,
        Samples::U64(v) => v,
        Samples::I16(v) => v,
        Samples::I32(v) => v,
        Samples::I64(v) => v,
        Samples::F32(v) => v,
        Samples::F64(v) => v,
    };
    any.downcast_mut()
}

/// `Conversion::map` over the native type of `$format`, the closure `|$v| $body` typed for it.
macro_rules! map_native {
    ($format:expr, |$v:ident| $body:expr) => {
        match $format {
            SampleFormat::U8 => Conversion::map(move |$v: u8| $body),
            SampleFormat::U16 => Conversion::map(move |$v: u16| $body),
            SampleFormat::U32 => Conversion::map(move |$v: u32| $body),
            SampleFormat::U64 => Conversion::map(move |$v: u64| $body),
            SampleFormat::I16 => Conversion::map(move |$v: i16| $body),
            SampleFormat::I32 => Conversion::map(move |$v: i32| $body),
            SampleFormat::I64 => Conversion::map(move |$v: i64| $body),
            SampleFormat::F32 => Conversion::map(move |$v: f32| $body),
            SampleFormat::F64 => Conversion::map(move |$v: f64| $body),
        }
    };
}

/// `U16`, `U32` or `U64` beside a scaling other than (1, 0): the caller's contradiction, which
/// the plan's sample-encoding step refuses and no built-in converter takes.
fn contradicts(image: &ImageSpec) -> bool {
    matches!(
        image.sample_format(),
        SampleFormat::U16 | SampleFormat::U32 | SampleFormat::U64
    ) && stated_pair(image).is_some()
}

/// The width of an image that denotes unsigned integers: `U8`, `U16`, `U32` or `U64` with no
/// scaling or (1, 0), or `I16`, `I32` or `I64` under exactly its Table 11 pair.
fn unsigned_bits(image: &ImageSpec) -> Option<u32> {
    use SampleFormat::{I16, I32, I64, U8, U16, U32, U64};
    let format = image.sample_format();
    let bits = format.bytes() * 8;
    match format {
        U8 | U16 | U32 | U64 => stated_pair(image).is_none().then_some(bits),
        I16 | I32 | I64 => {
            (stated_pair(image) == Some((1.0, table_11_bzero(format)?))).then_some(bits)
        }
        _ => None,
    }
}

/// The detail of a conversion by `normalize`.
const NORMALIZED: &str =
    "every sample is replaced by its normalized f32, as the reader normalizes this image";

/// `normalize()`'s answer for one image.
fn normalize(image: &ImageSpec, context: &ConvertContext) -> Conversion {
    if contradicts(image) {
        return Conversion::unchanged();
    }
    let range = match image.bounds {
        Some(range) => range,
        None if image.unusable_source_bounds() => {
            return Conversion::decline(
                "the source declared a range the reader could not use, and no `bounds` has been \
                 stated since; state `ImageSpec::bounds` to normalize the image",
            );
        }
        None => match unsigned_bits(image).and_then(SampleRange::unsigned_default) {
            Some(range) => range,
            None => {
                return Conversion::decline(format!(
                    "{:?} samples under {} have no range to normalize over; state \
                     `ImageSpec::bounds`",
                    image.sample_format(),
                    match stated_pair(image) {
                        Some((bscale, bzero)) => format!("BSCALE = {bscale}, BZERO = {bzero}"),
                        None => "no scaling".to_owned(),
                    }
                ));
            }
        },
    };
    let normalizer = Normalizer::new(image.scaling(), range);
    let conversion =
        map_native!(image.sample_format(), |v| normalizer.normalize(v)).described(NORMALIZED);
    match (context.target(), SampleRange::new(0.0, 1.0)) {
        (Format::Xisf, Some(unit)) => conversion.with_bounds(unit),
        _ => conversion,
    }
}

/// The float type a physical-value converter writes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Float {
    F32,
    F64,
}

/// What a physical-value conversion keeps, by the types and the scaling.
const PHYSICAL: [[&str; 3]; 2] = [
    [
        "every sample is replaced by its physical value as an f32, exactly for this sample type",
        "every sample is replaced by its physical value as an f32, rounded to 24 significant bits",
        "every sample is replaced by its physical value as an f32, after the two roundings of the \
         scaling and the cast",
    ],
    [
        "every sample is replaced by its physical value as an f64, exactly for this sample type",
        "every sample is replaced by its physical value as an f64, rounded to 53 significant bits",
        "every sample is replaced by its physical value as an f64, after the two roundings of the \
         scaling",
    ],
];

/// `physical_f32()`'s or `physical_f64()`'s answer for one image.
fn physical_value(image: &ImageSpec, context: &ConvertContext, float: Float) -> Conversion {
    use SampleFormat::{F32, F64, I16, I32, I64, U8, U16, U32, U64};
    let format = image.sample_format();
    let named = match float {
        Float::F32 => F32,
        Float::F64 => F64,
    };
    if contradicts(image) || (format == named && stated_pair(image).is_none()) {
        return Conversion::unchanged();
    }
    let scaling = image.scaling();
    // No scaling, (1, 0), or a signed type's Table 11 pair: the cases whose exactness follows
    // from the types alone.
    let plain = stated_pair(image).is_none() || unsigned_bits(image).is_some();
    let exact = match (float, format) {
        _ if !plain => 2,
        (_, U8 | U16 | I16) | (Float::F64, U32 | I32 | F32) => 0,
        _ => 1,
    };
    let detail = PHYSICAL[usize::from(float == Float::F64)][exact];
    let conversion = match float {
        Float::F32 => map_native!(format, |v| physical(scaling, v) as f32),
        Float::F64 => map_native!(format, |v| physical(scaling, v)),
    }
    .described(detail);
    let extremes = match format {
        U8 => Some((physical(scaling, u8::MIN), physical(scaling, u8::MAX))),
        U16 => Some((physical(scaling, u16::MIN), physical(scaling, u16::MAX))),
        U32 => Some((physical(scaling, u32::MIN), physical(scaling, u32::MAX))),
        U64 => Some((physical(scaling, u64::MIN), physical(scaling, u64::MAX))),
        I16 => Some((physical(scaling, i16::MIN), physical(scaling, i16::MAX))),
        I32 => Some((physical(scaling, i32::MIN), physical(scaling, i32::MAX))),
        I64 => Some((physical(scaling, i64::MIN), physical(scaling, i64::MAX))),
        F32 | F64 => None,
    };
    let derived = extremes
        .filter(|_| context.target() == Format::Xisf)
        .and_then(|(lo, hi)| SampleRange::new(lo, hi));
    match image.bounds.or(derived) {
        Some(range) => conversion.with_bounds(range),
        None => conversion,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::Scaling;

    fn image(format: SampleFormat, pair: Option<(f64, f64)>) -> ImageSpec {
        let image = ImageSpec::new(2, 2, 1, format).expect("sizes");
        match pair {
            Some((bscale, bzero)) => image.with_fits_scaling(bscale, bzero).expect("a pair"),
            None => image,
        }
    }

    /// The function a converter's answer holds, for `image` going to `target`.
    fn function(converter: &SampleConverter, image: &ImageSpec, target: Format) -> Mapped {
        match (converter.prepare)(image, &ConvertContext::new(target)).answer {
            Answer::Map(mapped) => mapped,
            Answer::Unchanged => panic!("unchanged for {image:?}"),
            Answer::Decline(reason) => panic!("declined: {reason}"),
        }
    }

    /// Run `function` over `samples` and return what it wrote.
    fn run(function: &Function, samples: SampleSlice<'_>) -> Samples {
        let mut out = match function.output() {
            SampleFormat::F32 => Samples::F32(Vec::new()),
            SampleFormat::F64 => Samples::F64(Vec::new()),
            other => panic!("{other:?}"),
        };
        assert!(function.convert(samples, &mut out));
        out
    }

    fn f32s(samples: Samples) -> Vec<u32> {
        match samples {
            Samples::F32(v) => v.into_iter().map(f32::to_bits).collect(),
            other => panic!("{other:?}"),
        }
    }

    fn f64s(samples: Samples) -> Vec<u64> {
        match samples {
            Samples::F64(v) => v.into_iter().map(f64::to_bits).collect(),
            other => panic!("{other:?}"),
        }
    }

    /// `normalize()`'s function is the reader's normalizer for the image's scaling and range,
    /// bit for bit, over every 8- and 16-bit value under each kind of pair it takes.
    #[test]
    fn normalize_is_the_readers_normalizer_exhaustively_at_8_and_16_bits() {
        let u8s: Vec<u8> = (0..=u8::MAX).collect();
        let u16s: Vec<u16> = (0..=u16::MAX).collect();
        let i16s: Vec<i16> = (i16::MIN..=i16::MAX).collect();
        type Case = (SampleFormat, Option<(f64, f64)>, Option<SampleRange>);
        let cases: Vec<Case> = vec![
            (SampleFormat::U8, None, None),
            (SampleFormat::U8, Some((1.0, 0.0)), None),
            (
                SampleFormat::U8,
                Some((2.0, -3.0)),
                SampleRange::new(-3.0, 507.0),
            ),
            (SampleFormat::U16, None, None),
            (SampleFormat::U16, None, SampleRange::new(0.0, 4095.0)),
            (SampleFormat::I16, Some((1.0, 32768.0)), None),
            (SampleFormat::I16, None, SampleRange::new(-32768.0, 32767.0)),
            (
                SampleFormat::I16,
                Some((0.5, 7.0)),
                SampleRange::new(-100.0, 100.0),
            ),
        ];
        for target in [Format::Fits, Format::Xisf] {
            for (format, pair, bounds) in &cases {
                let mut spec = image(*format, *pair);
                spec.bounds = *bounds;
                let mapped = function(&SampleConverter::normalize(), &spec, target);
                let range = bounds.unwrap_or_else(|| {
                    SampleRange::unsigned_default(format.bytes() * 8).expect("a width")
                });
                let normalizer = Normalizer::new(spec.scaling(), range);
                let (got, want): (Vec<u32>, Vec<u32>) = match format {
                    SampleFormat::U8 => (
                        f32s(run(&mapped.function, SampleSlice::U8(&u8s))),
                        u8s.iter()
                            .map(|&v| normalizer.normalize(v).to_bits())
                            .collect(),
                    ),
                    SampleFormat::U16 => (
                        f32s(run(&mapped.function, SampleSlice::U16(&u16s))),
                        u16s.iter()
                            .map(|&v| normalizer.normalize(v).to_bits())
                            .collect(),
                    ),
                    _ => (
                        f32s(run(&mapped.function, SampleSlice::I16(&i16s))),
                        i16s.iter()
                            .map(|&v| normalizer.normalize(v).to_bits())
                            .collect(),
                    ),
                };
                assert_eq!(got, want, "{target:?} {format:?} {pair:?} {bounds:?}");
            }
        }
    }

    /// The other seven formats, at their extremes and a spread between, against the same call.
    #[test]
    fn normalize_is_the_readers_normalizer_in_every_format() {
        let range = SampleRange::new(-1e3, 1e3).expect("a range");
        macro_rules! check {
            ($variant:ident, $values:expr) => {{
                let values = $values;
                for pair in [None, Some((3.0, -2.0))] {
                    let mut spec = image(SampleFormat::$variant, pair);
                    if matches!(
                        SampleFormat::$variant,
                        SampleFormat::U32 | SampleFormat::U64
                    ) && pair.is_some()
                    {
                        continue;
                    }
                    spec.bounds = Some(range);
                    let mapped = function(&SampleConverter::normalize(), &spec, Format::Xisf);
                    let n = Normalizer::new(spec.scaling(), range);
                    let got = f32s(run(&mapped.function, SampleSlice::$variant(&values)));
                    let want: Vec<u32> = values.iter().map(|&v| n.normalize(v).to_bits()).collect();
                    assert_eq!(got, want, "{} {pair:?}", stringify!($variant));
                }
            }};
        }
        check!(U32, vec![0, 1, 1000, u32::MAX / 3, u32::MAX]);
        check!(U64, vec![0, 1, 1 << 53, (1 << 53) + 1, u64::MAX]);
        check!(I32, vec![i32::MIN, -1, 0, 1, i32::MAX]);
        check!(I64, vec![i64::MIN, -1, 0, 1, i64::MAX]);
        check!(
            F32,
            vec![f32::MIN, -0.0, 0.0, 0.5, f32::MAX, f32::INFINITY, f32::NAN]
        );
        check!(
            F64,
            vec![
                f64::MIN,
                -0.0,
                0.0,
                0.5,
                f64::MAX,
                f64::NEG_INFINITY,
                f64::NAN
            ]
        );
    }

    /// The physical-value functions are step 1, and for `physical_f32` one cast after it, with
    /// no clamp: NaN stays NaN and an infinity stays one.
    #[test]
    fn the_physical_value_functions_are_step_1() {
        let i16s: Vec<i16> = (i16::MIN..=i16::MAX).collect();
        let f64s_in = vec![f64::MIN, -0.0, 1e300, f64::INFINITY, f64::NAN, 3.5];
        for pair in [
            None,
            Some((1.0, 32768.0)),
            Some((0.25, -7.5)),
            Some((0.0, 5.0)),
        ] {
            let spec = image(SampleFormat::I16, pair);
            let scaling = spec.scaling();
            let f32_fn = function(&SampleConverter::physical_f32(), &spec, Format::Fits);
            let f64_fn = function(&SampleConverter::physical_f64(), &spec, Format::Fits);
            let want64: Vec<u64> = i16s
                .iter()
                .map(|&v| physical(scaling, v).to_bits())
                .collect();
            let want32: Vec<u32> = i16s
                .iter()
                .map(|&v| (physical(scaling, v) as f32).to_bits())
                .collect();
            assert_eq!(f64s(run(&f64_fn.function, SampleSlice::I16(&i16s))), want64);
            assert_eq!(f32s(run(&f32_fn.function, SampleSlice::I16(&i16s))), want32);
        }
        let spec = image(SampleFormat::F64, None);
        let f32_fn = function(&SampleConverter::physical_f32(), &spec, Format::Xisf);
        let got = f32s(run(&f32_fn.function, SampleSlice::F64(&f64s_in)));
        let want: Vec<u32> = f64s_in.iter().map(|&v| (v as f32).to_bits()).collect();
        assert_eq!(got, want);
        assert!(f32::from_bits(got[2]).is_infinite(), "past f32::MAX");
        assert!(f32::from_bits(got[4]).is_nan());
        let scaled = Some(Scaling::Fits {
            bscale: 2.0,
            bzero: 1.0,
        });
        let spec = image(SampleFormat::F32, Some((2.0, 1.0)));
        let f32_fn = function(&SampleConverter::physical_f32(), &spec, Format::Fits);
        let values = [1.5f32, f32::NAN, f32::NEG_INFINITY];
        let got = f32s(run(&f32_fn.function, SampleSlice::F32(&values)));
        let want: Vec<u32> = values
            .iter()
            .map(|&v| (physical(scaled, v) as f32).to_bits())
            .collect();
        assert_eq!(got, want);
    }

    /// The function runs only on a run of its input format, into a buffer of its output format.
    #[test]
    fn a_function_takes_its_own_formats_only() {
        let mapped = function(
            &SampleConverter::physical_f32(),
            &image(SampleFormat::U16, None),
            Format::Fits,
        );
        assert_eq!(
            (mapped.function.input(), mapped.function.output()),
            (SampleFormat::U16, SampleFormat::F32)
        );
        let mut wrong_out = Samples::F64(vec![9.0]);
        assert!(
            !mapped
                .function
                .convert(SampleSlice::U16(&[1]), &mut wrong_out)
        );
        assert_eq!(wrong_out, Samples::F64(vec![9.0]));
        let mut out = Samples::F32(vec![9.0, 9.0, 9.0]);
        assert!(!mapped.function.convert(SampleSlice::U8(&[1]), &mut out));
        assert!(mapped.function.convert(SampleSlice::U16(&[1, 2]), &mut out));
        assert_eq!(out, Samples::F32(vec![1.0, 2.0]));
    }

    /// `Debug` shows the answer and, for a `map`, its two formats and its range.
    #[test]
    fn a_conversion_prints_its_answer() {
        let range = SampleRange::new(0.0, 1.0).expect("a range");
        let map = Conversion::map(|v: u16| f32::from(v)).with_bounds(range);
        let printed = format!("{map:?}");
        assert!(printed.starts_with("Conversion::map"), "{printed}");
        assert!(
            printed.contains("input: U16") && printed.contains("output: F32"),
            "{printed}"
        );
        assert!(printed.contains("bounds: Some"), "{printed}");
        assert_eq!(
            format!("{:?}", Conversion::unchanged()),
            "Conversion::unchanged"
        );
        assert_eq!(
            format!("{:?}", Conversion::decline("why")),
            r#"Conversion::decline("why")"#
        );
    }
}

/// The shapes a conversion must not have, graded from outside the crate. Each block fails to
/// compile for the one reason it names.
///
/// The function given to `map` is `Fn`: one that keeps state between samples is not element-wise.
///
/// ```compile_fail
/// let mut seen = 0u64;
/// let _ = astroframe::Conversion::map(move |v: u8| { seen += 1; v });
/// ```
///
/// It is handed one sample, never a run.
///
/// ```compile_fail
/// let _ = astroframe::Conversion::map(|run: &[u8]| run.len() as u8);
/// ```
///
/// It is `Send + Sync`.
///
/// ```compile_fail
/// let shared = std::rc::Rc::new(1u8);
/// let _ = astroframe::Conversion::map(move |v: u8| v + *shared);
/// ```
///
/// It has no error channel.
///
/// ```compile_fail
/// let _ = astroframe::Conversion::map(|v: u8| -> Result<u8, astroframe::Error> { Ok(v) });
/// ```
///
/// `prepare` is `Fn`, `Send + Sync + 'static`, and answers a `Conversion`, not a `Result`.
///
/// ```compile_fail
/// let mut asked = 0;
/// let _ = astroframe::SampleConverter::new("c", move |_, _| {
///     asked += 1;
///     astroframe::Conversion::unchanged()
/// });
/// ```
///
/// ```compile_fail
/// let shared = std::rc::Rc::new(());
/// let _ = astroframe::SampleConverter::new("c", move |_, _| {
///     let _ = &shared;
///     astroframe::Conversion::unchanged()
/// });
/// ```
///
/// ```compile_fail
/// let _ = astroframe::SampleConverter::new("c", |_, _| -> astroframe::Result<astroframe::Conversion> {
///     Ok(astroframe::Conversion::unchanged())
/// });
/// ```
///
/// A `Conversion` is not `Clone`, and its state is private.
///
/// ```compile_fail
/// let c = astroframe::Conversion::unchanged();
/// let _ = c.clone();
/// ```
///
/// ```compile_fail
/// let c = astroframe::Conversion::unchanged();
/// let _ = c.answer;
/// ```
///
/// Both are `#[must_use]`.
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// astroframe::Conversion::unchanged();
/// ```
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// astroframe::SampleConverter::normalize();
/// ```
///
/// A sample converter is no trait with `output()` and `convert()`: the hook has one operation,
/// and its state is private.
///
/// ```compile_fail
/// let _ = astroframe::SampleConverter::normalize().output();
/// ```
///
/// ```compile_fail
/// let _ = astroframe::SampleConverter::normalize().name;
/// ```
///
/// A conversion states a type and a range, and nothing else: no geometry, no channel count, no
/// feed order.
///
/// ```compile_fail
/// let _ = astroframe::Conversion::map(|v: u8| v).with_channels(1);
/// ```
///
/// What a well-formed one looks like, beside them.
///
/// ```
/// use astroframe::{Conversion, SampleConverter};
/// let _: SampleConverter = SampleConverter::new("c", |_, _| Conversion::map(|v: u8| f32::from(v)));
/// let _: SampleConverter = SampleConverter::normalize().where_refused().clone();
/// ```
#[cfg(doctest)]
struct ConversionShape;
