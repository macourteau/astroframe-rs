//! Reading: sources, the reader, its chunk cursor, headers and normalization.

use crate::types::*;
use astroframe::{
    BlockBytes, Bounds, BoundsUnavailable, Chunks, DecodeOptions, Error, Granularity, Header,
    Normalizer, Reader, Seekable, Sequential,
};
use std::ffi::c_void;
use std::io::{self, Read, Seek, SeekFrom};

// ---------------------------------------------------------------------------- sources

/// A byte source. Every function returns a negated `errno` on failure.
#[repr(C)]
pub struct af_source {
    pub context: *mut c_void,
    /// Read up to `len` bytes and return how many, 0 at the end.
    pub read:
        Option<unsafe extern "C" fn(context: *mut c_void, buffer: *mut u8, len: usize) -> i64>,
    /// Seek as `fseek` does (`whence` is 0 for the start, 1 for the position, 2 for the end) and
    /// return the position. Null for a forward-only source.
    pub seek: Option<unsafe extern "C" fn(context: *mut c_void, offset: i64, whence: i32) -> i64>,
    /// May be null.
    pub destroy: Option<unsafe extern "C" fn(context: *mut c_void)>,
}

pub(crate) fn io_result(n: i64) -> io::Result<u64> {
    u64::try_from(n).map_err(|_| match i32::try_from(n.unsigned_abs()) {
        // On Windows this function expects a `GetLastError` code, and would name another error.
        Ok(code) if cfg!(unix) => io::Error::from_raw_os_error(code),
        _ => io::Error::other(format!("a callback failed with {n}")),
    })
}

/// How much of `len` a read or write callback says it transferred.
pub(crate) fn transferred(n: i64, len: usize) -> io::Result<usize> {
    let n = usize::try_from(io_result(n)?).ok().filter(|&n| n <= len);
    n.ok_or_else(|| io::Error::other("a callback transferred more than it was asked to"))
}

pub(crate) fn seek_arguments(to: SeekFrom) -> io::Result<(i64, i32)> {
    Ok(match to {
        SeekFrom::Start(n) => (i64::try_from(n).map_err(io::Error::other)?, 0),
        SeekFrom::Current(n) => (n, 1),
        SeekFrom::End(n) => (n, 2),
    })
}

struct CallbackSource {
    context: Context,
    read: unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> i64,
    seek: Option<unsafe extern "C" fn(*mut c_void, i64, i32) -> i64>,
}

impl Read for CallbackSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = unsafe { (self.read)(self.context.get(), buf.as_mut_ptr(), buf.len()) };
        transferred(n, buf.len())
    }
}

impl Seek for CallbackSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let seek = self.seek.ok_or(io::ErrorKind::Unsupported)?;
        let (offset, whence) = seek_arguments(to)?;
        io_result(unsafe { seek(self.context.get(), offset, whence) })
    }
}

// ---------------------------------------------------------------------------- reader

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

type SeekSource = Seekable<Box<dyn ReadSeek>>;
type ForwardSource = Sequential<Box<dyn Read>>;

enum AnyReader {
    Seekable(Reader<SeekSource>),
    Sequential(Reader<ForwardSource>),
}

