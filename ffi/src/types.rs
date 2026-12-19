//! What the other modules share: handles, strings, errors, enums and plain structs.

use astroframe::{self as core, Error};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

// ---------------------------------------------------------------------------- handles

/// An opaque C type and the Rust type its pointers really point at.
pub(crate) trait Handle {
    type Inner;
}

macro_rules! handle {
    ($name:ident => $inner:ty) => {
        impl $crate::types::Handle for $name {
            type Inner = $inner;
        }
    };
}
pub(crate) use handle;

pub(crate) fn null() -> Error {
    Error::InvalidRequest("a required argument is null".to_owned())
}

// The functions below hold the handle contract of `RULES.md`, and every cast between a handle and
// its `Inner` is in them: a non-null pointer came from `own`, `borrow` or `borrow_mut` for the
// same `T`, is not freed yet, and no other thread or callback is using
// it. The lifetime is the caller's to bound, and no body keeps one past its own call.

pub(crate) unsafe fn get<'a, T: Handle>(p: *const T) -> Result<&'a T::Inner, Error> {
    unsafe { p.cast::<T::Inner>().as_ref() }.ok_or_else(null)
}

pub(crate) unsafe fn get_mut<'a, T: Handle>(p: *mut T) -> Result<&'a mut T::Inner, Error> {
    unsafe { p.cast::<T::Inner>().as_mut() }.ok_or_else(null)
}

/// For a function with no status to report a null handle through: a panic that reaches an
/// `extern "C"` boundary aborts the process.
pub(crate) unsafe fn get_or_abort<'a, T: Handle>(p: *const T) -> &'a T::Inner {
    unsafe { get(p) }.expect("a handle is null")
}

/// As `get_or_abort`.
pub(crate) unsafe fn get_mut_or_abort<'a, T: Handle>(p: *mut T) -> &'a mut T::Inner {
    unsafe { get_mut(p) }.expect("a handle is null")
}

pub(crate) fn borrow<T: Handle>(inner: &T::Inner) -> *const T {
    std::ptr::from_ref(inner).cast()
}

pub(crate) fn borrow_mut<T: Handle>(inner: &mut T::Inner) -> *mut T {
    std::ptr::from_mut(inner).cast()
}

/// A handle the caller frees.
pub(crate) fn own<T: Handle>(inner: T::Inner) -> *mut T {
    Box::into_raw(Box::new(inner)).cast()
}

pub(crate) unsafe fn give<T: Handle>(out: *mut *mut T, inner: T::Inner) -> Result<(), Error> {
    if out.is_null() {
        return Err(null());
    }
    unsafe { out.write(own(inner)) };
    Ok(())
}

/// Refuse a null `out` before a call that has an effect, so that the refusal has none.
pub(crate) fn check_out<T>(out: *mut T) -> Result<(), Error> {
    if out.is_null() { Err(null()) } else { Ok(()) }
}

pub(crate) unsafe fn put<T>(out: *mut T, value: T) -> Result<(), Error> {
    if out.is_null() {
        return Err(null());
    }
    unsafe { out.write(value) };
    Ok(())
}

pub(crate) unsafe fn free<T: Handle>(p: *mut T) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(p.cast::<T::Inner>()) });
    }
}

// ---------------------------------------------------------------------------- errors

/// The class of an error. 2 to 5 describe the file or the image: a batch skips it and goes on.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum af_status {
    Ok = 0,
    /// The source or sink failed.
    Io = 1,
    Malformed = 2,
    Unsupported = 3,
    ChecksumMismatch = 4,
    LimitExceeded = 5,
    /// The caller asked for something impossible.
    InvalidRequest = 6,
    /// A panic was caught at the boundary: a bug in the library.
    Panic = 7,
    /// An error class this ABI does not know.
    Other = 8,
}

/// An error's status, message and operating system code.
pub struct af_error;
pub(crate) struct ErrorInner {
    status: af_status,
    message: String,
    os: i32,
}
handle!(af_error => ErrorInner);

fn status_of(error: &Error) -> af_status {
    match error {
        Error::Io(_) => af_status::Io,
        Error::Malformed(_) => af_status::Malformed,
        Error::Unsupported(_) => af_status::Unsupported,
        Error::ChecksumMismatch(_) => af_status::ChecksumMismatch,
        Error::LimitExceeded(_) => af_status::LimitExceeded,
        Error::InvalidRequest(_) => af_status::InvalidRequest,
        _ => af_status::Other,
    }
}

