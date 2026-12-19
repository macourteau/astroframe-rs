//! What is written: a document, its images, and the metadata of both.

use crate::read::{af_header, af_reader, no_item};
use crate::types::*;
use astroframe::{Document, Error, ImageSpec, Keyword, Property};

/// The images to write and the metadata they share.
pub struct af_document;
handle!(af_document => Document);

/// One image of a document.
pub struct af_image;
handle!(af_image => ImageSpec);

/// An empty document, which the caller owns.
#[unsafe(no_mangle)]
pub extern "C" fn af_document_new() -> *mut af_document {
    own(Document::new())
}

/// A copy, which the caller owns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_clone(document: *const af_document) -> *mut af_document {
    own(unsafe { get_or_abort(document) }.clone())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_free(document: *mut af_document) {
    unsafe { free(document) }
}

/// Append the image a header describes, with its metadata. A declined header is refused with
/// the class and reason of its decline.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_push_header(
    document: *mut af_document,
    header: *const af_header,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        get_mut(document)?.push_header(get(header)?)
    })
}

/// Append an image that states nothing but its shape and `af_sample_format`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_push_image(
    document: *mut af_document,
    width: u32,
    height: u32,
    channels: u32,
    sample_format: u32,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        let format = af_sample_format::core(sample_format)?;
        let image = ImageSpec::new(width, height, channels, format)?;
        unsafe { get_mut(document) }?.push(image);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_image_count(document: *const af_document) -> usize {
    unsafe { get_or_abort(document) }.images().len()
}

/// Image `index`, borrowed until the document changes, or null past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_image(
    document: *const af_document,
    index: usize,
) -> *const af_image {
    let images = unsafe { get_or_abort(document) }.images();
    images.get(index).map_or(std::ptr::null(), borrow)
}

/// Image `index`, to be changed, or null past the end. Borrowed until an image is added.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_image_mut(
    document: *mut af_document,
    index: usize,
) -> *mut af_image {
    let images = unsafe { get_mut_or_abort(document) }.images_mut();
    images
        .get_mut(index)
        .map_or(std::ptr::null_mut(), borrow_mut)
}

/// What an image is, apart from its keywords and properties.
#[repr(C)]
pub struct af_image_info {
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    /// `af_sample_format`.
    pub sample_format: u32,
    pub sample_count: usize,
    pub scaling: af_scaling,
    /// `af_feed_order`.
    pub feed_order: u32,
    pub attributes: af_image_attributes,
}

/// The strings of the result borrow from the image.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_get_info(image: *const af_image) -> af_image_info {
    let i = unsafe { get_or_abort(image) };
    af_image_info {
        width: i.width(),
        height: i.height(),
        channels: i.channels(),
        sample_format: af_sample_format::code(i.sample_format()),
        sample_count: i.sample_count(),
        scaling: af_scaling::new(i.scaling()),
        feed_order: af_feed_order::code(i.feed_order()),
        attributes: af_image_attributes::new(Stated {
            bounds: i.bounds,
            color_space: i.color_space,
            pixel_storage: i.pixel_storage,
            offset: i.offset,
            orientation: i.orientation.as_ref(),
            image_type: i.image_type.as_ref(),
            id: i.id.as_deref(),
            uuid: i.uuid.as_deref(),
            cfa: i.cfa.as_ref(),
            resolution: i.resolution.as_ref(),
            display_function: i.display_function,
        }),
    }
}

/// Replace every attribute. The strings may borrow from this image.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_set_attributes(
    image: *mut af_image,
    attributes: *const af_image_attributes,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        attributes.as_ref().ok_or_else(null)?.apply(get_mut(image)?)
    })
}

/// State that the samples are FITS raw values under `bscale` and `bzero`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_set_fits_scaling(
    image: *mut af_image,
    bscale: f64,
    bzero: f64,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        let image = unsafe { get_mut(image) }?;
        // A copy, since the builder consumes it and a refusal leaves the image as it was.
        *image = image.clone().with_fits_scaling(bscale, bzero)?;
        Ok(())
    })
}

/// State another `af_sample_format` for the samples the writer is given.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_set_sample_format(
    image: *mut af_image,
    sample_format: u32,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        let image = unsafe { get_mut(image) }?;
        let format = af_sample_format::core(sample_format)?;
        *image = image.clone().with_sample_format(format)?;
        Ok(())
    })
}

/// Choose the `af_feed_order` the writer is given the samples in.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_set_feed_order(
    image: *mut af_image,
    feed_order: u32,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || {
        let image = unsafe { get_mut(image) }?;
        *image = image
            .clone()
            .with_feed_order(af_feed_order::core(feed_order)?);
        Ok(())
    })
}

// ---------------------------------------------------------------------------- lists

unsafe fn keyword_at(list: &[Keyword], index: usize, out: *mut af_keyword) -> bool {
    list.get(index)
        .is_some_and(|k| unsafe { put(out, af_keyword::new(k)) }.is_ok())
}

unsafe fn property_at(list: &[Property], index: usize, out: *mut af_property) -> bool {
    list.get(index)
        .is_some_and(|p| unsafe { put(out, af_property::new(p)) }.is_ok())
}

