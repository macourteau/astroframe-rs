//! The writer: [`Writer`], the three openers on [`WritePlan`] that are its only constructors,
//! the two one-call forms on [`WriteOptions`], station 3 of the write validation order, and the
//! writer's internal checks.
//!
//! The writer executes the plan. It holds no rule that can refuse: every decision about what is
//! written, and in which card, was made in `plan.rs`, and what is checked here is only what
//! depends on the samples supplied (station 3) and the writer's own arithmetic (the internal
//! checks, which no correct build fails).

use std::fmt;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::Path;

use super::digest::Hasher;
use super::observe::{NoObserver, SampleObserver, SampleRun};
use super::plan::{
    CONVERSION_SCRATCH, FITS_BLOCK, FitsHeader, RUN_BUFFER, SinkKind, Supply, WritePlan,
    WriteReport, XisfHeader, output_buffer,
};
use super::sample_convert::Function;
use super::samples::{
    Interleave, STAGE, interleave_row, part, shuffled, shuffled_samples, store, store_items,
    store_strided,
};
use super::{
    BlockLocation, Checksum, Compression, Conformance, FitsLayout, FitsStringPadding, WriteOptions,
};
use crate::error::{Error, Result};
use crate::header::{Format, PixelStorage};
use crate::metadata::{BlockBytes, ByteOrder};
use crate::samples::{SampleFormat, SampleSlice, Samples};
use crate::spec::{Document, FeedOrder};
#[cfg(feature = "xisf")]
use crate::xisf::compress::Encoder;

// ------------------------------------------------------------------ the one-call forms

impl WriteOptions {
    /// Writes a document of one image to `sink`, forward-only, from its samples held whole:
    /// [`plan`](Self::plan), then [`WritePlan::sequential`], [`Writer::write_image`] and
    /// [`Writer::finish`].
    ///
    /// It returns the sink and the final report. A sink that is a file the caller created
    /// exists afterwards whatever the outcome.
    ///
    /// # Errors
    ///
    /// A refused plan, with the class of its first [`Effect::Refused`](crate::Effect::Refused)
    /// finding, before the sink is touched. Then [`Error::InvalidRequest`] for a document of more
    /// than one image, also before the sink is touched. After that, the errors of
    /// [`WritePlan::sequential`], [`Writer::write_image`] and [`Writer::finish`]:
    /// [`Error::InvalidRequest`] for samples of the wrong format or length, and [`Error::Io`]
    /// when the sink fails, an allocation is refused or an internal check fails.
    pub fn write<W: Write>(
        &self,
        sink: W,
        document: &Document,
        samples: SampleSlice<'_>,
    ) -> Result<(W, WriteReport)> {
        let plan = self.plan(document);
        plan.admit()?;
        one_image("WriteOptions::write", &plan)?;
        let mut writer = plan.sequential(sink)?;
        writer.write_image(samples)?;
        writer.finish()
    }

    /// Writes a document of one image to a file at `path`, from its samples held whole: the same
    /// as [`write`](Self::write), through [`WritePlan::create`]. It returns the `File`, which
    /// `finish` has flushed and not synced.
    ///
    /// # Errors
    ///
    /// A refused plan, with the class of its first [`Effect::Refused`](crate::Effect::Refused)
    /// finding, then [`Error::InvalidRequest`] for a document of more than one image: both
    /// before anything is created, so neither leaves a file at `path`. After that, the errors of
    /// [`WritePlan::create`], [`Writer::write_image`] and [`Writer::finish`].
    pub fn write_file(
        &self,
        path: impl AsRef<Path>,
        document: &Document,
        samples: SampleSlice<'_>,
    ) -> Result<(File, WriteReport)> {
        let plan = self.plan(document);
        plan.admit()?;
        one_image("WriteOptions::write_file", &plan)?;
        let mut writer = plan.create(path)?;
        writer.write_image(samples)?;
        writer.finish()
    }
}

/// The one-call forms take one image: a writer of several needs a call per image.
fn one_image(call: &str, plan: &WritePlan) -> Result<()> {
    let count = plan.document.images().len();
    if count == 1 {
        return Ok(());
    }
    Err(invalid(format!(
        "{call}: the document holds {count} images; expected exactly one (open a writer with \
         `WritePlan::sequential`, `seekable` or `create` for several)"
    )))
}

// ------------------------------------------------------------------ the openers

impl WritePlan {
    /// A writer over `sink`, used forward-only: it never seeks.
    ///
    /// For a FITS target the opener writes the first header, and a data-less primary, before
    /// it returns. Under [`WriteOptions::fits_checksum`] an image's header states the sum of its
    /// data unit, so each data unit is held while it is summed, and the complete header and the
    /// data unit go out when the image's last sample arrives; the opener writes only a
    /// data-less primary.
    ///
    /// For an XISF target with uncompressed blocks the opener writes the signature and the
    /// whole header, every block's position resolved, then the attached property blocks, and
    /// each image's pixel block then streams. The opener stores every property block, one at a
    /// time and in file order, whatever else the unit holds: their bytes are in the description,
    /// and nothing about them waits for the samples. Under [`WriteOptions::compression`] or [`WriteOptions::checksum`] the unit is
    /// held, each block stored whole before the header can state its size and digest: nothing is
    /// written until [`finish`](Writer::finish), which writes the header and then the stored
    /// blocks, as [`residency`](Self::residency) states for a sequential sink. A seekable sink
    /// streams those blocks instead ([`seekable`](Self::seekable)). A held unit keeps an
    /// attached property block under a codec as the opener stored it, and one under none as the
    /// description's own bytes, never a copy. Under
    /// [`BlockLocation::EmbeddedBase64`] or [`BlockLocation::EmbeddedBase16`] the header carries
    /// every block as text, so the unit is held on either sink: each block is stored whole, and
    /// [`finish`](Writer::finish) writes the unit, header and text, in one write.
    ///
    /// # Errors
    ///
    /// For a refused plan, the class of its first [`Effect::Refused`](crate::Effect::Refused)
    /// finding, as [`require_lossless`](Self::require_lossless) gives it, before the sink is
    /// touched: no byte written and no other call made. Then [`Error::Io`] when an allocation
    /// is refused, the bytes written at opening fail, or an internal check fails; the sink then
    /// holds an unspecified prefix.
    pub fn sequential<W: Write>(self, sink: W) -> Result<Writer<W>> {
        self.admit()?;
        Writer::open(self, sink, None, 0)
    }

    /// A writer over a sink that can also seek. The positions it writes are relative to where
    /// the sink stands now, and bytes the sink holds past the end of the written unit are left
    /// as they are.
    ///
    /// This call truncates nothing. Bytes the sink already holds past the end of the unit are
    /// the caller's: a sink that is not empty keeps its tail, and a FITS file with such a tail
    /// is not a FITS file (§3.1). A caller who wants the
    /// sink cut at the end of the unit truncates it after [`finish`](Writer::finish);
    /// [`create`](Self::create) starts from a truncated file. A caller who wants the sink back
    /// afterwards passes `&mut` of it.
    ///
    /// A FITS target without `fits_checksum`, and an XISF target with uncompressed blocks and no
    /// [`WriteOptions::checksum`], is written exactly as [`sequential`](Self::sequential) writes
    /// it, and no seek happens. Under
    /// [`WriteOptions::fits_checksum`] each image's header goes out with its `CHECKSUM` and
    /// `DATASUM` cards blank, its samples stream and are summed, and when the last arrives the
    /// writer seeks back to write the two cards and then to the end of the data unit: those two
    /// seeks per image are the only ones a FITS write makes. A write abandoned partway leaves the
    /// unfinished HDU's cards blank, so no partial file carries a wrong sum.
    ///
    /// Under [`WriteOptions::compression`] or [`WriteOptions::checksum`] an XISF header states
    /// what the stored bytes decide, so it is written last. The opener writes the header's
    /// reservation, zero bytes as long as the longest header the plan allows, every stored size
    /// taken at the uncompressed one, then stores the attached property blocks after it; each
    /// image's block streams after them, placed where the block before it ends, and is not
    /// held; and [`finish`](Writer::finish) renders the
    /// header, seeks back to where the sink stood when the writer was built, writes the
    /// signature and the header into the reservation, and seeks to the end of the unit. The
    /// bytes between the header and the first block are zero. The unit's first sixteen bytes
    /// are zero until then, so a write abandoned partway leaves no XISF signature. An embedded
    /// unit is held on this sink as on a sequential one, and written at `finish` with no seek.
    ///
    /// # Errors
    ///
    /// For a refused plan, the class of its first [`Effect::Refused`](crate::Effect::Refused)
    /// finding, before the sink is touched: no byte written and no seek made. Then
    /// [`Error::Io`] when `stream_position` fails; [`Error::InvalidRequest`] when the sink stands where the
    /// unit's length does not fit in a `u64` after it; and [`Error::Io`] when an allocation is
    /// refused, the bytes written at opening fail, or an internal check fails.
    pub fn seekable<W: Write + Seek>(self, mut sink: W) -> Result<Writer<W>> {
        self.admit()?;
        let start = sink.stream_position()?;
        let seek: SeekFn<W> = <W as Seek>::seek;
        Writer::open(self, sink, Some(seek), start)
    }

    /// A writer over a file created at `path`: [`seekable`](Self::seekable) over
    /// [`File::create`]. An existing file is truncated. No temporary name and no rename: those
    /// are the caller's policy, as is syncing the file `finish` returns. The file is not
    /// wrapped in a `BufWriter`, since the writer hands it whole buffers.
    ///
    /// # Errors
    ///
    /// For a refused plan, the class of its first [`Effect::Refused`](crate::Effect::Refused)
    /// finding, before anything is opened: a refused plan leaves no file at `path` and does not
    /// truncate one there. Then [`Error::Io`] when the file cannot be created, and the errors of
    /// [`seekable`](Self::seekable).
    pub fn create(self, path: impl AsRef<Path>) -> Result<Writer<File>> {
        self.admit()?;
        let file = File::create(path)?;
        self.seekable(file)
    }

    /// What every opener checks before it touches a sink: the plan is not refused.
    fn admit(&self) -> Result<()> {
        match self.report.refusal() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

// ------------------------------------------------------------------ the writer

/// `<W as Seek>::seek`, stored beside the sink by `seekable`: how a writer whose `W` is bound
/// by `Write` alone can seek.
type SeekFn<W> = fn(&mut W, SeekFrom) -> io::Result<u64>;

/// A caller error on the write path: the call is wrong, and the corrected one succeeds.
fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidRequest(reason.into())
}

/// The fixed text of every call on a writer that failed earlier.
const POISONED: &str = "this writer failed earlier and cannot continue";

/// Puts the bytes of a planned document into a sink.
///
/// A writer is built by one of the openers of [`WritePlan`] and by nothing else, so every write
/// is the write a plan described. It owns the sink and the plan. It accepts the samples of each
/// image in document order, as a whole image with [`write_image`](Self::write_image) or as
/// runs with [`write_at`](Self::write_at), and advances to the next image by itself when an
/// image's last sample arrives. [`finish`](Self::finish) is the only way a file is completed,
/// and returns the sink.
///
/// Each accepted run passes, in order, the observer's
/// [`before_conversion`](SampleObserver::before_conversion), the conversion the plan resolved for
/// its image if there is one, the observer's
/// [`after_conversion`](SampleObserver::after_conversion), and then the stored-order bytes and
/// the sink. A writer an opener returns has no observer; [`with_observer`](Writer::with_observer)
/// attaches one.
///
/// Every misuse is an [`Error::InvalidRequest`] checked before a byte moves, after which the
/// writer is as it was and the corrected call succeeds. An [`Error::Io`], a failed internal
/// check, or a panic in attached code (a conversion function the plan runs, or the observer)
/// leaves the writer poisoned: every later call, `finish` included, is
/// [`Error::InvalidRequest`].
///
/// Dropping a writer writes nothing to the sink, so a file whose writer is dropped before
/// `finish` holds what was written up to then.
#[must_use]
pub struct Writer<W: Write, O: SampleObserver = NoObserver> {
    out: Out<W>,
    plan: WritePlan,
    observer: O,
    /// Whether `with_observer` attached the observer, for the message of a failed internal
    /// check.
    observed: bool,
    /// Each HDU of the file, in file order.
    hdus: Vec<Hdu>,
    /// The image the next samples belong to; the image count once every image is complete.
    image: usize,
    /// The samples of `image` accepted so far.
    done: usize,
    /// The headers written so far.
    headers: usize,
    /// Set by a failed call, and around each call into attached code.
    poisoned: bool,
    /// How samples have arrived so far, for the message of a failed internal check.
    supply: Option<Supply>,
    /// `S`: an image fed in an order its storage does not have, or one whose shuffled block is
    /// gathered from it, accumulated in stored bytes.
    held: Vec<u8>,
    /// The compressed block of the current image, cut into subblocks.
    coding: Coding,
    /// `K`: what the conversion returns for one piece of a run, allocated when the first
    /// converted samples arrive and reused for every later piece.
    scratch: Option<Samples>,
    /// The stored pixel blocks of an XISF unit whose header is written last, in image order,
    /// until `finish`: with their segments when the unit is held, and what they decided alone
    /// when they streamed into the sink.
    unit: Vec<HeldBlock>,
    /// Every property block of an XISF unit as the opener stored it, in file order, until
    /// `finish`.
    properties: Vec<StoredProperty>,
}

/// A property block of an XISF unit: the description's bytes, shared and never copied, the
/// compression the plan resolved for it, where it lies when it is attached, and what its bytes
/// decided once the opener stored it. A block under no codec is stored as it is, and is written
/// and encoded from the description's bytes.
struct StoredProperty {
    bytes: BlockBytes,
    coding: Option<Compression>,
    /// Where an attached block lies, from `start`.
    place: Option<Hdu>,
    /// Its stored subblocks under a codec, kept while the header or a held unit needs them.
    block: HeldBlock,
}

/// A pixel block of a held unit as stored: one segment per subblock, each an allocation of its
/// exact length, and what they decided.
#[derive(Default)]
struct HeldBlock {
    segments: Vec<Vec<u8>>,
    /// The stored size, the sum of the segments' lengths.
    size: u64,
    /// Whether the block is stored with its `compression` attribute: it shrank, or it is
    /// shuffled.
    #[cfg_attr(not(feature = "xisf"), allow(dead_code))]
    coded: bool,
    /// Whether a subblock shrank under its codec.
    shrank: bool,
    /// Each segment's length and the length of the subblock it stores: the `subblocks` pairs.
    #[cfg_attr(not(feature = "xisf"), allow(dead_code))]
    subblocks: Vec<(u64, u64)>,
    /// The digest in progress, fed each segment as it is stored.
    hasher: Option<Hasher>,
    /// The digest of the stored bytes as lowercase Base16, once the block is whole.
    #[cfg_attr(not(feature = "xisf"), allow(dead_code))]
    digest: Option<String>,
}

/// The compressed block of the image being written: the subblock being filled, the encoder's
/// output buffer, and the subblocks stored so far. A block whose samples arrive in the order it
/// is stored in, unshuffled, streams into it: runs are converted straight into the subblock,
/// with no run buffer, and each subblock is compressed as soon as its last byte arrives.
#[derive(Default)]
struct Coding {
    /// The subblock being filled, with room for the block's longest, `n` bytes.
    input: Vec<u8>,
    /// `B(n)`: the encoder's output buffer, one allocation for every subblock of the block.
    output: Vec<u8>,
    /// The block as stored so far.
    block: HeldBlock,
    /// An image in `Normal` storage fed a row of every channel at a time: the row as stored,
    /// one channel after another, woven into the block when its last channel arrives.
    row: Vec<u8>,
    /// Where in the block the subblock being filled starts.
    start: u64,
    /// The block's bytes that have arrived.
    at: u64,
}

/// The sink, where it stood when the writer was built, and what has been handed to it, with
/// the encoders whose subblocks go into it.
struct Out<W> {
    sink: W,
    seek: Option<SeekFn<W>>,
    start: u64,
    /// Bytes handed to the sink, from `start`.
    written: u64,
    /// The unit's length, which the plan bounded: no write goes past it.
    bound: u64,
    /// `R`: stored bytes not yet handed to the sink.
    buffer: Vec<u8>,
    /// Under `fits_checksum` on a seekable sink, the sum of the data unit being written, which
    /// every byte handed to the sink joins.
    sum: Option<OnesSum>,
    /// Under an XISF `checksum` on a seekable sink, the digest of the uncompressed block being
    /// written, which every byte handed to the sink joins until the block is whole.
    digest: Option<Hasher>,
    /// The unit is held to `finish`, on a sequential sink or embedded on either: each stored
    /// subblock is kept as a segment of its block. Otherwise it goes to the sink as it is
    /// stored.
    holds: bool,
    /// The unit's encoders, libzstd's context among them under `Codec::Zstd`, created before
    /// the opener writes a byte.
    encoder: Encoder,
}

/// One HDU as the writer places it. An XISF unit is laid out the same way: its header, with
/// the zero bytes before the first block, as a data-less HDU, then each image's pixel block as
/// an HDU with no header. An attached property block is placed as one too, beside them.
#[derive(Clone, Copy)]
struct Hdu {
    /// Where its header begins, from `start`.
    begin: u64,
    /// Its header's length, as the plan counted it.
    header: u64,
    /// The bytes of its samples at the stored width, before the fill.
    samples: u64,
    /// The zero bytes after its samples: the fill to the 2880-byte boundary in FITS, the gap
    /// to the next block in XISF.
    fill: u64,
    /// Where its data unit ends, or its header for a data-less primary, from `start`.
    end: u64,
}

/// Why a write into the sink did not happen.
enum Fault {
    Io(io::Error),
    Check(Observed),
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Fault {
        Fault::Io(error)
    }
}

impl<W: Write> Writer<W> {
    /// Every opener ends here, the plan checked: lays out the HDUs, allocates the run buffer,
    /// and writes what goes out at open.
    fn open(plan: WritePlan, sink: W, seek: Option<SeekFn<W>>, start: u64) -> Result<Writer<W>> {
        let mut writer = Writer::from_plan(plan, sink, seek, start)?;
        writer.at_open()?;
        Ok(writer)
    }

    /// The writer of `plan`, nothing written yet. The unit tests build their writers here and
    /// overwrite one field before the first write.
    fn from_plan(
        plan: WritePlan,
        sink: W,
        seek: Option<SeekFn<W>>,
        start: u64,
    ) -> Result<Writer<W>> {
        let kind = if seek.is_some() {
            SinkKind::Seekable
        } else {
            SinkKind::Sequential
        };
        let laid_out = match &plan.xisf {
            Some(header) => xisf_layout(header, &plan.settings),
            None => layout(&plan)
                .map(|hdus| Laid {
                    hdus,
                    properties: Vec::new(),
                })
                .ok_or(Observed::UnitSize),
        };
        let Laid { hdus, properties } = match laid_out {
            Ok(laid) => laid,
            Err(observed) => {
                let failure = Failure::new(&plan, kind, None, false, observed);
                return Err(failure.into_error());
            }
        };
        let bound = hdus.last().map_or(0, |h| h.end);
        if start.checked_add(bound).is_none() {
            return Err(invalid(format!(
                "WritePlan::seekable: the sink stands at byte {start}, and the unit's {bound} \
                 bytes from there do not fit in 64 bits; expected a position of at most {}",
                u64::MAX - bound
            )));
        }
        // A held unit converts runs straight into the subblock buffer, or accumulates them,
        // and writes each header and stored subblock whole: it has no run buffer. Nor has a
        // unit whose header is written last into its reservation when every block is
        // compressed; an uncompressed digested block streams through the run buffer. An
        // embedded unit is held on either sink: its header carries the blocks.
        let last = header_last(&plan);
        let holds = embeds(&plan) || (last && seek.is_none());
        let compressed = plan
            .report
            .images()
            .iter()
            .all(|r| r.compression().is_some());
        let buffer = match holds || (last && compressed) {
            true => Vec::new(),
            false => plain_buffer(RUN_BUFFER, "the run buffer")?,
        };
        let properties = match &plan.xisf {
            Some(header) => property_blocks(header, properties),
            None => Vec::new(),
        };
        // libzstd's context, before a byte is written: a refusal leaves the sink untouched.
        let encoder = encoder(&plan.settings).map_err(Error::Io)?;
        Ok(Writer {
            out: Out {
                sink,
                seek,
                start,
                written: 0,
                bound,
                buffer,
                sum: None,
                digest: None,
                holds,
                encoder,
            },
            plan,
            observer: NoObserver,
            observed: false,
            hdus,
            image: 0,
            done: 0,
            headers: 0,
            poisoned: false,
            supply: None,
            held: Vec::new(),
            coding: Coding::default(),
            scratch: None,
            unit: Vec::new(),
            properties,
        })
    }

    /// The same writer, lending its runs to `observer` (see [`SampleObserver`]). It cannot fail,
    /// and it takes effect from the next run the writer accepts: samples accepted before it are
    /// not shown to it, so an observer of a whole file is attached before the first sample.
    ///
    /// The writer owns `observer` and [`finish`](Writer::finish) drops it. A caller that wants
    /// the results passes `&mut` its observer and reads it once `finish` has consumed the
    /// writer, or once a failed writer is dropped. An observer changes nothing written: the
    /// bytes and the report are those of the same write with none.
    pub fn with_observer<O: SampleObserver>(self, observer: O) -> Writer<W, O> {
        let Writer {
            out,
            plan,
            observer: NoObserver,
            observed: _,
            hdus,
            image,
            done,
            headers,
            poisoned,
            supply,
            held,
            coding,
            scratch,
            unit,
            properties,
        } = self;
        Writer {
            out,
            plan,
            observer,
            observed: true,
            hdus,
            image,
            done,
            headers,
            poisoned,
            supply,
            held,
            coding,
            scratch,
            unit,
            properties,
        }
    }
}

impl<W: Write, O: SampleObserver> Writer<W, O> {
    /// The plan's report. [`WriteReport::bytes_written`] is `None` until
    /// [`finish`](Self::finish).
    pub fn report(&self) -> &WriteReport {
        &self.plan.report
    }

    /// Whether [`WritePlan::seekable`] or [`WritePlan::create`] built this writer, rather than
    /// [`WritePlan::sequential`].
    pub fn is_seekable(&self) -> bool {
        self.out.seek.is_some()
    }

    /// The image the next samples belong to, an index into [`Document::images`] in document
    /// order; `None` once every image is complete.
    pub fn image_index(&self) -> Option<usize> {
        (self.image < self.count()).then_some(self.image)
    }

    /// The samples the current image still needs; `0` once every image is complete. A caller
    /// that may be short of samples asks this before [`finish`](Self::finish), which consumes
    /// the writer.
    pub fn remaining(&self) -> usize {
        self.plan
            .document
            .images()
            .get(self.image)
            .map_or(0, |image| image.sample_count() - self.done)
    }

