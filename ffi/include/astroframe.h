// The rules every function follows:
//
// - **Version**: check `af_abi_version() == AF_ABI_VERSION` before any other call, since the
//   library that is loaded may not be the one this header came from. The C++ wrapper does it
//   itself.
// - **Handles** (`af_reader`, `af_plan`, ...) are opaque. One given through an `out` parameter, or
//   returned by a `_new` or `_clone` function, belongs to the caller, who frees it exactly once with
//   its `_free`, also after a call that spends it. Any other returned handle, and one passed to a
//   callback, is borrowed and is never freed. A `_free` function ignores null.
// - **Borrowing**: a borrowed handle, an `af_str`, an `af_samples` and every struct that holds one
//   are valid until the handle they were read from is freed or changed, or, in a callback, until it
//   returns. A string is UTF-8, is not NUL-terminated, and a null `data` means absent. A
//   path may be any bytes on Unix.
// - **Errors**: a fallible function returns an `af_status` and, when `error` is not null, stores an
//   `af_error` there that the caller frees. On failure the other `out` parameters are left as they
//   were, and on success `error` is, so set both to null first. A null required argument is
//   `AF_STATUS_INVALID_REQUEST`. A function that returns no status aborts the process on a null
//   handle, and a function that returns `bool` gives false when there is nothing to store or nowhere
//   to store it.
// - **Enums** cross as `uint32_t`. 0 means absent, or a value this ABI does not know, except where an
//   enum defines it. Open-ended names (a property type, an image type, an orientation) cross as
//   their text.
// - **Buffers** the library fills are initialized by the caller, aligned for their type, and overlap
//   no other argument.
// - **Callbacks** must not unwind into the library, and must not use the handle whose call they run
//   in. They run on the thread that makes the call. A `destroy` runs once, when the library drops the
//   context, also when the call it was passed to fails.
// - **Threads**: a handle may move between threads, its contexts with it, and is never used from two
//   at once. The exception is `af_options`: `af_options_plan` may run concurrently if the converters
//   allow it.

#ifndef ASTROFRAME_H
#define ASTROFRAME_H

/* Generated from ffi/src by `cargo run --example generate_header`. Do not edit. */

#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

// The version of the binary interface this header declares. A program compiled against one
// version must not call a library of another: struct layouts may differ.
//
// It is raised by any change a compiled caller could notice: to a struct's fields, a function's
// signature or an enumerator's value, or the removal of any of them. A new field is such a change,
// since it moves others or grows the struct. An added function, type or enumerator is not.
#define AF_ABI_VERSION 1

// The class of an error. 2 to 5 describe the file or the image: a batch skips it and goes on.
enum af_status
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_STATUS_OK = 0,
  // The source or sink failed.
  AF_STATUS_IO = 1,
  AF_STATUS_MALFORMED = 2,
  AF_STATUS_UNSUPPORTED = 3,
  AF_STATUS_CHECKSUM_MISMATCH = 4,
  AF_STATUS_LIMIT_EXCEEDED = 5,
  // The caller asked for something impossible.
  AF_STATUS_INVALID_REQUEST = 6,
  // A panic was caught at the boundary: a bug in the library.
  AF_STATUS_PANIC = 7,
  // An error class this ABI does not know.
  AF_STATUS_OTHER = 8,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_status af_status;
#else
typedef uint32_t af_status;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_format
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_FORMAT_FITS = 1,
  AF_FORMAT_XISF = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_format af_format;
#else
typedef uint32_t af_format;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_sample_format
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_SAMPLE_FORMAT_U8 = 1,
  AF_SAMPLE_FORMAT_U16 = 2,
  AF_SAMPLE_FORMAT_U32 = 3,
  AF_SAMPLE_FORMAT_U64 = 4,
  AF_SAMPLE_FORMAT_I16 = 5,
  AF_SAMPLE_FORMAT_I32 = 6,
  AF_SAMPLE_FORMAT_I64 = 7,
  AF_SAMPLE_FORMAT_F32 = 8,
  AF_SAMPLE_FORMAT_F64 = 9,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_sample_format af_sample_format;
#else
typedef uint32_t af_sample_format;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_color_space
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_COLOR_SPACE_GRAY = 1,
  AF_COLOR_SPACE_RGB = 2,
  AF_COLOR_SPACE_CIE_LAB = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_color_space af_color_space;
#else
typedef uint32_t af_color_space;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_pixel_storage
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_PIXEL_STORAGE_PLANAR = 1,
  AF_PIXEL_STORAGE_NORMAL = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_pixel_storage af_pixel_storage;
#else
typedef uint32_t af_pixel_storage;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// Where the range in `af_image_attributes` comes from. The first two have no range.
enum af_bounds_state
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_BOUNDS_STATE_NO_FORMAT_DEFAULT = 1,
  AF_BOUNDS_STATE_INVALID_DECLARED = 2,
  AF_BOUNDS_STATE_FORMAT_DEFAULT = 3,
  AF_BOUNDS_STATE_DECLARED = 4,
  AF_BOUNDS_STATE_CALLER_SUPPLIED = 5,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_bounds_state af_bounds_state;