enum AnyChunks {
    Seekable(Chunks<'static, SeekSource>),
    Sequential(Chunks<'static, ForwardSource>),
}

macro_rules! with_reader {
    ($inner:expr, $r:ident => $body:expr) => {
        match $inner.end_pass() {
            AnyReader::Seekable($r) => $body,
            AnyReader::Sequential($r) => $body,
        }
    };
}

/// Reads one file or stream, image by image.
pub struct af_reader;
handle!(af_reader => ReaderInner);

/// The reader and the cursor that borrows it. C has no lifetimes to keep the two apart, so this
/// does: the reader is reached only through `end_pass()`, which drops the cursor first, or through
/// the cursor.
pub(crate) struct ReaderInner {
    cursor: Option<AnyChunks>,
    // Not a `Box`, whose every move would assert that nothing else points into it.
    reader: *mut AnyReader,
    // Copies, so that asking for either does not end a pass.
    format: u32,
    seekable: bool,
}

impl ReaderInner {
    fn new(reader: AnyReader) -> ReaderInner {
        let (format, seekable) = match &reader {
            AnyReader::Seekable(r) => (r.format(), true),
            AnyReader::Sequential(r) => (r.format(), false),
        };
        ReaderInner {
            cursor: None,
            reader: Box::into_raw(Box::new(reader)),
            format: af_format::code(format),
            seekable,
        }
    }

    /// The reader, once no chunk cursor borrows it.
    fn end_pass(&mut self) -> &mut AnyReader {
        self.cursor = None;
        // SAFETY: the allocation is live until `Drop`, and the one other reference to it was the
        // cursor's. The result borrows `self`, so no cursor starts while it is in use.
        unsafe { &mut *self.reader }
    }

    fn start_chunks(&mut self) {
        self.cursor = None;
        // SAFETY: the allocation outlives the cursor (`Drop` ends the cursor first), and no
        // other reference to it exists while the cursor does.
        let reader: &'static mut AnyReader = unsafe { &mut *self.reader };
        self.cursor = Some(match reader {
            AnyReader::Seekable(r) => AnyChunks::Seekable(r.chunks()),
            AnyReader::Sequential(r) => AnyChunks::Sequential(r.chunks()),
        });
    }

    pub(crate) fn read_property_blocks(
        &mut self,
        properties: &mut [astroframe::Property],
    ) -> Result<(), Error> {
        with_reader!(self, r => r.read_property_blocks(properties))
    }

    pub(crate) fn read_property_block(
        &mut self,
        block: &astroframe::PropertyBlock,
    ) -> Result<BlockBytes, Error> {
        with_reader!(self, r => r.read_property_block(block))
    }
}

impl Drop for ReaderInner {
    fn drop(&mut self) {
        self.cursor = None;
        // SAFETY: `new` made the pointer from a `Box`, and nothing borrows from it any more.
        drop(unsafe { Box::from_raw(self.reader) });
    }
}

/// How a file is read. Start from `af_decode_options_default`.
#[repr(C)]
pub struct af_decode_options {
    pub limits: af_limits,
    /// `af_equal_length_subblocks`.
    pub equal_length_subblocks: u32,
}

#[unsafe(no_mangle)]
pub extern "C" fn af_decode_options_default() -> af_decode_options {
    let options = DecodeOptions::default();
    af_decode_options {
        limits: af_limits::new(&options.limits),
        equal_length_subblocks: af_equal_length_subblocks::code(options.equal_length_subblocks),
    }
}

unsafe fn decode_options(options: *const af_decode_options) -> Result<DecodeOptions, Error> {
    Ok(match unsafe { options.as_ref() } {
        None => DecodeOptions::default(),
        Some(o) => DecodeOptions::new()
            .with_limits(o.limits.core())
            .with_equal_length_subblocks(af_equal_length_subblocks::core(
                o.equal_length_subblocks,
            )?),
    })
}

/// Open a file. A null `options` means the defaults.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_open(
    path: af_str,
    options: *const af_decode_options,
    out: *mut *mut af_reader,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let file = std::fs::File::open(path.path()?)?;
        let source: Box<dyn ReadSeek> = Box::new(io::BufReader::new(file));
        let reader = decode_options(options)?.seekable(source)?;
        give(out, ReaderInner::new(AnyReader::Seekable(reader)))
    })
}

/// Read a caller's source, whose fields are copied.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_open_source(
    source: *const af_source,
    options: *const af_decode_options,
    out: *mut *mut af_reader,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let source = source.as_ref().ok_or_else(null)?;
        let context = Context::new(source.context, source.destroy);
        let source = CallbackSource {
            context,
            read: source.read.ok_or_else(null)?,
            seek: source.seek,
        };
        let options = decode_options(options)?;
        let seekable = source.seek.is_some();
        let buffered = io::BufReader::new(source);
        give(
            out,
            ReaderInner::new(if seekable {
                AnyReader::Seekable(options.seekable(Box::new(buffered) as Box<dyn ReadSeek>)?)
            } else {
                AnyReader::Sequential(options.sequential(Box::new(buffered) as Box<dyn Read>)?)
            }),
        )
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_free(reader: *mut af_reader) {
    unsafe { free(reader) }
}