    /// The current image, whole, in channel-planar order whatever its
    /// [`FeedOrder`]: exactly [`ImageSpec::sample_count`](crate::ImageSpec::sample_count)
    /// samples of the format the image was described with. Legal only before any sample of the
    /// image has been written.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidRequest`], with nothing written, in this order: the writer failed
    /// earlier; every image is complete; the samples are not of the image's supplied format;
    /// `write_at` has begun the image, or the length is not its sample count. [`Error::Io`] when
    /// the sink fails, an allocation is refused or an internal check fails, after which the
    /// writer is poisoned and the sink holds an unspecified prefix. Under `fits_checksum` on a
    /// seekable sink, a failed seek is `Io`, and so is a sink that is not where it was told to
    /// be after the patch of the checksum cards, as a file opened for appending is not.
    pub fn write_image(&mut self, samples: SampleSlice<'_>) -> Result<()> {
        self.station_3("write_image", samples)?;
        let count = self.sample_count();
        if self.done > 0 {
            return Err(invalid(format!(
                "write_image: image {} is partly written, {} of its {count} samples are still \
                 owed; expected write_at at offset {}",
                self.image,
                count - self.done,
                self.next().0
            )));
        }
        if samples.len() != count {
            return Err(invalid(format!(
                "write_image: {} samples; expected {count}, the sample count of image {}",
                samples.len(),
                self.image
            )));
        }
        self.supply = Some(Supply::Whole);
        let result = self.accept(0, samples, false);
        self.poison_on(result)
    }

    /// A run of the current image: consecutive samples in channel-planar order, at `offset`
    /// samples in channel-planar coordinates (those of `Chunk::range`), which must be the next
    /// run in the image's [`FeedOrder`]. Under [`FeedOrder::Planar`] a run may be any length up
    /// to [`remaining`](Self::remaining) and may cross from one channel into the next; under
    /// [`FeedOrder::RowInterleaved`] the sequence is row 0 of each channel in turn, then row 1,
    /// and a run ends at the latest at the end of its row. An empty run at the expected offset
    /// does nothing.
    ///
    /// `Ok` means the run was accepted, not that it reached the sink: a sink failure for it
    /// surfaces at the latest from the call that completes the image.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidRequest`], with nothing written, in this order: the writer failed
    /// earlier; every image is complete; the samples are not of the image's supplied format;
    /// `offset` is not the next one in the feed order, or the run goes past the end of the
    /// image or of its row. [`Error::Io`] when the sink fails, an allocation is refused or an
    /// internal check fails, after which the writer is poisoned; under `fits_checksum` on a
    /// seekable sink, also for a failed seek or a sink that is not where it was told to be
    /// after the patch of the checksum cards, as a file opened for appending is not.
    pub fn write_at(&mut self, offset: usize, samples: SampleSlice<'_>) -> Result<()> {
        self.station_3("write_at", samples)?;
        let (expected, room) = self.next();
        let order = self.feed();
        if offset != expected {
            return Err(invalid(format!(
                "write_at: offset {offset} is not the next sample of image {} in {order:?} \
                 order; expected {expected}",
                self.image
            )));
        }
        let length = samples.len();
        if length > room {
            let image = self.image;
            return Err(invalid(match order {
                FeedOrder::RowInterleaved => {
                    let (row, channel) = self.row_and_channel();
                    format!(
                        "write_at: a run of {length} samples at offset {offset} goes past the end \
                         of row {row} of channel {channel} of image {image} in RowInterleaved \
                         order; expected at most {room}"
                    )
                }
                FeedOrder::Planar => format!(
                    "write_at: a run of {length} samples at offset {offset} goes past the end of \
                     image {image}; expected at most {room}"
                ),
            }));
        }
        if length == 0 {
            return Ok(());
        }
        self.supply = Some(Supply::Runs);
        let accumulate = order == FeedOrder::RowInterleaved && self.channels() > 1;
        let result = self.accept(offset, samples, accumulate);
        self.poison_on(result)
    }

    /// Completes the write: checks that every image is complete, flushes the sink once, and
    /// returns it with the final report, whose [`WriteReport::bytes_written`] is the length of
    /// the unit from where the sink stood when the writer was built. A FITS file, and an XISF
    /// unit whose header went out at open, is whole in the sink when the last image's last
    /// sample has been accepted, so `finish` writes nothing to it. An XISF unit that compresses
    /// or checksums its blocks has its header written here, every stored size, digest and
    /// position in it: on a sequential sink the unit is held, and the header then the blocks go
    /// out; on a seekable one the blocks are in the sink already, and the header is written
    /// into the reservation the opener wrote, after a check that it fits there. Its report then
    /// states each block's [`stored_bytes`](crate::ImageReport::stored_bytes), and a block that
    /// did not shrink adds a [`Note`](crate::Effect::Note) on its image. It never syncs a file:
    /// durability is the caller's, through the `File` it returns.
    ///
    /// A caller that may be short of samples asks [`remaining`](Self::remaining) first: the
    /// call consumes the writer whatever its outcome, and a failed one returns neither the sink
    /// nor a report. A caller that wants the sink back after a failure passes `&mut` its sink
    /// to the opener.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidRequest`] when the writer failed earlier, and when an image is
    /// incomplete, naming it and the samples still owed, with nothing written.
    /// [`Error::Io`] when the flush fails; for a header written here also when the sink fails,
    /// an allocation is refused or an internal check fails, the sink then holding an
    /// unspecified prefix, and, on a seekable sink, when a seek fails or the sink is not where
    /// it was told to be after the header is written, as a file opened for appending is not.
    pub fn finish(mut self) -> Result<(W, WriteReport)> {
        if self.poisoned {
            return Err(invalid(POISONED));
        }
        if let Some(image) = self.image_index() {
            return Err(invalid(format!(
                "finish: image {image} is incomplete, {} of its {} samples are still owed; \
                 expected every image complete",
                self.remaining(),
                self.sample_count()
            )));
        }
        if self.holds_unit() {
            self.write_unit()?;
        } else if let (true, Some(seek)) = (self.reserves(), self.out.seek) {
            self.write_reserved(seek)?;
        }
        self.out.sink.flush()?;
        let mut report = self.plan.report;
        for (i, block) in self.unit.iter().enumerate() {
            report.stored(i, block.size, block.shrank);
        }
        report.bytes_written = Some(self.out.written);
        Ok((self.out.sink, report))
    }

    // -------------------------------------------------------------- station 3

    /// Checks 1 to 3 of station 3, which both write calls share.
    fn station_3(&self, call: &str, samples: SampleSlice<'_>) -> Result<()> {
        if self.poisoned {
            return Err(invalid(POISONED));
        }
        let Some(image) = self.image_index() else {
            return Err(invalid(format!(
                "{call}: every image is complete; expected no more samples"
            )));
        };
        let report = &self.plan.report.images()[image];
        let supplied = report.supplied_format();
        if samples.format() != supplied {
            let (written, stored) = (report.written_format(), report.stored_format());
            let encoding = if written != supplied || stored != supplied {
                format!(" (written as {written:?} and stored as {stored:?})")
            } else {
                String::new()
            };
            return Err(invalid(format!(
                "{call}: samples of {:?}; expected {supplied:?}, the format image {image} was \
                 described with{encoding}",
                samples.format()
            )));
        }
        Ok(())
    }

    /// The next channel-planar offset in the feed order, and how long a run there may be.
    ///
    /// Every product here is at most the image's sample count, which station 1 fitted in a
    /// `usize`.
    fn next(&self) -> (usize, usize) {
        let Some(spec) = self.plan.document.images().get(self.image) else {
            return (0, 0);
        };
        let left = spec.sample_count() - self.done;
        match spec.feed_order() {
            FeedOrder::Planar => (self.done, left),
            FeedOrder::RowInterleaved => {
                let width = spec.width() as usize;
                let plane = width * spec.height() as usize;
                let (row, channel) = self.row_and_channel();
                let column = self.done % width;
                (channel * plane + row * width + column, width - column)
            }
        }
    }

    /// The row and the channel the next sample is in, in row-interleaved order.
    fn row_and_channel(&self) -> (usize, usize) {
        let Some(spec) = self.plan.document.images().get(self.image) else {
            return (0, 0);
        };
        let width = spec.width() as usize;
        let rows = width * spec.channels() as usize;
        (self.done / rows, (self.done % rows) / width)
    }

    fn count(&self) -> usize {
        self.plan.document.images().len()
    }

    fn sample_count(&self) -> usize {
        self.plan
            .document
            .images()
            .get(self.image)
            .map_or(0, |i| i.sample_count())
    }

    fn feed(&self) -> FeedOrder {
        self.plan
            .document
            .images()
            .get(self.image)
            .map_or(FeedOrder::Planar, |i| i.feed_order())
    }

    fn channels(&self) -> u32 {
        self.plan
            .document
            .images()
            .get(self.image)
            .map_or(1, |i| i.channels())
    }

    /// How image `image`'s block is woven from its channels, when it is stored in `Normal`
    /// pixel storage with more than one: the storage of an XISF unit alone.
    fn interleave(&self, image: usize) -> Option<Interleave> {
        let spec = self.plan.document.images().get(image)?;
        let woven = self.plan.report.target() == Format::Xisf
            && spec.pixel_storage == Some(PixelStorage::Normal)
            && spec.channels() > 1;
        woven.then(|| Interleave {
            channels: spec.channels() as usize,
            plane: spec.width() as usize * spec.height() as usize,
            width: spec.width() as usize,
        })
    }

    // -------------------------------------------------------------- the bytes

    /// A failure after station 3 poisons the writer.
    fn poison_on(&mut self, result: Result<()>) -> Result<()> {
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }

    /// What every opener writes: an XISF unit's header whole, or the reservation of one written
    /// last; or a data-less primary, and the first image's header unless its data unit is held.
    fn at_open(&mut self) -> Result<()> {
        if self.holds_unit() {
            // Every header and block waits for `finish`, the property blocks stored.
            self.headers = self.hdus.len();
            return self.store_properties();
        }
        if self.reserves() {
            // The header written at `finish` states the time, which is read once, here.
            if let Some(header) = &mut self.plan.xisf {
                fix_time(header);
            }
            // The preamble, the header at its longest and the bytes to the first block: zero,
            // so that no signature exists until `finish` writes the header over them.
            let length = self.hdus.first().map_or(0, |unit| unit.end);
            let zeros = zeroed(length, "the XISF header reservation")?;
            self.out.write(&zeros).map_err(|f| self.fault(f))?;
            drop(zeros);
            self.headers = self.hdus.len();
            self.check_end(0)?;
            // The attached property blocks stream after the reservation, and the first pixel
            // block begins where the last of them ends.
            self.store_properties()?;
            let end = self.properties.iter().filter_map(|p| p.place).next_back();
            if let (Some(end), Some(first)) = (end, self.hdus.get_mut(1)) {
                first.begin = end.end;
            }
            return Ok(());
        }
        if self.plan.xisf.is_some() {
            // Under no codec and no digest, every property block is stored as it is.
            self.store_properties()?;
        }
        if let Some(header) = &self.plan.xisf {
            let (length, fill) = self
                .hdus
                .first()
                .map_or((0, 0), |unit| (unit.header, unit.fill));
            let mut bytes = plain_buffer(length, "the XISF header")?;
            xisf_header(header, &self.hdus, &self.properties, &[], &mut bytes)
                .map_err(|o| self.failed(o))?;
            self.out.write(&bytes).map_err(|f| self.fault(f))?;
            self.out.zeros(fill).map_err(|f| self.fault(f))?;
            self.out.flush().map_err(|f| self.fault(f))?;
            // One header states every block, so no image's samples wait for one.
            self.headers = self.hdus.len();
            self.check_end(0)?;
            return self.write_properties();
        }
        if self.plan.fits.first().is_some_and(|h| h.image.is_none()) {
            self.write_header()?;
        }
        if !self.plan.fits.is_empty() && !self.holds_data_unit(self.headers) {
            self.write_header()?;
        }
        Ok(())
    }

    /// Every property block of an XISF unit, stored by the opener one at a time in file order:
    /// through its encoder a subblock at a time, from the description's bytes, which are never
    /// copied, into one output buffer released before the next block; or, under no codec, as
    /// it is; and digested when an algorithm is chosen. An attached block streams to the sink
    /// in a unit whose header goes into its reservation, placed where the one before it ends
    /// and followed by the zero bytes to the next aligned position. Any other stored form is
    /// kept: the inline and embedded ones for the header, and the attached ones of a held unit
    /// to `finish`.
    fn store_properties(&mut self) -> Result<()> {
        let streams = !self.out.holds;
        let alignment = u64::from(self.plan.settings.block_alignment.max(1));
        for k in 0..self.properties.len() {
            let attached = self.properties[k].place.is_some();
            let to_sink = streams && attached && self.reserves();
            let bytes = self.properties[k].bytes.clone();
            let bytes = bytes.as_slice();
            let len = bytes.len() as u64;
            let begin = self.out.written;
            let mut block = HeldBlock::default();
            match self.properties[k].coding {
                None => {
                    let mut hasher = self.plan.settings.checksum.and_then(Hasher::new);
                    if let Some(hasher) = &mut hasher {
                        hasher.update(bytes);
                    }
                    if to_sink {
                        self.out.write(bytes).map_err(|f| self.fault(f))?;
                    }
                    block.size = len;
                    block.subblocks = vec![(len, len)];
                    block.digest = hasher.map(Hasher::finish);
                }
                Some(compression) => {
                    let Some(header) = self.plan.xisf.as_ref() else {
                        return Ok(());
                    };
                    let cut = Cut {
                        header,
                        compression: Some(compression),
                        digest: self.plan.settings.checksum,
                        block: Block::Property(k),
                    };
                    let n = cut.subblock(0);
                    let mut output = encoder_output(Some(compression), n, Block::Property(k))?;
                    let mut start = 0;
                    loop {
                        let length = cut.subblock(start);
                        if length == 0 {
                            break;
                        }
                        let end = start + length;
                        let piece = bytes.get(start as usize..end as usize).unwrap_or_default();
                        let stored = cut.store(
                            &mut block,
                            Piece::Borrowed(piece),
                            length,
                            &mut output,
                            &mut self.out,
                            !to_sink,
                        );
                        stored.map_err(|f| {
                            fault(&self.plan, &self.out, self.supply, self.observed, f)
                        })?;
                        start = end;
                    }
                    block.digest = cut
                        .digest
                        .and_then(|algorithm| {
                            block.hasher.take().or_else(|| Hasher::new(algorithm))
                        })
                        .map(Hasher::finish);
                    block.coded = block.shrank;
                }
            }
            if to_sink {
                let ends = begin.checked_add(block.size);
                // A pixel block always follows, at the next aligned position.
                let end = ends.and_then(|ends| ends.checked_next_multiple_of(alignment));
                let (Some(ends), Some(end)) = (ends, end) else {
                    return Err(self.failed(Observed::Position {
                        base: begin,
                        offset: block.size,
                    }));
                };
                self.out.zeros(end - ends).map_err(|f| self.fault(f))?;
                self.out.flush().map_err(|f| self.fault(f))?;
                self.properties[k].place = Some(Hdu {
                    begin,
                    header: 0,
                    samples: block.size,
                    fill: end - ends,
                    end,
                });
                self.check_property_end(k)?;
            }
            self.properties[k].block = block;
        }
        Ok(())
    }

    /// The attached property blocks, each after the one before it, at the places the layout
    /// gave them: from the description's bytes, or from the stored form a held unit kept,
    /// each segment released once the sink has it.
    fn write_properties(&mut self) -> Result<()> {
        for k in 0..self.properties.len() {
            let Some(place) = self.properties[k].place else {
                continue;
            };
            match self.properties[k].coding {
                None => {
                    let bytes = self.properties[k].bytes.clone();
                    self.out
                        .write(bytes.as_slice())
                        .map_err(|f| self.fault(f))?;
                }
                Some(_) => {
                    for segment in std::mem::take(&mut self.properties[k].block.segments) {
                        self.out.write(&segment).map_err(|f| self.fault(f))?;
                    }
                }
            }
            self.out.zeros(place.fill).map_err(|f| self.fault(f))?;
            self.out.flush().map_err(|f| self.fault(f))?;
            self.check_property_end(k)?;
        }
        Ok(())
    }

    /// Attached property block `k` ends where the layout placed its end.
    fn check_property_end(&self, k: usize) -> Result<()> {
        let planned = self
            .properties
            .get(k)
            .and_then(|p| p.place)
            .map_or(0, |p| p.end);
        if self.out.written != planned {
            return Err(self.failed(Observed::BlockEnd {
                block: Block::Property(k),
                at: self.out.written,
                planned,
            }));
        }
        Ok(())
    }

    /// An XISF unit whose header is written last, held to `finish` on a sequential sink, or
    /// one whose blocks are embedded, held on either sink.
    fn holds_unit(&self) -> bool {
        self.out.holds
    }

    /// An XISF unit whose header is written last into the reservation the opener writes, on a
    /// seekable sink, its blocks streamed.
    fn reserves(&self) -> bool {
        !self.out.holds && header_last(&self.plan)
    }

    /// Whether image `image`'s shuffled block is gathered from the caller's samples, one
    /// subblock at a time, once they have all arrived: supplied whole, with no conversion.
    /// Under runs or a conversion it is accumulated first.
    fn gathers(&self, image: usize) -> bool {
        self.supply == Some(Supply::Whole)
            && self.plan.conversions.get(image).is_none_or(Option::is_none)
    }

    /// Whether HDU `h`'s data unit is held, to be summed before its header is written: under
    /// `fits_checksum` on a sequential sink, for an HDU that has one.
    fn holds_data_unit(&self, h: usize) -> bool {
        self.out.seek.is_none()
            && self
                .plan
                .fits
                .get(h)
                .is_some_and(|p| p.sums && p.image.is_some())
    }

    /// The next header, rendered from the plan into one buffer and handed to the sink whole. A
    /// data-less primary is complete with its header, so its checksum cards are final; an image's
    /// header written before its samples carries them blank, and the sum of its data unit
    /// starts.
    fn write_header(&mut self) -> Result<()> {
        let h = self.headers;
        let Some(planned) = self.plan.fits.get(h) else {
            return Ok(());
        };
        let (dataless, sums) = (planned.image.is_none(), planned.sums);
        let step_4 = match (sums, dataless) {
            (false, _) => Sums::Absent,
            (true, true) => Sums::Summed(0),
            (true, false) => Sums::Unknown,
        };
        let buffer = self.render(h, step_4)?;
        self.out.flush().map_err(|f| self.fault(f))?;
        self.out.write(&buffer).map_err(|f| self.fault(f))?;
        self.headers += 1;
        if dataless {
            self.check_end(h)?;
        } else if sums {
            self.out.sum = Some(OnesSum::default());
        }
        Ok(())
    }

    /// HDU `h`'s header, rendered from the plan into one buffer, with header step 4 as `step_4`
    /// gives it. Once the data unit's sum is known, `CHECKSUM` is computed over the header as
    /// rendered with the final `DATASUM` and sixteen zeros in `CHECKSUM`, and its encoding
    /// written over the zeros.
    fn render(&self, h: usize, step_4: Sums) -> Result<Vec<u8>> {
        let (Some(planned), Some(hdu)) = (self.plan.fits.get(h), self.hdus.get(h)) else {
            return Ok(Vec::new());
        };
        let mut buffer = plain_buffer(hdu.header, "a FITS header")?;
        let records = render_fits(planned, step_4, &mut buffer);
        if records != planned.records {
            let observed = Observed::HeaderRecords {
                hdu: h,
                rendered: records,
                planned: planned.records,
            };
            return Err(self.failed(observed));
        }
        if let Sums::Summed(data) = step_4 {
            let mut header = OnesSum::default();
            header.add(&buffer);
            let total = ones_add(header.value(), data);
            // `CHECKSUM` is the record before `END`; the plan counted both.
            let at = self.sum_records(h, records, &buffer, 2, 1)?;
            seal(&mut buffer[at], !total);
        }
        Ok(buffer)
    }

    /// Where, in HDU `h`'s rendered header of `records` records, the `count` checksum records
    /// that start `back` records from its end lie. Their place follows from the plan's count;
    /// a header where they are not is the `position-overflow` check, so that no other record
    /// is sealed or patched in their place.
    fn sum_records(
        &self,
        h: usize,
        records: u64,
        header: &[u8],
        back: u64,
        count: u64,
    ) -> Result<std::ops::Range<usize>> {
        let range = records
            .checked_sub(back)
            .and_then(|first| {
                let from = first.checked_mul(RECORD as u64)?;
                Some(from..from.checked_add(count.checked_mul(RECORD as u64)?)?)
            })
            .filter(|range| range.end <= header.len() as u64)
            .and_then(|range| {
                Some(usize::try_from(range.start).ok()?..usize::try_from(range.end).ok()?)
            });
        range.ok_or_else(|| {
            self.failed(Observed::SumCards {
                hdu: h,
                count,
                back,
                records,
                bytes: header.len() as u64,
            })
        })
    }