#else
typedef uint32_t af_bounds_state;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_granularity
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_GRANULARITY_ROWS = 1,
  AF_GRANULARITY_BLOCK = 2,
  AF_GRANULARITY_WHOLE_IMAGE = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_granularity af_granularity;
#else
typedef uint32_t af_granularity;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// Where a file states a keyword.
enum af_keyword_origin
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_KEYWORD_ORIGIN_IMAGE = 1,
  AF_KEYWORD_ORIGIN_PRIMARY_HEADER = 2,
  AF_KEYWORD_ORIGIN_REFERENCE = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_keyword_origin af_keyword_origin;
#else
typedef uint32_t af_keyword_origin;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// How a keyword's value was written.
enum af_value_kind
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_VALUE_KIND_CHARACTER_STRING = 1,
  // A number, a logical, or anything else that is not quoted.
  AF_VALUE_KIND_OTHER = 2,
  AF_VALUE_KIND_COMMENTARY = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_value_kind af_value_kind;
#else
typedef uint32_t af_value_kind;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// Whether a property belongs to the file or to one image.
enum af_property_scope
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_PROPERTY_SCOPE_IMAGE = 1,
  AF_PROPERTY_SCOPE_METADATA = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_property_scope af_property_scope;
#else
typedef uint32_t af_property_scope;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// Which of an `af_property`'s value fields are set.
enum af_property_value_kind
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_PROPERTY_VALUE_KIND_TEXT = 1,
  // A block described and not fetched.
  AF_PROPERTY_VALUE_KIND_BLOCK = 2,
  // A block's bytes.
  AF_PROPERTY_VALUE_KIND_BYTES = 3,
  AF_PROPERTY_VALUE_KIND_UNAVAILABLE_EXTERNAL = 4,
  AF_PROPERTY_VALUE_KIND_UNAVAILABLE_INVALID = 5,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_property_value_kind af_property_value_kind;
#else
typedef uint32_t af_property_value_kind;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// The shape of a block value.
enum af_dimensions
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_DIMENSIONS_UNSPECIFIED = 0,
  AF_DIMENSIONS_VECTOR = 1,
  AF_DIMENSIONS_MATRIX = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_dimensions af_dimensions;
#else
typedef uint32_t af_dimensions;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_byte_order
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_BYTE_ORDER_LITTLE = 1,
  AF_BYTE_ORDER_BIG = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_byte_order af_byte_order;
#else
typedef uint32_t af_byte_order;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_equal_length_subblocks
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_EQUAL_LENGTH_SUBBLOCKS_UNCOMPRESSED = 1,
  AF_EQUAL_LENGTH_SUBBLOCKS_TRY_DECOMPRESS = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_equal_length_subblocks af_equal_length_subblocks;
#else
typedef uint32_t af_equal_length_subblocks;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// The order the writer is given the samples of several channels in.
enum af_feed_order
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_FEED_ORDER_PLANAR = 1,
  AF_FEED_ORDER_ROW_INTERLEAVED = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_feed_order af_feed_order;
#else
typedef uint32_t af_feed_order;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_conformance
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_CONFORMANCE_STRICT = 1,
  AF_CONFORMANCE_LENIENT = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_conformance af_conformance;
#else
typedef uint32_t af_conformance;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_codec
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_CODEC_ZLIB = 1,
  AF_CODEC_LZ4 = 2,
  AF_CODEC_ZSTD = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_codec af_codec;
#else
typedef uint32_t af_codec;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_checksum
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_CHECKSUM_SHA1 = 1,
  AF_CHECKSUM_SHA256 = 2,
  AF_CHECKSUM_SHA512 = 3,
  AF_CHECKSUM_SHA3_256 = 4,
  AF_CHECKSUM_SHA3_512 = 5,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_checksum af_checksum;
#else
typedef uint32_t af_checksum;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_block_location
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_BLOCK_LOCATION_ATTACHMENT = 1,
  AF_BLOCK_LOCATION_EMBEDDED_BASE64 = 2,
  AF_BLOCK_LOCATION_EMBEDDED_BASE16 = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_block_location af_block_location;
#else
typedef uint32_t af_block_location;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_fits_layout
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_FITS_LAYOUT_DERIVED = 1,
  AF_FITS_LAYOUT_PRIMARY_IMAGE = 2,
  AF_FITS_LAYOUT_EXTENSIONS = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_fits_layout af_fits_layout;
#else
typedef uint32_t af_fits_layout;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_fits_string_padding
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_FITS_STRING_PADDING_EIGHT = 1,
  AF_FITS_STRING_PADDING_NATURAL = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_fits_string_padding af_fits_string_padding;
#else
typedef uint32_t af_fits_string_padding;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// How a compressed block is cut.
enum af_subblocks
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_SUBBLOCKS_AUTO = 0,
  AF_SUBBLOCKS_WHOLE = 1,
  // `subblock_bytes` each.
  AF_SUBBLOCKS_BYTES = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_subblocks af_subblocks;