/// `af_format`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_format(reader: *const af_reader) -> u32 {
    unsafe { get_or_abort(reader) }.format
}

/// Whether an image can be read twice. A source with a `seek` is seekable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_is_seekable(reader: *const af_reader) -> bool {
    unsafe { get_or_abort(reader) }.seekable
}

/// Advance to the next image, skipping what is left of this one. `more` is false at the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_next_image(
    reader: *mut af_reader,
    more: *mut bool,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        check_out(more)?;
        let next = with_reader!(get_mut(reader)?, r => r.next_image())?;
        put(more, next)
    })
}

/// The current image's header, which stays valid after the reader moves on or is freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_current_header(
    reader: *mut af_reader,
    out: *mut *mut af_header,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let header = with_reader!(get_mut(reader)?, r => r.current_header())?;
        give(out, header)
    })
}

/// Override the range samples are normalized from, before any pixel is read.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_set_bounds(
    reader: *mut af_reader,
    lo: f64,
    hi: f64,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        with_reader!(get_mut(reader)?, r => r.set_bounds(lo, hi))
    })
}

/// Decode one channel of the current image alone.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_select_channel(
    reader: *mut af_reader,
    channel: u32,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        with_reader!(get_mut(reader)?, r => r.select_channel(channel))
    })
}

/// How many samples a whole-image read delivers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_destination_len(
    reader: *mut af_reader,
    out: *mut usize,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let len = with_reader!(get_mut(reader)?, r => r.destination_len())?;
        put(out, len)
    })
}

/// Decode the image, normalized to 0..1, straight into an initialized buffer of exactly
/// `af_reader_destination_len` floats, channel after channel.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_read_image_into(
    reader: *mut af_reader,
    destination: *mut f32,
    len: usize,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        check_buffer::<f32>(destination.cast(), len)?;
        let destination = std::slice::from_raw_parts_mut(destination, len);
        with_reader!(get_mut(reader)?, r => r.read_image_into(destination))
    })
}

/// Decode the image's own samples into an initialized buffer of exactly
/// `af_reader_destination_len` samples of the header's `af_sample_format`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_read_samples_into(
    reader: *mut af_reader,
    format: u32,
    destination: *mut c_void,
    len: usize,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        by_format!(format, T => {
            check_buffer::<T>(destination, len)?;
            let destination = std::slice::from_raw_parts_mut(destination.cast::<T>(), len);
            with_reader!(get_mut(reader)?, r => r.read_samples_into_slice(destination))
        })
    })
}

/// A run of an image's native samples.
#[repr(C)]
pub struct af_chunk {
    pub channel: u32,
    /// Where the run starts in the whole image's buffer.
    pub offset: usize,
    /// Valid until the next call on the reader.
    pub samples: af_samples,
}

/// Start reading the current image chunk by chunk. Any reader call but `af_reader_next_chunk`,
/// `_format` and `_is_seekable` ends the pass.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_start_chunks(
    reader: *mut af_reader,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        unsafe { get_mut(reader) }?.start_chunks();
        Ok(())
    })
}

/// The next chunk of the pass. `more` is false, and `chunk` untouched, at the image's end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_next_chunk(
    reader: *mut af_reader,
    chunk: *mut af_chunk,
    more: *mut bool,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        check_out(chunk)?;
        check_out(more)?;
        let next = match &mut get_mut(reader)?.cursor {
            Some(AnyChunks::Seekable(c)) => c.next_chunk()?,
            Some(AnyChunks::Sequential(c)) => c.next_chunk()?,
            None => {
                return Err(Error::InvalidRequest(
                    "no pass is under way: call af_reader_start_chunks".to_owned(),
                ));
            }
        };
        put(more, next.is_some())?;
        match next {
            Some(next) => put(
                chunk,
                af_chunk {
                    channel: next.channel(),
                    offset: next.range().start,
                    samples: af_samples::new(next.samples()),
                },
            ),
            None => Ok(()),
        }
    })
}

/// A property block's bytes.
pub struct af_block;
handle!(af_block => BlockBytes);