    /// Accepts samples of the current image at channel-planar `offset`, checked by station 3.
    ///
    /// The run is cut into pieces that each lie in one channel and, under a conversion, fit the
    /// scratch. Each piece is shown to the observer as supplied, converted by the function the
    /// plan holds for the image if any, shown again in the written format, and then stored: the
    /// image's header first when the piece is its first, and the image completed when the run
    /// holds its last sample.
    fn accept(&mut self, offset: usize, samples: SampleSlice<'_>, accumulate: bool) -> Result<()> {
        let image = self.image;
        // The HDUs before the first image's: a data-less primary, or an XISF unit's header.
        let dataless = self.hdus.len() - self.count();
        let held = self.holds_data_unit(image + dataless);
        // A header goes out when its image's first samples arrive; the first went out at open.
        let header = self.done == 0 && self.headers == image + dataless && !held;
        let report = &self.plan.report.images()[image];
        let (flip, stored) = (report.unsigned_offset(), report.stored_format());
        // An image in `Normal` storage is woven from its channels, which spans the block. Whole
        // and unconverted, the caller's buffer is strided when the block is placed. Fed a row of
        // every channel at a time, a row is held and woven as its last channel arrives, unless
        // the block is shuffled, which spans it anyway. Any other arrival is accumulated, each
        // sample stored where it lies in the block.
        let interleave = self.interleave(image);
        let shuffle = report.compression().is_some_and(|c| c.shuffle);
        let strided = interleave.is_some() && self.gathers(image);
        let rows = interleave.is_some()
            && !strided
            && !shuffle
            && self.supply == Some(Supply::Runs)
            && self.feed() == FeedOrder::RowInterleaved;
        // A data unit summed before its header is accumulated whole, whatever the supply: one
        // rule per sink kind, with no hashing pass ahead of a streaming one for a whole image.
        let accumulate = held
            || match interleave {
                Some(_) => !(strided || rows),
                None => accumulate,
            };
        // A compressed block streams into its subblocks when its samples arrive in stored
        // order. A shuffled one spans the block: supplied whole it is gathered from the
        // caller's samples, and otherwise accumulated first, as is a block fed out of order.
        let into = match report.compression() {
            Some(c) if c.shuffle && self.gathers(image) => Destination::Gathered,
            Some(c) if c.shuffle || accumulate => Destination::Held,
            Some(_) => Destination::Subblock,
            None if accumulate => Destination::Held,
            // A digested or embedded block is stored whole, as one subblock, and held.
            None if self.holds_unit() => Destination::Subblock,
            None => Destination::Run,
        };
        // An uncompressed block whose digest the header states, streamed, is hashed as it goes
        // to the sink, from its first byte.
        if self.done == 0 && self.reserves() && report.compression().is_none() {
            self.out.digest = self.plan.settings.checksum.and_then(Hasher::new);
        }
        if into == Destination::Held && self.held.is_empty() {
            let bytes = self.hdus.get(image + dataless).map_or(0, |h| h.samples);
            let what = format!("the accumulated samples of image {image}");
            self.held = zeroed(bytes, &what)?;
        }
        if into == Destination::Subblock
            && let Some(cut) = cut(&self.plan, image)
        {
            let n = cut.subblock(0);
            if self.coding.input.capacity() == 0 {
                self.coding.input = subblock_input(n, image)?;
            }
            if self.coding.output.is_empty() {
                self.coding.output = encoder_output(cut.compression, n, Block::Image(image))?;
            }
        }
        if rows && self.coding.row.is_empty() {
            let Some(row) = interleave.and_then(|il| {
                (il.channels as u64)
                    .checked_mul(il.width as u64)?
                    .checked_mul(u64::from(stored.bytes()))
            }) else {
                return Err(out_of_memory(u64::MAX, "a row of every channel"));
            };
            self.coding.row = zeroed(row, &format!("a row of every channel of image {image}"))?;
        }
        let reorder = match (interleave, into) {
            (None, _) => Reorder::None,
            (Some(il), Destination::Held) => Reorder::Scatter(il),
            (Some(il), _) if strided => Reorder::Whole(il),
            (Some(il), _) => Reorder::Rows(il),
        };
        let place = Place {
            flip,
            width: stored.bytes() as usize,
            order: match self.plan.report.target() {
                Format::Fits => ByteOrder::Big,
                Format::Xisf => self.plan.settings.byte_order,
            },
            into,
            reorder,
        };
        // The function and the scratch are taken out of the writer for the run, so that the
        // header can be written between the taps and the placement of the first piece; both
        // are put back whatever the outcome. A panic leaves them out, on a poisoned writer.
        let function = self.plan.conversions.get_mut(image).and_then(Option::take);
        let mut scratch = self.scratch.take();
        let result = self.stream(
            offset,
            samples,
            function.as_ref(),
            &mut scratch,
            place,
            header,
        );
        if let Some(slot) = self.plan.conversions.get_mut(image) {
            *slot = function;
        }
        self.scratch = scratch;
        result?;
        self.done += samples.len();
        if self.done == self.sample_count() {
            let whole = (into == Destination::Gathered).then_some(samples);
            self.complete(image + dataless, whole)?;
        }
        Ok(())
    }

    /// The pieces of an accepted run through the taps, the conversion and placement.
    fn stream(
        &mut self,
        offset: usize,
        samples: SampleSlice<'_>,
        function: Option<&Function>,
        scratch: &mut Option<Samples>,
        place: Place,
        mut header: bool,
    ) -> Result<()> {
        let image = self.image;
        // Station 1 fitted the image's sample count in a `usize`, so a plane does too.
        let plane = self
            .plan
            .document
            .images()
            .get(image)
            .map_or(usize::MAX, |s| s.width() as usize * s.height() as usize);
        let per_piece = match function {
            None => usize::MAX,
            Some(function) => {
                let output = function.output();
                let per_piece = (CONVERSION_SCRATCH / u64::from(output.bytes())) as usize;
                if scratch.as_ref().is_none_or(|s| s.format() != output) {
                    // The scratch of another written format is released before this one is
                    // allocated, so that the writer holds one at a time.
                    *scratch = None;
                    *scratch = Some(conversion_scratch(output, per_piece));
                }
                per_piece
            }
        };
        // A whole image is placed once its pieces have been shown, since the block is woven
        // across its channels.
        let whole = matches!(place.reorder, Reorder::Whole(_));
        let mut at = 0;
        while at < samples.len() {
            let position = offset + at;
            let channel = position / plane;
            let channel_end = (channel + 1).saturating_mul(plane) - offset;
            let to = samples
                .len()
                .min(channel_end)
                .min(at.saturating_add(per_piece));
            let piece = part(samples, at, to);
            let channel = channel as u32;
            // Attached code runs with the writer poisoned, so that a panic in it unwinds out of
            // the call and leaves every later call `InvalidRequest`.
            self.poisoned = true;
            self.observer
                .before_conversion(SampleRun::new(image, channel, position, piece));
            let written = match (function, scratch.as_mut()) {
                (None, _) => Some(piece),
                (Some(function), Some(out)) => function.convert(piece, out).then(|| out.as_slice()),
                (Some(_), None) => None,
            };
            self.poisoned = false;
            // Station 3 checked the run's format and the scratch is of the function's output,
            // so the function always runs. Were it not to, nothing is placed, and the check of
            // the data unit's end reports the shortfall.
            if let Some(written) = written {
                self.poisoned = true;
                self.observer
                    .after_conversion(SampleRun::new(image, channel, position, written));
                self.poisoned = false;
                if header {
                    self.write_header()?;
                    header = false;
                }
                if !whole {
                    let cut = cut(&self.plan, image);
                    place
                        .samples(
                            &mut self.out,
                            &mut self.held,
                            &mut self.coding,
                            cut,
                            position,
                            written,
                        )
                        .map_err(|f| fault(&self.plan, &self.out, self.supply, self.observed, f))?;
                }
            }
            at = to;
        }
        if whole {
            // A woven block is XISF, whose header went out at open, so none is owed first.
            let cut = cut(&self.plan, image);
            place
                .samples(
                    &mut self.out,
                    &mut self.held,
                    &mut self.coding,
                    cut,
                    offset,
                    samples,
                )
                .map_err(|f| fault(&self.plan, &self.out, self.supply, self.observed, f))?;
        }
        Ok(())
    }

    /// The last sample of the current image has arrived, the image whole in `whole` when it
    /// was supplied so and its shuffled block is gathered from it: a held data unit's header,
    /// then what is held, go to the sink, then the zero fill to the 2880-byte boundary or the
    /// next XISF block. Under `fits_checksum` on a seekable sink the two checksum cards are then
    /// patched. The writer moves to the next image with this HDU whole in the sink.
    fn complete(&mut self, h: usize, whole: Option<SampleSlice<'_>>) -> Result<()> {
        self.coding.row = Vec::new();
        if self.holds_unit() {
            self.hold(self.image, h, whole)?;
            self.image += 1;
            self.done = 0;
            return Ok(());
        }
        if self.reserves() {
            self.stream_block(h, whole)?;
        } else if self.holds_data_unit(h) {
            let held = std::mem::take(&mut self.held);
            let mut data = OnesSum::default();
            // The fill is zeros, which add nothing to a ones' complement sum: the held samples
            // sum to what the data unit does.
            data.add(&held);
            let header = self.render(h, Sums::Summed(data.value()))?;
            self.out.flush().map_err(|f| self.fault(f))?;
            self.out.write(&header).map_err(|f| self.fault(f))?;
            self.headers += 1;
            self.out.write(&held).map_err(|f| self.fault(f))?;
        } else if !self.held.is_empty() {
            let held = std::mem::take(&mut self.held);
            self.out.flush().map_err(|f| self.fault(f))?;
            self.out.write(&held).map_err(|f| self.fault(f))?;
        }
        let fill = self.hdus.get(h).map_or(0, |hdu| hdu.fill);
        self.out.zeros(fill).map_err(|f| self.fault(f))?;
        self.out.flush().map_err(|f| self.fault(f))?;
        self.check_end(h)?;
        if let (Some(data), Some(seek)) = (self.out.sum.take(), self.out.seek) {
            self.patch(h, data.value(), seek)?;
        }
        self.image += 1;
        self.done = 0;
        Ok(())
    }

    /// The last sample of image `image` of a held unit, HDU `h`, has arrived, and its block is
    /// held as stored, one segment per subblock, until `finish`; in a unit whose header goes
    /// into its reservation each stored subblock goes to the sink instead, and what the block
    /// decided is kept for the header. An unshuffled block fed in
    /// stored order has already streamed into its subblocks. Any other is whole in memory
    /// now: the caller's samples `whole` for a shuffled block supplied so, or the accumulated
    /// image. A shuffled block is gathered from it a subblock at a time into the subblock
    /// buffer, the accumulated image released once the last is gathered and before an unsplit
    /// block's output buffer is allocated; an unshuffled one is cut where it lies. The output
    /// buffer goes with the image.
    fn hold(&mut self, image: usize, h: usize, whole: Option<SampleSlice<'_>>) -> Result<()> {
        let mut held = Some(std::mem::take(&mut self.held)).filter(|b| !b.is_empty());
        let mut coding = std::mem::take(&mut self.coding);
        let Some(cut) = cut(&self.plan, image) else {
            return Ok(());
        };
        let report = &self.plan.report.images()[image];
        let width = report.stored_format().bytes() as usize;
        let (flip, order) = (report.unsigned_offset(), self.plan.settings.byte_order);
        let layout = self.interleave(image);
        let bytes = self.hdus.get(h).map_or(0, |hdu| hdu.samples);
        let shuffle = cut.compression.is_some_and(|c| c.shuffle);
        // A block that streamed has every byte in its subblocks already.
        if coding.at == 0 {
            let n = cut.subblock(0);
            if shuffle {
                coding.input = subblock_input(n, image)?;
            }
            let mut start = 0;
            loop {
                let length = cut.subblock(start);
                if length == 0 {
                    break;
                }
                let end = start + length;
                let last = cut.subblock(end) == 0;
                let missing = Observed::Held {
                    offset: start,
                    samples: length,
                    width: 1,
                    held: bytes,
                };
                let piece = if shuffle {
                    let (from, len) = (start as usize, length as usize);
                    coding.input.resize(len, 0);
                    let gathered = match (whole, held.as_deref()) {
                        (Some(samples), _) => {
                            shuffled_samples(samples, layout, flip, order, from, &mut coding.input)
                        }
                        (None, Some(block)) => shuffled(block, width, from, &mut coding.input),
                        (None, None) => None,
                    };
                    if gathered.is_none() {
                        return Err(self.failed(missing));
                    }
                    if last {
                        held = None;
                        Piece::Last(std::mem::take(&mut coding.input))
                    } else {
                        Piece::Borrowed(&coding.input)
                    }
                } else if last && start == 0 {
                    match held.take() {
                        Some(block) => Piece::Last(block),
                        None => return Err(self.failed(missing)),
                    }
                } else {
                    let range = start as usize..end as usize;
                    match held.as_deref().and_then(|block| block.get(range)) {
                        Some(subblock) => Piece::Borrowed(subblock),
                        None => return Err(self.failed(missing)),
                    }
                };
                if coding.output.is_empty() {
                    coding.output = encoder_output(cut.compression, n, Block::Image(image))?;
                }
                let keep = self.out.holds;
                let stored = cut.store(
                    &mut coding.block,
                    piece,
                    length,
                    &mut coding.output,
                    &mut self.out,
                    keep,
                );
                stored.map_err(|f| fault(&self.plan, &self.out, self.supply, self.observed, f))?;
                start = end;
            }
        }
        drop(held);
        drop(coding.output);
        let mut block = coding.block;
        block.digest = cut
            .digest
            .and_then(|algorithm| block.hasher.take().or_else(|| Hasher::new(algorithm)))
            .map(Hasher::finish);
        block.coded = block.shrank || shuffle;
        self.unit.push(block);
        Ok(())
    }

    /// The last sample of the current image, HDU `h`, has arrived in a unit whose header goes
    /// into its reservation: the rest of its block goes to the sink, a compressed one as
    /// [`hold`](Self::hold) stores it and an uncompressed one from the run buffer or the
    /// accumulated image, its digest then complete. The block is placed where it began, at the
    /// end of the one before rounded to the alignment, and not at its reserved position, which
    /// only bounds it: the next block begins at this one's rounded end.
    fn stream_block(&mut self, h: usize, whole: Option<SampleSlice<'_>>) -> Result<()> {
        let image = self.image;
        let report = self.plan.report.images().get(image);
        if report.is_some_and(|r| r.compression().is_some()) {
            self.hold(image, h, whole)?;
        } else {
            let held = std::mem::take(&mut self.held);
            self.out.flush().map_err(|f| self.fault(f))?;
            if !held.is_empty() {
                self.out.write(&held).map_err(|f| self.fault(f))?;
            }
            let size = self.hdus.get(h).map_or(0, |hdu| hdu.samples);
            self.unit.push(HeldBlock {
                size,
                subblocks: vec![(size, size)],
                digest: self.out.digest.take().map(Hasher::finish),
                ..HeldBlock::default()
            });
        }
        let stored = self.unit.last().map_or(0, |block| block.size);
        let begin = self.hdus.get(h).map_or(0, |hdu| hdu.begin);
        let alignment = u64::from(self.plan.settings.block_alignment.max(1));
        let following = h + 1 < self.hdus.len();
        let ends = begin.checked_add(stored);
        let end = match following {
            true => ends.and_then(|ends| ends.checked_next_multiple_of(alignment)),
            false => ends,
        };
        let (Some(ends), Some(end)) = (ends, end) else {
            return Err(self.failed(Observed::Position {
                base: begin,
                offset: stored,
            }));
        };
        if let Some(hdu) = self.hdus.get_mut(h) {
            *hdu = Hdu {
                begin,
                header: 0,
                samples: stored,
                fill: end - ends,
                end,
            };
        }
        if let Some(next) = self.hdus.get_mut(h + 1) {
            next.begin = end;
        }
        Ok(())
    }

    /// A held unit, at `finish`: the header, rendered once the stored sizes are known and laid
    /// out from them, then each block's segments, each released once the sink has it. An
    /// embedded unit is its header alone, every block's text in it, handed to the sink in one
    /// write once the segments the text encodes are released.
    fn write_unit(&mut self) -> Result<()> {
        let embedded = embeds(&self.plan);
        let Some(mut header) = self.plan.xisf.take() else {
            return Ok(());
        };
        let alignment = self.plan.settings.block_alignment;
        let laid = unit_layout(
            &mut header,
            &self.properties,
            &self.unit,
            !embedded,
            alignment,
        );
        let Laid { hdus, properties } = laid.map_err(|o| self.failed(o))?;
        let places = self.properties.iter_mut().filter(|p| p.place.is_some());
        for (property, place) in places.zip(properties) {
            property.place = Some(place);
        }
        let (length, fill) = hdus.first().map_or((0, 0), |unit| (unit.header, unit.fill));
        // An embedded unit's header holds the text of every block, which the description
        // sizes: it is reserved fallibly, as the other buffers of that kind are.
        let mut bytes = match embedded {
            true => reserve(length, "the embedded XISF unit")?.0,
            false => plain_buffer(length, "the XISF header")?,
        };
        xisf_header(&header, &hdus, &self.properties, &self.unit, &mut bytes)
            .map_err(|o| self.failed(o))?;
        // The header carries the inline and embedded blocks now.
        for property in self.properties.iter_mut().filter(|p| p.place.is_none()) {
            property.block.segments = Vec::new();
        }
        if embedded {
            // Nothing follows the header.
            for block in &mut self.unit {
                block.segments = Vec::new();
            }
        }
        self.hdus = hdus;
        self.out.write(&bytes).map_err(|f| self.fault(f))?;
        drop(bytes);
        self.out.zeros(fill).map_err(|f| self.fault(f))?;
        self.check_end(0)?;
        self.write_properties()?;
        for i in 0..self.unit.len() {
            for segment in std::mem::take(&mut self.unit[i].segments) {
                self.out.write(&segment).map_err(|f| self.fault(f))?;
            }
            let fill = self.hdus.get(i + 1).map_or(0, |hdu| hdu.fill);
            self.out.zeros(fill).map_err(|f| self.fault(f))?;
            self.out.flush().map_err(|f| self.fault(f))?;
            self.check_end(i + 1)?;
        }
        Ok(())
    }

    /// A unit whose header goes into its reservation, at `finish`: its blocks are in the sink,
    /// so the header is rendered with every stored size, digest and position, compared with the
    /// reservation, and only then written over the reservation's first bytes, at the position
    /// the sink stood at when the writer was built. The rest of the reservation keeps the zeros
    /// the opener wrote.
    fn write_reserved(&mut self, seek: SeekFn<W>) -> Result<()> {
        let Some(mut header) = self.plan.xisf.take() else {
            return Ok(());
        };
        let length = self.hdus.first().map_or(0, |unit| unit.header);
        let mut bytes = plain_buffer(length, "the XISF header")?;
        reserved_header(
            &mut header,
            &self.hdus,
            &self.properties,
            &self.unit,
            &mut bytes,
        )
        .map_err(|o| self.failed(o))?;
        // The header carries the inline property blocks now.
        for property in &mut self.properties {
            property.block.segments = Vec::new();
        }
        self.out
            .patch(0, &bytes, seek, "the XISF header")
            .map_err(|f| self.fault(f))
    }

    /// The final `DATASUM` and `CHECKSUM` of HDU `h`, whose data unit sums to `data`, written
    /// over the blank cards its header went out with.
    fn patch(&mut self, h: usize, data: u32, seek: SeekFn<W>) -> Result<()> {
        let header = self.render(h, Sums::Summed(data))?;
        let records = self.plan.fits.get(h).map_or(0, |p| p.records);
        let begin = self.hdus.get(h).map_or(0, |hdu| hdu.begin);
        // `DATASUM` and `CHECKSUM` are the two records before `END`.
        let cards = self.sum_records(h, records, &header, 3, 2)?;
        let Some(position) = begin.checked_add(cards.start as u64) else {
            return Err(self.failed(Observed::Position {
                base: begin,
                offset: cards.start as u64,
            }));
        };
        self.out
            .patch(position, &header[cards], seek, "the checksum cards")
            .map_err(|f| self.fault(f))
    }

    /// The HDU ends where the plan placed its end.
    fn check_end(&self, h: usize) -> Result<()> {
        let planned = self.hdus.get(h).map_or(0, |hdu| hdu.end);
        if self.out.written != planned {
            return Err(self.failed(Observed::HduEnd {
                hdu: h,
                at: self.out.written,
                planned,
            }));
        }
        Ok(())
    }

    fn fault(&self, f: Fault) -> Error {
        fault(&self.plan, &self.out, self.supply, self.observed, f)
    }

    /// A failed internal check, reported with the facts of this write.
    fn failed(&self, observed: Observed) -> Error {
        Failure::new(
            &self.plan,
            self.out.kind(),
            self.supply,
            self.observed,
            observed,
        )
        .into_error()
    }
}

/// A fault in the sink, or of a check its writes made, as the error it is. A free function, so
/// that a call holding a borrow of the writer's plan can make one.
fn fault<W: Write>(
    plan: &WritePlan,
    out: &Out<W>,
    supply: Option<Supply>,
    observer: bool,
    fault: Fault,
) -> Error {
    match fault {
        Fault::Io(error) => Error::Io(error),
        Fault::Check(observed) => {
            Failure::new(plan, out.kind(), supply, observer, observed).into_error()
        }
    }
}

/// Where the stored bytes of one image go.
#[derive(Clone, Copy)]
struct Place {
    flip: bool,
    width: usize,
    /// The stored byte order: big-endian in FITS, the option's in XISF.
    order: ByteOrder,
    into: Destination,
    reorder: Reorder,
}

/// How an image's channels reach its block.
#[derive(Clone, Copy)]
enum Reorder {
    /// In the order the block has.
    None,
    /// Each piece of a channel is stored where it lies in the woven block, which is held.
    Scatter(Interleave),
    /// The whole image, in the caller's channel-planar buffer, is woven as it is placed.
    Whole(Interleave),
    /// A row of every channel is held as it arrives and woven when its last channel is whole.
    Rows(Interleave),
}

/// The ways stored bytes leave a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Destination {
    /// Through the run buffer, to the sink.
    Run,
    /// Into the accumulated image, at the run's offset.
    Held,
    /// Straight into the subblock being filled, of a block stored in the order its samples
    /// arrive.
    Subblock,
    /// Nowhere yet: the shuffled block is gathered from the whole image once it has arrived.
    Gathered,
}

impl Place {
    /// The stored bytes of `samples`, which start at channel-planar `offset`. `cut` is how the
    /// image's block is compressed, for a block that streams into its subblocks.
    fn samples<W: Write>(
        self,
        out: &mut Out<W>,
        held: &mut [u8],
        coding: &mut Coding,
        cut: Option<Cut<'_>>,
        offset: usize,
        samples: SampleSlice<'_>,
    ) -> std::result::Result<(), Fault> {
        match self.reorder {
            Reorder::Scatter(layout) => return self.scatter(layout, held, offset, samples),
            Reorder::Whole(layout) if self.into != Destination::Gathered => {
                return self.weave(layout, out, coding, cut, samples);
            }
            Reorder::Rows(layout) => {
                return self.row(layout, out, coding, cut, offset, samples);
            }
            Reorder::None | Reorder::Whole(_) => {}
        }
        match self.into {
            Destination::Gathered => return Ok(()),
            Destination::Subblock => return self.subblocks(out, coding, cut, offset, samples),
            Destination::Held => {
                // Station 3 put the run inside the image, whose bytes `held` is; a run outside
                // them is the check, never a run left unstored.
                let range = offset.checked_mul(self.width).and_then(|from| {
                    Some(from..from.checked_add(samples.len().checked_mul(self.width)?)?)
                });
                let Some(into) = range.and_then(|range| held.get_mut(range)) else {
                    return Err(Fault::Check(Observed::Held {
                        offset: offset as u64,
                        samples: samples.len() as u64,
                        width: self.width as u64,
                        held: held.len() as u64,
                    }));
                };
                store(samples, self.flip, self.order, into);
                return Ok(());
            }
            Destination::Run => {}
        }
        // The run buffer holds whole samples, at least one: `RUN_BUFFER` is a multiple of
        // every width.
        let per_buffer = out.buffer.capacity() / self.width;
        let unfit = Fault::Check(Observed::RunBuffer {
            samples: samples.len() as u64,
            width: self.width as u64,
            capacity: out.buffer.capacity() as u64,
        });
        if per_buffer == 0 {
            return Err(unfit);
        }
        let mut at = 0;
        while at < samples.len() {
            let to = samples.len().min(at.saturating_add(per_buffer));
            let piece = part(samples, at, to);
            let Some(bytes) = piece.len().checked_mul(self.width) else {
                return Err(unfit);
            };
            let into = out.buffered(bytes)?;
            store(piece, self.flip, self.order, into);
            at = to;
        }
        Ok(())
    }