#else
typedef uint32_t af_subblocks;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// What a write does to the subject of a finding.
enum af_effect
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_EFFECT_REFUSED = 1,
  AF_EFFECT_NOT_WRITTEN = 2,
  AF_EFFECT_ALTERED = 3,
  AF_EFFECT_CONVERTED = 4,
  AF_EFFECT_NON_CONFORMING = 5,
  AF_EFFECT_NOTE = 6,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_effect af_effect;
#else
typedef uint32_t af_effect;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// Why a write has that effect.
enum af_cause
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_CAUSE_INVALID = 1,
  AF_CAUSE_TARGET_FORMAT = 2,
  AF_CAUSE_CONFORMANCE = 3,
  AF_CAUSE_WRITER_OWNED = 4,
  AF_CAUSE_BUILD = 5,
  AF_CAUSE_VALUE_UNAVAILABLE = 6,
  AF_CAUSE_READER_LIMITS = 7,
  AF_CAUSE_CONVERTER = 8,
  AF_CAUSE_DECLINED = 9,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_cause af_cause;
#else
typedef uint32_t af_cause;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// How a converter changed the subject.
enum af_change
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_CHANGE_REMOVED = 1,
  AF_CHANGE_ADDED = 2,
  AF_CHANGE_REPLACED = 3,
  AF_CHANGE_REORDERED = 4,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_change af_change;
#else
typedef uint32_t af_change;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// What a finding is about.
enum af_subject
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_SUBJECT_SAMPLES = 1,
  // Named by `subject_name`.
  AF_SUBJECT_ATTRIBUTE = 2,
  // Held in `keyword`.
  AF_SUBJECT_KEYWORD = 3,
  // Held in `property`.
  AF_SUBJECT_PROPERTY = 4,
  AF_SUBJECT_KEYWORDS = 5,
  AF_SUBJECT_PROPERTIES = 6,
  // Named by `subject_name`.
  AF_SUBJECT_SETTING = 7,
  AF_SUBJECT_DOCUMENT = 8,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_subject af_subject;
#else
typedef uint32_t af_subject;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_sink_kind
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_SINK_KIND_SEQUENTIAL = 1,
  AF_SINK_KIND_SEEKABLE = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_sink_kind af_sink_kind;
#else
typedef uint32_t af_sink_kind;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

enum af_supply
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  // A whole image per call.
  AF_SUPPLY_WHOLE = 1,
  AF_SUPPLY_RUNS = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_supply af_supply;
#else
typedef uint32_t af_supply;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// What the writer holds in memory at most.
enum af_residency_kind
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  AF_RESIDENCY_KIND_STREAMING = 1,
  AF_RESIDENCY_KIND_IMAGE = 2,
  AF_RESIDENCY_KIND_UNIT = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_residency_kind af_residency_kind;
#else
typedef uint32_t af_residency_kind;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// The library's sample converters.
enum af_builtin_converter
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  // Integers to `f32` in 0..1.
  AF_BUILTIN_CONVERTER_NORMALIZE = 1,
  AF_BUILTIN_CONVERTER_PHYSICAL_F32 = 2,
  AF_BUILTIN_CONVERTER_PHYSICAL_F64 = 3,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_builtin_converter af_builtin_converter;
#else
typedef uint32_t af_builtin_converter;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// How `af_plan_open_file` opens the file.
enum af_open_flags
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : uint32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  // Fail when the file exists, where 0 replaces it.
  AF_OPEN_FLAGS_CREATE_NEW = 1,
  // `af_writer_finish` returns once the file is on the disk.
  AF_OPEN_FLAGS_SYNC = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum af_open_flags af_open_flags;
#else
typedef uint32_t af_open_flags;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

// A property block's bytes.
typedef struct af_block af_block;

// What a sample converter answers for one image. Untouched, it means unchanged.
typedef struct af_conversion af_conversion;

// The images to write and the metadata they share.
typedef struct af_document af_document;

// An error's status, message and operating system code.
typedef struct af_error af_error;

// What a file says about one image.
typedef struct af_header af_header;

// One image of a document.
typedef struct af_image af_image;

// Maps native samples to 0..1, bit for bit as `af_reader_read_image_into` does.
typedef struct af_normalizer af_normalizer;

// Settings and converters, for any number of plans.
typedef struct af_options af_options;

// What a write will do, decided before anything is written. Spent by `af_plan_open_file`,
// `af_plan_open_sink` and a failed `af_plan_require_lossless`.
typedef struct af_plan af_plan;

// Reads one file or stream, image by image.
typedef struct af_reader af_reader;

// What a write does, or did, to a document.
typedef struct af_report af_report;

// Text the library allocated for the caller.
typedef struct af_string af_string;

// Writes one file. Spent by `af_writer_finish`.
typedef struct af_writer af_writer;

// `physical = bscale * raw + bzero`. `present` is false where the format has no such concept.
typedef struct af_scaling {
  bool present;
  double bscale;
  double bzero;
} af_scaling;

// UTF-8 text: borrowed, not NUL-terminated. A null `data` means absent.
typedef struct af_str {
  const uint8_t *data;
  size_t len;
} af_str;