/// Fetch the block of property `index` of a header this reader returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_read_property_block(
    reader: *mut af_reader,
    header: *const af_header,
    index: usize,
    out: *mut *mut af_block,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let property = get(header)?.properties().get(index).ok_or_else(no_item)?;
        let block = property.value().as_block().ok_or_else(|| {
            Error::InvalidRequest(format!("property {} is not a block", property.id()))
        })?;
        give(out, get_mut(reader)?.read_property_block(block)?)
    })
}

pub(crate) fn no_item() -> Error {
    Error::InvalidRequest("an index is past the end of its list".to_owned())
}

/// The bytes, as an `af_property` with `kind`, the value fields and nothing else set.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_block_view(block: *const af_block) -> af_property {
    let mut out = af_property::NONE;
    out.set_bytes(unsafe { get_or_abort(block) });
    out
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_block_free(block: *mut af_block) {
    unsafe { free(block) }
}

// ---------------------------------------------------------------------------- normalization

/// Maps native samples to 0..1, bit for bit as `af_reader_read_image_into` does.
pub struct af_normalizer;
handle!(af_normalizer => Normalizer);

/// The current image's normalizer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_reader_normalizer(
    reader: *mut af_reader,
    out: *mut *mut af_normalizer,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let normalizer = with_reader!(get_mut(reader)?, r => r.normalizer())?;
        give(out, normalizer)
    })
}

/// A normalizer for samples whose physical values span `lo` to `hi`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_normalizer_new(
    scaling: af_scaling,
    lo: f64,
    hi: f64,
    out: *mut *mut af_normalizer,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        let scaling = scaling.present.then_some(astroframe::Scaling::Fits {
            bscale: scaling.bscale,
            bzero: scaling.bzero,
        });
        unsafe { give(out, Normalizer::new(scaling, range(lo, hi)?)) }
    })
}

/// Normalize a run into an initialized buffer of `samples.len` floats, which must not overlap
/// `samples`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_normalizer_apply(
    normalizer: *const af_normalizer,
    samples: af_samples,
    destination: *mut f32,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let normalizer = get(normalizer)?;
        let samples = samples.slice()?;
        if samples.is_empty() {
            return Ok(());
        }
        check_buffer::<f32>(destination.cast(), samples.len())?;
        let destination = std::slice::from_raw_parts_mut(destination, samples.len());
        over_slice!(samples, v => normalizer.normalize_into(v, destination));
        Ok(())
    })
}

/// The range samples are normalized from.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_normalizer_range(
    normalizer: *const af_normalizer,
    lo: *mut f64,
    hi: *mut f64,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let range = get(normalizer)?.range();
        check_out(hi)?;
        put(lo, range.lo())?;
        put(hi, range.hi())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_normalizer_free(normalizer: *mut af_normalizer) {
    unsafe { free(normalizer) }
}

// ---------------------------------------------------------------------------- headers

/// What a file says about one image.
pub struct af_header;
handle!(af_header => Header);

#[repr(C)]
pub struct af_header_info {
    /// `af_format`.
    pub format: u32,
    /// 0 when the header does not settle it, as for the next three.
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    /// `af_sample_format`.
    pub sample_format: u32,
    /// `af_bounds_state`. The range itself is in `attributes`.
    pub bounds_state: u32,
    /// `CALLER_SUPPLIED`: what the file had declared.
    pub bounds_declared: af_str,
    pub scaling: af_scaling,
    /// FITS `ROWORDER`, absent when unspecified.
    pub row_order: af_str,
    pub has_channel_index: bool,
    pub channel_index: u32,
    /// `af_granularity`.
    pub granularity: u32,
    /// `BLOCK`: how many pieces the image arrives in.
    pub subblocks: u32,
    /// Why this image cannot be decoded, as an `af_status`, or 0 when it can.
    pub declined: u32,
    pub decline_reason: af_str,
    pub attributes: af_image_attributes,
}