    /// `samples`, a piece of one channel at channel-planar `offset`, stored where they lie in
    /// the woven block `held`.
    fn scatter(
        self,
        layout: Interleave,
        held: &mut [u8],
        offset: usize,
        samples: SampleSlice<'_>,
    ) -> std::result::Result<(), Fault> {
        let (channel, pixel) = (offset / layout.plane, offset % layout.plane);
        let at = pixel
            .checked_mul(layout.channels)
            .and_then(|sample| sample.checked_add(channel))
            .and_then(|sample| sample.checked_mul(self.width));
        let outside = self.outside(offset, samples.len(), held.len() as u64);
        let Some(into) = at.and_then(|at| held.get_mut(at..)) else {
            return Err(outside);
        };
        store_strided(samples, layout.channels, self.flip, self.order, into).ok_or(outside)
    }

    /// The whole image `samples`, in the caller's channel-planar buffer: woven a few thousand
    /// samples at a time through a buffer on the stack, and placed as the block's bytes.
    fn weave<W: Write>(
        self,
        layout: Interleave,
        out: &mut Out<W>,
        coding: &mut Coding,
        cut: Option<Cut<'_>>,
        samples: SampleSlice<'_>,
    ) -> std::result::Result<(), Fault> {
        let mut stage = [0u8; STAGE];
        let mut first = 0;
        while first < samples.len() {
            let items = (samples.len() - first).min(STAGE / self.width);
            let bytes = &mut stage[..items * self.width];
            let stored = store_items(samples, Some(layout), self.flip, self.order, first, bytes);
            if stored.is_none() {
                return Err(self.outside(first, samples.len() - first, 0));
            }
            self.emit(out, coding, cut, bytes)?;
            first += items;
        }
        Ok(())
    }

    /// `samples`, a piece of one channel of one row at channel-planar `offset`, stored as
    /// the coding's row holds it, one channel after another; once the row's last channel is
    /// whole the row is woven and placed as the block's bytes.
    fn row<W: Write>(
        self,
        layout: Interleave,
        out: &mut Out<W>,
        coding: &mut Coding,
        cut: Option<Cut<'_>>,
        offset: usize,
        samples: SampleSlice<'_>,
    ) -> std::result::Result<(), Fault> {
        let (channel, column) = (offset / layout.plane, offset % layout.plane % layout.width);
        let at = (channel * layout.width + column) * self.width;
        let range = samples
            .len()
            .checked_mul(self.width)
            .and_then(|bytes| Some(at..at.checked_add(bytes)?));
        let outside = self.outside(offset, samples.len(), coding.row.len() as u64);
        let Some(into) = range.and_then(|range| coding.row.get_mut(range)) else {
            return Err(outside);
        };
        store(samples, self.flip, self.order, into);
        if channel + 1 < layout.channels || column + samples.len() < layout.width {
            return Ok(());
        }
        let mut stage = [0u8; STAGE];
        let total = layout.channels * layout.width;
        let mut first = 0;
        while first < total {
            let items = (total - first).min(STAGE / self.width);
            let bytes = &mut stage[..items * self.width];
            let woven = interleave_row(
                &coding.row,
                layout.channels,
                layout.width,
                self.width,
                first,
                bytes,
            );
            if woven.is_none() {
                return Err(self.outside(offset, samples.len(), coding.row.len() as u64));
            }
            self.emit(out, coding, cut, bytes)?;
            first += items;
        }
        Ok(())
    }

    /// Stored `bytes` that are the next of the block, through the run buffer to the sink, or
    /// into the subblock being filled.
    fn emit<W: Write>(
        self,
        out: &mut Out<W>,
        coding: &mut Coding,
        cut: Option<Cut<'_>>,
        bytes: &[u8],
    ) -> std::result::Result<(), Fault> {
        match (self.into, cut) {
            (Destination::Subblock, Some(cut)) => coding.feed(cut, bytes, out),
            (Destination::Subblock, None) => Err(self.outside(0, bytes.len(), 0)),
            _ => {
                out.buffered(bytes.len())?.copy_from_slice(bytes);
                Ok(())
            }
        }
    }

    /// The internal check of a run that does not lie inside the block it is stored in.
    fn outside(self, offset: usize, samples: usize, held: u64) -> Fault {
        Fault::Check(Observed::Held {
            offset: offset as u64,
            samples: samples as u64,
            width: self.width as u64,
            held,
        })
    }

    /// The stored bytes of `samples`, at channel-planar `offset`, converted straight into the
    /// subblocks of `coding`'s block, each compressed once its last byte arrives. The samples
    /// that fit the subblock being filled are stored into it in one pass; a sample that a
    /// boundary cuts is stored on the stack and its bytes go to the subblocks either side.
    fn subblocks<W: Write>(
        self,
        out: &mut Out<W>,
        coding: &mut Coding,
        cut: Option<Cut<'_>>,
        offset: usize,
        samples: SampleSlice<'_>,
    ) -> std::result::Result<(), Fault> {
        let outside = |at: usize, held: u64| {
            Fault::Check(Observed::Held {
                offset: (offset + at) as u64,
                samples: (samples.len() - at) as u64,
                width: self.width as u64,
                held,
            })
        };
        let Some(cut) = cut else {
            return Err(outside(0, 0));
        };
        let mut at = 0;
        while at < samples.len() {
            let Some(room) = coding.room(cut) else {
                return Err(outside(at, coding.at));
            };
            let fit = usize::try_from(room / self.width as u64).unwrap_or(usize::MAX);
            if fit == 0 {
                let mut one = [0u8; 8];
                let one = &mut one[..self.width];
                store(part(samples, at, at + 1), self.flip, self.order, one);
                coding.feed(cut, one, out)?;
                at += 1;
                continue;
            }
            let to = samples.len().min(at.saturating_add(fit));
            let piece = part(samples, at, to);
            let bytes = piece.len() * self.width;
            let from = coding.input.len();
            coding.input.resize(from + bytes, 0);
            store(piece, self.flip, self.order, &mut coding.input[from..]);
            coding.at += bytes as u64;
            coding.complete(cut, out)?;
            at = to;
        }
        Ok(())
    }
}

impl Coding {
    /// The bytes still to arrive in the subblock being filled, or `None` past the block's end.
    fn room(&self, cut: Cut<'_>) -> Option<u64> {
        let end = self.start + cut.subblock(self.start);
        end.checked_sub(self.at).filter(|&room| room > 0)
    }

    /// `bytes` of the block, through as many subblocks as they reach.
    fn feed<W: Write>(
        &mut self,
        cut: Cut<'_>,
        mut bytes: &[u8],
        out: &mut Out<W>,
    ) -> std::result::Result<(), Fault> {
        while !bytes.is_empty() {
            let Some(room) = self.room(cut) else {
                return Err(Fault::Check(Observed::Held {
                    offset: self.at,
                    samples: bytes.len() as u64,
                    width: 1,
                    held: self.at,
                }));
            };
            let take = bytes.len().min(usize::try_from(room).unwrap_or(usize::MAX));
            self.input.extend_from_slice(&bytes[..take]);
            self.at += take as u64;
            bytes = &bytes[take..];
            self.complete(cut, out)?;
        }
        Ok(())
    }

    /// Stores the subblock being filled once its last byte has arrived, into `out` unless the
    /// unit is held. The block's last subblock takes the buffer with it, and the output buffer
    /// goes with it.
    fn complete<W: Write>(
        &mut self,
        cut: Cut<'_>,
        out: &mut Out<W>,
    ) -> std::result::Result<(), Fault> {
        let length = cut.subblock(self.start);
        if self.at < self.start + length {
            return Ok(());
        }
        let last = cut.subblock(self.at) == 0;
        let piece = match last {
            true => Piece::Last(std::mem::take(&mut self.input)),
            false => Piece::Borrowed(&self.input),
        };
        let keep = out.holds;
        cut.store(&mut self.block, piece, length, &mut self.output, out, keep)?;
        self.input.clear();
        self.start = self.at;
        if last {
            self.output = Vec::new();
        }
        Ok(())
    }
}

/// How one block is cut and compressed: the unit's header, which records the subblock size the
/// plan resolved, the block's resolved compression, and which block it is.
#[derive(Clone, Copy)]
struct Cut<'a> {
    header: &'a XisfHeader,
    /// `None` for a block that is digested or embedded and not compressed: one subblock, stored
    /// as it is.
    compression: Option<Compression>,
    /// The algorithm every stored block is digested under.
    digest: Option<Checksum>,
    block: Block,
}

/// A block of an XISF unit: an image's pixel block, or the `k`th property block in file order.
#[derive(Clone, Copy, Debug)]
enum Block {
    Image(usize),
    Property(usize),
}

impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Block::Image(image) => write!(f, "image {image}"),
            Block::Property(k) => write!(f, "property block {k}"),
        }
    }
}

/// How image `image`'s block is cut, compressed and digested, when the plan does either or
/// embeds it: an embedded block is stored, as its text encodes it, before the header is.
fn cut(plan: &WritePlan, image: usize) -> Option<Cut<'_>> {
    let compression = plan.report.images().get(image)?.compression();
    let digest = plan.settings.checksum;
    if compression.is_none() && digest.is_none() && !embeds(plan) {
        return None;
    }
    Some(Cut {
        header: plan.xisf.as_ref()?,
        compression,
        digest,
        block: Block::Image(image),
    })
}

/// A subblock handed to the encoder: borrowed from a buffer that outlives it, or the block's
/// last in a buffer of its own, released before its compressed form is copied out.
enum Piece<'a> {
    Borrowed(&'a [u8]),
    Last(Vec<u8>),
}

impl Piece<'_> {
    fn bytes(&self) -> &[u8] {
        match self {
            Piece::Borrowed(bytes) => bytes,
            Piece::Last(bytes) => bytes,
        }
    }

    /// The subblock's own bytes, in an allocation of their exact length.
    fn into_segment(self) -> Vec<u8> {
        match self {
            Piece::Last(bytes) if bytes.len() == bytes.capacity() => bytes,
            other => other.bytes().to_vec(),
        }
    }
}

impl Cut<'_> {
    /// The length of the subblock that starts `at` bytes into the block, 0 at its end.
    fn subblock(self, at: u64) -> u64 {
        split(self.header, self.block, at)
    }

    /// Subblock `piece`, `planned` bytes as the plan cut it, through its encoder into `output`
    /// and onto `block`: its compressed form, or its own bytes for the raw fallback, checked by
    /// `subblock-growth` before it is placed. Under `keep` it is kept in a segment of its exact
    /// length, as a held unit keeps it; otherwise it is handed to `out` in one write.
    fn store<W: Write>(
        self,
        block: &mut HeldBlock,
        piece: Piece<'_>,
        planned: u64,
        output: &mut [u8],
        out: &mut Out<W>,
        keep: bool,
    ) -> std::result::Result<(), Fault> {
        let length = piece.bytes().len() as u64;
        // An allocation libzstd was refused is the error, ahead of the raw fallback, which
        // would store the subblock as if the encoder had found nothing to shrink.
        let compressed = match self.compression {
            Some(compression) => encode(
                self.header,
                &mut out.encoder,
                compression,
                piece.bytes(),
                output,
            )?,
            None => None,
        };
        let stored = compressed.map_or(length, |n| n as u64);
        if stored > planned {
            return Err(Fault::Check(Observed::SubblockGrowth {
                block: self.block,
                subblock: block.subblocks.len() as u64,
                stored,
                input: planned,
            }));
        }
        // The digest covers each subblock as it is stored, so the block is hashed once.
        if block.subblocks.is_empty() {
            block.hasher = self.digest.and_then(Hasher::new);
        }
        let hash = |block: &mut HeldBlock, bytes: &[u8]| {
            if let Some(hasher) = &mut block.hasher {
                hasher.update(bytes);
            }
        };
        match compressed {
            Some(n) => {
                drop(piece);
                let bytes = output.get(..n).unwrap_or_default();
                hash(block, bytes);
                match keep {
                    true => block.segments.push(bytes.to_vec()),
                    false => out.write(bytes)?,
                }
            }
            None => {
                hash(block, piece.bytes());
                match keep {
                    true => block.segments.push(piece.into_segment()),
                    false => out.write(piece.bytes())?,
                }
            }
        }
        block.size = block.size.saturating_add(stored);
        block.shrank |= compressed.is_some();
        block.subblocks.push((stored, length));
        Ok(())
    }
}

/// The subblock buffer of image `image`, room for its longest subblock, `n` bytes: one
/// fallible reservation, cleared and refilled for each subblock.
fn subblock_input(n: u64, image: usize) -> Result<Vec<u8>> {
    let (input, _) = reserve(n, &format!("the subblock buffer of image {image}"))?;
    Ok(input)
}

/// `B(n)` for a block of `compression` whose longest subblock is `n` bytes: one fallible
/// allocation, reused for each of `block`'s subblocks. Empty for a block that is digested and
/// not compressed, which no encoder sees.
fn encoder_output(compression: Option<Compression>, n: u64, block: Block) -> Result<Vec<u8>> {
    let Some(compression) = compression else {
        return Ok(Vec::new());
    };
    let what = format!("the encoder output buffer of {block}");
    let output = zeroed(output_buffer(compression.codec, n), &what)?;
    Ok(output)
}

/// Whether the unit is XISF with embedded blocks: its header carries each block as text, so it
/// is held to `finish` on either sink.
fn embeds(plan: &WritePlan) -> bool {
    plan.xisf.is_some() && plan.settings.location != BlockLocation::Attachment
}

/// Whether the unit's header is written last: an XISF unit whose blocks are compressed or
/// digested, since the header states what the stored bytes decided. A sequential sink holds
/// the unit to `finish`; a seekable one streams its blocks after the header's reservation.
fn header_last(plan: &WritePlan) -> bool {
    plan.settings.checksum.is_some()
        || plan
            .report
            .images()
            .iter()
            .any(|r| r.compression().is_some())
}

impl<W: Write> Out<W> {
    fn kind(&self) -> SinkKind {
        if self.seek.is_some() {
            SinkKind::Seekable
        } else {
            SinkKind::Sequential
        }
    }

    /// `n` bytes at the end of the run buffer, which is handed to the sink first if they do not
    /// fit; `n` is at most its capacity.
    fn buffered(&mut self, n: usize) -> std::result::Result<&mut [u8], Fault> {
        if self.buffer.len() + n > self.buffer.capacity() {
            self.flush()?;
        }
        let at = self.buffer.len();
        self.buffer.resize(at + n, 0);
        Ok(&mut self.buffer[at..])
    }

    /// `n` zero bytes after what the run buffer holds: the fill to the 2880-byte boundary, or
    /// the gap the alignment puts after an XISF header or block. They go through the run buffer
    /// when the writer has one, and are otherwise handed to the sink from [`ZEROS`]: a writer
    /// with no run buffer allocates no gap, whose size `residency` does not count.
    fn zeros(&mut self, n: u64) -> std::result::Result<(), Fault> {
        let mut left = n;
        while left > 0 {
            let capacity = self.buffer.capacity();
            let room = if capacity == 0 { ZEROS.len() } else { capacity };
            let length = usize::try_from(left).map_or(room, |left| left.min(room));
            match capacity {
                0 => self.write(&ZEROS[..length])?,
                _ => self.buffered(length)?.fill(0),
            }
            left -= length as u64;
        }
        Ok(())
    }

    /// Hands the run buffer to the sink, and empties it.
    fn flush(&mut self) -> std::result::Result<(), Fault> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let buffer = std::mem::take(&mut self.buffer);
        let result = self.write(&buffer);
        self.buffer = buffer;
        self.buffer.clear();
        result
    }

    /// Writes `bytes`, which are `what`, over what the sink holds at `at`, from `start`, and
    /// seeks back to the end of what was written. A sink that stands anywhere else after that
    /// seek, as a file opened for appending does, which writes at its end whatever the seek, is
    /// a sink fault.
    fn patch(
        &mut self,
        at: u64,
        bytes: &[u8],
        seek: SeekFn<W>,
        what: &str,
    ) -> std::result::Result<(), Fault> {
        let length = bytes.len() as u64;
        let end = at.checked_add(length).filter(|&end| end <= self.written);
        let back = end.and_then(|end| i64::try_from(self.written - end).ok());
        let (Some(_), Some(back)) = (end, back) else {
            return Err(Fault::Check(Observed::Bound {
                at,
                length,
                bound: self.written,
            }));
        };
        // Both fit, since the opener checked `start + bound`; checked regardless, before the
        // seek they would aim.
        let past = |offset: u64| {
            self.start
                .checked_add(offset)
                .ok_or(Fault::Check(Observed::Position {
                    base: self.start,
                    offset,
                }))
        };
        let expected = past(self.written)?;
        let target = past(at)?;
        seek(&mut self.sink, SeekFrom::Start(target))?;
        self.sink.write_all(bytes)?;
        // Back by the distance, not to the absolute end: an appending sink would land at the
        // expected position after an absolute seek too, and the check below would not see it.
        let now = seek(&mut self.sink, SeekFrom::Current(back))?;
        if now != expected {
            return Err(Fault::Io(io::Error::other(format!(
                "after patching {what} the sink stands at byte {now}, and the unit ends at byte \
                 {expected}: the sink writes elsewhere than it seeks to, as a file opened for \
                 appending does, so {what} cannot be patched"
            ))));
        }
        Ok(())
    }

    /// One `write_all`, after the position it ends at is checked against the unit's bound.
    fn write(&mut self, bytes: &[u8]) -> std::result::Result<(), Fault> {
        let end = self
            .written
            .checked_add(bytes.len() as u64)
            .filter(|&end| end <= self.bound && self.start.checked_add(end).is_some());
        let Some(end) = end else {
            return Err(Fault::Check(Observed::Bound {
                at: self.written,
                length: bytes.len() as u64,
                bound: self.bound,
            }));
        };
        self.sink.write_all(bytes)?;
        self.written = end;
        if let Some(sum) = &mut self.sum {
            sum.add(bytes);
        }
        if let Some(digest) = &mut self.digest {
            digest.update(bytes);
        }
        Ok(())
    }
}

/// Header step 4 as a header is rendered.
#[derive(Clone, Copy, Debug)]
enum Sums {
    /// No `fits_checksum`: no step 4.
    Absent,
    /// The HDU is not complete: both cards blank.
    Unknown,
    /// The HDU's data unit sums to this: the final cards.
    Summed(u32),
}

/// The zero bytes a writer with no run buffer hands the sink for a fill or a gap, a piece at a
/// time: at least the longest gap an alignment of at most 65,535 bytes leaves, so that any gap
/// goes out in one write.
static ZEROS: [u8; 64 << 10] = [0; 64 << 10];

/// One header record.
const RECORD: usize = 80;

/// The ones' complement sum of bytes read as big-endian 32-bit unsigned integers (FITS 4.0
/// Appendix J.1): a carry out of bit 31 is added back into bit 0. The bytes may arrive in any
/// pieces: up to three that do not yet make a word are kept until the next, so the sum is the
/// same however a data unit is cut into runs.
#[derive(Clone, Copy, Debug, Default)]
struct OnesSum {
    total: u32,
    pending: [u8; 4],
    /// The bytes of `pending` in use, at most three between calls.
    held: usize,
}

impl OnesSum {
    fn add(&mut self, mut bytes: &[u8]) {
        if self.held > 0 {
            let take = (4 - self.held).min(bytes.len());
            self.pending[self.held..self.held + take].copy_from_slice(&bytes[..take]);
            self.held += take;
            bytes = &bytes[take..];
            if self.held < 4 {
                return;
            }
            self.total = ones_add(self.total, u32::from_be_bytes(self.pending));
            self.held = 0;
        }
        let (words, rest) = bytes.as_chunks::<4>();
        for word in words {
            self.total = ones_add(self.total, u32::from_be_bytes(*word));
        }
        self.pending[..rest.len()].copy_from_slice(rest);
        self.held = rest.len();
    }

    /// The sum, bytes still pending completed with zeros: a header and a data unit are whole
    /// 2880-byte blocks, so none are pending at the end of either.
    fn value(&self) -> u32 {
        let mut last = [0u8; 4];
        last[..self.held].copy_from_slice(&self.pending[..self.held]);
        ones_add(self.total, u32::from_be_bytes(last))
    }
}

/// `a + b` in ones' complement: the carry out of bit 31 goes back into bit 0. The sum before
/// the carry is at most `2^32 - 2` when there is one, so adding it back does not overflow.
fn ones_add(a: u32, b: u32) -> u32 {
    let (sum, carry) = a.overflowing_add(b);
    sum + u32::from(carry)
}

/// The HDUs of the file in order, with their sizes and where each ends; `None` when a size does
/// not compute, which the plan's step 6a refused.
fn layout(plan: &WritePlan) -> Option<Vec<Hdu>> {
    let mut end: u64 = 0;
    let mut hdus = Vec::with_capacity(plan.fits.len());
    for header in &plan.fits {
        let bytes = header
            .records
            .checked_mul(80)?
            .checked_next_multiple_of(FITS_BLOCK)?;
        let (samples, data) = match header.image {
            None => (0, 0),
            Some(i) => {
                let spec = plan.document.images().get(i)?;
                let report = plan.report.images().get(i)?;
                let samples = (spec.sample_count() as u64)
                    .checked_mul(u64::from(report.stored_format().bytes()))?;
                (samples, samples.checked_next_multiple_of(FITS_BLOCK)?)
            }
        };
        let begin = end;
        end = end.checked_add(bytes)?.checked_add(data)?;
        hdus.push(Hdu {
            begin,
            header: bytes,
            samples,
            fill: data - samples,
            end,
        });
    }
    Some(hdus)
}

/// An XISF unit as laid out: its HDUs, the header and then each image's pixel block, and
/// beside them where each attached property block lies, in file order.
struct Laid {
    hdus: Vec<Hdu>,
    properties: Vec<Hdu>,
}

/// The HDUs of an XISF unit: its header, through the zero bytes before the first block, then
/// each image's pixel block and the zero bytes before the next; and the attached property
/// blocks, which lie between the two. The positions are the least fixed point of § Writing
/// XISF → File layout, from the header's length as the plan counted it and the blocks' exact
/// sizes. The pixel blocks are attached when `location` says so, whatever the header states,
/// so that a header whose attachments are not those blocks is the failed check.
#[cfg(feature = "xisf")]
fn xisf_layout(header: &XisfHeader, settings: &Settings) -> std::result::Result<Laid, Observed> {
    use crate::xisf::encode::Location;
    let pixels: Vec<u64> = header
        .images
        .iter()
        .map(|image| image.block.bytes)
        .collect();
    let properties = header
        .property_blocks()
        .filter(|(stored, _, _)| matches!(stored.location, Location::Attachment))
        .count();
    placed(
        header.counted,
        &header.attachments(),
        properties,
        &pixels,
        settings.location == BlockLocation::Attachment,
        settings.block_alignment,
    )
}