// What an image states about itself, as a header reports it and a document holds it. Zero
// the struct to state nothing.
typedef struct af_image_attributes {
  bool has_bounds;
  double bounds_lo;
  double bounds_hi;
  // `af_color_space`.
  uint32_t color_space;
  // `af_pixel_storage`.
  uint32_t pixel_storage;
  bool has_offset;
  double offset;
  struct af_str orientation;
  struct af_str image_type;
  struct af_str id;
  struct af_str uuid;
  // The CFA pattern, absent when the image states none.
  struct af_str cfa_pattern;
  uint32_t cfa_width;
  uint32_t cfa_height;
  struct af_str cfa_name;
  bool has_resolution;
  double resolution_horizontal;
  double resolution_vertical;
  struct af_str resolution_unit;
  bool has_display_function;
  // Midtones, shadows, highlights, low range, high range; each red/gray, green, blue,
  // lightness.
  double display_function[5][4];
} af_image_attributes;

// What an image is, apart from its keywords and properties.
typedef struct af_image_info {
  uint32_t width;
  uint32_t height;
  uint32_t channels;
  // `af_sample_format`.
  uint32_t sample_format;
  size_t sample_count;
  struct af_scaling scaling;
  // `af_feed_order`.
  uint32_t feed_order;
  struct af_image_attributes attributes;
} af_image_info;

// A FITS keyword. For a commentary keyword the text is `comment`.
typedef struct af_keyword {
  struct af_str name;
  struct af_str value;
  struct af_str comment;
  // `af_value_kind`.
  uint32_t kind;
  // `af_keyword_origin`. Not read when a keyword is inserted.
  uint32_t origin;
} af_keyword;

// An XISF property. `kind` says which of the value fields hold something.
typedef struct af_property {
  struct af_str id;
  // The XISF type name, such as `Float64` or `F64Matrix`.
  struct af_str type_name;
  // `af_property_value_kind`.
  uint32_t kind;
  // `TEXT`: the value.
  struct af_str text;
  // `BYTES`: the value, in `byte_order`.
  const uint8_t *bytes;
  size_t bytes_len;
  // `BLOCK` and `BYTES`: `af_dimensions`.
  uint32_t dimensions;
  // A vector's length or a matrix's rows.
  uint64_t rows;
  // A matrix's columns.
  uint64_t columns;
  // `BLOCK` and `BYTES`: `af_byte_order`.
  uint32_t byte_order;
  // `BLOCK`: the offset of an attached block.
  bool has_position;
  uint64_t position;
  struct af_str format;
  struct af_str comment;
  // `af_property_scope`. Not read when a property is inserted.
  uint32_t scope;
} af_property;

// Every cap the library enforces. Start from `af_limits_default`.
typedef struct af_limits {
  uint64_t xml_header_bytes;
  uint32_t xml_depth;
  uint64_t xml_elements;
  uint32_t subblock_count;
  uint32_t attributes_per_element;
  uint64_t attribute_value_bytes;
  uint64_t keyword_value_bytes;
  uint64_t stored_block_multiple;
  uint64_t stored_block_floor_bytes;
  uint64_t zstd_window_bytes;
  uint64_t property_block_bytes;
  uint64_t property_blocks_total_bytes;
  uint64_t fits_header_bytes;
  uint32_t fits_header_cards;
  uint32_t hdus_per_advance;
  uint64_t total_samples;
  uint64_t decoded_output_bytes;
  uint64_t materialized_bytes;
  uint64_t skipped_block_bytes;
  uint32_t images_per_source;
} af_limits;

// How a file is read. Start from `af_decode_options_default`.
typedef struct af_decode_options {
  struct af_limits limits;
  // `af_equal_length_subblocks`.
  uint32_t equal_length_subblocks;
} af_decode_options;

// A byte source. Every function returns a negated `errno` on failure.
typedef struct af_source {
  void *context;
  // Read up to `len` bytes and return how many, 0 at the end.
  int64_t (*read)(void *context, uint8_t *buffer, size_t len);
  // Seek as `fseek` does (`whence` is 0 for the start, 1 for the position, 2 for the end) and
  // return the position. Null for a forward-only source.
  int64_t (*seek)(void *context, int64_t offset, int32_t whence);
  // May be null.
  void (*destroy)(void *context);
} af_source;

// A run of native samples: `len` samples of an `af_sample_format`, aligned for its type.
typedef struct af_samples {
  uint32_t format;
  const void *data;
  size_t len;
} af_samples;

// A run of an image's native samples.
typedef struct af_chunk {
  uint32_t channel;
  // Where the run starts in the whole image's buffer.
  size_t offset;
  // Valid until the next call on the reader.
  struct af_samples samples;
} af_chunk;

typedef struct af_header_info {
  // `af_format`.
  uint32_t format;
  // 0 when the header does not settle it, as for the next three.
  uint32_t width;
  uint32_t height;
  uint32_t channels;
  // `af_sample_format`.
  uint32_t sample_format;
  // `af_bounds_state`. The range itself is in `attributes`.
  uint32_t bounds_state;
  // `CALLER_SUPPLIED`: what the file had declared.
  struct af_str bounds_declared;
  struct af_scaling scaling;
  // FITS `ROWORDER`, absent when unspecified.
  struct af_str row_order;
  bool has_channel_index;
  uint32_t channel_index;
  // `af_granularity`.
  uint32_t granularity;
  // `BLOCK`: how many pieces the image arrives in.
  uint32_t subblocks;
  // Why this image cannot be decoded, as an `af_status`, or 0 when it can.
  uint32_t declined;
  struct af_str decline_reason;
  struct af_image_attributes attributes;
} af_header_info;

