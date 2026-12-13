//! The sample observer: the one public trait on the write surface, and the run it is shown.

use std::ops::Range;

use crate::samples::SampleSlice;

/// What a [`Writer`](crate::Writer) shows the runs it accepts to: the caller's own value, for a
/// measure that would otherwise need a second pass over the samples, such as an extent, a
/// histogram, a count of NaN or saturated pixels, or a digest of what was written.
///
/// Both methods do nothing unless overridden, so an observer overrides the tap it wants. Every
/// sample a writer accepts once the observer is attached is shown exactly once at each tap, in
/// the order supplied, and for any one sample [`before_conversion`](Self::before_conversion)
/// is called before [`after_conversion`](Self::after_conversion). The extent of a run shown is
/// the writer's choice, and no run shown crosses from one channel into the next. A run the
/// writer rejects is shown to neither tap.
///
/// An observer cannot change a sample, and cannot stop, fail or delay a write: the methods
/// return nothing and the run is a shared borrow. The taps run before the samples reach the
/// sink, so after an [`Error::Io`](crate::Error::Io) the observer holds results for samples no
/// file contains. A panic in either method unwinds out of the write call and poisons the
/// writer.
///
/// The writer owns its observer. A caller that wants the results back lends one with
/// `&mut`, which implements this trait wherever the observer does, and reads it once
/// [`Writer::finish`](crate::Writer::finish) has consumed the writer or a failed writer is
/// dropped. An observer given by value is dropped with the writer.
///
/// ```
/// use astroframe::{SampleObserver, SampleRun};
///
/// /// The least and greatest value written, NaN aside.
/// struct Extent {
///     min: f64,
///     max: f64,
/// }
///
/// impl SampleObserver for Extent {
///     fn after_conversion(&mut self, run: SampleRun<'_>) {
///         for value in run.samples().iter_f64().filter(|v| !v.is_nan()) {
///             (self.min, self.max) = (self.min.min(value), self.max.max(value));
///         }
///     }
/// }
/// ```
pub trait SampleObserver {
    /// A run as supplied: samples of the format the image was described with.
    fn before_conversion(&mut self, run: SampleRun<'_>) {
        let _ = run;
    }

    /// The same samples in the written format, as a reread reports them, before the sign-bit
    /// flip FITS stores unsigned integers under: what the image's sample converter returned for
    /// them, or with no conversion on the image the supplied run again.
    fn after_conversion(&mut self, run: SampleRun<'_>) {
        let _ = run;
    }
}

/// Forwards both taps to the observer lent.
impl<T: SampleObserver + ?Sized> SampleObserver for &mut T {
    fn before_conversion(&mut self, run: SampleRun<'_>) {
        (**self).before_conversion(run);
    }

    fn after_conversion(&mut self, run: SampleRun<'_>) {
        (**self).after_conversion(run);
    }
}

/// The observer of a writer that has none: every writer an opener returns.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoObserver;

impl SampleObserver for NoObserver {}

/// A run of one channel of one image, as a [`SampleObserver`] is shown it. It mirrors a
/// reader's `Chunk`.
#[derive(Clone, Debug)]
pub struct SampleRun<'a> {
    image: usize,
    channel: u32,
    start: usize,
    samples: SampleSlice<'a>,
}

impl<'a> SampleRun<'a> {
    /// The run of `samples` at channel-planar `start` of channel `channel` of image `image`.
    pub(super) fn new(
        image: usize,
        channel: u32,
        start: usize,
        samples: SampleSlice<'a>,
    ) -> SampleRun<'a> {
        SampleRun {
            image,
            channel,
            start,
            samples,
        }
    }

    /// The image the run belongs to, an index into
    /// [`Document::images`](crate::Document::images).
    pub fn image(&self) -> usize {
        self.image
    }

    /// The channel the run belongs to.
    pub fn channel(&self) -> u32 {
        self.channel
    }

    /// Where the run lies in the image, in channel-planar sample offsets: the coordinates of
    /// [`Writer::write_at`](crate::Writer::write_at)'s offset.
    pub fn range(&self) -> Range<usize> {
        self.start..self.start + self.samples.len()
    }

    /// The samples.
    pub fn samples(&self) -> SampleSlice<'a> {
        self.samples
    }
}