/// The layout of a held unit at `finish`, from the stored sizes of its `properties` and its
/// pixel `blocks`: `XISF:CompressionCodecs` and `XISF:CompressionLevel` settled from what was
/// stored, the creation time fixed, and the header's length less its positions' digits measured
/// by rendering it with every position `0`, one digit each, and without the text of its inline
/// and embedded blocks, whose length is their stored size's: a header measured holds no second
/// copy of the text. `attached`: the pixel blocks are attachments.
#[cfg(feature = "xisf")]
fn unit_layout(
    header: &mut XisfHeader,
    properties: &[StoredProperty],
    blocks: &[HeldBlock],
    attached: bool,
    alignment: u16,
) -> std::result::Result<Laid, Observed> {
    use crate::xisf::encode::{Blocks, Location};
    let pixels = decided(blocks, false);
    let stated = property_decided(properties, false);
    header.settle_codecs(Blocks {
        properties: &stated,
        pixels: &pixels,
    });
    let time = *header.time.get_or_insert_with(std::time::SystemTime::now);
    let sizes: Vec<u64> = pixels.iter().map(|d| d.size).collect();
    let mut attachments = Vec::new();
    let mut text = 0u64;
    let locations = header
        .property_blocks()
        .map(|(stored, _, _)| stored.location);
    let property_blocks = locations.zip(stated.iter().map(|d| d.size));
    let locations = header.images.iter().map(|image| image.block.location);
    let pixel_blocks = locations.zip(sizes.iter().copied());
    for (location, size) in property_blocks.chain(pixel_blocks) {
        let length = match location {
            Location::Embedded(encoding) | Location::Inline(encoding) => encoding.text(size),
            Location::Attachment => {
                attachments.push(size);
                Some(0)
            }
        };
        text = length
            .and_then(|length| text.checked_add(length))
            .ok_or(Observed::UnitSize)?;
    }
    let mut probe = Vec::new();
    let measured = Blocks {
        properties: &stated,
        pixels: &pixels,
    };
    header.render(time, &vec![0; attachments.len()], measured, &mut probe);
    let f = (probe.len() as u64)
        .checked_sub(attachments.len() as u64)
        .and_then(|f| f.checked_add(text))
        .ok_or(Observed::UnitSize)?;
    let attached_properties = header
        .property_blocks()
        .filter(|(stored, _, _)| matches!(stored.location, Location::Attachment))
        .count();
    placed(
        f,
        &attachments,
        attached_properties,
        &sizes,
        attached,
        alignment,
    )
}

/// A build without the `xisf` feature resolves no XISF header.
#[cfg(not(feature = "xisf"))]
fn unit_layout(
    header: &mut XisfHeader,
    _properties: &[StoredProperty],
    _blocks: &[HeldBlock],
    _attached: bool,
    _alignment: u16,
) -> std::result::Result<Laid, Observed> {
    match *header {}
}

/// What each held block decided, as the header states it, and, under `text`, the segments an
/// embedded block's text encodes.
#[cfg(feature = "xisf")]
fn decided(blocks: &[HeldBlock], text: bool) -> Vec<crate::xisf::encode::Decided<'_>> {
    use crate::xisf::encode::{Decided, Text};
    blocks
        .iter()
        .map(|b| Decided {
            size: b.size,
            coded: b.coded,
            subblocks: &b.subblocks,
            digest: b.digest.as_deref(),
            text: Text::Segments(if text { &b.segments } else { &[] }),
        })
        .collect()
}

/// What each property block decided, as the header states it, and, under `text`, what an
/// inline or embedded block's text encodes: its stored subblocks, or the description's own
/// bytes for a block stored as it is.
#[cfg(feature = "xisf")]
fn property_decided(
    properties: &[StoredProperty],
    text: bool,
) -> Vec<crate::xisf::encode::Decided<'_>> {
    use crate::xisf::encode::{Decided, Text};
    properties
        .iter()
        .map(|p| Decided {
            size: p.block.size,
            coded: p.block.coded,
            subblocks: &p.block.subblocks,
            digest: p.block.digest.as_deref(),
            text: match (p.coding, text) {
                (_, false) => Text::Segments(&[]),
                (None, true) => Text::Bytes(p.bytes.as_slice()),
                (Some(_), true) => Text::Segments(&p.block.segments),
            },
        })
        .collect()
}

/// Every property block of the unit `header` resolves, in file order, the attached ones at the
/// places the layout gave them, in order; nothing stored yet.
#[cfg(feature = "xisf")]
fn property_blocks(header: &XisfHeader, places: Vec<Hdu>) -> Vec<StoredProperty> {
    use crate::xisf::encode::Location;
    let mut places = places.into_iter();
    header
        .property_blocks()
        .map(|(stored, coding, bytes)| StoredProperty {
            bytes: bytes.clone(),
            coding,
            place: match stored.location {
                Location::Attachment => places.next(),
                _ => None,
            },
            block: HeldBlock::default(),
        })
        .collect()
}

/// A build without the `xisf` feature resolves no XISF header.
#[cfg(not(feature = "xisf"))]
fn property_blocks(header: &XisfHeader, _places: Vec<Hdu>) -> Vec<StoredProperty> {
    match *header {}
}

/// The position of every attached block, in file order: the property blocks, then the HDUs
/// after the header.
#[cfg(feature = "xisf")]
fn positions(properties: &[StoredProperty], hdus: &[Hdu]) -> Vec<u64> {
    let blocks = hdus.get(1..).unwrap_or_default();
    properties
        .iter()
        .filter_map(|p| p.place)
        .chain(blocks.iter().copied())
        .map(|hdu| hdu.begin)
        .collect()
}

/// `input` compressed into `out` by the unit's `encoder` under `compression`, or `None` for the
/// raw fallback; an allocation libzstd was refused is the error. `header` is what makes the
/// unit an XISF one, which a build without `xisf` has none of.
#[cfg(feature = "xisf")]
fn encode(
    _header: &XisfHeader,
    encoder: &mut Encoder,
    compression: Compression,
    input: &[u8],
    out: &mut [u8],
) -> io::Result<Option<usize>> {
    encoder.compress(compression.codec, compression.level, input, out)
}

/// The encoders of `settings`' unit: libzstd's context when its blocks are compressed by zstd,
/// at the level the plan resolved.
#[cfg(feature = "xisf")]
fn encoder(settings: &Settings) -> io::Result<Encoder> {
    let zstd = settings
        .compression
        .filter(|c| c.codec == super::Codec::Zstd)
        .and_then(super::plan::level);
    Encoder::new(zstd)
}

/// A build without the `xisf` feature compresses nothing, and holds no encoder state.
#[cfg(not(feature = "xisf"))]
struct Encoder;

/// A build without the `xisf` feature compresses nothing.
#[cfg(not(feature = "xisf"))]
fn encoder(_settings: &Settings) -> io::Result<Encoder> {
    Ok(Encoder)
}

/// The length of the subblock that starts `at` bytes into `block`, cut by the subblock size
/// the plan recorded in `header`: `src/xisf/compress.rs` splits by that value.
#[cfg(feature = "xisf")]
fn split(header: &XisfHeader, block: Block, at: u64) -> u64 {
    let stored = match block {
        Block::Image(image) => header.images.get(image).map(|image| &image.block),
        Block::Property(k) => header.property_blocks().nth(k).map(|(stored, _, _)| stored),
    };
    stored.map_or(0, |stored| {
        crate::xisf::compress::subblock(stored.bytes, stored.subblock, at)
    })
}

/// A build without the `xisf` feature resolves no XISF header.
#[cfg(not(feature = "xisf"))]
fn split(header: &XisfHeader, _block: Block, _at: u64) -> u64 {
    match *header {}
}

/// A build without the `xisf` feature resolves no XISF header.
#[cfg(not(feature = "xisf"))]
fn encode(
    header: &XisfHeader,
    _encoder: &mut Encoder,
    _compression: Compression,
    _input: &[u8],
    _out: &mut [u8],
) -> io::Result<Option<usize>> {
    match *header {}
}

/// The layout of an XISF unit whose attached blocks, in file order, are of the sizes of
/// `attached`, the first `properties` of them property blocks, and whose pixel blocks are of
/// `pixels` bytes, from `f`, the header's length less the digits of its positions: the layout's
/// fixed point, then the blocks placed. `attachments`: the pixel blocks are attachments, the
/// rest of `attached`, and every one of them. Otherwise they are embedded, each an HDU of its
/// stored size that takes no byte after the header, and every attachment is a property block.
#[cfg(feature = "xisf")]
fn placed(
    f: u64,
    attached: &[u64],
    properties: usize,
    pixels: &[u64],
    attachments: bool,
    alignment: u16,
) -> std::result::Result<Laid, Observed> {
    use crate::xisf::encode::{self, LayoutFault};
    let images = if attachments { pixels.len() } else { 0 };
    if attached.len() != properties.saturating_add(images) {
        return Err(Observed::Attachments {
            properties: properties as u64,
            images: images as u64,
            placed: attached.len() as u64,
        });
    }
    let laid_out = encode::layout(f, attached, alignment);
    let laid_out = laid_out.map_err(|fault| match fault {
        LayoutFault::Overflow => Observed::UnitSize,
        LayoutFault::Convergence { steps } => Observed::Convergence {
            steps,
            blocks: attached.len() as u64,
        },
    })?;
    // The signature, the length field and the reserved bytes, then the header.
    let preamble = 16;
    let header_end = laid_out
        .header
        .checked_add(preamble)
        .ok_or(Observed::UnitSize)?;
    let positions = &laid_out.positions;
    let first = positions.first().copied().unwrap_or(header_end);
    let mut placed = vec![Hdu {
        begin: 0,
        header: header_end,
        samples: 0,
        fill: first - header_end,
        end: first,
    }];
    for (i, (&samples, &begin)) in attached.iter().zip(positions).enumerate() {
        let ends = begin.checked_add(samples).ok_or(Observed::UnitSize)?;
        let end = positions.get(i + 1).copied().unwrap_or(ends);
        placed.push(Hdu {
            begin,
            header: 0,
            samples,
            fill: end - ends,
            end,
        });
    }
    let mut hdus: Vec<Hdu> = placed.drain(..1).collect();
    let properties: Vec<Hdu> = placed.drain(..properties).collect();
    match attachments {
        true => hdus.extend(placed),
        false => {
            // Embedded pixel blocks follow every attachment, which none of them is.
            let end = properties.last().map_or(header_end, |hdu| hdu.end);
            hdus.extend(pixels.iter().map(|&samples| Hdu {
                begin: end,
                header: 0,
                samples,
                fill: 0,
                end,
            }));
        }
    }
    Ok(Laid { hdus, properties })
}

/// A build without the `xisf` feature resolves no XISF header.
#[cfg(not(feature = "xisf"))]
fn xisf_layout(header: &XisfHeader, _settings: &Settings) -> std::result::Result<Laid, Observed> {
    match *header {}
}

/// An XISF unit's first bytes into `out`, which has room for them: the signature, the header's
/// length, the reserved bytes, and the header with every position `hdus` and `properties`
/// place, what each property block decided, and, for a held unit, what each of its `held`
/// blocks decided. The zero bytes before the first block are not part of `out`: the caller
/// writes them from no buffer of their size. `XISF:CreationTime` is the time stated, or the
/// clock read now. A header of another length than the layout fixed is the check, before any
/// byte is written.
#[cfg(feature = "xisf")]
fn xisf_header(
    header: &XisfHeader,
    hdus: &[Hdu],
    properties: &[StoredProperty],
    held: &[HeldBlock],
    out: &mut Vec<u8>,
) -> std::result::Result<(), Observed> {
    use crate::xisf::encode::Blocks;
    use std::time::SystemTime;
    let Some(unit) = hdus.first() else {
        return Err(Observed::UnitSize);
    };
    let laid_out = unit.header - 16;
    let field = u32::try_from(laid_out).map_err(|_| Observed::HeaderField { length: laid_out })?;
    crate::xisf::encode::preamble(field, out);
    let time = header.time.unwrap_or_else(SystemTime::now);
    let decided = Blocks {
        properties: &property_decided(properties, true),
        pixels: &decided(held, true),
    };
    header.render(time, &positions(properties, hdus), decided, out);
    let rendered = out.len() as u64 - 16;
    if rendered != laid_out {
        return Err(Observed::HeaderLength { rendered, laid_out });
    }
    Ok(())
}

/// The first bytes of a unit whose header is written last into its reservation, into `out`:
/// the signature, the header's length, the reserved bytes and the header, with
/// `XISF:CompressionCodecs` and `XISF:CompressionLevel` settled from what each of the
/// `properties` and `held`'s blocks decided, every attached block at the position `hdus` and
/// `properties` place it, and the text of every inline property block. The bytes after it, to
/// the first block, are the reservation's zeros and are not part of `out`. A header longer than
/// the reservation `hdus` begins with is the check `xisf-header-reservation`, before any byte is
/// written.
#[cfg(feature = "xisf")]
fn reserved_header(
    header: &mut XisfHeader,
    hdus: &[Hdu],
    properties: &[StoredProperty],
    held: &[HeldBlock],
    out: &mut Vec<u8>,
) -> std::result::Result<(), Observed> {
    use crate::xisf::encode::Blocks;
    use std::time::SystemTime;
    let Some(unit) = hdus.first() else {
        return Err(Observed::UnitSize);
    };
    let reservation = unit.header.checked_sub(16).ok_or(Observed::UnitSize)?;
    let pixels = decided(held, false);
    let stated = property_decided(properties, true);
    let decided = Blocks {
        properties: &stated,
        pixels: &pixels,
    };
    header.settle_codecs(decided);
    let time = header.time.unwrap_or_else(SystemTime::now);
    // The preamble states the header's length, known once it is rendered after it.
    out.resize(16, 0);
    header.render(time, &positions(properties, hdus), decided, out);
    let rendered = out.len() as u64 - 16;
    if rendered > reservation {
        return Err(Observed::Reservation {
            rendered,
            reservation,
        });
    }
    let field = u32::try_from(rendered).map_err(|_| Observed::HeaderField { length: rendered })?;
    let mut preamble = Vec::with_capacity(16);
    crate::xisf::encode::preamble(field, &mut preamble);
    out[..16].copy_from_slice(&preamble);
    Ok(())
}

/// A build without the `xisf` feature resolves no XISF header.
#[cfg(not(feature = "xisf"))]
fn reserved_header(
    header: &mut XisfHeader,
    _hdus: &[Hdu],
    _properties: &[StoredProperty],
    _held: &[HeldBlock],
    _out: &mut Vec<u8>,
) -> std::result::Result<(), Observed> {
    match *header {}
}

/// `XISF:CreationTime` fixed: the time stated, or the clock read now.
#[cfg(feature = "xisf")]
fn fix_time(header: &mut XisfHeader) {
    header.time.get_or_insert_with(std::time::SystemTime::now);
}

/// A build without the `xisf` feature resolves no XISF header.
#[cfg(not(feature = "xisf"))]
fn fix_time(header: &mut XisfHeader) {
    match *header {}
}

/// A build without the `xisf` feature resolves no XISF header.
#[cfg(not(feature = "xisf"))]
fn xisf_header(
    header: &XisfHeader,
    _hdus: &[Hdu],
    _properties: &[StoredProperty],
    _blocks: &[HeldBlock],
    _out: &mut Vec<u8>,
) -> std::result::Result<(), Observed> {
    match *header {}
}

/// A buffer of `bytes` bytes' capacity, allocated plainly: what it holds is the header text,
/// which grows only with the description the caller supplied, or a buffer of fixed size
/// (§ Allocation). A size that does not narrow to a `usize` a `Vec` can hold is still refused
/// as [`reserve`] refuses one, since `Vec::with_capacity` would panic on it.
fn plain_buffer(bytes: u64, what: &str) -> Result<Vec<u8>> {
    let narrowed = usize::try_from(bytes)
        .ok()
        .filter(|&n| isize::try_from(n).is_ok());
    match narrowed {
        Some(capacity) => Ok(Vec::with_capacity(capacity)),
        None => Err(out_of_memory(bytes, what)),
    }
}

/// A buffer of `bytes` zero bytes, allocated fallibly: a refusal is [`Error::Io`] with
/// [`io::ErrorKind::OutOfMemory`], naming the size and what it was for.
fn zeroed(bytes: u64, what: &str) -> Result<Vec<u8>> {
    let (mut buffer, length) = reserve(bytes, what)?;
    buffer.resize(length, 0);
    Ok(buffer)
}

/// An empty buffer with room for `bytes` bytes, reserved fallibly, and that size narrowed to
/// `usize`.
fn reserve(bytes: u64, what: &str) -> Result<(Vec<u8>, usize)> {
    let mut buffer = Vec::new();
    let reserved = usize::try_from(bytes)
        .ok()
        .filter(|&n| buffer.try_reserve_exact(n).is_ok());
    match reserved {
        Some(length) => Ok((buffer, length)),
        None => Err(out_of_memory(bytes, what)),
    }
}

/// The conversion scratch `K`: `samples` samples of `format`, a buffer of fixed size and so
/// allocated plainly (§ Allocation).
fn conversion_scratch(format: SampleFormat, samples: usize) -> Samples {
    let mut buffer = Samples::zeroed(format, 0);
    macro_rules! reserve {
        ($($variant:ident),*) => {
            match &mut buffer {
                $(Samples::$variant(v) => v.reserve_exact(samples),)*
            }
        };
    }
    reserve!(U8, U16, U32, U64, I16, I32, I64, F32, F64);
    buffer
}

fn out_of_memory(bytes: u64, what: &str) -> Error {
    Error::Io(io::Error::new(
        io::ErrorKind::OutOfMemory,
        format!("{bytes} bytes for {what} could not be allocated"),
    ))
}

/// The header's cards through the layout function the plan judged them with, then the cards of
/// step 4 as `step_4` gives them, then `END` and the fill. Returns the records written.
#[cfg(feature = "fits")]
fn render_fits(header: &FitsHeader, step_4: Sums, out: &mut Vec<u8>) -> u64 {
    use super::plan::{CardForm, CardText, Formatted};
    use crate::fits::encode::{
        self, Card, Name, SUMMED_CHECKSUM, UNKNOWN_CHECKSUM, UNKNOWN_DATASUM, Value, real,
    };
    use std::borrow::Cow;
    // Every card's name, value and comment first, the writer's own spelled, so that each card
    // can borrow its text.
    let texts: Vec<(Cow<'_, str>, Cow<'_, str>, Option<&str>)> = header
        .cards
        .iter()
        .map(|card| match &card.text {
            CardText::Keyword(keyword) => (
                Cow::Borrowed(keyword.name()),
                Cow::Borrowed(keyword.value()),
                keyword.comment(),
            ),
            CardText::Formatted { name, value, copy } => {
                let value = match *value {
                    Formatted::Logical(true) => "T".to_owned(),
                    Formatted::Logical(false) => "F".to_owned(),
                    Formatted::Count(n) => n.to_string(),
                    Formatted::Integer(n) => n.to_string(),
                    Formatted::Real(v) => real(v),
                    Formatted::Image => "IMAGE".to_owned(),
                };
                let comment = copy.as_ref().and_then(|k| k.comment());
                (name.name(), Cow::Owned(value), comment)
            }
        })
        .collect();
    let cards = header
        .cards
        .iter()
        .zip(&texts)
        .map(|(card, (name, value, comment))| {
            let comment = *comment;
            Card {
                name: if card.hierarch {
                    Name::Hierarch(name)
                } else {
                    Name::Field(name)
                },
                value: match card.form {
                    CardForm::String => Value::String(value),
                    CardForm::Bare => Value::Bare(value),
                    CardForm::Commentary => Value::Commentary(comment.unwrap_or("")),
                },
                comment: comment.filter(|_| card.comment),
                mandatory: card.mandatory,
                pad: card.pad,
                spans: card.spans,
            }
        });
    let datasum = match step_4 {
        Sums::Summed(data) => Cow::Owned(data.to_string()),
        Sums::Absent | Sums::Unknown => Cow::Borrowed(UNKNOWN_DATASUM),
    };
    let checksum = match step_4 {
        Sums::Summed(_) => SUMMED_CHECKSUM,
        Sums::Absent | Sums::Unknown => UNKNOWN_CHECKSUM,
    };
    let sums = encode::sum_cards(&datasum, checksum, header.pad);
    let step_4 = sums
        .into_iter()
        .filter(|_| header.sums && !matches!(step_4, Sums::Absent));
    encode::header(cards.chain(step_4), out)
}

/// A build without the `fits` feature refuses a FITS target at step 1b, so no writer renders a
/// FITS header in it.
#[cfg(not(feature = "fits"))]
fn render_fits(_header: &FitsHeader, _step_4: Sums, _out: &mut Vec<u8>) -> u64 {
    0
}

/// Writes the Appendix J.2 encoding of `complement` over the zeros of a `CHECKSUM` record.
#[cfg(feature = "fits")]
fn seal(record: &mut [u8], complement: u32) {
    crate::fits::encode::seal(record, complement);
}

/// A build without the `fits` feature writes no FITS header.
#[cfg(not(feature = "fits"))]
fn seal(_record: &mut [u8], _complement: u32) {}

impl<W: Write, O: SampleObserver> fmt::Debug for Writer<W, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Writer")
            .field("sink", &self.out.kind())
            .field("image", &self.image_index())
            .field("remaining", &self.remaining())
            .finish()
    }
}

// ------------------------------------------------------------------ a failed internal check

/// The options, as a failed internal check reports them: every field that is an enumeration, a
/// number or a flag, and of the rest whether it is set. It holds no text and no time, so none
/// can reach the message.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settings {
    pub(super) format: Format,
    pub(super) conformance: Conformance,
    pub(super) limits_default: bool,
    pub(super) compression: Option<Compression>,
    pub(super) checksum: Option<Checksum>,
    pub(super) byte_order: ByteOrder,
    pub(super) location: BlockLocation,
    pub(super) block_alignment: u16,
    pub(super) max_inline_block_bytes: u16,
    pub(super) creator_application: bool,
    pub(super) creator_os: bool,
    pub(super) creation_time: bool,
    pub(super) fits_layout: FitsLayout,
    pub(super) fits_string_padding: FitsStringPadding,
    pub(super) fits_checksum: bool,
    pub(super) metadata_converters: usize,
    pub(super) sample_converters: usize,
}