/// Run a fallible body: no panic leaves it, and its error goes to `out`.
pub(crate) fn guard(
    out: *mut *mut af_error,
    body: impl FnOnce() -> Result<(), Error>,
) -> af_status {
    let inner = match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(())) => return af_status::Ok,
        Ok(Err(error)) => ErrorInner {
            status: status_of(&error),
            os: match &error {
                Error::Io(e) => e.raw_os_error().unwrap_or(0),
                _ => 0,
            },
            message: error.to_string(),
        },
        Err(panic) => ErrorInner {
            status: af_status::Panic,
            os: 0,
            message: panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("panic")
                .to_owned(),
        },
    };
    let status = inner.status;
    if !out.is_null() {
        let _ = unsafe { give(out, inner) };
    }
    status
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_error_status(error: *const af_error) -> af_status {
    unsafe { get_or_abort(error) }.status
}

/// What went wrong, borrowed from the error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_error_message(error: *const af_error) -> af_str {
    af_str::new(&unsafe { get_or_abort(error) }.message)
}

/// The operating system's code, or 0: `errno`, and on Windows what `GetLastError` gives.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_error_os_code(error: *const af_error) -> i32 {
    unsafe { get_or_abort(error) }.os
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_error_free(error: *mut af_error) {
    unsafe { free(error) }
}

// ---------------------------------------------------------------------------- strings

/// UTF-8 text: borrowed, not NUL-terminated. A null `data` means absent.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct af_str {
    pub data: *const u8,
    pub len: usize,
}

impl af_str {
    pub(crate) const NONE: af_str = af_str {
        data: std::ptr::null(),
        len: 0,
    };

    pub(crate) fn new(text: &str) -> af_str {
        af_str {
            data: text.as_ptr(),
            len: text.len(),
        }
    }

    pub(crate) fn opt(text: Option<&str>) -> af_str {
        text.map_or(af_str::NONE, af_str::new)
    }

    pub(crate) unsafe fn bytes<'a>(self) -> Option<&'a [u8]> {
        (!self.data.is_null()).then(|| unsafe { std::slice::from_raw_parts(self.data, self.len) })
    }

    pub(crate) unsafe fn text<'a>(self) -> Result<Option<&'a str>, Error> {
        unsafe { self.bytes() }
            .map(|bytes| {
                std::str::from_utf8(bytes)
                    .map_err(|_| Error::InvalidRequest("a string is not UTF-8".to_owned()))
            })
            .transpose()
    }

    pub(crate) unsafe fn required<'a>(self) -> Result<&'a str, Error> {
        unsafe { self.text() }?.ok_or_else(null)
    }

    /// A path: any bytes on Unix, UTF-8 elsewhere.
    pub(crate) unsafe fn path<'a>(self) -> Result<&'a std::path::Path, Error> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bytes = unsafe { self.bytes() }.ok_or_else(null)?;
            Ok(std::ffi::OsStr::from_bytes(bytes).as_ref())
        }
        #[cfg(not(unix))]
        Ok(unsafe { self.required() }?.as_ref())
    }
}

/// Text the library allocated for the caller.
pub struct af_string;
handle!(af_string => String);