fn insert<T>(list: &mut Vec<T>, index: usize, item: T) -> Result<(), Error> {
    if index > list.len() {
        return Err(no_item());
    }
    list.insert(index, item);
    Ok(())
}

fn remove<T>(list: &mut Vec<T>, index: usize) -> Result<(), Error> {
    if index >= list.len() {
        return Err(no_item());
    }
    list.remove(index);
    Ok(())
}

unsafe fn fetch(list: &mut [Property], index: usize, reader: *mut af_reader) -> Result<(), Error> {
    let property = list.get_mut(index).ok_or_else(no_item)?;
    if let Some(block) = property.value().as_block() {
        let bytes = unsafe { get_mut(reader) }?.read_property_block(block)?;
        *property = property.clone().with_bytes(bytes);
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_keyword_count(document: *const af_document) -> usize {
    unsafe { get_or_abort(document) }.keywords().len()
}

/// Keyword `index`, or false past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_keyword(
    document: *const af_document,
    index: usize,
    out: *mut af_keyword,
) -> bool {
    unsafe { keyword_at(get_or_abort(document).keywords(), index, out) }
}

/// Insert before `index`, which may be the count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_insert_keyword(
    document: *mut af_document,
    index: usize,
    keyword: *const af_keyword,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let keyword = keyword.as_ref().ok_or_else(null)?.core()?;
        insert(get_mut(document)?.keywords_mut(), index, keyword)
    })
}

/// Remove keyword `index`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_remove_keyword(
    document: *mut af_document,
    index: usize,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        remove(get_mut(document)?.keywords_mut(), index)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_property_count(document: *const af_document) -> usize {
    unsafe { get_or_abort(document) }.properties().len()
}

/// Property `index`, or false past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_property(
    document: *const af_document,
    index: usize,
    out: *mut af_property,
) -> bool {
    unsafe { property_at(get_or_abort(document).properties(), index, out) }
}

/// Insert a copy before property `index`, or at the end when it is the count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_insert_property(
    document: *mut af_document,
    index: usize,
    property: *const af_property,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let property = property.as_ref().ok_or_else(null)?.core()?;
        insert(get_mut(document)?.properties_mut(), index, property)
    })
}

/// Remove property `index`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_remove_property(
    document: *mut af_document,
    index: usize,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        remove(get_mut(document)?.properties_mut(), index)
    })
}

/// Replace a property's block description with its bytes. Any other value is left as it is.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_fetch_property(
    document: *mut af_document,
    index: usize,
    reader: *mut af_reader,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        fetch(get_mut(document)?.properties_mut(), index, reader)
    })
}

/// Fetch every block of the list, in the order a forward-only source needs, up to the first
/// that fails.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_document_fetch_properties(
    document: *mut af_document,
    reader: *mut af_reader,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        get_mut(reader)?.read_property_blocks(get_mut(document)?.properties_mut())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_keyword_count(image: *const af_image) -> usize {
    unsafe { get_or_abort(image) }.keywords().len()
}

/// Keyword `index`, or false past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_keyword(
    image: *const af_image,
    index: usize,
    out: *mut af_keyword,
) -> bool {
    unsafe { keyword_at(get_or_abort(image).keywords(), index, out) }
}

/// Insert a copy before keyword `index`, or at the end when it is the count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_insert_keyword(
    image: *mut af_image,
    index: usize,
    keyword: *const af_keyword,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let keyword = keyword.as_ref().ok_or_else(null)?.core()?;
        insert(get_mut(image)?.keywords_mut(), index, keyword)
    })
}

/// Remove keyword `index`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_remove_keyword(
    image: *mut af_image,
    index: usize,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        remove(get_mut(image)?.keywords_mut(), index)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_property_count(image: *const af_image) -> usize {
    unsafe { get_or_abort(image) }.properties().len()
}

/// Property `index`, or false past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_property(
    image: *const af_image,
    index: usize,
    out: *mut af_property,
) -> bool {
    unsafe { property_at(get_or_abort(image).properties(), index, out) }
}

/// Insert a copy before property `index`, or at the end when it is the count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_insert_property(
    image: *mut af_image,
    index: usize,
    property: *const af_property,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        let property = property.as_ref().ok_or_else(null)?.core()?;
        insert(get_mut(image)?.properties_mut(), index, property)
    })
}

/// Remove property `index`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_remove_property(
    image: *mut af_image,
    index: usize,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        remove(get_mut(image)?.properties_mut(), index)
    })
}

/// As `af_document_fetch_property`, for the image's list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_fetch_property(
    image: *mut af_image,
    index: usize,
    reader: *mut af_reader,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        fetch(get_mut(image)?.properties_mut(), index, reader)
    })
}

/// As `af_document_fetch_properties`, for the image's list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_image_fetch_properties(
    image: *mut af_image,
    reader: *mut af_reader,
    error: *mut *mut af_error,
) -> af_status {
    guard(error, || unsafe {
        get_mut(reader)?.read_property_blocks(get_mut(image)?.properties_mut())
    })
}