/// The fixed name of an internal check, which a report can be searched by.
#[derive(Clone, Copy, Debug)]
enum Check {
    /// A position or size the plan bounded computes without overflow, before the bytes at it
    /// are written.
    PositionOverflow,
    /// The header length and the first block position reach the fixed point, before the header
    /// is written.
    XisfLayoutConvergence,
    /// A stored subblock is no longer than its input, before it is placed.
    SubblockGrowth,
    /// The rendered header fits the header reservation, before the seek to the recorded start.
    XisfHeaderReservation,
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Check::PositionOverflow => "position-overflow",
            Check::XisfLayoutConvergence => "xisf-layout-convergence",
            Check::SubblockGrowth => "subblock-growth",
            Check::XisfHeaderReservation => "xisf-header-reservation",
        })
    }
}

/// The numbers a check compared, and nothing else.
#[derive(Clone, Copy, Debug)]
enum Observed {
    /// A write of `length` bytes at `at` would pass the unit's `bound`.
    Bound { at: u64, length: u64, bound: u64 },
    /// A rendered header holds another number of records than the plan placed.
    HeaderRecords {
        hdu: usize,
        rendered: u64,
        planned: u64,
    },
    /// An HDU ends elsewhere than the plan placed its end.
    HduEnd { hdu: usize, at: u64, planned: u64 },
    /// The unit's size does not compute in 64 bits.
    UnitSize,
    /// `offset` bytes past byte `base` is past `u64`.
    Position { base: u64, offset: u64 },
    /// A run of an image held whole does not lie within the bytes held for it.
    Held {
        offset: u64,
        samples: u64,
        width: u64,
        held: u64,
    },
    /// A run's samples do not fit the run buffer at their width.
    RunBuffer {
        samples: u64,
        width: u64,
        capacity: u64,
    },
    /// `count` checksum records, `back` records from the end of an HDU's rendered header, are
    /// not within it.
    SumCards {
        hdu: usize,
        count: u64,
        back: u64,
        records: u64,
        bytes: u64,
    },
    /// The XISF header's length is past its 32-bit field.
    #[cfg_attr(not(feature = "xisf"), allow(dead_code))]
    HeaderField { length: u64 },
    /// The XISF layout took `steps` steps over `blocks` attached blocks, past `19n + 1`.
    #[cfg_attr(not(feature = "xisf"), allow(dead_code))]
    Convergence { steps: u64, blocks: u64 },
    /// The XISF header states another number of attachments than the unit's attached property
    /// blocks and attached pixel blocks.
    #[cfg_attr(not(feature = "xisf"), allow(dead_code))]
    Attachments {
        properties: u64,
        images: u64,
        placed: u64,
    },
    /// An attached property block ends elsewhere than the layout placed its end.
    BlockEnd { block: Block, at: u64, planned: u64 },
    /// The XISF header renders another length than the layout fixed.
    #[cfg_attr(not(feature = "xisf"), allow(dead_code))]
    HeaderLength { rendered: u64, laid_out: u64 },
    /// A header written last renders longer than its reservation.
    #[cfg_attr(not(feature = "xisf"), allow(dead_code))]
    Reservation { rendered: u64, reservation: u64 },
    /// A stored subblock of a block is longer than its input.
    SubblockGrowth {
        block: Block,
        subblock: u64,
        stored: u64,
        input: u64,
    },
}

impl Observed {
    fn check(self) -> Check {
        match self {
            Observed::Convergence { .. }
            | Observed::Attachments { .. }
            | Observed::HeaderLength { .. } => Check::XisfLayoutConvergence,
            Observed::SubblockGrowth { .. } => Check::SubblockGrowth,
            Observed::Reservation { .. } => Check::XisfHeaderReservation,
            _ => Check::PositionOverflow,
        }
    }
}

impl fmt::Display for Observed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Observed::Bound { at, length, bound } => write!(
                f,
                "a write of {length} bytes at byte {at} passes the unit's {bound} bytes"
            ),
            Observed::HeaderRecords {
                hdu,
                rendered,
                planned,
            } => write!(
                f,
                "the header of HDU {hdu} renders {rendered} records and the plan placed {planned}"
            ),
            Observed::HduEnd { hdu, at, planned } => write!(
                f,
                "HDU {hdu} ends at byte {at} and the plan placed its end at byte {planned}"
            ),
            Observed::UnitSize => f.write_str("the unit's size does not compute in 64 bits"),
            Observed::Position { base, offset } => write!(
                f,
                "{offset} bytes past byte {base} does not compute in 64 bits"
            ),
            Observed::Held {
                offset,
                samples,
                width,
                held,
            } => write!(
                f,
                "a run of {samples} samples of {width} bytes at sample {offset} passes the \
                 {held} bytes held"
            ),
            Observed::RunBuffer {
                samples,
                width,
                capacity,
            } => write!(
                f,
                "a run of {samples} samples of {width} bytes does not fit the run buffer of \
                 {capacity} bytes"
            ),
            Observed::SumCards {
                hdu,
                count,
                back,
                records,
                bytes,
            } => write!(
                f,
                "{count} checksum records {back} from the end of the {records} records of HDU \
                 {hdu} are not within its {bytes} rendered bytes"
            ),
            Observed::HeaderField { length } => write!(
                f,
                "the header's {length} bytes do not fit its 32-bit length field"
            ),
            Observed::Convergence { steps, blocks } => write!(
                f,
                "the layout took {steps} steps over {blocks} attached blocks and converges in \
                 at most {}",
                blocks.saturating_mul(19).saturating_add(1)
            ),
            Observed::Attachments {
                properties,
                images,
                placed,
            } => write!(
                f,
                "the header states {placed} attachments for {properties} attached property \
                 blocks and {images} attached pixel blocks"
            ),
            Observed::BlockEnd { block, at, planned } => write!(
                f,
                "{block} ends at byte {at} and the layout placed its end at byte {planned}"
            ),
            Observed::HeaderLength { rendered, laid_out } => write!(
                f,
                "the rendered header is {rendered} bytes and the layout fixed {laid_out}"
            ),
            Observed::Reservation {
                rendered,
                reservation,
            } => write!(
                f,
                "the rendered header is {rendered} bytes and the reservation is {reservation}"
            ),
            Observed::SubblockGrowth {
                block,
                subblock,
                stored,
                input,
            } => write!(
                f,
                "subblock {subblock} of {block} is stored in {stored} bytes and its input is \
                 {input}"
            ),
        }
    }
}

/// One image, as a failed internal check reports it: sizes, formats and counts.
#[derive(Clone, Copy, Debug)]
struct ImageFacts {
    width: u32,
    height: u32,
    channels: u32,
    supplied: SampleFormat,
    stored: SampleFormat,
    storage: Option<PixelStorage>,
    feed: FeedOrder,
    keywords: usize,
    properties: usize,
}

/// The images a failed internal check describes, at most; then a count of the rest.
const DESCRIBED_IMAGES: usize = 16;

/// A failed internal check: the one value its message is formatted from. It holds integers and
/// enumerations and no field of text, so no keyword, property, attribute, path or converter
/// name can reach the message.
#[derive(Clone, Debug)]
struct Failure {
    check: Check,
    observed: Observed,
    settings: Settings,
    observer: bool,
    sink: SinkKind,
    supply: Option<Supply>,
    images: usize,
    described: Vec<ImageFacts>,
}

impl Failure {
    fn new(
        plan: &WritePlan,
        sink: SinkKind,
        supply: Option<Supply>,
        observer: bool,
        observed: Observed,
    ) -> Failure {
        let described = plan
            .document
            .images()
            .iter()
            .zip(plan.report.images())
            .take(DESCRIBED_IMAGES)
            .map(|(spec, report)| ImageFacts {
                width: spec.width(),
                height: spec.height(),
                channels: spec.channels(),
                supplied: report.supplied_format(),
                stored: report.stored_format(),
                storage: spec.pixel_storage,
                feed: spec.feed_order(),
                keywords: spec.keywords().len(),
                properties: spec.properties().len(),
            })
            .collect();
        Failure {
            check: observed.check(),
            observed,
            settings: plan.settings,
            observer,
            sink,
            supply,
            images: plan.document.images().len(),
            described,
        }
    }

    fn into_error(self) -> Error {
        Error::Io(io::Error::other(self.to_string()))
    }
}

/// The features of this build, in manifest order.
fn features() -> String {
    let all = [
        ("read", cfg!(feature = "read")),
        ("write", cfg!(feature = "write")),
        ("fits", cfg!(feature = "fits")),
        ("xisf", cfg!(feature = "xisf")),
        ("checksum", cfg!(feature = "checksum")),
        ("libzstd", cfg!(feature = "libzstd")),
    ];
    let on: Vec<&str> = all.iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
    if on.is_empty() {
        "none".to_owned()
    } else {
        on.join(",")
    }
}

impl fmt::Display for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let set = |on: bool| if on { "set" } else { "unset" };
        write!(
            f,
            "format={:?} conformance={:?}",
            self.format, self.conformance
        )?;
        let limits = if self.limits_default {
            "default"
        } else {
            "custom"
        };
        write!(f, " limits={limits}")?;
        match self.compression {
            None => f.write_str(" compression=none")?,
            Some(c) => {
                write!(f, " compression={:?}(level=", c.codec)?;
                match c.level {
                    Some(level) => write!(f, "{level}")?,
                    None => f.write_str("default")?,
                }
                write!(f, ",shuffle={},subblocks={:?})", c.shuffle, c.subblocks)?;
            }
        }
        match self.checksum {
            None => f.write_str(" checksum=none")?,
            Some(c) => write!(f, " checksum={c:?}")?,
        }
        write!(
            f,
            " byte_order={:?} location={:?} block_alignment={} max_inline_block_bytes={} \
             creator_application={} creator_os={} creation_time={} fits_layout={:?} \
             fits_string_padding={:?} fits_checksum={} metadata-converters={} \
             sample-converters={}",
            self.byte_order,
            self.location,
            self.block_alignment,
            self.max_inline_block_bytes,
            set(self.creator_application),
            set(self.creator_os),
            set(self.creation_time),
            self.fits_layout,
            self.fits_string_padding,
            self.fits_checksum,
            self.metadata_converters,
            self.sample_converters,
        )
    }
}

impl fmt::Display for ImageFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let storage = match self.storage {
            Some(PixelStorage::Normal) => "normal",
            _ => "planar",
        };
        let feed = match self.feed {
            FeedOrder::Planar => "planar",
            FeedOrder::RowInterleaved => "row-interleaved",
        };
        write!(
            f,
            "{}x{}x{} {:?}>{:?} {storage} {feed} {}kw {}pr",
            self.width,
            self.height,
            self.channels,
            self.supplied,
            self.stored,
            self.keywords,
            self.properties
        )
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let target = match self.settings.format {
            Format::Fits => "FITS",
            Format::Xisf => "XISF",
        };
        let sink = match self.sink {
            SinkKind::Sequential => "sequential",
            SinkKind::Seekable => "seekable",
        };
        let supply = match self.supply {
            None => "not started",
            Some(Supply::Whole) => "whole",
            Some(Supply::Runs) => "runs",
        };
        let observer = if self.observer { "attached" } else { "none" };
        write!(
            f,
            "astroframe internal check failed: {}: {}. This is a defect in astroframe, not in \
             the calling program, its data or the sink. The output is incomplete and must be \
             discarded. Please report it at {}/issues and paste this message whole. It carries \
             what the report needs: astroframe {}; features {}; {}-{}, {}-bit; target {target}; \
             options {} observer={observer}; sink {sink}, supply {supply}; images {}",
            self.check,
            self.observed,
            env!("CARGO_PKG_REPOSITORY"),
            env!("CARGO_PKG_VERSION"),
            features(),
            std::env::consts::ARCH,
            std::env::consts::OS,
            usize::BITS,
            self.settings,
            self.images,
        )?;
        for (i, image) in self.described.iter().enumerate() {
            let separator = if i == 0 { ": " } else { "; " };
            write!(f, "{separator}{image}")?;
        }
        let rest = self.images - self.described.len();
        if rest > 0 {
            write!(f, "; and {rest} more")?;
        }
        f.write_str(
            ". Do not add pixel data, the input or output file, or any keyword, property or \
             attribute text: they can carry observatory coordinates.",
        )
    }
}

/// The shape of the writer, graded from outside the crate. Each block fails to compile for the
/// one reason it names.
///
/// A writer is built from a plan and from nothing else: there is no `Writer::create` and no
/// other constructor.
///
/// ```compile_fail
/// let _ = astroframe::Writer::<std::fs::File>::create("out.fits");
/// ```
///
/// ```compile_fail
/// fn f() -> astroframe::Writer<Vec<u8>> { astroframe::Writer::new(Vec::new()) }
/// ```
///
/// An opener consumes the plan.
///
/// ```compile_fail
/// fn f(p: astroframe::WritePlan) {
///     let _w = p.sequential(Vec::new());
///     let _ = p.report();
/// }
/// ```
///
/// A dropped writer is a missing call.
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// fn f(p: astroframe::WritePlan) -> astroframe::Result<()> {
///     p.sequential(Vec::new())?;
///     Ok(())
/// }
/// ```
///
/// The writer has no configuration call, and no image is declared after an opener.
///
/// ```compile_fail
/// fn f(w: astroframe::Writer<Vec<u8>>) { let _ = w.with_limits(astroframe::Limits::default()); }
/// ```
///
/// ```compile_fail
/// fn f(w: &mut astroframe::Writer<Vec<u8>>, s: astroframe::ImageSpec) { w.push(s); }
/// ```
///
/// No per-image writer, no `write_chunk` and no `copy_image`: each is caller code over
/// `write_at`.
///
/// ```compile_fail
/// fn f(w: &mut astroframe::Writer<Vec<u8>>) { let _ = w.image(0); }
/// ```
///
/// ```compile_fail
/// fn f(w: &mut astroframe::Writer<Vec<u8>>, c: &astroframe::Chunk<'_>) { let _ = w.write_chunk(c); }
/// ```
///
/// ```compile_fail
/// fn f<S>(w: &mut astroframe::Writer<Vec<u8>>, r: &mut astroframe::Reader<S>) { let _ = w.copy_image(r); }
/// ```
///
/// An observer is attached at most once: `with_observer` is on the unobserved writer only.
///
/// ```compile_fail
/// struct Counts;
/// impl astroframe::SampleObserver for Counts {}
/// fn f(w: astroframe::Writer<Vec<u8>>) {
///     let _ = w.with_observer(Counts).with_observer(Counts);
/// }
/// ```
///
/// The options and the plan know no observer, and `residency` does not ask about one.
///
/// ```compile_fail
/// let _ = astroframe::WriteOptions::new(astroframe::Format::Fits)
///     .with_observer(astroframe::NoObserver);
/// ```
///
/// ```compile_fail
/// fn f(p: astroframe::WritePlan) { let _ = p.with_observer(astroframe::NoObserver); }
/// ```
///
/// ```compile_fail
/// use astroframe::{NoObserver, SinkKind, Supply, WritePlan};
/// fn f(p: &WritePlan) { let _ = p.residency(SinkKind::Sequential, Supply::Whole, NoObserver); }
/// ```
///
/// `finish` drops an owned observer and does not return it, and the writer has no accessor for
/// one.
///
/// ```compile_fail
/// fn f(w: astroframe::Writer<Vec<u8>>) -> astroframe::Result<()> {
///     let (_sink, _report, _observer) = w.finish()?;
///     Ok(())
/// }
/// ```
///
/// ```compile_fail
/// fn f(w: astroframe::Writer<Vec<u8>>) { let _ = w.observer(); }
/// ```
///
/// A tap returns nothing, a run's samples are a shared borrow, and its state is private.
///
/// ```compile_fail
/// struct Stops;
/// impl astroframe::SampleObserver for Stops {
///     fn before_conversion(&mut self, _: astroframe::SampleRun<'_>) -> bool { true }
/// }
/// ```
///
/// ```compile_fail
/// struct Edits;
/// impl astroframe::SampleObserver for Edits {
///     fn before_conversion(&mut self, run: astroframe::SampleRun<'_>) {
///         if let astroframe::SampleSlice::U16(v) = run.samples() { v[0] = 1; }
///     }
/// }
/// ```
///
/// ```compile_fail
/// fn f(run: astroframe::SampleRun<'_>) -> usize { run.start }
/// ```
///
/// A failed `finish` returns neither the sink nor the report.
///
/// ```compile_fail
/// fn f(w: astroframe::Writer<Vec<u8>>) {
///     if let Err(e) = w.finish() { let _sink: Vec<u8> = e.into_inner(); }
/// }
/// ```
#[cfg(doctest)]
struct WriterShape;

// The FITS checks need `fits`, since a build without it refuses every FITS plan before a writer
// exists; the XISF checks, in `xisf_tests` below, need `xisf` for the same reason.
#[cfg(all(test, feature = "fits"))]
mod tests {
    use std::io::{self, Write};

    use super::{POISONED, RUN_BUFFER, Writer, plain_buffer};
    use crate::error::Error;
    use crate::header::Format;
    use crate::metadata::{
        BlockBytes, BlockDimensions, ByteOrder, Cfa, Keyword, Property, PropertyType,
    };
    use crate::samples::{SampleFormat, SampleSlice};
    use crate::spec::{Document, FeedOrder, ImageSpec};
    use crate::write::{SampleConverter, WriteOptions, WritePlan};

    /// A sink that records every call made on it.
    #[derive(Default)]
    struct Recording {
        bytes: Vec<u8>,
        calls: usize,
    }