/// The text, borrowed from the string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_string_view(string: *const af_string) -> af_str {
    af_str::new(unsafe { get_or_abort(string) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn af_string_free(string: *mut af_string) {
    unsafe { free(string) }
}

/// The version of the binary interface this header declares. A program compiled against one
/// version must not call a library of another: struct layouts may differ.
///
/// It is raised by any change a compiled caller could notice: to a struct's fields, a function's
/// signature or an enumerator's value, or the removal of any of them. A new field is such a change,
/// since it moves others or grows the struct. An added function, type or enumerator is not.
pub const AF_ABI_VERSION: u32 = 1;

/// The `AF_ABI_VERSION` this library was built with. Compare it with the header's before any
/// other call: `af_abi_version() == AF_ABI_VERSION`. Its own signature never changes.
#[unsafe(no_mangle)]
pub extern "C" fn af_abi_version() -> u32 {
    AF_ABI_VERSION
}

/// This library's version.
#[unsafe(no_mangle)]
pub extern "C" fn af_version() -> af_str {
    af_str::new(env!("CARGO_PKG_VERSION"))
}

// ---------------------------------------------------------------------------- contexts

/// A callback's context and what releases it.
pub(crate) struct Context {
    ptr: *mut c_void,
    destroy: Option<unsafe extern "C" fn(*mut c_void)>,
}

// SAFETY: `RULES.md` has the caller allow it: a context moves between threads with the handle that
// holds it, and only converters, through `af_options_plan`, are called from several at once.
unsafe impl Send for Context {}
unsafe impl Sync for Context {}

impl Context {
    /// Called before anything that can fail, outside `guard` too: `destroy` runs when this drops,
    /// and the rules promise it on a refused call as well.
    pub(crate) fn new(
        ptr: *mut c_void,
        destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    ) -> Context {
        Context { ptr, destroy }
    }

    /// A method and not a field, so that a closure calling it captures the whole `Context`,
    /// its `Drop` included.
    pub(crate) fn get(&self) -> *mut c_void {
        self.ptr
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        if let Some(destroy) = self.destroy {
            unsafe { destroy(self.ptr) }
        }
    }
}

// ---------------------------------------------------------------------------- enums

/// `code(core) -> u32` and `core(u32) -> Result<core>` for an enum whose variants share names.
///
/// The core's enums are non-exhaustive, so a variant missing from a list is no compile error: it
/// crosses as 0, a value this ABI does not know.
macro_rules! enum_map {
    ($af:ident, $core:ty, [$($v:ident),* $(,)?]) => {
        impl $af {
            #[allow(unreachable_patterns, dead_code)]
            pub(crate) fn code(value: $core) -> u32 {
                match value {
                    $(<$core>::$v => $af::$v as u32,)*
                    _ => 0,
                }
            }

            #[allow(dead_code)]
            pub(crate) fn opt(value: Option<$core>) -> u32 {
                value.map_or(0, $af::code)
            }

            #[allow(dead_code)]
            pub(crate) fn core(code: u32) -> Result<$core, Error> {
                $(if code == $af::$v as u32 { return Ok(<$core>::$v); })*
                Err(Error::InvalidRequest(format!(
                    concat!("{} is not a value of ", stringify!($af)), code
                )))
            }

            /// 0 is `None`.
            #[allow(dead_code)]
            pub(crate) fn core_opt(code: u32) -> Result<Option<$core>, Error> {
                if code == 0 { Ok(None) } else { $af::core(code).map(Some) }
            }
        }
    };
}
pub(crate) use enum_map;

#[repr(u32)]
pub enum af_format {
    Fits = 1,
    Xisf = 2,
}
enum_map!(af_format, core::Format, [Fits, Xisf]);

#[repr(u32)]
pub enum af_sample_format {
    U8 = 1,
    U16 = 2,
    U32 = 3,
    U64 = 4,
    I16 = 5,
    I32 = 6,
    I64 = 7,
    F32 = 8,
    F64 = 9,
}
enum_map!(
    af_sample_format,
    core::SampleFormat,
    [U8, U16, U32, U64, I16, I32, I64, F32, F64]
);

#[repr(u32)]
pub enum af_color_space {
    Gray = 1,
    Rgb = 2,
    CieLab = 3,
}
enum_map!(af_color_space, core::ColorSpace, [Gray, Rgb, CieLab]);

#[repr(u32)]
pub enum af_pixel_storage {
    Planar = 1,
    Normal = 2,
}
enum_map!(af_pixel_storage, core::PixelStorage, [Planar, Normal]);

/// Where the range in `af_image_attributes` comes from. The first two have no range.
#[repr(u32)]
pub enum af_bounds_state {
    NoFormatDefault = 1,
    InvalidDeclared = 2,
    FormatDefault = 3,
    Declared = 4,
    CallerSupplied = 5,
}

#[repr(u32)]
pub enum af_granularity {
    Rows = 1,
    Block = 2,
    WholeImage = 3,
}

/// Where a file states a keyword.
#[repr(u32)]
pub enum af_keyword_origin {
    Image = 1,
    PrimaryHeader = 2,
    Reference = 3,
}
enum_map!(
    af_keyword_origin,
    core::KeywordOrigin,
    [Image, PrimaryHeader, Reference]
);

/// How a keyword's value was written.
#[repr(u32)]
pub enum af_value_kind {
    CharacterString = 1,
    /// A number, a logical, or anything else that is not quoted.
    Other = 2,
    Commentary = 3,
}
enum_map!(
    af_value_kind,
    core::ValueKind,
    [CharacterString, Other, Commentary]
);

/// Whether a property belongs to the file or to one image.
#[repr(u32)]
pub enum af_property_scope {
    Image = 1,
    Metadata = 2,
}
enum_map!(af_property_scope, core::PropertyScope, [Image, Metadata]);

/// Which of an `af_property`'s value fields are set.
#[repr(u32)]
pub enum af_property_value_kind {
    Text = 1,
    /// A block described and not fetched.
    Block = 2,
    /// A block's bytes.
    Bytes = 3,
    UnavailableExternal = 4,
    UnavailableInvalid = 5,
}

/// The shape of a block value.
#[repr(u32)]
pub enum af_dimensions {
    Unspecified = 0,
    Vector = 1,
    Matrix = 2,
}

#[repr(u32)]
pub enum af_byte_order {
    Little = 1,
    Big = 2,
}
enum_map!(af_byte_order, core::ByteOrder, [Little, Big]);

#[repr(u32)]
pub enum af_equal_length_subblocks {
    Uncompressed = 1,
    TryDecompress = 2,
}
enum_map!(
    af_equal_length_subblocks,
    core::EqualLengthSubblocks,
    [Uncompressed, TryDecompress]
);

/// The order the writer is given the samples of several channels in.
#[repr(u32)]
pub enum af_feed_order {
    Planar = 1,
    RowInterleaved = 2,
}
enum_map!(af_feed_order, core::FeedOrder, [Planar, RowInterleaved]);

// ---------------------------------------------------------------------------- samples

/// A run of native samples: `len` samples of an `af_sample_format`, aligned for its type.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct af_samples {
    pub format: u32,
    pub data: *const c_void,
    pub len: usize,
}

/// Bind `$t` to the sample type `$code` names, or return the error that says it names none.
macro_rules! by_format {
    ($code:expr, $t:ident => $body:expr) => {
        match $crate::types::af_sample_format::core($code)? {
            astroframe::SampleFormat::U8 => {
                type $t = u8;
                $body
            }
            astroframe::SampleFormat::U16 => {
                type $t = u16;
                $body
            }
            astroframe::SampleFormat::U32 => {
                type $t = u32;
                $body
            }
            astroframe::SampleFormat::U64 => {
                type $t = u64;
                $body
            }
            astroframe::SampleFormat::I16 => {
                type $t = i16;
                $body
            }
            astroframe::SampleFormat::I32 => {
                type $t = i32;
                $body
            }
            astroframe::SampleFormat::I64 => {
                type $t = i64;
                $body
            }
            astroframe::SampleFormat::F32 => {
                type $t = f32;
                $body
            }
            astroframe::SampleFormat::F64 => {
                type $t = f64;
                $body
            }
            _ => {
                return Err(astroframe::Error::Unsupported(
                    "a sample format this ABI does not carry".to_owned(),
                ));
            }
        }
    };
}
pub(crate) use by_format;

/// Evaluate `$body` over the typed slice a `SampleSlice` holds.
macro_rules! over_slice {
    ($slice:expr, $v:ident => $body:expr) => {
        match $slice {
            astroframe::SampleSlice::U8($v) => $body,
            astroframe::SampleSlice::U16($v) => $body,
            astroframe::SampleSlice::U32($v) => $body,
            astroframe::SampleSlice::U64($v) => $body,
            astroframe::SampleSlice::I16($v) => $body,
            astroframe::SampleSlice::I32($v) => $body,
            astroframe::SampleSlice::I64($v) => $body,
            astroframe::SampleSlice::F32($v) => $body,
            astroframe::SampleSlice::F64($v) => $body,
        }
    };
}
pub(crate) use over_slice;

pub(crate) trait ToSlice: Sized {
    fn wrap(v: &[Self]) -> core::SampleSlice<'_>;
}
macro_rules! to_slice {
    ($($t:ty => $v:ident),*) => {
        $(impl ToSlice for $t {
            fn wrap(v: &[Self]) -> core::SampleSlice<'_> { core::SampleSlice::$v(v) }
        })*
    };
}
to_slice!(u8 => U8, u16 => U16, u32 => U32, u64 => U64, i16 => I16, i32 => I32, i64 => I64,
          f32 => F32, f64 => F64);

pub(crate) fn check_buffer<T>(data: *const c_void, len: usize) -> Result<(), Error> {
    if data.is_null() {
        return Err(null());
    }
    if !data.cast::<T>().is_aligned() || len > isize::MAX as usize / size_of::<T>() {
        return Err(Error::InvalidRequest(
            "a sample buffer is misaligned or too long".to_owned(),
        ));
    }
    Ok(())
}

impl af_samples {
    pub(crate) fn new(slice: core::SampleSlice<'_>) -> af_samples {
        af_samples {
            format: af_sample_format::code(slice.format()),
            data: over_slice!(slice, v => v.as_ptr().cast()),
            len: slice.len(),
        }
    }

    pub(crate) unsafe fn slice<'a>(self) -> Result<core::SampleSlice<'a>, Error> {
        by_format!(self.format, T => {
            if self.len == 0 {
                return Ok(T::wrap(&[]));
            }
            check_buffer::<T>(self.data, self.len)?;
            Ok(T::wrap(unsafe { std::slice::from_raw_parts(self.data.cast::<T>(), self.len) }))
        })
    }
}

/// `physical = bscale * raw + bzero`. `present` is false where the format has no such concept.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct af_scaling {
    pub present: bool,
    pub bscale: f64,
    pub bzero: f64,
}