/// The strings of the result borrow from the header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_header_get_info(header: *const af_header) -> af_header_info {
    let h = unsafe { get_or_abort(header) };
    let (state, bounds, declared) = match h.bounds() {
        Bounds::Unavailable(BoundsUnavailable::InvalidDeclared) => {
            (af_bounds_state::InvalidDeclared as u32, None, None)
        }
        Bounds::Unavailable(BoundsUnavailable::NoFormatDefault) => {
            (af_bounds_state::NoFormatDefault as u32, None, None)
        }
        Bounds::FormatDefault(range) => (af_bounds_state::FormatDefault as u32, Some(*range), None),
        Bounds::Declared(range) => (af_bounds_state::Declared as u32, Some(*range), None),
        Bounds::CallerSupplied {
            effective,
            declared,
        } => (
            af_bounds_state::CallerSupplied as u32,
            Some(*effective),
            declared.as_deref(),
        ),
        _ => (0, None, None),
    };
    let (granularity, subblocks) = match h.granularity() {
        Granularity::Rows => (af_granularity::Rows as u32, 0),
        Granularity::Block { subblocks } => (af_granularity::Block as u32, subblocks),
        Granularity::WholeImage => (af_granularity::WholeImage as u32, 0),
        _ => (0, 0),
    };
    af_header_info {
        format: af_format::code(h.format()),
        width: h.width().unwrap_or(0),
        height: h.height().unwrap_or(0),
        channels: h.channels().unwrap_or(0),
        sample_format: af_sample_format::opt(h.sample_format()),
        bounds_state: state,
        bounds_declared: af_str::opt(declared),
        scaling: af_scaling::new(h.scaling()),
        row_order: af_str::opt(h.row_order().and_then(|r| r.as_str())),
        has_channel_index: h.channel_index().is_some(),
        channel_index: h.channel_index().unwrap_or(0),
        granularity,
        subblocks,
        declined: h.decline_reason().map_or(0, |d| match d.class() {
            astroframe::DeclineClass::Malformed => af_status::Malformed,
            astroframe::DeclineClass::Unsupported => af_status::Unsupported,
            astroframe::DeclineClass::LimitExceeded => af_status::LimitExceeded,
            astroframe::DeclineClass::ChecksumMismatch => af_status::ChecksumMismatch,
            _ => af_status::Other,
        } as u32),
        decline_reason: af_str::opt(h.decline_reason().map(|d| d.reason())),
        attributes: af_image_attributes::new(Stated {
            bounds,
            color_space: h.color_space(),
            pixel_storage: h.pixel_storage(),
            offset: h.offset(),
            orientation: h.orientation(),
            image_type: h.image_type(),
            id: h.image_id(),
            uuid: h.image_uuid(),
            cfa: h.cfa(),
            resolution: h.resolution(),
            display_function: h.display_function(),
        }),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_header_keyword_count(header: *const af_header) -> usize {
    unsafe { get_or_abort(header) }.keywords().len()
}

/// Keyword `index`, or false past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_header_keyword(
    header: *const af_header,
    index: usize,
    out: *mut af_keyword,
) -> bool {
    let keyword = unsafe { get_or_abort(header) }.keywords().get(index);
    keyword.is_some_and(|k| unsafe { put(out, af_keyword::new(k)) }.is_ok())
}

/// The keyword `Header::keyword` finds under `name`, or false.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_header_find_keyword(
    header: *const af_header,
    name: af_str,
    out: *mut af_keyword,
) -> bool {
    let Ok(name) = (unsafe { name.required() }) else {
        return false;
    };
    let keyword = unsafe { get_or_abort(header) }.keyword(name);
    keyword.is_some_and(|k| unsafe { put(out, af_keyword::new(k)) }.is_ok())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_header_property_count(header: *const af_header) -> usize {
    unsafe { get_or_abort(header) }.properties().len()
}

/// Property `index`, or false past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_header_property(
    header: *const af_header,
    index: usize,
    out: *mut af_property,
) -> bool {
    let property = unsafe { get_or_abort(header) }.properties().get(index);
    property.is_some_and(|p| unsafe { put(out, af_property::new(p)) }.is_ok())
}

/// The property `Header::property` finds under `id`, or false.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_header_find_property(
    header: *const af_header,
    id: af_str,
    out: *mut af_property,
) -> bool {
    let Ok(id) = (unsafe { id.required() }) else {
        return false;
    };
    let property = unsafe { get_or_abort(header) }.property(id);
    property.is_some_and(|p| unsafe { put(out, af_property::new(p)) }.is_ok())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_header_free(header: *mut af_header) {
    unsafe { free(header) }
}
