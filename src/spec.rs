//! The description a write starts from: [`ImageSpec`], one image, and [`Document`], the images
//! of one output file with the metadata that belongs to the file.
//!
//! A description commits nothing and names no target format; the target is the write options'.
//! What is checked here needs no target (station 1 of the write validation order): an axis of
//! zero, a size no integer of this target holds, a scaling that is not a number, a declined
//! reader position, and a second source's document scope. Everything a target decides is the
//! plan's.

use std::sync::Arc;

use crate::error::{Error, Result};
use crate::header::{
    Bounds, BoundsUnavailable, ColorSpace, Geometry, Header, ImageType, Orientation, PixelStorage,
};
use crate::keyword_text::{lex_integer, lex_logical};
use crate::metadata::{Cfa, DisplayFunction, Keyword, Property, Resolution, ValueKind};
use crate::normalize::{SampleRange, Scaling};
use crate::samples::SampleFormat;

/// The order in which an image's runs of samples reach the writer.
///
/// The writer checks each run against it, so a caller states the order its source delivers
/// in. A reader delivers every image in planar order except one kind, which
/// [`ImageSpec::from_header`] recognises.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum FeedOrder {
    /// Channel after channel, each channel's rows in order: the channel-planar sample order.
    #[default]
    Planar,
    /// One row of each channel in turn: the order a reader delivers an XISF image in `Normal`
    /// pixel storage with several channels.
    RowInterleaved,
}

/// One list of a description: a header's allocation until the first edit, then the
/// description's own.
///
/// No `&mut Vec<T>` can be lent out of an `Arc<[T]>`, so the first edit copies a shared list,
/// at one reference count per item since every item's texts are shared. Both arms clone by
/// reference count, so a clone of a description copies no list. An owned arm holding a bare
/// `Vec<T>` would copy the list on every clone.
#[derive(Clone)]
enum List<T> {
    Shared(Arc<[T]>),
    Owned(Arc<Vec<T>>),
}

impl<T: Clone> List<T> {
    fn as_slice(&self) -> &[T] {
        match self {
            List::Shared(items) => items,
            List::Owned(items) => items,
        }
    }