impl af_scaling {
    pub(crate) fn new(scaling: Option<core::Scaling>) -> af_scaling {
        match scaling {
            Some(core::Scaling::Fits { bscale, bzero }) => af_scaling {
                present: true,
                bscale,
                bzero,
            },
            _ => af_scaling {
                present: false,
                bscale: 1.0,
                bzero: 0.0,
            },
        }
    }
}

pub(crate) fn range(lo: f64, hi: f64) -> Result<core::SampleRange, Error> {
    core::SampleRange::new(lo, hi)
        .ok_or_else(|| Error::InvalidRequest(format!("{lo}:{hi} is not a usable range")))
}

// ---------------------------------------------------------------------------- limits

/// Every cap the library enforces. Start from `af_limits_default`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct af_limits {
    pub xml_header_bytes: u64,
    pub xml_depth: u32,
    pub xml_elements: u64,
    pub subblock_count: u32,
    pub attributes_per_element: u32,
    pub attribute_value_bytes: u64,
    pub keyword_value_bytes: u64,
    pub stored_block_multiple: u64,
    pub stored_block_floor_bytes: u64,
    pub zstd_window_bytes: u64,
    pub property_block_bytes: u64,
    pub property_blocks_total_bytes: u64,
    pub fits_header_bytes: u64,
    pub fits_header_cards: u32,
    pub hdus_per_advance: u32,
    pub total_samples: u64,
    pub decoded_output_bytes: u64,
    pub materialized_bytes: u64,
    pub skipped_block_bytes: u64,
    pub images_per_source: u32,
}