// How the pixel blocks of an XISF file are compressed.
typedef struct af_compression {
  // `af_codec`, 0 for none.
  uint32_t codec;
  bool shuffle;
  // False for the codec's default level.
  bool has_level;
  int32_t level;
  // `af_subblocks`.
  uint32_t subblocks;
  uint32_t subblock_bytes;
} af_compression;

// How a file is written. Start from `af_write_settings_default`.
typedef struct af_write_settings {
  // `af_format`.
  uint32_t format;
  // `af_conformance`.
  uint32_t conformance;
  struct af_limits limits;
  struct af_compression compression;
  // `af_checksum`, 0 for none.
  uint32_t checksum;
  // `af_byte_order`.
  uint32_t byte_order;
  // `af_block_location`.
  uint32_t location;
  uint16_t block_alignment;
  uint16_t max_inline_block_bytes;
  // Absent for the library's name.
  struct af_str creator_application;
  struct af_str creator_os;
  // False has the writer read the clock.
  bool has_creation_time;
  // Seconds since 1970-01-01 UTC.
  int64_t creation_time_seconds;
  uint32_t creation_time_nanoseconds;
  // `af_fits_layout`.
  uint32_t fits_layout;
  // `af_fits_string_padding`.
  uint32_t fits_string_padding;
  bool fits_checksum;
} af_write_settings;

// Edits the plan's own copy of a document for a target `af_format`.
typedef void (*af_convert_metadata)(void *context, struct af_document *document, uint32_t target);

// Answers for one image, through the `af_conversion_` functions.
typedef void (*af_prepare_conversion)(void *context,
                                      const struct af_image *image,
                                      uint32_t target,
                                      struct af_conversion *answer);

// Converts one sample. Called once per sample, from the writing thread.
typedef void (*af_map_sample)(void *context, const void *input, void *output);

// What a report says as a whole.
typedef struct af_report_info {
  // `af_format`.
  uint32_t target;
  bool is_refused;
  bool samples_lossless;
  bool metadata_lossless;
  bool is_lossless;
  bool is_verbatim;
  bool is_conforming;
  // Once the writer has finished.
  bool has_bytes_written;
  uint64_t bytes_written;
  size_t finding_count;
  size_t image_count;
} af_report_info;

typedef struct af_finding {
  // False for a finding on the document.
  bool has_image;
  size_t image;
  // `af_subject`.
  uint32_t subject;
  struct af_str subject_name;
  struct af_keyword keyword;
  struct af_property property;
  // The item's index in its list.
  bool has_position;
  size_t position;
  // `af_effect`.
  uint32_t effect;
  // `af_cause`, 0 for none.
  uint32_t cause;
  // `af_change`, 0 for none.
  uint32_t change;
  struct af_str converter;
  struct af_str detail;
} af_finding;

typedef struct af_image_report {
  // `af_sample_format`, as are the next two.
  uint32_t supplied_format;
  uint32_t written_format;
  uint32_t stored_format;
  struct af_scaling scaling;
  bool unsigned_offset;
  struct af_compression compression;
  bool has_stored_bytes;
  uint64_t stored_bytes;
} af_image_report;

// A run of samples on its way to the file.
typedef struct af_run {
  size_t image;
  uint32_t channel;
  // Where the run starts in the whole image.
  size_t offset;
  // Valid during the call.
  struct af_samples samples;
} af_run;

// Shown every run as supplied and as converted. Either function may be null.
typedef struct af_observer {
  void *context;
  void (*before_conversion)(void *context, const struct af_run *run);
  void (*after_conversion)(void *context, const struct af_run *run);
  // May be null.
  void (*destroy)(void *context);
} af_observer;

// A byte sink. Every function returns a negated `errno` on failure.
typedef struct af_sink {
  void *context;
  // Write up to `len` bytes and return how many, at least 1.
  int64_t (*write)(void *context, const uint8_t *buffer, size_t len);
  // Return 0. May be null.
  int64_t (*flush)(void *context);
  // As in `af_source`. Null for a forward-only sink.
  int64_t (*seek)(void *context, int64_t offset, int32_t whence);
  // May be null.
  void (*destroy)(void *context);
} af_sink;