    /// Whether `other` is this list's allocation. A list still on the allocation a clone took is
    /// unedited: the clone's own reference makes the first edit through
    /// [`make_mut`](Self::make_mut) copy, so a list that was edited never compares equal here.
    fn same_allocation(&self, other: &List<T>) -> bool {
        match (self, other) {
            (List::Shared(a), List::Shared(b)) => Arc::ptr_eq(a, b),
            (List::Owned(a), List::Owned(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// The list as the description's own. A shared list is copied into an owned one once, and
    /// an owned one goes through `Arc::make_mut`, which copies only when a clone still holds it.
    fn make_mut(&mut self) -> &mut Vec<T> {
        loop {
            match self {
                List::Owned(items) => return Arc::make_mut(items),
                List::Shared(items) => *self = List::Owned(Arc::new(items.to_vec())),
            }
        }
    }
}

impl<T> Default for List<T> {
    fn default() -> Self {
        List::Shared(Arc::default())
    }
}

/// Printed as the one list it is, so which arm holds it does not show.
impl<T: Clone + std::fmt::Debug> std::fmt::Debug for List<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}

/// Why a geometry has no size: the faults of [`ImageSpec::new`], in the order it checks them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SizeFault {
    /// The named axis is 0.
    ZeroAxis(&'static str),
    /// `width × height × channels` does not fit this target's `usize`.
    Samples,
    /// The sample count times the sample width does not fit a `u64`.
    Bytes,
}

impl SizeFault {
    fn describe(self, geometry: Geometry, sample_format: SampleFormat) -> String {
        let Geometry {
            width,
            height,
            channels,
        } = geometry;
        match self {
            SizeFault::ZeroAxis(axis) => {
                format!("{axis} is 0; every axis must be at least 1")
            }
            SizeFault::Samples => format!(
                "{width} × {height} × {channels} samples do not fit this target's usize; \
                 expected at most {} samples",
                usize::MAX
            ),
            SizeFault::Bytes => format!(
                "{width} × {height} × {channels} samples of {sample_format:?} are more bytes \
                 than a u64 holds; expected at most {} bytes",
                u64::MAX
            ),
        }
    }
}

/// The sample count of `geometry`, checked in the order [`ImageSpec::new`] states: an axis of
/// zero, then a count that does not fit `usize`. The product is taken in `u64` and narrowed
/// once, so a product past `u64` is the second fault too.
fn sample_count(geometry: Geometry) -> std::result::Result<usize, SizeFault> {
    for (axis, length) in [
        ("width", geometry.width),
        ("height", geometry.height),
        ("channels", geometry.channels),
    ] {
        if length == 0 {
            return Err(SizeFault::ZeroAxis(axis));
        }
    }
    u64::from(geometry.width)
        .checked_mul(u64::from(geometry.height))
        .and_then(|n| n.checked_mul(u64::from(geometry.channels)))
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(SizeFault::Samples)
}

/// Whether `samples` samples of `sample_format` have a byte count a `u64` holds.
fn check_bytes(samples: usize, sample_format: SampleFormat) -> std::result::Result<(), SizeFault> {
    u64::try_from(samples)
        .ok()
        .and_then(|n| n.checked_mul(u64::from(sample_format.bytes())))
        .map(|_| ())
        .ok_or(SizeFault::Bytes)
}

/// Every check of [`ImageSpec::new`], in its order.
fn size(geometry: Geometry, sample_format: SampleFormat) -> std::result::Result<usize, SizeFault> {
    let samples = sample_count(geometry)?;
    check_bytes(samples, sample_format)?;
    Ok(samples)
}

/// The description of one image to write.
///
/// The eleven public fields are statements the caller, or a metadata converter, supplies or
/// corrects by assignment. Each is an `Option`, and `None` means "not stated": the writer omits
/// it, and a reread reports the format's default. The rest is private, because it states what
/// the samples are and how they arrive: the geometry and sample format, fixed when the
/// description is built; the FITS scaling and the feed order, stated by
/// [`with_fits_scaling`](Self::with_fits_scaling) and [`with_feed_order`](Self::with_feed_order);
/// and the keyword and property lists, edited through [`keywords_mut`](Self::keywords_mut) and
/// [`properties_mut`](Self::properties_mut).
///
/// An `ImageSpec` names no target format and holds no reader state. It is built from nothing
/// with [`ImageSpec::new`], or from what a reader reported with [`ImageSpec::from_header`].
///
/// ```
/// use astroframe::{ImageSpec, Keyword, SampleFormat, SampleRange};
///
/// let mut spec = ImageSpec::new(4096, 2160, 1, SampleFormat::U16)?;
/// spec.bounds = SampleRange::new(0.0, 4095.0);
/// spec.keywords_mut().push(Keyword::literal("EXPTIME", "300.0").with_comment("[s] exposure"));
/// assert_eq!(spec.sample_count(), 4096 * 2160);
/// # Ok::<(), astroframe::Error>(())
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ImageSpec {
    /// The representable range, XISF `bounds` (§11.5.1). A [`SampleRange`] is valid by
    /// construction, under the rule the reader applies to a range it reads.
    pub bounds: Option<SampleRange>,
    /// XISF `colorSpace` (§11.5.2).
    pub color_space: Option<ColorSpace>,
    /// XISF `pixelStorage` (§11.5.2). `None` and [`PixelStorage::Planar`] both store the
    /// channels as planes.
    pub pixel_storage: Option<PixelStorage>,
    /// XISF `offset` (§11.5.2), the pedestal. Applied to no sample.
    pub offset: Option<f64>,
    /// XISF `orientation` (§11.5.2). Applied to no sample.
    pub orientation: Option<Orientation>,
    /// XISF `imageType` (§11.5.1).
    pub image_type: Option<ImageType>,
    /// XISF `id` (§11.5.2).
    pub id: Option<Arc<str>>,
    /// XISF `uuid` (§11.5.2).
    pub uuid: Option<Arc<str>>,
    /// XISF `ColorFilterArray` (§11.10).
    pub cfa: Option<Cfa>,
    /// XISF `Resolution` (§11.11).
    pub resolution: Option<Resolution>,
    /// XISF `DisplayFunction` (§11.9).
    pub display_function: Option<DisplayFunction>,
    geometry: Geometry,
    sample_format: SampleFormat,
    /// `geometry`'s product, checked when the geometry was fixed: every later size computed
    /// from it starts from a number that fits.
    sample_count: usize,
    scaling: Option<Scaling>,
    feed_order: FeedOrder,
    keywords: List<Keyword>,
    properties: List<Property>,
    /// The source declared a range, or omitted a required one, that the reader could not use
    /// (`Bounds::Unavailable(InvalidDeclared)`). Written with no `bounds`, such an image could
    /// reread with a default range the source never had, so the plan says so. No public accessor:
    /// the statement a caller makes about it is assigning `bounds`.
    unusable_source_bounds: bool,
}

impl ImageSpec {
    /// The description of a `width` × `height` image of `channels` channels of `sample_format`
    /// samples, stating nothing else.
    ///
    /// All eleven fields are `None`, both lists are empty, no FITS scaling is stated, and the
    /// feed order is [`FeedOrder::Planar`].
    ///
    /// # Errors
    ///
    /// [`Error::InvalidRequest`], checked in this order, when an axis is 0; when
    /// `width × height × channels` does not fit this target's `usize`; and when that count
    /// times the sample width does not fit a `u64`. Every size computed from a spec that was
    /// built therefore fits.
    pub fn new(
        width: u32,
        height: u32,
        channels: u32,
        sample_format: SampleFormat,
    ) -> Result<ImageSpec> {
        let geometry = Geometry {
            width,
            height,
            channels,
        };
        let sample_count = size(geometry, sample_format).map_err(|fault| {
            Error::InvalidRequest(format!(
                "ImageSpec::new: {}",
                fault.describe(geometry, sample_format)
            ))
        })?;
        Ok(ImageSpec::stating(geometry, sample_format, sample_count))
    }

    /// The image a reader position reports, **at image scope only**: its own keywords and its
    /// image-scope properties, never the cards of a FITS primary header behind it nor the
    /// properties of the XISF `Metadata` element.
    ///
    /// This is the form for combining frames from several files, where the caller states the
    /// document scope itself. A caller copying one source uses [`Document::from_header`] or
    /// [`Document::push_header`], which carry both scopes.
    ///
    /// | The header reports | The description states |
    /// | --- | --- |
    /// | `geometry()`, `sample_format()`, `scaling()` | the same: after `select_channel`, one channel |
    /// | `bounds()` of `Declared(r)` or `CallerSupplied { effective: r, .. }` | `bounds: Some(r)` |
    /// | `bounds()` of `FormatDefault` or `Unavailable` | `bounds: None`; for `Unavailable(InvalidDeclared)` a private record that the plan reports |
    /// | the ten other attribute accessors | the matching field, `image_id()` as `id` and `image_uuid()` as `uuid` |
    /// | its own keywords; its image-scope properties | `keywords()`; `properties()`, the header's own allocations in order |
    /// | `pixel_storage()` of `Normal` with several channels | [`FeedOrder::RowInterleaved`], the order the reader delivers that image in |
    /// | `format()`, `row_order()`, `granularity()`, `channel_index()` | nothing |
    ///
    /// Nothing is fetched: a property whose value is a block the reader described and did not
    /// fetch is carried as that description, which the writer does not write. A caller copying
    /// one replaces it with its bytes first, through the reader's `read_property_blocks`.
    ///
    /// # Errors
    ///
    /// At a declined position, `Error::from(header.decline_reason())`: the class that position's
    /// pixel calls raise, so a batch skips it on the path it already has. A geometry whose size
    /// does not fit this target is [`Error::LimitExceeded`], the class of the reader's own
    /// narrowing.
    pub fn from_header(header: &Header) -> Result<ImageSpec> {
        if let Some(decline) = header.decline_reason() {
            return Err(Error::from(decline));
        }
        // The reader reports a geometry and a sample format at every position it does not
        // decline; a header without one has no image to describe.
        let (Some(geometry), Some(sample_format)) = (header.geometry(), header.sample_format())
        else {
            return Err(Error::Unsupported(
                "ImageSpec::from_header: the header reports no geometry or no sample format; \
                 expected a position the reader decodes"
                    .to_owned(),
            ));
        };
        let sample_count = size(geometry, sample_format).map_err(|fault| {
            let what = format!(
                "ImageSpec::from_header: {}",
                fault.describe(geometry, sample_format)
            );
            match fault {
                SizeFault::ZeroAxis(_) => Error::Unsupported(what),
                SizeFault::Samples | SizeFault::Bytes => Error::LimitExceeded(what),
            }
        })?;
        let mut spec = ImageSpec::stating(geometry, sample_format, sample_count);
        spec.bounds = match header.bounds() {
            Bounds::Declared(range) => Some(*range),
            Bounds::CallerSupplied { effective, .. } => Some(*effective),
            Bounds::FormatDefault(_) | Bounds::Unavailable(BoundsUnavailable::NoFormatDefault) => {
                None
            }
            Bounds::Unavailable(BoundsUnavailable::InvalidDeclared) => {
                spec.unusable_source_bounds = true;
                None
            }
        };
        spec.color_space = header.color_space();
        spec.pixel_storage = header.pixel_storage();
        spec.offset = header.offset();
        spec.orientation = header.orientation.clone();
        spec.image_type = header.image_type.clone();
        spec.id = header.image_id.clone();
        spec.uuid = header.image_uuid.clone();
        spec.cfa = header.cfa.clone();
        spec.resolution = header.resolution.clone();
        spec.display_function = header.display_function();
        spec.scaling = header.scaling();
        if header.pixel_storage() == Some(PixelStorage::Normal) && geometry.channels > 1 {
            spec.feed_order = FeedOrder::RowInterleaved;
        }
        spec.keywords = List::Shared(header.keywords.own.clone());
        spec.properties = List::Shared(header.properties.own.clone());
        Ok(spec)
    }

    /// The same description with the FITS scaling `BSCALE = bscale`, `BZERO = bzero` stated
    /// beside the stored integers, replacing any stated before.
    ///
    /// The pair is metadata: the writer applies no scaling to a sample. `bscale == 0` is
    /// accepted, because the reader reports that pair for a file that states it. Whether the pair
    /// can stand beside the sample format, and whether the target can carry it, are the plan's
    /// questions.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidRequest`] when `bscale` or `bzero` is not finite, and for nothing else.
    pub fn with_fits_scaling(mut self, bscale: f64, bzero: f64) -> Result<ImageSpec> {
        for (name, value) in [("bscale", bscale), ("bzero", bzero)] {
            if !value.is_finite() {
                return Err(Error::InvalidRequest(format!(
                    "ImageSpec::with_fits_scaling: {name} is {value}; expected a finite value"
                )));
            }
        }
        self.scaling = Some(Scaling::Fits { bscale, bzero });
        Ok(self)
    }

    /// The same description with `order` as the order its runs will reach the writer,
    /// replacing any stated before.
    pub fn with_feed_order(mut self, order: FeedOrder) -> ImageSpec {
        self.feed_order = order;
        self
    }

    /// The same description of an image of `sample_format` samples, for a caller that converts
    /// the samples itself and is about to supply the result.
    ///
    /// Nothing is converted. The geometry, the eleven fields, both lists and the feed order are
    /// kept, and so is the private record of a source range the reader could not use, which a
    /// description rebuilt with [`ImageSpec::new`] could not carry. The FITS scaling is cleared,
    /// since a pair stated beside one stored type says nothing about another. Keyword copies of
    /// `BITPIX`, `BSCALE` and `BZERO` stay in the list, and the plan judges them like any other
    /// copy.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidRequest`] when the byte count at `sample_format` does not fit a `u64`.
    pub fn with_sample_format(mut self, sample_format: SampleFormat) -> Result<ImageSpec> {
        check_bytes(self.sample_count, sample_format).map_err(|fault| {
            Error::InvalidRequest(format!(
                "ImageSpec::with_sample_format: {}",
                fault.describe(self.geometry, sample_format)
            ))
        })?;
        self.sample_format = sample_format;
        self.scaling = None;
        Ok(self)
    }

    /// Image width in pixels.
    pub fn width(&self) -> u32 {
        self.geometry.width
    }

    /// Image height in pixels.
    pub fn height(&self) -> u32 {
        self.geometry.height
    }

    /// Channel count.
    pub fn channels(&self) -> u32 {
        self.geometry.channels
    }

    /// The three axes as one value.
    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// The format of the samples the caller supplies.
    pub fn sample_format(&self) -> SampleFormat {
        self.sample_format
    }

    /// `width × height × channels`, which fits by construction.
    pub fn sample_count(&self) -> usize {
        self.sample_count
    }

    /// The FITS scaling stated beside the stored integers, or `None` when none is stated.
    pub fn scaling(&self) -> Option<Scaling> {
        self.scaling
    }

    /// The order the image's runs will reach the writer in.
    pub fn feed_order(&self) -> FeedOrder {
        self.feed_order
    }

    /// The image's keywords, in the order they will be written.
    pub fn keywords(&self) -> &[Keyword] {
        self.keywords.as_slice()
    }

    /// The image's keywords, to edit with the `Vec` API.
    ///
    /// A list taken from a header is that header's allocation until this is first called, and
    /// is copied then, at one reference count per keyword.
    pub fn keywords_mut(&mut self) -> &mut Vec<Keyword> {
        self.keywords.make_mut()
    }

    /// The image's properties, in the order they will be written.
    pub fn properties(&self) -> &[Property] {
        self.properties.as_slice()
    }

    /// The image's properties, to edit with the `Vec` API, copied on first use as
    /// [`keywords_mut`](Self::keywords_mut) describes.
    pub fn properties_mut(&mut self) -> &mut Vec<Property> {
        self.properties.make_mut()
    }

    /// Whether the source declared a range the reader could not use. The plan reports it while
    /// [`bounds`](Self::bounds) states none.
    pub(crate) fn unusable_source_bounds(&self) -> bool {
        self.unusable_source_bounds
    }

    /// Whether this image's keyword list is still the allocation `before`'s is, so that the
    /// metadata-converter comparison need not read it.
    pub(crate) fn shares_keywords(&self, before: &ImageSpec) -> bool {
        self.keywords.same_allocation(&before.keywords)
    }

    /// [`shares_keywords`](Self::shares_keywords) for the property list.
    pub(crate) fn shares_properties(&self, before: &ImageSpec) -> bool {
        self.properties.same_allocation(&before.properties)
    }

    /// A description of a geometry already sized, stating nothing else.
    fn stating(geometry: Geometry, sample_format: SampleFormat, sample_count: usize) -> Self {
        ImageSpec {
            bounds: None,
            color_space: None,
            pixel_storage: None,
            offset: None,
            orientation: None,
            image_type: None,
            id: None,
            uuid: None,
            cfa: None,
            resolution: None,
            display_function: None,
            geometry,
            sample_format,
            sample_count,
            scaling: None,
            feed_order: FeedOrder::Planar,
            keywords: List::default(),
            properties: List::default(),
            unusable_source_bounds: false,
        }
    }
}

/// The images of one output file, and the two lists that belong to the file and to no image.
///
/// The two document-scope lists are the keywords of a FITS primary header that holds no image,
/// and the properties of the XISF `Metadata` element. Where an item is written follows from the
/// list that holds it: an item in an [`ImageSpec`] list belongs to that image, and one in a
/// `Document` list to the document. [`Keyword::origin`] and [`Property::scope`] are tags the
/// reader set, and the writer does not read them.
///
/// The whole document exists before anything is written. Images are added by
/// [`push`](Self::push) and the header constructors, and never removed.
///
/// ```
/// use astroframe::{Document, ImageSpec, Keyword, SampleFormat};
///
/// let mut document = Document::new();
/// document.keywords_mut().push(Keyword::string("OBSERVER", "A. Observer"));
/// document.push(ImageSpec::new(64, 64, 1, SampleFormat::F32)?);
/// document.push(ImageSpec::new(64, 64, 3, SampleFormat::U8)?);
/// assert_eq!(document.images().len(), 2);
/// # Ok::<(), astroframe::Error>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct Document {
    images: Vec<ImageSpec>,
    keywords: List<Keyword>,
    properties: List<Property>,
    /// The first array-describing primary list a pushed header carried, which the document's
    /// keywords leave out. Held by reference count: whether the document holds one is the
    /// record the plan reports, and the allocation spares a later header over the same primary
    /// the test of what describes an array. No accessor.
    left_out_primary: Option<Arc<[Keyword]>>,
}

impl Document {
    /// A document with no image and no metadata. Its plan is refused until an image is pushed.
    pub fn new() -> Document {
        Document::default()
    }

    /// The document a reader position describes: that image, and the header's document scope.
    ///
    /// The same as [`Document::new`] followed by [`push_header`](Self::push_header), which
    /// states every rule.
    ///
    /// # Errors
    ///
    /// Those of [`push_header`](Self::push_header) into an empty document: the class of a
    /// declined position, or [`Error::LimitExceeded`] for a geometry this target cannot size.
    pub fn from_header(header: &Header) -> Result<Document> {
        let mut document = Document::new();
        document.push_header(header)?;
        Ok(document)
    }

    /// Append `image`. Nothing is added to the document scope, so nothing can conflict.
    pub fn push(&mut self, image: ImageSpec) {
        self.images.push(image);
    }

    /// Append the image a reader position reports, as [`ImageSpec::from_header`] describes it,
    /// and reconcile the header's document scope with the document's.
    ///
    /// The header's document scope is its keywords of `PrimaryHeader` origin and its
    /// `Metadata`-scope properties.
    ///
    /// - Into an empty document (no image and no metadata, as [`Document::new`] gives), the
    ///   header's `Metadata` properties become [`properties`](Self::properties) and its
    ///   primary-header keywords become [`keywords`](Self::keywords).
    /// - Into any other document, the header's document scope must equal the document's: equal
    ///   properties, and keywords that are equal. Items are compared as the tuples the reader
    ///   reports, with the origin and scope tags ignored. A caller combining several files
    ///   pushes `ImageSpec::from_header` for each and states the document scope itself, because
    ///   merging scopes by guesswork would write one source's metadata onto images it was never
    ///   said about.
    /// - Either way, a primary-header list that describes an array is never document scope. The
    ///   cards of a FITS primary that holds an image describe that image, and written into a
    ///   primary holding none they would describe nothing. Such a list is left out of
    ///   [`keywords`](Self::keywords) while they are empty, the document keeps a private record
    ///   that it was, and the plan reports it once. The primary's own header carries its cards as
    ///   that image's keywords, so pushing it keeps them. A list describes an array when, read
    ///   as the reader sizes a header, `NAXIS` is above 0 and either no `NAXISn` for n from 1 to
    ///   `NAXIS` is 0, or `GROUPS` is `T`.
    ///
    /// # What a copy cannot carry
    ///
    /// What never reaches a [`Header`] is never handed to the writer, so a copy cannot carry it
    /// and no plan reports it. The set is complete.
    ///
    /// From FITS:
    ///
    /// - non-image HDUs, tile-compressed images, random groups and special records, which the
    ///   reader skips or declines;
    /// - entirely blank cards, the points where `CONTINUE` split a string, the comments of
    ///   intermediate `CONTINUE` records, the column a value sat in, and the spacing of a folded
    ///   `HIERARCH` name, because the reader folds cards into tuples and keeps no bytes;
    /// - the original bytes of non-ASCII text in comments and commentary, decoded to U+FFFD;
    /// - the difference between the null string `''` and a string of blanks (§4.2.1.1): the
    ///   reader trims every string and reports both as empty, and the writer renders `''`.
    ///
    /// From XISF:
    ///
    /// - `Thumbnail`, `ICCProfile`, `RGBWorkingSpace`, `Table`, `Structure`, extension
    ///   elements, unknown attributes and XML comments, which the reader skips or declines;
    /// - an XML signature, which is not read, and the output is a different byte stream;
    /// - root-level `Property` and `FITSKeyword` elements that no image references, and
    ///   `FITSKeyword` elements inside `Metadata`, which are attached to no image and so
    ///   reported against none;
    /// - the `Reference` structure, flattened on read: a shared element is reported, and
    ///   written, once per image that reaches it;
    /// - the second and later `ColorFilterArray`, `Resolution` and `DisplayFunction` of one
    ///   image, because the first wins, and a `DisplayFunction`'s `name`;
    /// - how a block was stored (codec, level, shuffling, subblock split, checksum, pixel byte
    ///   order, location, alignment): a copy stores each block as [`WriteOptions`](crate::WriteOptions) says, with
    ///   no finding;
    /// - the spelling of anything parsed, such as a `bounds` text, a type's alternate name, or
    ///   whether a value sat in an attribute or in character data: the parsed value is
    ///   reported and written in the writer's spelling.
    ///
    /// # Errors
    ///
    /// The class of a declined position, or [`Error::LimitExceeded`] for a geometry this target
    /// cannot size, as [`ImageSpec::from_header`] raises them. [`Error::InvalidRequest`],
    /// naming the list that differed, when the header's document scope is not the document's.
    /// On an error the document is unchanged.
    pub fn push_header(&mut self, header: &Header) -> Result<()> {
        let image = ImageSpec::from_header(header)?;
        let primary = &header.keywords.inherited;
        let metadata = &header.properties.metadata;
        let empty = self.images.is_empty()
            && self.keywords.as_slice().is_empty()
            && self.properties.as_slice().is_empty();
        let left_out = self.keywords.as_slice().is_empty()
            && !primary.is_empty()
            && self.describes_an_array(primary);
        if empty {
            if !left_out {
                self.keywords = List::Shared(primary.clone());
            }
            self.properties = List::Shared(metadata.clone());
        } else {
            if !left_out && !same_keywords(&self.keywords, primary) {
                return Err(Error::InvalidRequest(
                    "Document::push_header: the header's primary-header keywords differ from \
                     Document::keywords; expected the document scope of the source the document \
                     was built from"
                        .to_owned(),
                ));
            }
            if !same_properties(&self.properties, metadata) {
                return Err(Error::InvalidRequest(
                    "Document::push_header: the header's Metadata properties differ from \
                     Document::properties; expected the document scope of the source the \
                     document was built from"
                        .to_owned(),
                ));
            }
        }
        if left_out && self.left_out_primary.is_none() {
            self.left_out_primary = Some(primary.clone());
        }
        self.images.push(image);
        Ok(())
    }

    /// The images, in the order they will be written. An index here is the image index every
    /// part of the write reports.
    pub fn images(&self) -> &[ImageSpec] {
        &self.images
    }

    /// The images, to edit in place. A slice, so the image count changes only through
    /// [`push`](Self::push) and the header constructors.
    pub fn images_mut(&mut self) -> &mut [ImageSpec] {
        &mut self.images
    }

    /// The document's keywords, in the order they will be written.
    pub fn keywords(&self) -> &[Keyword] {
        self.keywords.as_slice()
    }

    /// The document's keywords, to edit with the `Vec` API, copied on first use as
    /// [`ImageSpec::keywords_mut`] describes.
    pub fn keywords_mut(&mut self) -> &mut Vec<Keyword> {
        self.keywords.make_mut()
    }

    /// The document's properties, in the order they will be written.
    pub fn properties(&self) -> &[Property] {
        self.properties.as_slice()
    }

    /// The document's properties, to edit with the `Vec` API, copied on first use as
    /// [`ImageSpec::keywords_mut`] describes.
    pub fn properties_mut(&mut self) -> &mut Vec<Property> {
        self.properties.make_mut()
    }

    /// Whether a pushed header's array-describing primary list was left out of
    /// [`keywords`](Self::keywords). The plan reports it.
    pub(crate) fn left_out_primary(&self) -> bool {
        self.left_out_primary.is_some()
    }

    /// Whether the document's keyword list is still the allocation `before`'s is, as
    /// [`ImageSpec::shares_keywords`] asks of an image's.
    pub(crate) fn shares_keywords(&self, before: &Document) -> bool {
        self.keywords.same_allocation(&before.keywords)
    }

    /// [`shares_keywords`](Self::shares_keywords) for the property list.
    pub(crate) fn shares_properties(&self, before: &Document) -> bool {
        self.properties.same_allocation(&before.properties)
    }

    /// [`describes_an_array`], answered from the record for the list it already holds: every
    /// extension of one file carries the same primary allocation.
    fn describes_an_array(&self, list: &Arc<[Keyword]>) -> bool {
        if let Some(recorded) = &self.left_out_primary
            && Arc::ptr_eq(recorded, list)
        {
            return true;
        }
        describes_an_array(list)
    }
}

/// One image, and an empty document scope.
impl From<ImageSpec> for Document {
    fn from(image: ImageSpec) -> Document {
        Document {
            images: vec![image],
            ..Document::default()
        }
    }
}

/// Whether a primary header's cards describe an array, read as the reader sizes a header: a
/// card is the first of its name, and a quoted value is a character string and not a number.
///
/// `NAXIS` above 0 and either no `NAXISn` for n from 1 to `NAXIS` equal to 0, or `GROUPS = T`
/// (random groups, whose `NAXIS1 = 0` FITS 4.0 §4.4.1.1 excepts, and data follow). The `NAXISn`
/// run stops at the first card that does not read, as the reader's does, so no card past
/// `NAXIS` is read and the walk is bounded by the cards the list holds. Nothing is sized from
/// these cards.
fn describes_an_array(keywords: &[Keyword]) -> bool {
    let structural = |name: &str| {
        keywords
            .iter()
            .find(|k| k.name() == name)
            .filter(|k| k.value_kind() != ValueKind::CharacterString)
            .map(Keyword::value)
    };
    let Some(naxis) = structural("NAXIS").and_then(lex_integer) else {
        return false;
    };
    if naxis <= 0 {
        return false;
    }
    if structural("GROUPS").and_then(lex_logical) == Some(true) {
        return true;
    }
    for i in 1..=naxis {
        match structural(&format!("NAXIS{i}")).and_then(lex_integer) {
            None => break,
            Some(0) => return false,
            Some(_) => {}
        }
    }
    true
}

/// Two keyword lists are one document scope: the same allocation, or the same tuples in order,
/// origin ignored.
fn same_keywords(list: &List<Keyword>, other: &Arc<[Keyword]>) -> bool {
    if let List::Shared(shared) = list
        && Arc::ptr_eq(shared, other)
    {
        return true;
    }
    let ours = list.as_slice();
    ours.len() == other.len()
        && ours.iter().zip(other.iter()).all(|(a, b)| {
            a.name() == b.name()
                && a.value() == b.value()
                && a.comment() == b.comment()
                && a.value_kind() == b.value_kind()
        })
}

/// Two property lists are one document scope: the same allocation, or the same tuples in order,
/// scope ignored.
fn same_properties(list: &List<Property>, other: &Arc<[Property]>) -> bool {
    if let List::Shared(shared) = list
        && Arc::ptr_eq(shared, other)
    {
        return true;
    }
    let ours = list.as_slice();
    ours.len() == other.len()
        && ours.iter().zip(other.iter()).all(|(a, b)| {
            a.id() == b.id()
                && a.property_type() == b.property_type()
                && a.value() == b.value()
                && a.format() == b.format()
                && a.comment() == b.comment()
        })
}

/// The shape of the description, graded from outside the crate. Each block fails to compile for
/// the one reason it names.
///
/// `FeedOrder` is `#[non_exhaustive]`: a match naming both variants still needs a wildcard arm.
///
/// ```compile_fail
/// fn f(order: astroframe::FeedOrder) -> u8 {
///     match order { astroframe::FeedOrder::Planar => 0, astroframe::FeedOrder::RowInterleaved => 1 }
/// }
/// ```
///
/// What states the samples has no assignable field: geometry and sample format are fixed when the
/// spec is built, and scaling, feed order and the lists change only through their methods.
///
/// ```compile_fail
/// fn f(spec: &mut astroframe::ImageSpec) { spec.geometry.width = 1; }
/// ```
///
/// ```compile_fail
/// fn f(spec: &mut astroframe::ImageSpec) { spec.sample_format = astroframe::SampleFormat::U8; }
/// ```
///
/// ```compile_fail
/// fn f(spec: &mut astroframe::ImageSpec) { spec.scaling = None; }
/// ```
///
/// ```compile_fail
/// fn f(spec: &mut astroframe::ImageSpec) { spec.feed_order = astroframe::FeedOrder::Planar; }
/// ```
///
/// ```compile_fail
/// fn f(spec: &mut astroframe::ImageSpec) { let _ = &spec.keywords; }
/// ```
///
/// ```compile_fail
/// fn f(spec: &mut astroframe::ImageSpec) { let _ = &spec.properties; }
/// ```
///
/// No reader state: a spec has no granularity, no decline reason and no four-state `Bounds`.
///
/// ```compile_fail
/// fn f(spec: &astroframe::ImageSpec) { let _ = spec.granularity(); }
/// ```
///
/// ```compile_fail
/// fn f(spec: &astroframe::ImageSpec) { let _ = spec.decline_reason(); }
/// ```
///
/// ```compile_fail
/// fn f(spec: &mut astroframe::ImageSpec, b: astroframe::Bounds) { spec.bounds = Some(b); }
/// ```
///
/// A `Document`'s state is private: images arrive by `push` and the header constructors.
///
/// ```compile_fail
/// fn f(d: &mut astroframe::Document) { let _ = &d.images; }
/// ```
///
/// ```compile_fail
/// fn f(d: &mut astroframe::Document) -> &mut Vec<astroframe::ImageSpec> { d.images_mut() }
/// ```
///
/// ```compile_fail
/// fn f(d: &mut astroframe::Document) { let _ = &d.keywords; }
/// ```
///
/// ```compile_fail
/// fn f(d: &mut astroframe::Document) { let _ = &d.properties; }
/// ```
///
/// A fallible by-value call consumes the spec: after an `Err` no description is left.
///
/// ```compile_fail
/// fn f(spec: astroframe::ImageSpec) {
///     let _ = spec.with_fits_scaling(f64::NAN, 0.0);
///     let _ = spec.width();
/// }
/// ```
///
/// `Header` is the reader's report and is not made constructible.
///
/// ```compile_fail
/// let _ = astroframe::Header::default();
/// ```
///
/// A description names no target format: the header's `format()` does not cross.
///
/// ```compile_fail
/// fn f(spec: &astroframe::ImageSpec) { let _ = spec.format(); }
/// ```
///
/// ```compile_fail
/// fn f(d: &astroframe::Document) { let _ = d.format(); }
/// ```
///
/// Images are not declared as they come: the document is complete before it is planned.
///
/// ```compile_fail
/// fn f(d: &mut astroframe::Document, s: astroframe::ImageSpec) { let _ = d.declare(s); }
/// ```
///
/// No helper on `Document` takes a reader to fetch property blocks.
///
/// ```compile_fail
/// fn f<S: astroframe::Source>(d: &mut astroframe::Document, r: &mut astroframe::Reader<S>) {
///     let _ = d.read_property_blocks(r);
/// }
/// ```
///
/// The metadata constructors take value text: there are no typed value constructors.
///
/// ```compile_fail
/// let _ = astroframe::Keyword::integer("NAXIS", 2);
/// ```
///
/// ```compile_fail
/// let _ = astroframe::Property::scalar::<f64>("A:B", 1.0);
/// ```
#[cfg(doctest)]
struct DescriptionShape;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::KeywordOrigin;

    fn geometry(width: u32, height: u32, channels: u32) -> Geometry {
        Geometry {
            width,
            height,
            channels,
        }
    }

    /// Station 1's order for `ImageSpec::new`: a zero axis, then the sample count, then the
    /// byte count, so a geometry with all three faults reports the first.
    #[test]
    fn the_size_checks_run_in_the_stated_order() {
        use SampleFormat::{F64, U8};
        let max = u32::MAX;
        for (g, format, want) in [
            (geometry(0, max, max), F64, SizeFault::ZeroAxis("width")),
            (geometry(1, 0, 0), F64, SizeFault::ZeroAxis("height")),
            (geometry(1, 1, 0), U8, SizeFault::ZeroAxis("channels")),
            (geometry(max, max, max), F64, SizeFault::Samples),
            (geometry(max, max, 2), U8, SizeFault::Samples),
        ] {
            assert_eq!(size(g, format), Err(want), "{g:?} {format:?}");
        }
        if usize::BITS == 64 {
            assert_eq!(size(geometry(max, max, 1), F64), Err(SizeFault::Bytes));
            assert_eq!(
                size(geometry(max, max, 1), U8),
                Ok(usize::MAX - 2 * max as usize)
            );
        }
    }

    /// A card as a decoder reports it: `quoted` is a character-string value.
    fn card(name: &str, value: &str, quoted: bool) -> Keyword {
        let kind = if quoted {
            ValueKind::CharacterString
        } else {
            ValueKind::Other
        };
        Keyword::new(name, value, None, KeywordOrigin::PrimaryHeader, kind)
    }

    fn cards(list: &[(&str, &str)]) -> Vec<Keyword> {
        list.iter()
            .map(|(name, value)| match value.strip_prefix('\'') {
                Some(text) => card(name, text, true),
                None => card(name, value, false),
            })
            .collect()
    }

    /// The test of what describes an array, read as the reader sizes a header: a quoted card is
    /// not a number, the first card of a name is the one read, the `NAXISn` run stops at the
    /// first card that does not read, and no card past `NAXIS` is read.
    #[test]
    fn what_describes_an_array() {
        for (list, want) in [
            (
                &[("NAXIS", "2"), ("NAXIS1", "4"), ("NAXIS2", "3")][..],
                true,
            ),
            (&[("NAXIS", "0")], false),
            (&[("NAXIS", "-1"), ("NAXIS1", "4")], false),
            (&[("NAXIS1", "4")], false),
            (&[("NAXIS", "'2"), ("NAXIS1", "4"), ("NAXIS2", "3")], false),
            (&[("NAXIS", "2"), ("NAXIS1", "0"), ("NAXIS2", "3")], false),
            (&[("NAXIS", "2"), ("NAXIS1", "4"), ("NAXIS2", "0")], false),
            // A stray axis past NAXIS is not read.
            (
                &[
                    ("NAXIS", "2"),
                    ("NAXIS1", "4"),
                    ("NAXIS2", "3"),
                    ("NAXIS3", "0"),
                ],
                true,
            ),
            // A quoted zero is a string, and the run stops there.
            (&[("NAXIS", "2"), ("NAXIS1", "'0"), ("NAXIS2", "0")], true),
            (&[("NAXIS", "2"), ("NAXIS2", "0")], true),
            (
                &[
                    ("NAXIS", "2"),
                    ("NAXIS1", "4"),
                    ("NAXIS1", "0"),
                    ("NAXIS2", "3"),
                ],
                true,
            ),
            (&[("NAXIS", "1"), ("NAXIS", "0"), ("NAXIS1", "4")], true),
            // Random groups: data follow the zero first axis.
            (
                &[
                    ("NAXIS", "2"),
                    ("NAXIS1", "0"),
                    ("NAXIS2", "3"),
                    ("GROUPS", "T"),
                ],
                true,
            ),
            (&[("NAXIS", "2"), ("NAXIS1", "0"), ("GROUPS", "'T")], false),
            (&[("NAXIS", "2"), ("NAXIS1", "0"), ("GROUPS", "F")], false),
            (&[("NAXIS", "0"), ("GROUPS", "T")], false),
        ] {
            assert_eq!(describes_an_array(&cards(list)), want, "{list:?}");
        }
    }

    #[test]
    fn a_shared_list_is_copied_once_and_an_owned_one_in_place() {
        let shared: Arc<[Keyword]> = cards(&[("A", "1"), ("B", "2")]).into();
        let mut list = List::Shared(shared.clone());
        assert_eq!(list.as_slice().as_ptr(), shared.as_ptr());
        list.make_mut().push(card("C", "3", false));
        assert!(matches!(list, List::Owned(_)));
        assert_ne!(list.as_slice().as_ptr(), shared.as_ptr());
        assert_eq!(shared.len(), 2, "the header's list is untouched");
        let at = list.as_slice().as_ptr();
        list.make_mut().pop();
        assert_eq!(list.as_slice().as_ptr(), at);
        // The copy took a reference count per item: the texts are the same allocations.
        assert!(Arc::ptr_eq(&list.as_slice()[0].buf, &shared[0].buf));
    }

    /// Fixtures for the records, built byte by byte and read by the real reader.
    #[cfg(feature = "read")]
    mod through_the_reader {
        use super::*;
        use crate::reader::Reader;
        use std::io::Cursor;

        #[cfg_attr(not(any(feature = "fits", feature = "xisf")), allow(dead_code))]
        fn headers(bytes: Vec<u8>) -> Vec<Header> {
            let mut reader = Reader::seekable(Cursor::new(bytes)).expect("constructs");
            let mut out = Vec::new();
            while reader.next_image().expect("advances") {
                out.push(reader.current_header().expect("advanced"));
            }
            out
        }

        #[cfg(feature = "fits")]
        mod fits {
            use super::*;

            /// One header and data unit: valued cards in the fixed format, `END`, blank fill,
            /// then `data` with zero fill.
            fn hdu(cards: &[(&str, &str)], data: &[u8]) -> Vec<u8> {
                let mut out = Vec::new();
                for (name, value) in cards.iter().chain(&[("END", "")]) {
                    let record = match *value {
                        "" => format!("{name:<80}"),
                        value => format!("{name:<8}= {value:>20}{:50}", ""),
                    };
                    out.extend_from_slice(record.as_bytes());
                }
                out.resize(out.len().next_multiple_of(2880), b' ');
                out.extend_from_slice(data);
                out.resize(out.len().next_multiple_of(2880), 0);
                out
            }

            const ARRAY: [(&str, &str); 5] = [
                ("SIMPLE", "T"),
                ("BITPIX", "8"),
                ("NAXIS", "2"),
                ("NAXIS1", "2"),
                ("NAXIS2", "2"),
            ];
            const DATALESS: [(&str, &str); 4] = [
                ("SIMPLE", "T"),
                ("BITPIX", "8"),
                ("NAXIS", "0"),
                ("EXTEND", "T"),
            ];
            const EXTENSION: [(&str, &str); 7] = [
                ("XTENSION", "'IMAGE   '"),
                ("BITPIX", "8"),
                ("NAXIS", "2"),
                ("NAXIS1", "2"),
                ("NAXIS2", "2"),
                ("PCOUNT", "0"),
                ("GCOUNT", "1"),
            ];

            fn file(
                primary: &[(&str, &str)],
                primary_data: &[u8],
                extensions: usize,
            ) -> Vec<Header> {
                let mut bytes = hdu(primary, primary_data);
                for _ in 0..extensions {
                    bytes.extend(hdu(&EXTENSION, &[1; 4]));
                }
                headers(bytes)
            }

            fn pushed(headers: &[Header]) -> Document {
                let mut document = Document::new();
                for header in headers {
                    document.push_header(header).expect("one source");
                }
                document
            }

            #[test]
            fn a_left_out_array_list_is_recorded_however_it_is_met() {
                let every_hdu = file(&ARRAY, &[9; 4], 2);
                assert_eq!(every_hdu.len(), 3);
                let document = pushed(&every_hdu);
                assert!(document.keywords().is_empty());
                let recorded = document.left_out_primary.as_ref().expect("recorded");
                assert!(Arc::ptr_eq(recorded, &every_hdu[1].keywords.inherited));
                assert!(
                    document.clone().left_out_primary.is_some(),
                    "Clone keeps it"
                );

                let alone = Document::from_header(&every_hdu[2]).expect("decodable");
                assert!(alone.left_out_primary.is_some());
            }

            #[test]
            fn no_record_without_a_left_out_list() {
                let one_hdu = file(&ARRAY, &[9; 4], 0);
                assert!(pushed(&one_hdu).left_out_primary.is_none());
                let dataless = file(&DATALESS, &[], 2);
                let document = pushed(&dataless);
                assert!(document.left_out_primary.is_none());
                assert_eq!(document.keywords().len(), DATALESS.len());
            }

            /// A refused push leaves no record behind.
            #[test]
            fn a_refused_push_records_nothing() {
                let mut document = pushed(&file(&DATALESS, &[], 1));
                let array = file(&ARRAY, &[9; 4], 1);
                document
                    .push_header(&array[1])
                    .expect_err("keywords already set");
                assert!(document.left_out_primary.is_none());
                assert_eq!(document.images.len(), 1);
            }

            /// FITS defines no range for a float frame: `NoFormatDefault` makes no record.
            #[test]
            fn a_float_frame_makes_no_record() {
                let header = file(
                    &[
                        ("SIMPLE", "T"),
                        ("BITPIX", "-32"),
                        ("NAXIS", "2"),
                        ("NAXIS1", "1"),
                        ("NAXIS2", "1"),
                    ],
                    &[0; 4],
                    0,
                )
                .remove(0);
                assert_eq!(
                    header.bounds(),
                    &Bounds::Unavailable(BoundsUnavailable::NoFormatDefault)
                );
                assert!(
                    !ImageSpec::from_header(&header)
                        .expect("decodable")
                        .unusable_source_bounds
                );
            }
        }

        #[cfg(feature = "xisf")]
        mod xisf {
            use super::*;

            /// A monolithic unit of one attached `Image` with `attributes`, over `data`.
            fn unit(attributes: &str, data: &[u8]) -> Vec<u8> {
                let xml = |position: usize| {
                    format!(
                        r#"<?xml version="1.0" encoding="UTF-8"?><xisf version="1.0" xmlns="http://www.pixinsight.com/xisf"><Image geometry="1:1:1" {attributes} location="attachment:{position}:{}"/></xisf>"#,
                        data.len()
                    )
                };
                let mut position = 16;
                while 16 + xml(position).len() != position {
                    position = 16 + xml(position).len();
                }
                let header = xml(position);
                let mut out = b"XISF0100".to_vec();
                out.extend_from_slice(&u32::try_from(header.len()).expect("short").to_le_bytes());
                out.extend_from_slice(&[0; 4]);
                out.extend_from_slice(header.as_bytes());
                out.extend_from_slice(data);
                out
            }

            fn spec(attributes: &str, data: &[u8]) -> ImageSpec {
                let header = headers(unit(attributes, data)).remove(0);
                ImageSpec::from_header(&header).expect("decodable")
            }

            #[test]
            fn an_unusable_source_range_is_recorded_and_kept() {
                // A float image's `bounds` is mandatory (§11.5.1), and an inverted one fails
                // the range rule: both are `InvalidDeclared`.
                for attributes in [
                    r#"sampleFormat="Float32""#,
                    r#"sampleFormat="Float32" bounds="1:0""#,
                    r#"sampleFormat="UInt16" bounds="5:5""#,
                ] {
                    let data = vec![0; if attributes.contains("UInt16") { 2 } else { 4 }];
                    let spec = spec(attributes, &data);
                    assert!(spec.bounds.is_none(), "{attributes}");
                    assert!(spec.unusable_source_bounds, "{attributes}");
                    assert!(spec.clone().unusable_source_bounds, "Clone keeps it");
                    let converted = spec.with_sample_format(SampleFormat::F64).expect("sizes");
                    assert!(
                        converted.unusable_source_bounds,
                        "with_sample_format keeps it"
                    );
                }
            }

            #[test]
            fn a_usable_or_default_range_makes_no_record() {
                for attributes in [
                    r#"sampleFormat="UInt16""#,
                    r#"sampleFormat="UInt16" bounds="0:4095""#,
                    r#"sampleFormat="Float32" bounds="0:1""#,
                ] {
                    let data = vec![0; if attributes.contains("UInt16") { 2 } else { 4 }];
                    assert!(
                        !spec(attributes, &data).unusable_source_bounds,
                        "{attributes}"
                    );
                }
            }
        }
    }
}