/// A cap missing from the list is no compile error: it keeps its default, out of C's reach.
macro_rules! limits_map {
    ($($field:ident),* $(,)?) => {
        impl af_limits {
            pub(crate) fn new(limits: &core::Limits) -> af_limits {
                af_limits { $($field: limits.$field),* }
            }
            pub(crate) fn core(&self) -> core::Limits {
                let mut limits = core::Limits::default();
                $(limits.$field = self.$field;)*
                limits
            }
        }
    };
}
limits_map!(
    xml_header_bytes,
    xml_depth,
    xml_elements,
    subblock_count,
    attributes_per_element,
    attribute_value_bytes,
    keyword_value_bytes,
    stored_block_multiple,
    stored_block_floor_bytes,
    zstd_window_bytes,
    property_block_bytes,
    property_blocks_total_bytes,
    fits_header_bytes,
    fits_header_cards,
    hdus_per_advance,
    total_samples,
    decoded_output_bytes,
    materialized_bytes,
    skipped_block_bytes,
    images_per_source,
);

#[unsafe(no_mangle)]
pub extern "C" fn af_limits_default() -> af_limits {
    af_limits::new(&core::Limits::default())
}

// ---------------------------------------------------------------------------- metadata

/// A FITS keyword. For a commentary keyword the text is `comment`.
#[repr(C)]
pub struct af_keyword {
    pub name: af_str,
    pub value: af_str,
    pub comment: af_str,
    /// `af_value_kind`.
    pub kind: u32,
    /// `af_keyword_origin`. Not read when a keyword is inserted.
    pub origin: u32,
}