    impl Write for Recording {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.calls += 1;
            Ok(())
        }
    }

    impl io::Seek for Recording {
        fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
            self.calls += 1;
            match to {
                io::SeekFrom::Current(0) => Ok(self.bytes.len() as u64),
                _ => Err(io::Error::other("the recording does not seek")),
            }
        }
    }

    /// One text in every field of the document that holds text, and none of it may reach the
    /// message.
    const SENTINEL: &str = "SENTINEL-OBSERVATORY-49.3N";

    /// The samples' sentinel: a value no number of the message is.
    const SAMPLE: u16 = 48_879;

    fn document() -> Document {
        document_of(1, FeedOrder::Planar)
    }

    /// The sentinel's document, of `channels` channels fed in `feed` order.
    fn document_of(channels: u32, feed: FeedOrder) -> Document {
        let mut spec = ImageSpec::new(5, 3, channels, SampleFormat::U16)
            .expect("sizes")
            .with_feed_order(feed);
        spec.id = Some(SENTINEL.into());
        spec.uuid = Some(SENTINEL.into());
        spec.keywords_mut()
            .push(Keyword::string("OBSERVER", SENTINEL).with_comment(SENTINEL));
        spec.keywords_mut()
            .push(Keyword::commentary("HISTORY", SENTINEL));
        spec.properties_mut().push(
            Property::new("Observation:Location:Name", PropertyType::String, SENTINEL)
                .with_comment(SENTINEL),
        );
        let bytes = BlockBytes::new(
            SENTINEL.as_bytes().to_vec(),
            BlockDimensions::Unspecified,
            ByteOrder::Little,
        );
        spec.properties_mut().push(
            Property::new("Observation:Object:Name", PropertyType::String, "").with_bytes(bytes),
        );
        spec.cfa = Some(Cfa::new(SENTINEL, SENTINEL.len() as u32, 1).with_name(SENTINEL));
        let mut document = Document::from(spec);
        document
            .keywords_mut()
            .push(Keyword::string("ORIGIN", SENTINEL));
        document
    }

    /// Options holding the sentinel in every text they can: both creator texts and both kinds
    /// of converter name.
    fn options() -> WriteOptions {
        WriteOptions::new(Format::Fits)
            .with_creator_application(SENTINEL)
            .with_creator_os(SENTINEL)
            .with_metadata_converter(SENTINEL, |_, _| {})
            .with_sample_converter(SampleConverter::new(SENTINEL, |_, _| {
                crate::write::Conversion::unchanged()
            }))
    }

    fn plan() -> WritePlan {
        let plan = options().plan(&document());
        assert!(!plan.is_refused(), "{}", plan.report());
        plan
    }

    /// The message a failed `position-overflow` check gives, with what this build supplies
    /// spliced in.
    fn expected(observed: &str, supply: &str) -> String {
        let features: Vec<&str> = [
            ("read", cfg!(feature = "read")),
            ("write", cfg!(feature = "write")),
            ("fits", cfg!(feature = "fits")),
            ("xisf", cfg!(feature = "xisf")),
            ("checksum", cfg!(feature = "checksum")),
            ("libzstd", cfg!(feature = "libzstd")),
        ]
        .iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| *name)
        .collect();
        format!(
            "astroframe internal check failed: position-overflow: {observed}. This is a defect in \
             astroframe, not in the calling program, its data or the sink. The output is \
             incomplete and must be discarded. Please report it at \
             https://github.com/macourteau/astroframe-rs/issues and paste this message whole. It \
             carries what the report needs: astroframe {}; features {}; {}-{}, {}-bit; target \
             FITS; options format=Fits conformance=Strict limits=default compression=none \
             checksum=none byte_order=Little location=Attachment block_alignment=0 \
             max_inline_block_bytes=0 creator_application=set creator_os=set \
             creation_time=unset fits_layout=Derived fits_string_padding=Eight \
             fits_checksum=false metadata-converters=1 sample-converters=1 observer=none; sink \
             sequential, supply {supply}; images 1: 5x3x1 U16>I16 planar planar 2kw 2pr. Do not \
             add pixel data, the input or output file, or any keyword, property or attribute \
             text: they can carry observatory coordinates.",
            env!("CARGO_PKG_VERSION"),
            features.join(","),
            std::env::consts::ARCH,
            std::env::consts::OS,
            usize::BITS,
        )
    }

    fn message(error: &Error) -> String {
        match error {
            Error::Io(e) => {
                assert_eq!(e.kind(), io::ErrorKind::Other);
                e.to_string()
            }
            other => panic!("expected Io, got {other:?}"),
        }
    }

    /// `position-overflow`, tripped by a bound lowered under the writer: the write that would
    /// pass it is never handed to the sink, the error is `Io` with the fixed message, and every
    /// later call is `InvalidRequest`.
    #[test]
    fn position_overflow_is_io_before_the_bytes_it_protects() {
        let mut writer = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        let calls = writer.out.sink.calls;
        let header = writer.out.written;
        writer.out.bound = header + 10;
        let samples = [SAMPLE; 15];
        let error = writer
            .write_image(SampleSlice::U16(&samples))
            .expect_err("the data unit passes the lowered bound");
        let observed = format!(
            "a write of 2880 bytes at byte {header} passes the unit's {} bytes",
            header + 10
        );
        assert_eq!(message(&error), expected(&observed, "whole"));
        assert_eq!(error.to_string(), format!("i/o error: {}", message(&error)));
        assert_eq!(writer.out.sink.calls, calls, "nothing after the check");
        assert_eq!(writer.out.sink.bytes.len() as u64, header);
        for later in [
            writer.write_image(SampleSlice::U16(&samples)),
            writer.write_at(0, SampleSlice::U16(&samples)),
        ] {
            match later {
                Err(Error::InvalidRequest(reason)) => assert_eq!(reason, POISONED),
                other => panic!("expected InvalidRequest, got {other:?}"),
            }
        }
        assert!(matches!(writer.finish(), Err(Error::InvalidRequest(_))));
    }

    /// The same check in an opener, on a header the plan counted one record short: nothing is
    /// written, and the supply is `not started`.
    #[test]
    fn position_overflow_in_an_opener_says_not_started() {
        let mut plan = plan();
        plan.fits[0].records += 1;
        let records = plan.fits[0].records;
        let mut writer = Writer::from_plan(plan, Recording::default(), None, 0).expect("opens");
        let error = writer.at_open().expect_err("the header is not the plan's");
        let observed = format!(
            "the header of HDU 0 renders {} records and the plan placed {records}",
            records - 1
        );
        assert_eq!(message(&error), expected(&observed, "not started"));
        assert_eq!(writer.out.sink.calls, 0);
    }

    /// `position-overflow` at the patch of the checksum cards, tripped by an HDU placed where
    /// its cards would end past what was written: the check fails before the seek to the cards,
    /// so the sink sees neither a seek nor a write after it.
    #[test]
    fn position_overflow_before_the_checksum_patch() {
        use std::io::Seek;
        let plan = WriteOptions::new(Format::Fits)
            .with_fits_checksum(true)
            .plan(&Document::from(
                ImageSpec::new(5, 3, 1, SampleFormat::U16).expect("sizes"),
            ));
        let seek = <Recording as Seek>::seek;
        let mut writer =
            Writer::from_plan(plan, Recording::default(), Some(seek), 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.hdus[0].begin = 5760;
        writer
            .write_at(0, SampleSlice::U16(&[SAMPLE; 14]))
            .expect("a run");
        let calls = writer.out.sink.calls;
        let error = writer
            .write_at(14, SampleSlice::U16(&[SAMPLE; 1]))
            .expect_err("the cards would pass the unit");
        let text = message(&error);
        assert!(
            text.starts_with(
                "astroframe internal check failed: position-overflow: a write of 160 bytes at \
                 byte 6320 passes the unit's 5760 bytes."
            ),
            "{text}"
        );
        // The data unit went out, as one write of the run buffer, and nothing after it.
        assert_eq!(writer.out.sink.calls, calls + 1);
        assert_eq!(writer.out.sink.bytes.len(), 5760);
        assert!(matches!(
            writer.write_at(0, SampleSlice::U16(&[SAMPLE; 1])),
            Err(Error::InvalidRequest(_))
        ));
    }

    /// `position-overflow` at the seek of a patch: a sink start that puts the cards, or the end
    /// of the unit, past `u64` is the check, before any seek or write, and never a wrapped
    /// seek.
    #[test]
    fn position_overflow_before_a_patch_seeks_past_u64() {
        use super::{Fault, Observed};
        use std::io::Seek;
        let plan = WriteOptions::new(Format::Fits)
            .with_fits_checksum(true)
            .plan(&Document::from(
                ImageSpec::new(5, 3, 1, SampleFormat::U16).expect("sizes"),
            ));
        let seek = <Recording as Seek>::seek;
        let mut writer =
            Writer::from_plan(plan, Recording::default(), Some(seek), 0).expect("opens");
        writer.at_open().expect("the header goes out");
        let calls = writer.out.sink.calls;
        writer.out.start = u64::MAX - 100;
        let written = writer.out.written;
        match writer
            .out
            .patch(written - 160, &[0; 160], seek, "the checksum cards")
        {
            Err(Fault::Check(observed @ Observed::Position { .. })) => assert_eq!(
                observed.to_string(),
                format!(
                    "{written} bytes past byte {} does not compute in 64 bits",
                    u64::MAX - 100
                )
            ),
            Err(Fault::Check(other)) => panic!("another check: {other}"),
            Err(Fault::Io(e)) => panic!("a sink fault, not the check: {e}"),
            Ok(()) => panic!("patched past u64"),
        }
        assert_eq!(
            writer.out.sink.calls, calls,
            "no seek and no write after the check"
        );
    }

    /// `position-overflow` on a run of an accumulated image whose bytes miss what is held: the
    /// run is never silently dropped, the error is the check, and nothing reaches the sink.
    #[test]
    fn position_overflow_on_a_run_outside_the_held_image() {
        use crate::spec::FeedOrder;
        let spec = ImageSpec::new(5, 3, 2, SampleFormat::U16)
            .expect("sizes")
            .with_feed_order(FeedOrder::RowInterleaved);
        let plan = WriteOptions::new(Format::Fits).plan(&Document::from(spec));
        let mut writer = Writer::from_plan(plan, Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        let calls = writer.out.sink.calls;
        // Four bytes held where the image's sixty belong.
        writer.held = vec![0; 4];
        let error = writer
            .write_at(0, SampleSlice::U16(&[SAMPLE; 5]))
            .expect_err("the run misses what is held");
        let text = message(&error);
        assert!(
            text.starts_with(
                "astroframe internal check failed: position-overflow: a run of 5 samples of 2 \
                 bytes at sample 0 passes the 4 bytes held."
            ),
            "{text}"
        );
        assert_eq!(writer.out.sink.calls, calls, "nothing after the check");
        assert!(matches!(
            writer.write_at(0, SampleSlice::U16(&[SAMPLE; 5])),
            Err(Error::InvalidRequest(_))
        ));
    }

    /// `position-overflow` on a run buffer that holds no sample of the image's width: the check,
    /// not a loop that never advances.
    #[test]
    fn position_overflow_on_a_run_buffer_narrower_than_a_sample() {
        let mut writer = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        let calls = writer.out.sink.calls;
        writer.out.buffer = Vec::with_capacity(1);
        let capacity = writer.out.buffer.capacity();
        let error = writer
            .write_image(SampleSlice::U16(&[SAMPLE; 15]))
            .expect_err("no sample fits");
        let text = message(&error);
        assert!(
            text.starts_with(&format!(
                "astroframe internal check failed: position-overflow: a run of 15 samples of 2 \
                 bytes does not fit the run buffer of {capacity} bytes."
            )),
            "{text}"
        );
        assert_eq!(writer.out.sink.calls, calls, "nothing after the check");
    }

    /// `position-overflow` where the checksum cards are not where the plan counted them: the
    /// header is never sealed at another record, and the cards are never patched from another.
    /// Here headers of one record, `END` alone, which has room for neither card, and of two,
    /// which has room for `CHECKSUM` and not for `DATASUM` before it.
    #[test]
    fn position_overflow_when_the_checksum_cards_are_not_counted() {
        use super::{SeekFn, Sums};
        use std::io::Seek;
        let seek: SeekFn<Recording> = <Recording as Seek>::seek;
        let writer = |records: u64| {
            let mut plan = WriteOptions::new(Format::Fits).plan(&Document::from(
                ImageSpec::new(5, 3, 1, SampleFormat::U16).expect("sizes"),
            ));
            plan.fits[0].cards.truncate(records as usize - 1);
            plan.fits[0].records = records;
            Writer::from_plan(plan, Recording::default(), Some(seek), 0).expect("opens")
        };
        let one = writer(1);
        let sealed = one
            .render(0, Sums::Summed(0))
            .expect_err("no CHECKSUM record");
        let mut two = writer(2);
        let patched = two.patch(0, 0, seek).expect_err("no DATASUM record");
        for (error, count, back, records) in [(sealed, 1, 2, 1), (patched, 2, 3, 2)] {
            let text = message(&error);
            assert!(
                text.starts_with(&format!(
                    "astroframe internal check failed: position-overflow: {count} checksum \
                     records {back} from the end of the {records} records of HDU 0 are not \
                     within its 2880 rendered bytes."
                )),
                "{text}"
            );
        }
        assert_eq!(
            one.out.sink.calls + two.out.sink.calls,
            0,
            "no seek and no write"
        );
    }

    /// The data sum is the same however the bytes are cut: every piece length from one to
    /// seven bytes, at every offset, against the whole.
    #[test]
    fn the_data_sum_keeps_its_pending_bytes_between_pieces() {
        let bytes: Vec<u8> = (0..2880u32).map(|i| (i * 251 + 17) as u8 | 0x80).collect();
        let mut whole = super::OnesSum::default();
        whole.add(&bytes);
        for first in 0..8 {
            for piece in 1..8 {
                let mut cut = super::OnesSum::default();
                cut.add(&bytes[..first]);
                for chunk in bytes[first..].chunks(piece) {
                    cut.add(chunk);
                }
                assert_eq!(cut.value(), whole.value(), "{first}, then {piece}");
            }
        }
        // A carry out of bit 31 goes back into bit 0, every time: three words of all ones sum
        // to all ones, `0x80000000` takes that to `0x80000000`, and `0x80000001` to 2.
        let mut carries = super::OnesSum::default();
        carries.add(&[0xFF; 12]);
        assert_eq!(carries.value(), 0xFFFF_FFFF);
        carries.add(&[0x80, 0, 0, 0, 0x80, 0, 0, 1]);
        assert_eq!(carries.value(), 2);
    }

    /// The message carries no text of the document, the options, the converters, the output
    /// path or the samples, whatever check fails and wherever: each site of `position-overflow`
    /// is tripped on the sentinel's document, the last through `create` at a path holding it.
    #[test]
    fn the_message_says_nothing_it_must_not() {
        use super::{SeekFn, Sums};
        use std::io::Seek;
        let samples = [SAMPLE; 30];
        let mut errors = Vec::new();
        // A bound lowered under a write.
        let mut writer = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.out.bound = writer.out.written;
        errors.push(writer.write_image(SampleSlice::U16(&samples[..15])));
        // A header the plan counted a record short, in the opener.
        let mut short = plan();
        short.fits[0].records += 1;
        let mut writer = Writer::from_plan(short, Recording::default(), None, 0).expect("opens");
        errors.push(writer.at_open());
        // A run outside the image held whole.
        let held = options().plan(&document_of(2, FeedOrder::RowInterleaved));
        let mut writer = Writer::from_plan(held, Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.held = vec![0; 4];
        errors.push(writer.write_at(0, SampleSlice::U16(&samples[..5])));
        // A run buffer narrower than a sample.
        let mut writer = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.out.buffer = Vec::with_capacity(1);
        errors.push(writer.write_image(SampleSlice::U16(&samples[..15])));
        // Checksum records not where they were counted, and a patch past `u64`.
        let seek: SeekFn<Recording> = <Recording as Seek>::seek;
        let mut none = plan();
        none.fits[0].cards.clear();
        none.fits[0].records = 1;
        let writer = Writer::from_plan(none, Recording::default(), Some(seek), 0).expect("opens");
        errors.push(writer.render(0, Sums::Summed(0)).map(drop));
        let mut writer =
            Writer::from_plan(plan(), Recording::default(), Some(seek), 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.out.start = u64::MAX - 100;
        let written = writer.out.written;
        let patched = writer
            .out
            .patch(written - 160, &[0; 160], seek, "the checksum cards");
        errors.push(patched.map_err(|f| writer.fault(f)));
        // Through `create`, at a path holding the sentinel.
        let path =
            std::env::temp_dir().join(format!("astroframe-{SENTINEL}-{}.fits", std::process::id()));
        let mut writer = plan().create(&path).expect("creates");
        writer.out.bound = writer.out.written;
        errors.push(writer.write_image(SampleSlice::U16(&samples[..15])));
        std::fs::remove_file(&path).expect("removes the file");
        assert_eq!(errors.len(), 7);
        for error in errors {
            let text = message(&error.expect_err("trips"));
            assert!(text.starts_with("astroframe internal check failed: position-overflow"));
            assert!(!text.contains(SENTINEL), "{text}");
            assert!(!text.contains(&SAMPLE.to_string()), "{text}");
            assert!(!text.contains(&format!("{SAMPLE:x}")), "{text}");
        }
    }

    /// Past sixteen images the message counts the rest.
    #[test]
    fn the_message_describes_sixteen_images_at_most() {
        let mut document = Document::new();
        for _ in 0..18 {
            document.push(ImageSpec::new(2, 2, 1, SampleFormat::U8).expect("sizes"));
        }
        let plan = WriteOptions::new(Format::Fits).plan(&document);
        let failure = super::Failure::new(
            &plan,
            super::SinkKind::Seekable,
            Some(super::Supply::Runs),
            false,
            super::Observed::UnitSize,
        );
        let text = failure.to_string();
        assert_eq!(
            text.matches("2x2x1 U8>U8 planar planar 0kw 0pr").count(),
            16
        );
        assert!(text.contains("images 18: 2x2x1"), "{text}");
        assert!(text.contains("2x2x1 U8>U8 planar planar 0kw 0pr; and 2 more. Do not"));
        assert!(text.contains("sink seekable, supply runs;"), "{text}");
    }

    /// A plain buffer of a size no `Vec` can hold is refused as a fallible one is, rather than
    /// panicking in `Vec::with_capacity`; one of any other size is simply allocated.
    #[test]
    fn a_plain_buffer_too_large_for_a_vec_is_out_of_memory() {
        let error = plain_buffer(u64::MAX, "the XISF header").expect_err("refused");
        match &error {
            Error::Io(e) => assert_eq!(e.kind(), io::ErrorKind::OutOfMemory),
            other => panic!("expected Io, got {other:?}"),
        }
        assert_eq!(
            error.to_string(),
            "i/o error: 18446744073709551615 bytes for the XISF header could not be allocated"
        );
        let buffer = plain_buffer(RUN_BUFFER, "the run buffer").expect("allocated");
        assert!(buffer.capacity() >= 1);
    }

    /// A buffer the allocator refuses is `Io` with `OutOfMemory`, naming its size and what it
    /// was for, and poisons the writer: here the image-sized buffer of a row-interleaved image,
    /// made too large to reserve.
    #[test]
    fn a_refused_allocation_is_out_of_memory() {
        use crate::spec::FeedOrder;
        let spec = ImageSpec::new(5, 3, 2, SampleFormat::U16)
            .expect("sizes")
            .with_feed_order(FeedOrder::RowInterleaved);
        let plan = WriteOptions::new(Format::Fits).plan(&Document::from(spec));
        let mut writer = Writer::from_plan(plan, Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.hdus[0].samples = u64::MAX;
        let error = writer
            .write_at(0, SampleSlice::U16(&[1; 5]))
            .expect_err("refused");
        match &error {
            Error::Io(e) => assert_eq!(e.kind(), io::ErrorKind::OutOfMemory),
            other => panic!("expected Io, got {other:?}"),
        }
        assert_eq!(
            error.to_string(),
            "i/o error: 18446744073709551615 bytes for the accumulated samples of image 0 could \
             not be allocated"
        );
        match writer.write_at(0, SampleSlice::U16(&[1; 5])) {
            Err(Error::InvalidRequest(reason)) => assert_eq!(reason, POISONED),
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    /// With no sample converter attached, or with every one answering `unchanged`, the plan
    /// holds no function for any image, so the writer reaches nothing of layer 2; a converter
    /// that maps gives its image one.
    #[test]
    fn only_an_attached_converter_gives_the_writer_a_function() {
        let mut document =
            Document::from(ImageSpec::new(2, 2, 1, SampleFormat::U16).expect("sizes"));
        document.push(ImageSpec::new(2, 2, 1, SampleFormat::U8).expect("sizes"));
        let unchanged = SampleConverter::new("u", |_, _| crate::write::Conversion::unchanged());
        for options in [
            WriteOptions::new(Format::Fits),
            WriteOptions::new(Format::Fits).with_sample_converter(unchanged),
        ] {
            let plan = options.plan(&document);
            assert_eq!(plan.conversions.len(), 2);
            assert!(plan.conversions.iter().all(Option::is_none));
        }
        let plan = WriteOptions::new(Format::Fits)
            .with_sample_converter(SampleConverter::normalize())
            .plan(&document);
        assert!(plan.conversions.iter().all(Option::is_some));
    }

    /// The conversion scratch is allocated once per writer and reused for every later image
    /// written in the same format: a scratch the test put in its place, of a capacity no
    /// allocation of the writer has, is still there after the second image. A conversion to
    /// another format releases it for one of that format.
    #[test]
    fn the_conversion_scratch_is_allocated_once_per_writer() {
        use crate::samples::Samples;
        let mut document = Document::new();
        for format in [SampleFormat::U16, SampleFormat::U8, SampleFormat::F64] {
            document.push(ImageSpec::new(3, 2, 1, format).expect("sizes"));
        }
        let to_f32 = SampleConverter::new("to-f32", |image, _| match image.sample_format() {
            SampleFormat::U16 => crate::write::Conversion::map(|v: u16| f32::from(v)),
            SampleFormat::U8 => crate::write::Conversion::map(|v: u8| f32::from(v)),
            _ => crate::write::Conversion::map(|v: f64| v),
        });
        let plan = WriteOptions::new(Format::Fits)
            .with_sample_converter(to_f32)
            .plan(&document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let mut writer = Writer::from_plan(plan, Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the headers go out");
        writer
            .write_image(SampleSlice::U16(&[1; 6]))
            .expect("image 0");
        let per_piece = (super::CONVERSION_SCRATCH / 4) as usize;
        let capacity = |w: &Writer<Recording>| match &w.scratch {
            Some(Samples::F32(v)) => Some(v.capacity()),
            _ => None,
        };
        assert_eq!(capacity(&writer), Some(per_piece));
        writer.scratch = Some(Samples::F32(Vec::with_capacity(per_piece + 7)));
        writer
            .write_image(SampleSlice::U8(&[2; 6]))
            .expect("image 1");
        assert_eq!(
            capacity(&writer),
            Some(per_piece + 7),
            "the scratch was allocated again"
        );
        writer
            .write_image(SampleSlice::F64(&[3.0; 6]))
            .expect("image 2");
        match &writer.scratch {
            Some(Samples::F64(v)) => assert_eq!(v.capacity(), per_piece / 2),
            other => panic!("{other:?}"),
        }
        writer.finish().expect("finishes");
    }
}

#[cfg(all(test, feature = "xisf"))]
mod xisf_tests {
    use std::io::{self, Write};
    use std::time::{Duration, UNIX_EPOCH};

    use super::{POISONED, RUN_BUFFER, Writer};
    use crate::error::Error;
    use crate::header::Format;
    use crate::metadata::{Cfa, Keyword, Property, PropertyType};
    use crate::samples::{SampleFormat, SampleSlice};
    use crate::spec::{Document, ImageSpec};
    use crate::write::{SampleConverter, WriteOptions, WritePlan};

    /// A sink that records every call made on it, and seeks within what it holds.
    #[derive(Default)]
    struct Recording {
        bytes: Vec<u8>,
        position: usize,
        calls: usize,
    }

    impl Write for Recording {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            let end = self.position + buf.len();
            if self.bytes.len() < end {
                self.bytes.resize(end, 0);
            }
            self.bytes[self.position..end].copy_from_slice(buf);
            self.position = end;
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.calls += 1;
            Ok(())
        }
    }

    impl io::Seek for Recording {
        fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
            self.calls += 1;
            let position = match to {
                io::SeekFrom::Start(n) => i64::try_from(n).map_err(io::Error::other)?,
                io::SeekFrom::Current(n) => self.position as i64 + n,
                io::SeekFrom::End(n) => self.bytes.len() as i64 + n,
            };
            self.position = usize::try_from(position).map_err(io::Error::other)?;
            Ok(self.position as u64)
        }
    }

    /// A writer over `sink`, seekable, of the sentinel's document under `compression`, its
    /// header written last into the reservation the opener writes. The test keeps the sink,
    /// which a failed `finish` does not return.
    fn reserving(
        compression: crate::write::Compression,
        sink: &mut Recording,
    ) -> Writer<&mut Recording> {
        reserving_of(&document(), compression, sink)
    }

    /// [`reserving`], of `document`.
    fn reserving_of<'a>(
        document: &Document,
        compression: crate::write::Compression,
        sink: &'a mut Recording,
    ) -> Writer<&'a mut Recording> {
        use std::io::Seek;
        let plan = options().with_compression(compression).plan(document);
        assert!(!plan.is_refused(), "{}", plan.report());
        assert!(plan.admit().is_ok());
        let seek = <&mut Recording as Seek>::seek;
        Writer::from_plan(plan, sink, Some(seek), 0).expect("opens")
    }

    /// One text in every field of the document and the options that holds text on an XISF
    /// target, and none of it may reach the message.
    const SENTINEL: &str = "SENTINEL-OBSERVATORY-49.3N";

    /// The samples' sentinel: a value no number of the message is.
    const SAMPLE: u16 = 48_879;

    fn document() -> Document {
        let mut spec = ImageSpec::new(5, 3, 1, SampleFormat::U16).expect("sizes");
        spec.id = Some(SENTINEL.into());
        spec.uuid = Some(SENTINEL.into());
        spec.keywords_mut()
            .push(Keyword::string("OBSERVER", SENTINEL).with_comment(SENTINEL));
        spec.keywords_mut()
            .push(Keyword::commentary("HISTORY", SENTINEL));
        spec.properties_mut().push(
            Property::new("Observation:Location:Name", PropertyType::String, SENTINEL)
                .with_comment(SENTINEL),
        );
        spec.cfa = Some(Cfa::new(SENTINEL, SENTINEL.len() as u32, 1).with_name(SENTINEL));
        let mut document = Document::from(spec);
        document
            .keywords_mut()
            .push(Keyword::string("ORIGIN", SENTINEL));
        document.properties_mut().push(Property::new(
            "Observation:Object:Name",
            PropertyType::String,
            SENTINEL,
        ));
        document
    }

    /// Lenient, so that the sentinel CFA pattern is written; a stated time, so that the header
    /// is the same in every test.
    fn options() -> WriteOptions {
        WriteOptions::new(Format::Xisf)
            .with_conformance(crate::write::Conformance::Lenient)
            .with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .with_creator_application(SENTINEL)
            .with_creator_os(SENTINEL)
            .with_metadata_converter(SENTINEL, |_, _| {})
            .with_sample_converter(SampleConverter::new(SENTINEL, |_, _| {
                crate::write::Conversion::unchanged()
            }))
    }

    fn plan() -> WritePlan {
        let plan = options().plan(&document());
        assert!(!plan.is_refused(), "{}", plan.report());
        assert!(plan.admit().is_ok());
        plan
    }

    /// [`document`] with the sentinel's bytes in property blocks too: an attached one under
    /// `Metadata`, and one under the image a threshold of 64 puts inline.
    fn blocked() -> Document {
        use crate::metadata::{BlockBytes, BlockDimensions, ByteOrder};
        let block = |bytes: Vec<u8>| {
            let length = bytes.len() as u64;
            BlockBytes::new(bytes, BlockDimensions::Vector { length }, ByteOrder::Little)
        };
        let mut document = document();
        let attached = SENTINEL.repeat(4).into_bytes();
        document.properties_mut().push(Property::block(
            "Observation:Location:Name",
            PropertyType::UI8Vector,
            block(attached),
        ));
        document.images_mut()[0]
            .properties_mut()
            .push(Property::block(
                "Observation:Object:Name",
                PropertyType::UI8Vector,
                block(SENTINEL.as_bytes().to_vec()),
            ));
        document
    }

    /// The message a failed check on the sentinel's plan gives, with what this build supplies
    /// spliced in.
    fn expected(check: &str, observed: &str, sink: &str, supply: &str) -> String {
        expected_under(check, observed, sink, supply, "none")
    }

    /// [`expected`], the plan's `compression` setting reported as `compression`.
    fn expected_under(
        check: &str,
        observed: &str,
        sink: &str,
        supply: &str,
        compression: &str,
    ) -> String {
        let features: Vec<&str> = [
            ("read", cfg!(feature = "read")),
            ("write", cfg!(feature = "write")),
            ("fits", cfg!(feature = "fits")),
            ("xisf", cfg!(feature = "xisf")),
            ("checksum", cfg!(feature = "checksum")),
            ("libzstd", cfg!(feature = "libzstd")),
        ]
        .iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| *name)
        .collect();
        format!(
            "astroframe internal check failed: {check}: {observed}. This is a defect in \
             astroframe, not in the calling program, its data or the sink. The output is \
             incomplete and must be discarded. Please report it at \
             https://github.com/macourteau/astroframe-rs/issues and paste this message whole. It \
             carries what the report needs: astroframe {}; features {}; {}-{}, {}-bit; target \
             XISF; options format=Xisf conformance=Lenient limits=default \
             compression={compression} checksum=none byte_order=Little location=Attachment block_alignment=0 \
             max_inline_block_bytes=0 creator_application=set creator_os=set \
             creation_time=set fits_layout=Derived fits_string_padding=Eight \
             fits_checksum=false metadata-converters=1 sample-converters=1 observer=none; sink \
             {sink}, supply {supply}; images 1: 5x3x1 U16>U16 planar planar 2kw 1pr. Do not \
             add pixel data, the input or output file, or any keyword, property or attribute \
             text: they can carry observatory coordinates.",
            env!("CARGO_PKG_VERSION"),
            features.join(","),
            std::env::consts::ARCH,
            std::env::consts::OS,
            usize::BITS,
        )
    }

    fn message(error: &Error) -> String {
        match error {
            Error::Io(e) => {
                assert_eq!(e.kind(), io::ErrorKind::Other);
                e.to_string()
            }
            other => panic!("expected Io, got {other:?}"),
        }
    }

    /// `subblock-growth`, tripped by a subblock buffer that holds eight bytes before the thirty
    /// the image's samples stream into it: LZ4 does not shrink the 38, the raw fallback stores
    /// them whole, and the check fails before the subblock is held. A held unit hands the sink nothing before `finish`, so
    /// the recording has seen no call; the error is `Io` with the fixed message, and every
    /// later call is `InvalidRequest`. The same plan, the block its own size, writes.
    #[test]
    fn subblock_growth_is_io_before_the_block_is_placed() {
        use crate::write::{Codec, Compression};
        let compressed = || {
            let plan = options()
                .with_compression(Compression::new(Codec::Lz4))
                .plan(&document());
            assert!(!plan.is_refused(), "{}", plan.report());
            assert!(plan.admit().is_ok());
            plan
        };
        let samples: Vec<u16> = (0..15u16)
            .map(|i| SAMPLE.wrapping_add(i.wrapping_mul(40_503)))
            .collect();
        let mut writer =
            Writer::from_plan(compressed(), Recording::default(), None, 0).expect("opens");
        writer
            .at_open()
            .expect("a held unit writes nothing at open");
        writer.coding.input = vec![0; 8];
        let error = writer
            .write_image(SampleSlice::U16(&samples))
            .expect_err("the stored block is longer than its input");
        assert_eq!(
            message(&error),
            expected_under(
                "subblock-growth",
                "subblock 0 of image 0 is stored in 38 bytes and its input is 30",
                "sequential",
                "whole",
                "Lz4(level=default,shuffle=false,subblocks=Auto)",
            )
        );
        assert_eq!(writer.out.sink.calls, 0, "nothing reaches the sink");
        for later in [
            writer.write_image(SampleSlice::U16(&samples)),
            writer.write_at(0, SampleSlice::U16(&samples)),
        ] {
            match later {
                Err(Error::InvalidRequest(reason)) => assert_eq!(reason, POISONED),
                other => panic!("expected InvalidRequest, got {other:?}"),
            }
        }
        assert!(matches!(writer.finish(), Err(Error::InvalidRequest(_))));
        let mut writer =
            Writer::from_plan(compressed(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("opens");
        writer
            .write_image(SampleSlice::U16(&samples))
            .expect("writes");
        writer.finish().expect("finishes");
    }

    /// A held unit has no run buffer `R`: an unshuffled block's runs are converted straight
    /// into the subblock buffer, which holds one subblock, `n` bytes, and an uncompressed unit
    /// keeps its run buffer.
    #[test]
    fn a_compressed_unit_converts_runs_straight_into_the_subblock() {
        use crate::write::{Codec, Compression, Subblocks};
        let samples: Vec<u16> = (0..15).collect();
        let split = options()
            .with_compression(Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(7)))
            .plan(&document());
        let mut writer = Writer::from_plan(split, Recording::default(), None, 0).expect("opens");
        assert_eq!(writer.out.buffer.capacity(), 0, "no run buffer");
        writer
            .at_open()
            .expect("a held unit writes nothing at open");
        writer
            .write_at(0, SampleSlice::U16(&samples[..5]))
            .expect("a run");
        assert_eq!(writer.out.buffer.capacity(), 0, "no run buffer");
        assert!(writer.held.is_empty(), "nothing accumulated");
        assert!(
            (7..8).contains(&writer.coding.input.capacity()),
            "one subblock"
        );
        assert_eq!(
            writer.coding.input.len(),
            3,
            "the run's ten bytes, past one subblock"
        );
        writer
            .write_at(5, SampleSlice::U16(&samples[5..]))
            .expect("a run");
        writer.finish().expect("finishes");
        let plain = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        assert_eq!(plain.out.buffer.capacity() as u64, RUN_BUFFER);
    }

    /// The subblock size has one owner: the writer cuts a block by the size the plan recorded
    /// for it, never by the setting. A plan under `Bytes(7)` with its record overwritten to 11
    /// cuts the 30-byte block into 11, 11 and 8, streamed unshuffled and gathered shuffled, in
    /// either supply, and the header states those pairs.
    #[test]
    fn the_writer_cuts_by_the_size_the_plan_recorded() {
        use crate::write::{Codec, Compression, Subblocks};
        let samples: Vec<u16> = (0..15).collect();
        for shuffle in [false, true] {
            for whole in [true, false] {
                let mut plan = options()
                    .with_compression(
                        Compression::new(Codec::Zlib)
                            .with_shuffle(shuffle)
                            .with_subblocks(Subblocks::Bytes(7)),
                    )
                    .plan(&document());
                assert!(!plan.is_refused(), "{}", plan.report());
                let header = plan.xisf.as_mut().expect("an XISF header");
                assert_eq!(
                    header.images[0].block.subblock,
                    Some(7),
                    "the plan's record"
                );
                header.images[0].block.subblock = Some(11);
                let mut writer =
                    Writer::from_plan(plan, Recording::default(), None, 0).expect("opens");
                writer
                    .at_open()
                    .expect("a held unit writes nothing at open");
                if whole {
                    writer
                        .write_image(SampleSlice::U16(&samples))
                        .expect("writes");
                } else {
                    for (k, run) in samples.chunks(4).enumerate() {
                        writer
                            .write_at(k * 4, SampleSlice::U16(run))
                            .expect("a run");
                    }
                }
                let lengths: Vec<u64> = writer.unit[0].subblocks.iter().map(|p| p.1).collect();
                assert_eq!(lengths, [11, 11, 8], "shuffle {shuffle}, whole {whole}");
                let (sink, _) = writer.finish().expect("finishes");
                let text = String::from_utf8_lossy(&sink.bytes);
                if shuffle {
                    assert!(text.contains(",11:11,11:8,8\""), "{text}");
                }
            }
        }
    }

    /// `xisf-layout-convergence`, tripped by a header the plan counted one byte long: the
    /// layout fixes a header a byte longer than the one rendered, the opener finds it before
    /// any byte reaches the sink, and the error is `Io` with the fixed message.
    #[test]
    fn layout_convergence_is_io_before_the_header() {
        let mut counted = plan();
        counted.xisf.as_mut().expect("an XISF header").counted += 1;
        let mut writer = Writer::from_plan(counted, Recording::default(), None, 0).expect("opens");
        let laid_out = writer.hdus[0].header - 16;
        let error = writer
            .at_open()
            .expect_err("the header is not the layout's");
        let observed = format!(
            "the rendered header is {} bytes and the layout fixed {laid_out}",
            laid_out - 1
        );
        assert_eq!(
            message(&error),
            expected(
                "xisf-layout-convergence",
                &observed,
                "sequential",
                "not started"
            )
        );
        assert_eq!(writer.out.sink.calls, 0, "nothing before the check");
        // The same plan, uncounted, writes.
        let mut writer = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer
            .write_image(SampleSlice::U16(&[SAMPLE; 15]))
            .expect("writes");
        writer.finish().expect("finishes");
    }

    /// `xisf-layout-convergence` for a header whose attachments are not the unit's attached
    /// property blocks and pixel blocks, which no plan resolves: a property block's attachment
    /// beside a pixel block the header states embedded. One attachment for one image is the
    /// count a check of attachments against images alone would take for the pixel block's.
    #[test]
    fn layout_convergence_on_an_attachment_that_is_not_a_pixel_block() {
        use crate::metadata::{BlockBytes, BlockDimensions, ByteOrder};
        let mut document = document();
        let bytes = BlockBytes::new(
            vec![1; 100],
            BlockDimensions::Vector { length: 100 },
            ByteOrder::Little,
        );
        document.images_mut()[0].properties_mut().push(
            Property::new("Observation:Object:RA", PropertyType::UI8Vector, "").with_bytes(bytes),
        );
        let mut plan = options().plan(&document);
        assert!(!plan.is_refused(), "{}", plan.report());
        assert!(plan.admit().is_ok());
        let header = plan.xisf.as_mut().expect("an XISF header");
        assert_eq!(header.attachments(), [100, 30]);
        header.images[0].block.location =
            crate::xisf::encode::Location::Embedded(crate::xisf::encode::Encoding::Base64);
        let error = Writer::from_plan(plan, Recording::default(), None, 0)
            .map(drop)
            .expect_err("the attachment is not the pixel block");
        assert_eq!(
            message(&error),
            expected(
                "xisf-layout-convergence",
                "the header states 1 attachments for 1 attached property blocks and 1 attached \
                 pixel blocks",
                "sequential",
                "not started"
            )
            .replace("2kw 1pr", "2kw 2pr")
        );
    }

    /// `xisf-header-reservation`, tripped by a reservation shortened to ten bytes, the first
    /// block where the plan placed it: the block streams after the reservation, and `finish`
    /// renders the header, finds it longer than the reservation, and stops before the seek to
    /// the recorded start. The recording sees no seek and no write after the block, the unit's
    /// first sixteen bytes are still zero, and the error is `Io` with the fixed message; the
    /// call consumed the writer, so no later call exists to make. The same plan unshortened
    /// writes its header into the reservation.
    #[test]
    fn header_reservation_is_io_before_the_seek() {
        use crate::write::{Codec, Compression};
        let zlib = || Compression::new(Codec::Zlib);
        let samples = [SAMPLE; 15];
        let mut whole = Recording::default();
        let mut writer = reserving(zlib(), &mut whole);
        writer.at_open().expect("the reservation goes out");
        writer
            .write_image(SampleSlice::U16(&samples))
            .expect("writes");
        writer.finish().expect("the header fits its reservation");
        let rendered = u32::from_le_bytes(whole.bytes[8..12].try_into().expect("four bytes"));
        assert_eq!(&whole.bytes[..8], b"XISF0100");

        let mut sink = Recording::default();
        let mut writer = reserving(zlib(), &mut sink);
        let (header, reservation) = (writer.hdus[0].header, writer.hdus[0].end as usize);
        writer.hdus[0].header = 16 + 10;
        writer.hdus[0].fill += header - (16 + 10);
        writer.at_open().expect("the reservation goes out");
        writer
            .write_image(SampleSlice::U16(&samples))
            .expect("the block streams");
        let calls = writer.out.sink.calls;
        let Err(error) = writer.finish().map(drop) else {
            panic!("the header passes its reservation, and finish wrote it");
        };
        assert_eq!(
            message(&error),
            expected_under(
                "xisf-header-reservation",
                &format!("the rendered header is {rendered} bytes and the reservation is 10"),
                "seekable",
                "whole",
                "Zlib(level=default,shuffle=false,subblocks=Auto)",
            )
        );
        assert_eq!(sink.calls, calls, "no seek and no write after the check");
        // The reservation is zero throughout, signature included, and the block after it is
        // the block the unshortened write placed there.
        assert!(
            sink.bytes[..reservation].iter().all(|&b| b == 0),
            "no signature"
        );
        assert_eq!(sink.bytes.len(), whole.bytes.len());
        assert_eq!(sink.bytes[reservation..], whole.bytes[reservation..]);
    }

    /// The zero-filled header reservation is reserved fallibly, its size narrowed to `usize`
    /// first: a reservation no machine can hold is `Io` with `OutOfMemory`, naming it, before
    /// any byte reaches the sink.
    #[test]
    fn a_reservation_too_large_to_hold_is_out_of_memory() {
        use crate::write::{Codec, Compression};
        let mut sink = Recording::default();
        let mut writer = reserving(Compression::new(Codec::Lz4), &mut sink);
        writer.hdus[0].end = u64::MAX;
        let error = writer.at_open().expect_err("refused");
        match &error {
            Error::Io(e) => assert_eq!(e.kind(), io::ErrorKind::OutOfMemory),
            other => panic!("expected Io, got {other:?}"),
        }
        assert_eq!(
            error.to_string(),
            "i/o error: 18446744073709551615 bytes for the XISF header reservation could not be \
             allocated"
        );
        drop(writer);
        assert_eq!(sink.calls, 0, "nothing reaches the sink");
    }

    /// The writer of the sentinel's document with its pixel block embedded as Base64, over
    /// `sink`, the image accepted: held until `finish`.
    fn embedding(sink: &mut Recording) -> Writer<&mut Recording> {
        let plan = options()
            .with_location(crate::write::BlockLocation::EmbeddedBase64)
            .plan(&document());
        assert!(!plan.is_refused(), "{}", plan.report());
        assert!(plan.admit().is_ok());
        let mut writer = Writer::from_plan(plan, sink, None, 0).expect("opens");
        writer
            .at_open()
            .expect("a held unit writes nothing at open");
        writer
            .write_image(SampleSlice::U16(&[SAMPLE; 15]))
            .expect("the block is held");
        writer
    }

    /// The embedded unit, whose header holds every block's text, is reserved fallibly, its size
    /// narrowed to `usize` first: a unit no machine can hold is `Io` with `OutOfMemory`, naming
    /// it, before any byte reaches the sink. Its block is made to state 3 × 2^60 bytes, whose
    /// 2^62 bytes of text narrow to `usize` on a 64-bit target, which `Vec::with_capacity` aborts
    /// on.
    #[test]
    fn an_embedded_unit_too_large_to_hold_is_out_of_memory() {
        let mut sink = Recording::default();
        let mut writer = embedding(&mut sink);
        writer.unit[0].size = 3 << 60;
        writer.unit[0].segments.clear();
        let error = writer.finish().map(drop).expect_err("refused");
        match &error {
            Error::Io(e) => assert_eq!(e.kind(), io::ErrorKind::OutOfMemory),
            other => panic!("expected Io, got {other:?}"),
        }
        let text = error.to_string();
        assert!(
            text.ends_with(" bytes for the embedded XISF unit could not be allocated"),
            "{text}"
        );
        assert_eq!(sink.calls, 0, "nothing reaches the sink");
    }

    /// `xisf-layout-convergence` on an embedded unit, tripped by a stored size that is not its
    /// segments' length: the text rendered is not the length the layout fixed, the error is
    /// `Io` with the fixed message before any byte reaches the sink, and it carries no text of
    /// the document, the options or the samples.
    #[test]
    fn an_embedded_unit_whose_text_is_not_its_layouts_is_io() {
        let mut sink = Recording::default();
        let mut writer = embedding(&mut sink);
        writer.unit[0].size += 3;
        let error = writer.finish().map(drop).expect_err("the check trips");
        let text = message(&error);
        assert!(
            text.starts_with("astroframe internal check failed: xisf-layout-convergence: "),
            "{text}"
        );
        assert!(text.contains("the rendered header is "), "{text}");
        assert!(text.contains("location=EmbeddedBase64"), "{text}");
        assert!(!text.contains(SENTINEL), "{text}");
        assert!(!text.contains(&SAMPLE.to_string()), "{text}");
        assert_eq!(sink.calls, 0, "nothing reaches the sink");
    }

    /// `position-overflow` on an XISF unit, tripped by a bound lowered under the writer: the
    /// pixel block that would pass it is never handed to the sink, and every later call is
    /// `InvalidRequest`.
    #[test]
    fn position_overflow_before_a_pixel_block() {
        let mut writer = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        let (calls, header) = (writer.out.sink.calls, writer.out.written);
        writer.out.bound = header + 10;
        let error = writer
            .write_image(SampleSlice::U16(&[SAMPLE; 15]))
            .expect_err("the block passes the lowered bound");
        let observed = format!(
            "a write of 30 bytes at byte {header} passes the unit's {} bytes",
            header + 10
        );
        assert_eq!(
            message(&error),
            expected("position-overflow", &observed, "sequential", "whole")
        );
        assert_eq!(writer.out.sink.calls, calls, "nothing after the check");
        match writer.write_image(SampleSlice::U16(&[SAMPLE; 15])) {
            Err(Error::InvalidRequest(reason)) => assert_eq!(reason, POISONED),
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
        assert!(matches!(writer.finish(), Err(Error::InvalidRequest(_))));
    }

    /// The message carries no text of the document, the options, the converters, the output
    /// path or the samples, at each check an XISF write reaches: the sentinel's document trips
    /// each, the last through `create` at a path holding it.
    #[test]
    fn the_message_says_nothing_it_must_not() {
        let samples = [SAMPLE; 15];
        let mut errors = Vec::new();
        let options = || options().with_max_inline_block_bytes(64);
        let plan = || {
            let plan = options().plan(&blocked());
            assert!(!plan.is_refused(), "{}", plan.report());
            let header = plan.xisf.as_ref().expect("an XISF header");
            assert_eq!(header.property_blocks().count(), 2, "{}", plan.report());
            plan
        };
        let mut counted = plan();
        counted.xisf.as_mut().expect("an XISF header").counted += 1;
        let mut writer = Writer::from_plan(counted, Recording::default(), None, 0).expect("opens");
        errors.push(writer.at_open());
        let mut writer = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.out.bound = writer.out.written;
        errors.push(writer.write_image(SampleSlice::U16(&samples)));
        let mut writer = Writer::from_plan(plan(), Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.out.buffer = Vec::with_capacity(1);
        errors.push(writer.write_image(SampleSlice::U16(&samples)));
        let path =
            std::env::temp_dir().join(format!("astroframe-{SENTINEL}-{}.xisf", std::process::id()));
        let mut writer = plan().create(&path).expect("creates");
        writer.out.bound = writer.out.written;
        errors.push(writer.write_image(SampleSlice::U16(&samples)));
        std::fs::remove_file(&path).expect("removes the file");
        let compressed = options()
            .with_compression(crate::write::Compression::new(crate::write::Codec::Lz4))
            .plan(&blocked());
        let mut writer =
            Writer::from_plan(compressed, Recording::default(), None, 0).expect("opens");
        writer
            .at_open()
            .expect("a held unit writes nothing at open");
        writer.coding.input = vec![0; 8];
        let mixed: Vec<u16> = (0..15u16)
            .map(|i| SAMPLE.wrapping_add(i.wrapping_mul(40_503)))
            .collect();
        errors.push(writer.write_image(SampleSlice::U16(&mixed)));
        let mut sink = Recording::default();
        let mut writer = reserving_of(
            &blocked(),
            crate::write::Compression::new(crate::write::Codec::Lz4),
            &mut sink,
        );
        writer.hdus[0].header = 16;
        writer.at_open().expect("the reservation goes out");
        writer
            .write_image(SampleSlice::U16(&mixed))
            .expect("the block streams");
        errors.push(writer.finish().map(drop));
        assert_eq!(errors.len(), 6);
        for (i, error) in errors.into_iter().enumerate() {
            let text = message(&error.expect_err("trips"));
            let check = match i {
                0 => "xisf-layout-convergence",
                4 => "subblock-growth",
                5 => "xisf-header-reservation",
                _ => "position-overflow",
            };
            assert!(
                text.starts_with(&format!("astroframe internal check failed: {check}: ")),
                "{text}"
            );
            assert!(text.contains("target XISF;"), "{text}");
            assert!(!text.contains(SENTINEL), "{text}");
            assert!(!text.contains(&SAMPLE.to_string()), "{text}");
            assert!(!text.contains(&format!("{SAMPLE:x}")), "{text}");
        }
    }

    /// The image-sized buffer an image in `Normal` storage is accumulated in, when its runs
    /// arrive in planes, is reserved fallibly from a size narrowed to `usize`: a size the
    /// allocator refuses is `Io` with `OutOfMemory` naming it, and poisons the writer, with no
    /// panic.
    #[test]
    fn a_refused_normal_accumulation_is_out_of_memory() {
        let mut spec = ImageSpec::new(5, 3, 3, SampleFormat::U16).expect("sizes");
        spec.pixel_storage = Some(crate::header::PixelStorage::Normal);
        let plan = options().plan(&Document::from(spec));
        let mut writer = Writer::from_plan(plan, Recording::default(), None, 0).expect("opens");
        writer.at_open().expect("the header goes out");
        writer.hdus[1].samples = u64::MAX;
        let error = writer
            .write_at(0, SampleSlice::U16(&[1; 7]))
            .expect_err("refused");
        match &error {
            Error::Io(e) => assert_eq!(e.kind(), io::ErrorKind::OutOfMemory),
            other => panic!("expected Io, got {other:?}"),
        }
        assert_eq!(
            error.to_string(),
            "i/o error: 18446744073709551615 bytes for the accumulated samples of image 0 could \
             not be allocated"
        );
        match writer.write_at(0, SampleSlice::U16(&[1; 7])) {
            Err(Error::InvalidRequest(reason)) => assert_eq!(reason, POISONED),
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }
}