#ifdef __cplusplus
extern "C" {
#endif // __cplusplus

// An empty document, which the caller owns.
struct af_document *af_document_new(void);

// A copy, which the caller owns.
struct af_document *af_document_clone(const struct af_document *document);

void af_document_free(struct af_document *document);

// Append the image a header describes, with its metadata. A declined header is refused with
// the class and reason of its decline.
af_status af_document_push_header(struct af_document *document,
                                  const struct af_header *header,
                                  struct af_error **error);

// Append an image that states nothing but its shape and `af_sample_format`.
af_status af_document_push_image(struct af_document *document,
                                 uint32_t width,
                                 uint32_t height,
                                 uint32_t channels,
                                 uint32_t sample_format,
                                 struct af_error **error);

size_t af_document_image_count(const struct af_document *document);

// Image `index`, borrowed until the document changes, or null past the end.
const struct af_image *af_document_image(const struct af_document *document, size_t index);

// Image `index`, to be changed, or null past the end. Borrowed until an image is added.
struct af_image *af_document_image_mut(struct af_document *document, size_t index);

// The strings of the result borrow from the image.
struct af_image_info af_image_get_info(const struct af_image *image);

// Replace every attribute. The strings may borrow from this image.
af_status af_image_set_attributes(struct af_image *image,
                                  const struct af_image_attributes *attributes,
                                  struct af_error **error);

// State that the samples are FITS raw values under `bscale` and `bzero`.
af_status af_image_set_fits_scaling(struct af_image *image,
                                    double bscale,
                                    double bzero,
                                    struct af_error **error);

// State another `af_sample_format` for the samples the writer is given.
af_status af_image_set_sample_format(struct af_image *image,
                                     uint32_t sample_format,
                                     struct af_error **error);

// Choose the `af_feed_order` the writer is given the samples in.
af_status af_image_set_feed_order(struct af_image *image,
                                  uint32_t feed_order,
                                  struct af_error **error);

size_t af_document_keyword_count(const struct af_document *document);

// Keyword `index`, or false past the end.
bool af_document_keyword(const struct af_document *document, size_t index, struct af_keyword *out);

// Insert before `index`, which may be the count.
af_status af_document_insert_keyword(struct af_document *document,
                                     size_t index,
                                     const struct af_keyword *keyword,
                                     struct af_error **error);

// Remove keyword `index`.
af_status af_document_remove_keyword(struct af_document *document,
                                     size_t index,
                                     struct af_error **error);

size_t af_document_property_count(const struct af_document *document);

// Property `index`, or false past the end.
bool af_document_property(const struct af_document *document,
                          size_t index,
                          struct af_property *out);

// Insert a copy before property `index`, or at the end when it is the count.
af_status af_document_insert_property(struct af_document *document,
                                      size_t index,
                                      const struct af_property *property,
                                      struct af_error **error);

// Remove property `index`.
af_status af_document_remove_property(struct af_document *document,
                                      size_t index,
                                      struct af_error **error);

// Replace a property's block description with its bytes. Any other value is left as it is.
af_status af_document_fetch_property(struct af_document *document,
                                     size_t index,
                                     struct af_reader *reader,
                                     struct af_error **error);

// Fetch every block of the list, in the order a forward-only source needs, up to the first
// that fails.
af_status af_document_fetch_properties(struct af_document *document,
                                       struct af_reader *reader,
                                       struct af_error **error);

size_t af_image_keyword_count(const struct af_image *image);

// Keyword `index`, or false past the end.
bool af_image_keyword(const struct af_image *image, size_t index, struct af_keyword *out);

// Insert a copy before keyword `index`, or at the end when it is the count.
af_status af_image_insert_keyword(struct af_image *image,
                                  size_t index,
                                  const struct af_keyword *keyword,
                                  struct af_error **error);

// Remove keyword `index`.
af_status af_image_remove_keyword(struct af_image *image, size_t index, struct af_error **error);

size_t af_image_property_count(const struct af_image *image);

// Property `index`, or false past the end.
bool af_image_property(const struct af_image *image, size_t index, struct af_property *out);

// Insert a copy before property `index`, or at the end when it is the count.
af_status af_image_insert_property(struct af_image *image,
                                   size_t index,
                                   const struct af_property *property,
                                   struct af_error **error);

// Remove property `index`.
af_status af_image_remove_property(struct af_image *image, size_t index, struct af_error **error);

// As `af_document_fetch_property`, for the image's list.
af_status af_image_fetch_property(struct af_image *image,
                                  size_t index,
                                  struct af_reader *reader,
                                  struct af_error **error);

// As `af_document_fetch_properties`, for the image's list.
af_status af_image_fetch_properties(struct af_image *image,
                                    struct af_reader *reader,
                                    struct af_error **error);

struct af_decode_options af_decode_options_default(void);

// Open a file. A null `options` means the defaults.
af_status af_reader_open(struct af_str path,
                         const struct af_decode_options *options,
                         struct af_reader **out,
                         struct af_error **error);

// Read a caller's source, whose fields are copied.
af_status af_reader_open_source(const struct af_source *source,
                                const struct af_decode_options *options,
                                struct af_reader **out,
                                struct af_error **error);

void af_reader_free(struct af_reader *reader);

// `af_format`.
uint32_t af_reader_format(const struct af_reader *reader);

// Whether an image can be read twice. A source with a `seek` is seekable.
bool af_reader_is_seekable(const struct af_reader *reader);

// Advance to the next image, skipping what is left of this one. `more` is false at the end.
af_status af_reader_next_image(struct af_reader *reader, bool *more, struct af_error **error);

// The current image's header, which stays valid after the reader moves on or is freed.
af_status af_reader_current_header(struct af_reader *reader,
                                   struct af_header **out,
                                   struct af_error **error);

// Override the range samples are normalized from, before any pixel is read.
af_status af_reader_set_bounds(struct af_reader *reader,
                               double lo,
                               double hi,
                               struct af_error **error);

// Decode one channel of the current image alone.
af_status af_reader_select_channel(struct af_reader *reader,
                                   uint32_t channel,
                                   struct af_error **error);

// How many samples a whole-image read delivers.
af_status af_reader_destination_len(struct af_reader *reader, size_t *out, struct af_error **error);

// Decode the image, normalized to 0..1, straight into an initialized buffer of exactly
// `af_reader_destination_len` floats, channel after channel.
af_status af_reader_read_image_into(struct af_reader *reader,
                                    float *destination,
                                    size_t len,
                                    struct af_error **error);

// Decode the image's own samples into an initialized buffer of exactly
// `af_reader_destination_len` samples of the header's `af_sample_format`.
af_status af_reader_read_samples_into(struct af_reader *reader,
                                      uint32_t format,
                                      void *destination,
                                      size_t len,
                                      struct af_error **error);

// Start reading the current image chunk by chunk. Any reader call but `af_reader_next_chunk`,
// `_format` and `_is_seekable` ends the pass.
af_status af_reader_start_chunks(struct af_reader *reader, struct af_error **error);

// The next chunk of the pass. `more` is false, and `chunk` untouched, at the image's end.
af_status af_reader_next_chunk(struct af_reader *reader,
                               struct af_chunk *chunk,
                               bool *more,
                               struct af_error **error);

// Fetch the block of property `index` of a header this reader returned.
af_status af_reader_read_property_block(struct af_reader *reader,
                                        const struct af_header *header,
                                        size_t index,
                                        struct af_block **out,
                                        struct af_error **error);

// The bytes, as an `af_property` with `kind`, the value fields and nothing else set.
struct af_property af_block_view(const struct af_block *block);

void af_block_free(struct af_block *block);

// The current image's normalizer.
af_status af_reader_normalizer(struct af_reader *reader,
                               struct af_normalizer **out,
                               struct af_error **error);

// A normalizer for samples whose physical values span `lo` to `hi`.
af_status af_normalizer_new(struct af_scaling scaling,
                            double lo,
                            double hi,
                            struct af_normalizer **out,
                            struct af_error **error);

// Normalize a run into an initialized buffer of `samples.len` floats, which must not overlap
// `samples`.
af_status af_normalizer_apply(const struct af_normalizer *normalizer,
                              struct af_samples samples,
                              float *destination,
                              struct af_error **error);

// The range samples are normalized from.
af_status af_normalizer_range(const struct af_normalizer *normalizer,
                              double *lo,
                              double *hi,
                              struct af_error **error);

void af_normalizer_free(struct af_normalizer *normalizer);

// The strings of the result borrow from the header.
struct af_header_info af_header_get_info(const struct af_header *header);

size_t af_header_keyword_count(const struct af_header *header);

// Keyword `index`, or false past the end.
bool af_header_keyword(const struct af_header *header, size_t index, struct af_keyword *out);

// The keyword `Header::keyword` finds under `name`, or false.
bool af_header_find_keyword(const struct af_header *header,
                            struct af_str name,
                            struct af_keyword *out);

size_t af_header_property_count(const struct af_header *header);

// Property `index`, or false past the end.
bool af_header_property(const struct af_header *header, size_t index, struct af_property *out);

// The property `Header::property` finds under `id`, or false.
bool af_header_find_property(const struct af_header *header,
                             struct af_str id,
                             struct af_property *out);

void af_header_free(struct af_header *header);

af_status af_error_status(const struct af_error *error);

// What went wrong, borrowed from the error.
struct af_str af_error_message(const struct af_error *error);

// The operating system's code, or 0: `errno`, and on Windows what `GetLastError` gives.
int32_t af_error_os_code(const struct af_error *error);

void af_error_free(struct af_error *error);

// The text, borrowed from the string.
struct af_str af_string_view(const struct af_string *string);

void af_string_free(struct af_string *string);

// The `AF_ABI_VERSION` this library was built with. Compare it with the header's before any
// other call: `af_abi_version() == AF_ABI_VERSION`. Its own signature never changes.
uint32_t af_abi_version(void);

// This library's version.
struct af_str af_version(void);

struct af_limits af_limits_default(void);

// The defaults of a write to an `af_format`.
struct af_write_settings af_write_settings_default(uint32_t format);

// Options with no converter. The strings of `settings` are copied.
af_status af_options_new(const struct af_write_settings *settings,
                         struct af_options **out,
                         struct af_error **error);

void af_options_free(struct af_options *options);

// Attach a metadata converter, whose changes are reported under `name`.
af_status af_options_add_metadata_converter(struct af_options *options,
                                            struct af_str name,
                                            af_convert_metadata convert,
                                            void *context,
                                            void (*destroy)(void *context),
                                            struct af_error **error);

// Attach one of the library's converters, `where_refused` limiting it to images the target
// cannot hold otherwise.
af_status af_options_add_builtin_converter(struct af_options *options,
                                           uint32_t converter,
                                           bool where_refused,
                                           struct af_error **error);

// Attach a sample converter. `where_refused` has it asked only about images the target cannot hold
// as they are.
af_status af_options_add_sample_converter(struct af_options *options,
                                          struct af_str name,
                                          af_prepare_conversion prepare,
                                          void *context,
                                          void (*destroy)(void *context),
                                          bool where_refused,
                                          struct af_error **error);

// Convert every sample from one `af_sample_format` to another with `map`.
af_status af_conversion_map(struct af_conversion *answer,
                            uint32_t input,
                            uint32_t output,
                            af_map_sample map,
                            void *context,
                            void (*destroy)(void *context),
                            struct af_error **error);

// Convert every sample by looking it up in `table`, which is copied: its format is the written
// one, and it holds an entry for each value of `input`, from the least to the greatest. `input`
// is `U8` (256 entries), `U16` or `I16` (65536 entries).
//
// The form for a caller whose functions are slow to call: no call is made while writing.
af_status af_conversion_map_table(struct af_conversion *answer,
                                  uint32_t input,
                                  struct af_samples table,
                                  struct af_error **error);

// State the range of the converted samples, after `af_conversion_map` or
// `af_conversion_map_table`.
af_status af_conversion_set_bounds(struct af_conversion *answer,
                                   double lo,
                                   double hi,
                                   struct af_error **error);

// Refuse the image, for a reason the report gives.
af_status af_conversion_decline(struct af_conversion *answer,
                                struct af_str reason,
                                struct af_error **error);

// Plan a write. Never refused here: a document these options cannot write gives a plan whose
// report says so.
af_status af_options_plan(const struct af_options *options,
                          const struct af_document *document,
                          struct af_plan **out,
                          struct af_error **error);

void af_plan_free(struct af_plan *plan);

// The plan's report, borrowed, or null when the plan is spent.
const struct af_report *af_plan_report(const struct af_plan *plan);

// The document as the converters left it, borrowed, or null when the plan is spent.
const struct af_document *af_plan_document(const struct af_plan *plan);

// Fail unless the write is lossless, with the first loss as the error.
af_status af_plan_require_lossless(struct af_plan *plan, struct af_error **error);

// How much memory the writer would hold, as an `af_residency_kind` and a bound in bytes, for an
// `af_sink_kind` and an `af_supply`.
af_status af_plan_residency(const struct af_plan *plan,
                            uint32_t sink,
                            uint32_t supply,
                            uint32_t *kind,
                            uint64_t *bytes,
                            struct af_error **error);

// `bytes_written` is set in the report `af_writer_finish` gives.
struct af_report_info af_report_get_info(const struct af_report *report);

// A copy, which the caller owns.
struct af_report *af_report_clone(const struct af_report *report);

// Free a report the caller owns: one from `af_writer_finish` or `af_report_clone`.
void af_report_free(struct af_report *report);

// Finding `index`, or false past the end.
bool af_report_finding(const struct af_report *report, size_t index, struct af_finding *out);

// Finding `index` as the one line the library prints for it. The caller frees it.
af_status af_report_finding_text(const struct af_report *report,
                                 size_t index,
                                 struct af_string **out,
                                 struct af_error **error);

// Image `index` of the report, or false past the end.
bool af_report_image(const struct af_report *report, size_t index, struct af_image_report *out);

// Open a file for the plan, which is spent. `flags` combines `af_open_flags`, `observer` may be
// null. A refused plan creates nothing.
af_status af_plan_open_file(struct af_plan *plan,
                            struct af_str path,
                            uint32_t flags,
                            const struct af_observer *observer,
                            struct af_writer **out,
                            struct af_error **error);

// Write the plan to a caller's sink, whose fields are copied. The plan is spent.
af_status af_plan_open_sink(struct af_plan *plan,
                            const struct af_sink *sink,
                            const struct af_observer *observer,
                            struct af_writer **out,
                            struct af_error **error);

// Write the current image whole.
af_status af_writer_write_image(struct af_writer *writer,
                                struct af_samples samples,
                                struct af_error **error);

// Write the current image's next run, which must start at `offset`. The last run completes the
// image and the next begins.
af_status af_writer_write_at(struct af_writer *writer,
                             size_t offset,
                             struct af_samples samples,
                             struct af_error **error);

// The current image's index, or false when every image is complete or the writer is finished.
bool af_writer_image_index(const struct af_writer *writer, size_t *index);

// How many samples the current image still needs.
size_t af_writer_remaining(const struct af_writer *writer);

// The report so far, borrowed, or null when the writer is finished.
const struct af_report *af_writer_report(const struct af_writer *writer);

// Complete the file. The writer is spent whether this succeeds or not. `report` may be null.
af_status af_writer_finish(struct af_writer *writer,
                           struct af_report **report,
                           struct af_error **error);

// Free the writer. Unfinished, it leaves an incomplete file behind.
void af_writer_free(struct af_writer *writer);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus

#endif  /* ASTROFRAME_H */