impl af_keyword {
    pub(crate) const NONE: af_keyword = af_keyword {
        name: af_str::NONE,
        value: af_str::NONE,
        comment: af_str::NONE,
        kind: 0,
        origin: 0,
    };

    pub(crate) fn new(k: &core::Keyword) -> af_keyword {
        af_keyword {
            name: af_str::new(k.name()),
            value: af_str::new(k.value()),
            comment: af_str::opt(k.comment()),
            kind: af_value_kind::code(k.value_kind()),
            origin: af_keyword_origin::code(k.origin()),
        }
    }

    pub(crate) unsafe fn core(&self) -> Result<core::Keyword, Error> {
        let name = unsafe { self.name.required() }?;
        let comment = unsafe { self.comment.text() }?;
        let value = || unsafe { self.value.required() };
        let keyword = match af_value_kind::core(self.kind)? {
            core::ValueKind::Commentary => {
                return Ok(core::Keyword::commentary(name, comment.unwrap_or("")));
            }
            core::ValueKind::CharacterString => core::Keyword::string(name, value()?),
            _ => core::Keyword::literal(name, value()?),
        };
        Ok(match comment {
            Some(comment) => keyword.with_comment(comment),
            None => keyword,
        })
    }
}

/// An XISF property. `kind` says which of the value fields hold something.
#[repr(C)]
pub struct af_property {
    pub id: af_str,
    /// The XISF type name, such as `Float64` or `F64Matrix`.
    pub type_name: af_str,
    /// `af_property_value_kind`.
    pub kind: u32,
    /// `TEXT`: the value.
    pub text: af_str,
    /// `BYTES`: the value, in `byte_order`.
    pub bytes: *const u8,
    pub bytes_len: usize,
    /// `BLOCK` and `BYTES`: `af_dimensions`.
    pub dimensions: u32,
    /// A vector's length or a matrix's rows.
    pub rows: u64,
    /// A matrix's columns.
    pub columns: u64,
    /// `BLOCK` and `BYTES`: `af_byte_order`.
    pub byte_order: u32,
    /// `BLOCK`: the offset of an attached block.
    pub has_position: bool,
    pub position: u64,
    pub format: af_str,
    pub comment: af_str,
    /// `af_property_scope`. Not read when a property is inserted.
    pub scope: u32,
}

fn dimensions(d: core::BlockDimensions) -> (u32, u64, u64) {
    match d {
        core::BlockDimensions::Vector { length } => (af_dimensions::Vector as u32, length, 0),
        core::BlockDimensions::Matrix { rows, columns } => {
            (af_dimensions::Matrix as u32, rows, columns)
        }
        _ => (0, 0, 0),
    }
}

impl af_property {
    pub(crate) const NONE: af_property = af_property {
        id: af_str::NONE,
        type_name: af_str::NONE,
        kind: 0,
        text: af_str::NONE,
        bytes: std::ptr::null(),
        bytes_len: 0,
        dimensions: 0,
        rows: 0,
        columns: 0,
        byte_order: 0,
        has_position: false,
        position: 0,
        format: af_str::NONE,
        comment: af_str::NONE,
        scope: 0,
    };

    pub(crate) fn new(p: &core::Property) -> af_property {
        let mut out = af_property {
            id: af_str::new(p.id()),
            type_name: af_str::new(p.property_type().as_str()),
            format: af_str::opt(p.format()),
            comment: af_str::opt(p.comment()),
            scope: af_property_scope::code(p.scope()),
            ..af_property::NONE
        };
        match p.value() {
            core::PropertyValue::Text(text) => {
                out.kind = af_property_value_kind::Text as u32;
                out.text = af_str::new(text);
            }
            core::PropertyValue::Block(block) => {
                out.kind = af_property_value_kind::Block as u32;
                (out.dimensions, out.rows, out.columns) = dimensions(block.dimensions());
                out.byte_order = af_byte_order::code(block.byte_order());
                out.has_position = block.position().is_some();
                out.position = block.position().unwrap_or(0);
            }
            core::PropertyValue::Bytes(bytes) => out.set_bytes(bytes),
            core::PropertyValue::Unavailable(core::PropertyUnavailable::External) => {
                out.kind = af_property_value_kind::UnavailableExternal as u32;
            }
            core::PropertyValue::Unavailable(core::PropertyUnavailable::InvalidDeclared) => {
                out.kind = af_property_value_kind::UnavailableInvalid as u32;
            }
            _ => {}
        }
        out
    }

    pub(crate) fn set_bytes(&mut self, bytes: &core::BlockBytes) {
        self.kind = af_property_value_kind::Bytes as u32;
        self.bytes = bytes.as_slice().as_ptr();
        self.bytes_len = bytes.as_slice().len();
        (self.dimensions, self.rows, self.columns) = dimensions(bytes.dimensions());
        self.byte_order = af_byte_order::code(bytes.byte_order());
    }

    pub(crate) unsafe fn core(&self) -> Result<core::Property, Error> {
        let id = unsafe { self.id.required() }?;
        let property_type = core::PropertyType::classify(unsafe { self.type_name.required() }?);
        let mut property = if self.kind == af_property_value_kind::Text as u32 {
            core::Property::new(id, property_type, unsafe { self.text.required() }?)
        } else if self.kind == af_property_value_kind::Bytes as u32 {
            let bytes = if self.bytes_len == 0 {
                &[]
            } else {
                check_buffer::<u8>(self.bytes.cast(), self.bytes_len)?;
                unsafe { std::slice::from_raw_parts(self.bytes, self.bytes_len) }
            };
            let dimensions = match self.dimensions {
                n if n == af_dimensions::Unspecified as u32 => core::BlockDimensions::Unspecified,
                n if n == af_dimensions::Vector as u32 => {
                    core::BlockDimensions::Vector { length: self.rows }
                }
                n if n == af_dimensions::Matrix as u32 => core::BlockDimensions::Matrix {
                    rows: self.rows,
                    columns: self.columns,
                },
                other => {
                    return Err(Error::InvalidRequest(format!(
                        "{other} is not a value of af_dimensions"
                    )));
                }
            };
            let order = af_byte_order::core(self.byte_order)?;
            let block = core::BlockBytes::new(bytes.to_vec(), dimensions, order);
            core::Property::block(id, property_type, block)
        } else {
            return Err(Error::InvalidRequest(
                "a property is inserted from TEXT or BYTES".to_owned(),
            ));
        };
        if let Some(format) = unsafe { self.format.text() }? {
            property = property.with_format(format);
        }
        if let Some(comment) = unsafe { self.comment.text() }? {
            property = property.with_comment(comment);
        }
        Ok(property)
    }
}

/// What an image states about itself, as a header reports it and a document holds it. Zero
/// the struct to state nothing.
#[repr(C)]
pub struct af_image_attributes {
    pub has_bounds: bool,
    pub bounds_lo: f64,
    pub bounds_hi: f64,
    /// `af_color_space`.
    pub color_space: u32,
    /// `af_pixel_storage`.
    pub pixel_storage: u32,
    pub has_offset: bool,
    pub offset: f64,
    pub orientation: af_str,
    pub image_type: af_str,
    pub id: af_str,
    pub uuid: af_str,
    /// The CFA pattern, absent when the image states none.
    pub cfa_pattern: af_str,
    pub cfa_width: u32,
    pub cfa_height: u32,
    pub cfa_name: af_str,
    pub has_resolution: bool,
    pub resolution_horizontal: f64,
    pub resolution_vertical: f64,
    pub resolution_unit: af_str,
    pub has_display_function: bool,
    /// Midtones, shadows, highlights, low range, high range; each red/gray, green, blue,
    /// lightness.
    pub display_function: [[f64; 4]; 5],
}

/// The parts `Header` and `ImageSpec` both state.
pub(crate) struct Stated<'a> {
    pub bounds: Option<core::SampleRange>,
    pub color_space: Option<core::ColorSpace>,
    pub pixel_storage: Option<core::PixelStorage>,
    pub offset: Option<f64>,
    pub orientation: Option<&'a core::Orientation>,
    pub image_type: Option<&'a core::ImageType>,
    pub id: Option<&'a str>,
    pub uuid: Option<&'a str>,
    pub cfa: Option<&'a core::Cfa>,
    pub resolution: Option<&'a core::Resolution>,
    pub display_function: Option<core::DisplayFunction>,
}

impl af_image_attributes {
    pub(crate) fn new(s: Stated<'_>) -> af_image_attributes {
        let channels = |c: core::DisplayChannels| [c.red_gray, c.green, c.blue, c.lightness];
        af_image_attributes {
            has_bounds: s.bounds.is_some(),
            bounds_lo: s.bounds.map_or(0.0, |b| b.lo()),
            bounds_hi: s.bounds.map_or(0.0, |b| b.hi()),
            color_space: af_color_space::opt(s.color_space),
            pixel_storage: af_pixel_storage::opt(s.pixel_storage),
            has_offset: s.offset.is_some(),
            offset: s.offset.unwrap_or(0.0),
            orientation: af_str::opt(s.orientation.map(|o| o.as_str())),
            image_type: af_str::opt(s.image_type.map(|t| t.as_str())),
            id: af_str::opt(s.id),
            uuid: af_str::opt(s.uuid),
            cfa_pattern: af_str::opt(s.cfa.map(|c| c.pattern())),
            cfa_width: s.cfa.map_or(0, |c| c.width()),
            cfa_height: s.cfa.map_or(0, |c| c.height()),
            cfa_name: af_str::opt(s.cfa.and_then(|c| c.name())),
            has_resolution: s.resolution.is_some(),
            resolution_horizontal: s.resolution.map_or(0.0, |r| r.horizontal()),
            resolution_vertical: s.resolution.map_or(0.0, |r| r.vertical()),
            resolution_unit: af_str::opt(s.resolution.map(|r| r.unit().as_str())),
            has_display_function: s.display_function.is_some(),
            display_function: s.display_function.map_or([[0.0; 4]; 5], |d| {
                [
                    channels(d.midtones()),
                    channels(d.shadows()),
                    channels(d.highlights()),
                    channels(d.low_range()),
                    channels(d.high_range()),
                ]
            }),
        }
    }

    /// Everything is converted before `image` changes, because these strings may borrow from it.
    pub(crate) unsafe fn apply(&self, image: &mut core::ImageSpec) -> Result<(), Error> {
        let text = |s: af_str| unsafe { s.text() };
        let channels = |c: [f64; 4]| core::DisplayChannels {
            red_gray: c[0],
            green: c[1],
            blue: c[2],
            lightness: c[3],
        };
        let bounds = match self.has_bounds {
            true => Some(range(self.bounds_lo, self.bounds_hi)?),
            false => None,
        };
        let color_space = af_color_space::core_opt(self.color_space)?;
        let pixel_storage = af_pixel_storage::core_opt(self.pixel_storage)?;
        let orientation = text(self.orientation)?.map(core::Orientation::classify);
        let image_type = text(self.image_type)?.map(core::ImageType::classify);
        let id = text(self.id)?.map(Into::into);
        let uuid = text(self.uuid)?.map(Into::into);
        let cfa_name = text(self.cfa_name)?;
        let cfa = text(self.cfa_pattern)?.map(|pattern| {
            let cfa = core::Cfa::new(pattern, self.cfa_width, self.cfa_height);
            match cfa_name {
                Some(name) => cfa.with_name(name),
                None => cfa,
            }
        });
        let resolution = match self.has_resolution {
            true => Some(core::Resolution::new(
                self.resolution_horizontal,
                self.resolution_vertical,
                core::ResolutionUnit::classify(unsafe { self.resolution_unit.required() }?),
            )),
            false => None,
        };
        let d = self.display_function;
        let display_function = self.has_display_function.then(|| {
            core::DisplayFunction::default()
                .with_midtones(channels(d[0]))
                .with_shadows(channels(d[1]))
                .with_highlights(channels(d[2]))
                .with_low_range(channels(d[3]))
                .with_high_range(channels(d[4]))
        });
        image.bounds = bounds;
        image.color_space = color_space;
        image.pixel_storage = pixel_storage;
        image.offset = self.has_offset.then_some(self.offset);
        image.orientation = orientation;
        image.image_type = image_type;
        image.id = id;
        image.uuid = uuid;
        image.cfa = cfa;
        image.resolution = resolution;
        image.display_function = display_function;
        Ok(())
    }
}
