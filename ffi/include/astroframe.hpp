// C++17 over astroframe.h: handles that free themselves, errors as exceptions, callbacks as
// std::function. Views (string_view, samples, references to parts of a document or a report)
// borrow as the C ones do; astroframe.h says until when. A moved-from object may only be assigned
// to or destroyed.
#ifndef ASTROFRAME_HPP
#define ASTROFRAME_HPP

#include "astroframe.h"

#include <cerrno>
#include <cstdint>
#include <exception>
#include <filesystem>
#include <functional>
#include <iterator>
#include <limits>
#include <memory>
#include <optional>
#include <stdexcept>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <variant>
#include <vector>

namespace astroframe {

// ------------------------------------------------------------------------------ errors, text

inline af_str to_c(std::string_view s) {
    // A non-null pointer, since null means absent.
    return {reinterpret_cast<const std::uint8_t*>(s.data() ? s.data() : ""), s.size()};
}
inline std::string_view text(af_str s) {
    return s.data ? std::string_view(reinterpret_cast<const char*>(s.data), s.len)
                  : std::string_view();
}
inline std::optional<std::string_view> opt(af_str s) {
    return s.data ? std::optional(text(s)) : std::nullopt;
}

class error : public std::runtime_error {
public:
    error(af_status status, int os_code, const std::string& message)
        : std::runtime_error(message), status_(status), os_code_(os_code) {}
    af_status status() const noexcept { return status_; }
    int os_code() const noexcept { return os_code_; }
    bool is_io() const noexcept { return status_ == AF_STATUS_IO; }
    bool is_invalid_request() const noexcept { return status_ == AF_STATUS_INVALID_REQUEST; }
    // The file or the image is at fault: a batch skips it and goes on.
    bool is_skippable() const noexcept {
        return status_ >= AF_STATUS_MALFORMED && status_ <= AF_STATUS_LIMIT_EXCEEDED;
    }

private:
    af_status status_;
    int os_code_;
};

namespace detail {

// An exception thrown in a callback waits here while the library returns, and is rethrown by
// the call that ran the callback. Both happen on one thread.
inline std::exception_ptr& pending() {
    thread_local std::exception_ptr e;
    return e;
}

// Run a callback body so that nothing unwinds into the library. Once one has thrown, the others
// are skipped: a call one of them made would rethrow the exception there, and could lose it.
template <class F, class R>
R shield(R fallback, F&& body) noexcept {
    if (pending()) return fallback;
    try {
        return body();
    } catch (...) {
        pending() = std::current_exception();
        return fallback;
    }
}
template <class F>
void shield(F&& body) noexcept {
    shield(0, [&] {
        body();
        return 0;
    });
}

// Refuse a library whose structs may not be laid out as this header's. Every path into the
// library that does not start from a handle comes through here first.
inline void check_abi() {
    static const std::uint32_t library = af_abi_version();
    if (library != AF_ABI_VERSION)
        throw std::runtime_error("astroframe: compiled against ABI version " +
                                 std::to_string(AF_ABI_VERSION) + ", but the library has version " +
                                 std::to_string(library));
}

// Call a fallible function, whose last argument is `af_error**`.
template <class F, class... A>
void call(F* f, A... args) {
    check_abi();
    af_error* e = nullptr;
    const af_status status = f(args..., &e);
    std::unique_ptr<af_error, decltype(&af_error_free)> owned(e, af_error_free);
    if (pending()) std::rethrow_exception(std::exchange(pending(), nullptr));
    if (status != AF_STATUS_OK)
        throw error(status, af_error_os_code(e), std::string(text(af_error_message(e))));
}

template <class T, void (*Free)(T*)>
struct deleter {
    void operator()(T* p) const noexcept { Free(p); }
};
template <class T, void (*Free)(T*)>
using handle = std::unique_ptr<T, deleter<T, Free>>;

// Call a function that gives a handle through the argument before `af_error**`. A callback that
// threw does not stop the library from giving one, so it is freed on that path too.
template <class H, class F, class... A>
H make(F* f, A... args) {
    typename H::pointer p = nullptr;
    try {
        call(f, args..., &p);
    } catch (...) {
        H(p).reset();
        throw;
    }
    return H(p);
}

// `u8string` gives a `std::string` in C++17 and a `std::u8string` from C++20.
inline std::string utf8(const std::filesystem::path& path) {
    const auto text = path.u8string();
    return std::string(text.begin(), text.end());
}

template <class F>
void destroy(void* p) {
    delete static_cast<F*>(p);
}

}  // namespace detail

// The defaults to start from. These are the C functions behind the ABI check: each returns a
// struct by value, and a library with a larger one would write past the caller's.
inline af_limits default_limits() {
    detail::check_abi();
    return af_limits_default();
}
inline af_decode_options default_decode_options() {
    detail::check_abi();
    return af_decode_options_default();
}
inline af_write_settings default_settings(af_format format) {
    detail::check_abi();
    return af_write_settings_default(format);
}

// The names of two enums that cross as `uint32_t`, "?" for a code this header does not know.
inline const char* format_name(std::uint32_t format) {
    switch (format) {
    case AF_FORMAT_FITS: return "FITS";
    case AF_FORMAT_XISF: return "XISF";
    }
    return "?";
}
inline const char* sample_format_name(std::uint32_t format) {
    switch (format) {
    case AF_SAMPLE_FORMAT_U8: return "U8";
    case AF_SAMPLE_FORMAT_U16: return "U16";
    case AF_SAMPLE_FORMAT_U32: return "U32";
    case AF_SAMPLE_FORMAT_U64: return "U64";
    case AF_SAMPLE_FORMAT_I16: return "I16";
    case AF_SAMPLE_FORMAT_I32: return "I32";
    case AF_SAMPLE_FORMAT_I64: return "I64";
    case AF_SAMPLE_FORMAT_F32: return "F32";
    case AF_SAMPLE_FORMAT_F64: return "F64";
    }
    return "?";
}

// ---------------------------------------------------------------------------------- samples

template <class T> constexpr std::uint32_t format_of() {
    if constexpr (std::is_same_v<T, std::uint8_t>) return AF_SAMPLE_FORMAT_U8;
    else if constexpr (std::is_same_v<T, std::uint16_t>) return AF_SAMPLE_FORMAT_U16;
    else if constexpr (std::is_same_v<T, std::uint32_t>) return AF_SAMPLE_FORMAT_U32;
    else if constexpr (std::is_same_v<T, std::uint64_t>) return AF_SAMPLE_FORMAT_U64;
    else if constexpr (std::is_same_v<T, std::int16_t>) return AF_SAMPLE_FORMAT_I16;
    else if constexpr (std::is_same_v<T, std::int32_t>) return AF_SAMPLE_FORMAT_I32;
    else if constexpr (std::is_same_v<T, std::int64_t>) return AF_SAMPLE_FORMAT_I64;
    else if constexpr (std::is_same_v<T, float>) return AF_SAMPLE_FORMAT_F32;
    else if constexpr (std::is_same_v<T, double>) return AF_SAMPLE_FORMAT_F64;
    else static_assert(!sizeof(T), "not a sample type");
}

// An image's samples in whichever of the nine types they have, for `std::visit`.
using any_samples =
    std::variant<std::vector<std::uint8_t>, std::vector<std::uint16_t>, std::vector<std::uint32_t>,
                 std::vector<std::uint64_t>, std::vector<std::int16_t>, std::vector<std::int32_t>,
                 std::vector<std::int64_t>, std::vector<float>, std::vector<double>>;

// A borrowed run of samples of one of the nine types.
struct samples : af_samples {
    samples(af_samples s) : af_samples(s) {}
    template <class T> samples(const T* data, std::size_t n)
        : af_samples{format_of<T>(), data, n} {}
    template <class T> samples(const std::vector<T>& v) : samples(v.data(), v.size()) {}
    samples(const any_samples& v)
        : samples(std::visit([](const auto& typed) { return samples(typed); }, v)) {}

    // The samples as `T`, or null when they are of another type.
    template <class T> const T* as() const {
        return format == format_of<T>() ? static_cast<const T*>(data) : nullptr;
    }
    // Call `f(const T*, len)` with the type the samples have.
    template <class F> auto visit(F&& f) const {
        switch (format) {
        case AF_SAMPLE_FORMAT_U8: return f(static_cast<const std::uint8_t*>(data), len);
        case AF_SAMPLE_FORMAT_U16: return f(static_cast<const std::uint16_t*>(data), len);
        case AF_SAMPLE_FORMAT_U32: return f(static_cast<const std::uint32_t*>(data), len);
        case AF_SAMPLE_FORMAT_U64: return f(static_cast<const std::uint64_t*>(data), len);
        case AF_SAMPLE_FORMAT_I16: return f(static_cast<const std::int16_t*>(data), len);
        case AF_SAMPLE_FORMAT_I32: return f(static_cast<const std::int32_t*>(data), len);
        case AF_SAMPLE_FORMAT_I64: return f(static_cast<const std::int64_t*>(data), len);
        case AF_SAMPLE_FORMAT_F32: return f(static_cast<const float*>(data), len);
        case AF_SAMPLE_FORMAT_F64: return f(static_cast<const double*>(data), len);
        }
        throw std::logic_error("samples of an unknown format");
    }
};

// The bytes one sample of an `af_sample_format` takes.
inline std::size_t sample_size(std::uint32_t format) {
    return samples(af_samples{format, nullptr, 0}).visit([](auto* typed, std::size_t) {
        return sizeof *typed;
    });
}

// --------------------------------------------------------------------------------- metadata

// A view: its strings are the caller's or the library's, and must outlive it.
struct keyword : af_keyword {
    keyword() : af_keyword{} {}
    static keyword string(std::string_view name, std::string_view value) {
        return make(name, value, AF_VALUE_KIND_CHARACTER_STRING);
    }
    static keyword literal(std::string_view name, std::string_view value) {
        return make(name, value, AF_VALUE_KIND_OTHER);
    }
    static keyword commentary(std::string_view name, std::string_view text) {
        return make(name, "", AF_VALUE_KIND_COMMENTARY).with_comment(text);
    }
    keyword with_comment(std::string_view c) const {
        keyword k = *this;
        k.comment = to_c(c);
        return k;
    }

private:
    static keyword make(std::string_view name, std::string_view value, std::uint32_t kind) {
        keyword k;
        k.name = to_c(name);
        k.value = to_c(value);
        k.kind = kind;
        return k;
    }
};

// A view, as `keyword` is.
struct property : af_property {
    property() : af_property{} {}
    static property of_text(std::string_view id, std::string_view type, std::string_view value) {
        property p;
        p.id = to_c(id);
        p.type_name = to_c(type);
        p.kind = AF_PROPERTY_VALUE_KIND_TEXT;
        p.text = to_c(value);
        return p;
    }
    bool is_text() const { return kind == AF_PROPERTY_VALUE_KIND_TEXT; }
    bool is_block() const { return kind == AF_PROPERTY_VALUE_KIND_BLOCK; }
};

// A list of keywords or properties of a header, a document or an image: `size`, `[]` and a
// range-for, each item a view.
template <class Item, class C, class Owner, std::size_t (*Count)(const Owner*),
          bool (*Get)(const Owner*, std::size_t, C*)>
class list {
public:
    explicit list(const Owner* owner) : owner_(owner) {}
    std::size_t size() const { return Count(owner_); }
    Item operator[](std::size_t i) const {
        Item item;
        if (!Get(owner_, i, &item)) throw std::out_of_range("astroframe: list index");
        return item;
    }
    class iterator {
    public:
        using iterator_category = std::input_iterator_tag;
        using value_type = Item;
        using difference_type = std::ptrdiff_t;
        // An item is made when asked for, so `->` points into a copy that lives as long.
        struct pointer {
            Item item;
            const Item* operator->() const { return &item; }
        };
        using reference = Item;
        iterator() = default;
        iterator(const Owner* owner, std::size_t i) : owner_(owner), i_(i) {}
        Item operator*() const { return list(owner_)[i_]; }
        pointer operator->() const { return {**this}; }
        iterator& operator++() {
            ++i_;
            return *this;
        }
        iterator operator++(int) {
            iterator old = *this;
            ++i_;
            return old;
        }
        bool operator==(const iterator& o) const { return i_ == o.i_; }
        bool operator!=(const iterator& o) const { return i_ != o.i_; }

    private:
        const Owner* owner_ = nullptr;
        std::size_t i_ = 0;
    };
    iterator begin() const { return {owner_, 0}; }
    iterator end() const { return {owner_, size()}; }

private:
    const Owner* owner_;
};

// ---------------------------------------------------------------------------------- reading

// What it gives borrows from it, so nothing is taken from a temporary:
// `reader.current_header().info()` does not compile.
class header {
public:
    using handle = detail::handle<af_header, af_header_free>;
    explicit header(handle h) : h_(std::move(h)) {}
    const af_header* get() const { return h_.get(); }
    af_header_info info() const& { return af_header_get_info(h_.get()); }
    auto keywords() const& {
        return list<keyword, af_keyword, af_header, af_header_keyword_count, af_header_keyword>(
            h_.get());
    }
    auto properties() const& {
        return list<property, af_property, af_header, af_header_property_count, af_header_property>(
            h_.get());
    }
    std::optional<keyword> find_keyword(std::string_view name) const& {
        keyword k;
        return af_header_find_keyword(h_.get(), to_c(name), &k) ? std::optional(k) : std::nullopt;
    }
    std::optional<property> find_property(std::string_view id) const& {
        property p;
        return af_header_find_property(h_.get(), to_c(id), &p) ? std::optional(p) : std::nullopt;
    }
    void info() && = delete;
    void keywords() && = delete;
    void properties() && = delete;
    void find_keyword(std::string_view name) && = delete;
    void find_property(std::string_view id) && = delete;

private:
    handle h_;
};

// A byte source of the caller's. Report a failure by throwing. Leave `seek` empty for a
// forward-only source.
struct source {
    std::function<std::size_t(std::uint8_t* buffer, std::size_t len)> read;
    std::function<std::uint64_t(std::int64_t offset, int whence)> seek;
};

struct chunk {
    std::uint32_t channel;
    std::size_t offset;
    astroframe::samples samples;
};

class normalizer {
public:
    using handle = detail::handle<af_normalizer, af_normalizer_free>;
    explicit normalizer(handle n) : n_(std::move(n)) {}
    // `out` holds `in.len` floats and does not overlap `in`.
    void operator()(const samples& in, float* out) const {
        detail::call(af_normalizer_apply, n_.get(), static_cast<af_samples>(in), out);
    }
    // The range samples are normalized from, as the least and the greatest value.
    std::pair<double, double> range() const {
        double lo = 0, hi = 0;
        detail::call(af_normalizer_range, n_.get(), &lo, &hi);
        return {lo, hi};
    }
    const af_normalizer* get() const { return n_.get(); }

private:
    handle n_;
};

class reader {
public:
    using handle = detail::handle<af_reader, af_reader_free>;
    explicit reader(const std::filesystem::path& path,
                    const af_decode_options& options = default_decode_options()) {
        const std::string p = detail::utf8(path);
        r_ = detail::make<handle>(af_reader_open, to_c(p), &options);
    }
    explicit reader(source s, const af_decode_options& options = default_decode_options()) {
        const bool seekable = static_cast<bool>(s.seek);
        af_source c{};
        c.context = new source(std::move(s));
        c.destroy = detail::destroy<source>;
        c.read = [](void* ctx, std::uint8_t* buffer, std::size_t len) -> std::int64_t {
            return detail::shield(std::int64_t{-EIO}, [&] {
                return static_cast<std::int64_t>(static_cast<source*>(ctx)->read(buffer, len));
            });
        };
        if (seekable)
            c.seek = [](void* ctx, std::int64_t offset, std::int32_t whence) -> std::int64_t {
                return detail::shield(std::int64_t{-EIO}, [&] {
                    return static_cast<std::int64_t>(
                        static_cast<source*>(ctx)->seek(offset, whence));
                });
            };
        r_ = detail::make<handle>(af_reader_open_source, &c, &options);
    }

    af_reader* get() const { return r_.get(); }
    af_format format() const { return static_cast<af_format>(af_reader_format(r_.get())); }
    bool is_seekable() const { return af_reader_is_seekable(r_.get()); }
    bool next_image() {
        bool more = false;
        detail::call(af_reader_next_image, r_.get(), &more);
        return more;
    }
    header current_header() {
        return header(detail::make<header::handle>(af_reader_current_header, r_.get()));
    }
    void set_bounds(double lo, double hi) { detail::call(af_reader_set_bounds, r_.get(), lo, hi); }
    void select_channel(std::uint32_t c) { detail::call(af_reader_select_channel, r_.get(), c); }
    std::size_t destination_len() {
        std::size_t n = 0;
        detail::call(af_reader_destination_len, r_.get(), &n);
        return n;
    }
    // The whole image, normalized to 0..1.
    std::vector<float> read_image() {
        std::vector<float> v(destination_len());
        read_image_into(v.data(), v.size());
        return v;
    }
    // `len` is exactly `destination_len()`.
    void read_image_into(float* out, std::size_t len) {
        detail::call(af_reader_read_image_into, r_.get(), out, len);
    }
    // The whole image in its own sample type, which must be `T`.
    template <class T> std::vector<T> read_samples() {
        std::vector<T> v(destination_len());
        detail::call(af_reader_read_samples_into, r_.get(), format_of<T>(),
                     static_cast<void*>(v.data()), v.size());
        return v;
    }
    // The whole image in its own sample type, whichever that is.
    any_samples read_samples() {
        destination_len();  // Throws for an image that cannot be decoded, which may have no type.
        const header h = current_header();
        const af_samples shape{h.info().sample_format, nullptr, 0};
        return samples(shape).visit([&](auto* typed, std::size_t) {
            using T = std::remove_const_t<std::remove_pointer_t<decltype(typed)>>;
            return any_samples(read_samples<T>());
        });
    }
    astroframe::normalizer normalizer() {
        return astroframe::normalizer(
            detail::make<astroframe::normalizer::handle>(af_reader_normalizer, r_.get()));
    }
    // The current image chunk by chunk. A chunk is valid during its call. An `f` that returns a
    // `bool` stops the pass with false.
    template <class F> void for_each_chunk(F&& f) {
        detail::call(af_reader_start_chunks, r_.get());
        af_chunk c{};
        for (bool more = true;;) {
            detail::call(af_reader_next_chunk, r_.get(), &c, &more);
            if (!more) return;
            const chunk current{c.channel, c.offset, c.samples};
            if constexpr (std::is_same_v<std::invoke_result_t<F&, const chunk&>, bool>) {
                if (!f(current)) return;
            } else {
                f(current);
            }
        }
    }

private:
    handle r_;
};

// --------------------------------------------------------------------------------- documents

// The lists of a document or an image.
#define ASTROFRAME_LISTS(OWNER)                                                     \
    auto keywords() const {                                                         \
        return list<keyword, af_keyword, af_##OWNER, af_##OWNER##_keyword_count,    \
                    af_##OWNER##_keyword>(get());                                   \
    }                                                                               \
    auto properties() const {                                                       \
        return list<property, af_property, af_##OWNER, af_##OWNER##_property_count, \
                    af_##OWNER##_property>(get());                                  \
    }
#define ASTROFRAME_LIST_EDITS(OWNER)                                                              \
    void insert_keyword(std::size_t at, const af_keyword& k) {                                    \
        detail::call(af_##OWNER##_insert_keyword, get(), at, &k);                                 \
    }                                                                                             \
    void add_keyword(const af_keyword& k) { insert_keyword(keywords().size(), k); }               \
    void remove_keyword(std::size_t at) { detail::call(af_##OWNER##_remove_keyword, get(), at); } \
    void insert_property(std::size_t at, const af_property& p) {                                  \
        detail::call(af_##OWNER##_insert_property, get(), at, &p);                                \
    }                                                                                             \
    void add_property(const af_property& p) { insert_property(properties().size(), p); }          \
    void remove_property(std::size_t at) {                                                        \
        detail::call(af_##OWNER##_remove_property, get(), at);                                    \
    }                                                                                             \
    void fetch_property(std::size_t at, reader& from) {                                           \
        detail::call(af_##OWNER##_fetch_property, get(), at, from.get());                         \
    }                                                                                             \
    void fetch_properties(reader& from) {                                                         \
        detail::call(af_##OWNER##_fetch_properties, get(), from.get());                           \
    }

// An image to read and not to change: what a sample converter is given, until it returns.
class image_view {
public:
    explicit image_view(const af_image* i) : i_(i) {}
    const af_image* get() const { return i_; }
    af_image_info info() const { return af_image_get_info(i_); }
    ASTROFRAME_LISTS(image)

private:
    const af_image* i_;
};

// One image of a document, by its index: it stays good when images are added after it.
class image_ref {
public:
    image_ref(af_document* d, std::size_t index) : d_(d), index_(index) {
        if (index >= af_document_image_count(d)) throw std::out_of_range("astroframe: image index");
    }
    // Borrowed until an image is added, as are the lists below.
    af_image* get() const { return af_document_image_mut(d_, index_); }
    af_image_info info() const { return af_image_get_info(get()); }
    af_image_attributes attributes() const { return info().attributes; }
    void set_attributes(const af_image_attributes& a) {
        detail::call(af_image_set_attributes, get(), &a);
    }
    void set_bounds(double lo, double hi) {
        af_image_attributes a = attributes();
        a.has_bounds = true;
        a.bounds_lo = lo;
        a.bounds_hi = hi;
        set_attributes(a);
    }
    void set_fits_scaling(double bscale, double bzero) {
        detail::call(af_image_set_fits_scaling, get(), bscale, bzero);
    }
    void set_sample_format(af_sample_format f) {
        detail::call(af_image_set_sample_format, get(), static_cast<std::uint32_t>(f));
    }
    void set_feed_order(af_feed_order o) {
        detail::call(af_image_set_feed_order, get(), static_cast<std::uint32_t>(o));
    }
    ASTROFRAME_LISTS(image)
    ASTROFRAME_LIST_EDITS(image)

private:
    af_document* d_;
    std::size_t index_;
};

class document;

// A document, borrowed: what a metadata converter is given. As with a pointer, a const one still
// changes the document.
class document_ref {
public:
    explicit document_ref(af_document* d) : d_(d) {}
    af_document* get() const { return d_; }
    std::size_t image_count() const { return af_document_image_count(d_); }
    image_ref image(std::size_t i) const { return image_ref(d_, i); }
    void push_header(const header& h) { detail::call(af_document_push_header, d_, h.get()); }
    image_ref push_image(std::uint32_t width, std::uint32_t height, std::uint32_t channels,
                         af_sample_format format) {
        detail::call(af_document_push_image, d_, width, height, channels,
                     static_cast<std::uint32_t>(format));
        return image(image_count() - 1);
    }
    ASTROFRAME_LISTS(document)
    ASTROFRAME_LIST_EDITS(document)
    document clone() const;

protected:
    af_document* d_;
};
#undef ASTROFRAME_LISTS
#undef ASTROFRAME_LIST_EDITS

class document : public document_ref {
public:
    document() : document((detail::check_abi(), af_document_new())) {}
    document(document&& o) noexcept
        : document_ref(std::exchange(o.d_, nullptr)), owned_(std::move(o.owned_)) {}
    document& operator=(document&& o) noexcept {
        owned_ = std::move(o.owned_);
        d_ = std::exchange(o.d_, nullptr);
        return *this;
    }

    // A temporary would free the image the reference names.
    image_ref image(std::size_t i) const& { return document_ref::image(i); }
    image_ref push_image(std::uint32_t width, std::uint32_t height, std::uint32_t channels,
                         af_sample_format format) & {
        return document_ref::push_image(width, height, channels, format);
    }
    void image(std::size_t i) && = delete;

private:
    friend class document_ref;
    explicit document(af_document* owned) : document_ref(owned), owned_(owned) {}
    detail::handle<af_document, af_document_free> owned_;
};
inline document document_ref::clone() const { return document(af_document_clone(d_)); }

// ---------------------------------------------------------------------------------- reports

// One finding of a report, and the sentence the library prints for it.
struct finding : af_finding {
    finding() : af_finding{} {}
    std::string sentence;
};

// A report, owned or borrowed from a plan. The strings of its findings borrow from it, so they are
// not taken from a temporary.
class report {
public:
    using handle = detail::handle<af_report, af_report_free>;
    explicit report(handle owned) : owned_(std::move(owned)) {}
    static report borrowed(const af_report* r) {
        if (!r) throw error(AF_STATUS_INVALID_REQUEST, 0, "invalid request: the plan is spent");
        report out(nullptr);
        out.borrowed_ = r;
        return out;
    }
    report clone() const { return report(handle(af_report_clone(get()))); }
    af_report_info info() const { return af_report_get_info(get()); }
    std::vector<finding> findings() const& {
        std::vector<finding> all(info().finding_count);
        for (std::size_t i = 0; i < all.size(); ++i) {
            af_report_finding(get(), i, &all[i]);
            const auto s = detail::make<detail::handle<af_string, af_string_free>>(
                af_report_finding_text, get(), i);
            all[i].sentence = text(af_string_view(s.get()));
        }
        return all;
    }
    void findings() && = delete;
    af_image_report image(std::size_t i) const {
        af_image_report out{};
        if (!af_report_image(get(), i, &out)) throw std::out_of_range("astroframe: image index");
        return out;
    }
    const af_report* get() const { return owned_ ? owned_.get() : borrowed_; }

private:
    handle owned_;
    const af_report* borrowed_ = nullptr;
};

// ---------------------------------------------------------------------------------- writing

// A byte sink of the caller's. Report a failure by throwing. Leave `seek` empty for a
// forward-only sink and `flush` empty when there is nothing to flush.
struct sink {
    std::function<std::size_t(const std::uint8_t* buffer, std::size_t len)> write;
    std::function<void()> flush;
    std::function<std::uint64_t(std::int64_t offset, int whence)> seek;
};

// Functions shown each run of samples around a conversion. Either may be empty.
struct observer {
    std::function<void(const af_run&)> before_conversion;
    std::function<void(const af_run&)> after_conversion;
};

// A file without `finish` is incomplete, and destroying the writer does not call it.
class writer {
public:
    using handle = detail::handle<af_writer, af_writer_free>;
    explicit writer(handle w) : w_(std::move(w)) {}
    void write_image(const samples& s) {
        detail::call(af_writer_write_image, w_.get(), static_cast<af_samples>(s));
    }
    void write_at(std::size_t offset, const samples& s) {
        detail::call(af_writer_write_at, w_.get(), offset, static_cast<af_samples>(s));
    }
    std::optional<std::size_t> image_index() const {
        std::size_t i = 0;
        return af_writer_image_index(w_.get(), &i) ? std::optional(i) : std::nullopt;
    }
    std::size_t remaining() const { return af_writer_remaining(w_.get()); }
    astroframe::report finish() {
        return astroframe::report(
            detail::make<astroframe::report::handle>(af_writer_finish, w_.get()));
    }
    af_writer* get() const { return w_.get(); }

private:
    handle w_;
};

class plan {
public:
    using handle = detail::handle<af_plan, af_plan_free>;
    explicit plan(handle p) : p_(std::move(p)) {}
    // Borrowed from the plan, so not taken from a temporary. `clone` it to outlive the plan.
    astroframe::report report() const& { return report::borrowed(af_plan_report(p_.get())); }
    void report() && = delete;
    bool is_refused() const { return report().info().is_refused; }
    // Throws unless lossless, and the plan is then spent.
    void require_lossless() { detail::call(af_plan_require_lossless, p_.get()); }
    std::pair<af_residency_kind, std::uint64_t> residency(af_sink_kind k, af_supply s) const {
        std::uint32_t kind = 0;
        std::uint64_t bytes = 0;
        detail::call(af_plan_residency, p_.get(), static_cast<std::uint32_t>(k),
                     static_cast<std::uint32_t>(s), &kind, &bytes);
        return {static_cast<af_residency_kind>(kind), bytes};
    }
    // Opening spends the plan. `flags` combines `af_open_flags`.
    writer open(const std::filesystem::path& path, std::uint32_t flags = 0, observer o = {}) {
        const std::string p = detail::utf8(path);
        const auto c = to_c_observer(std::move(o));
        return writer(detail::make<writer::handle>(af_plan_open_file, p_.get(), to_c(p), flags,
                                                   c ? &*c : nullptr));
    }
    writer open(sink s, observer o = {}) {
        const auto observed = to_c_observer(std::move(o));
        const bool seekable = static_cast<bool>(s.seek);
        af_sink c{};
        c.context = new sink(std::move(s));
        c.destroy = detail::destroy<sink>;
        c.write = [](void* ctx, const std::uint8_t* buffer, std::size_t len) -> std::int64_t {
            return detail::shield(std::int64_t{-EIO}, [&] {
                return static_cast<std::int64_t>(static_cast<sink*>(ctx)->write(buffer, len));
            });
        };
        c.flush = [](void* ctx) -> std::int64_t {
            return detail::shield(std::int64_t{-EIO}, [&] {
                if (auto& flush = static_cast<sink*>(ctx)->flush) flush();
                return std::int64_t{0};
            });
        };
        if (seekable)
            c.seek = [](void* ctx, std::int64_t offset, std::int32_t whence) -> std::int64_t {
                return detail::shield(std::int64_t{-EIO}, [&] {
                    return static_cast<std::int64_t>(static_cast<sink*>(ctx)->seek(offset, whence));
                });
            };
        return writer(detail::make<writer::handle>(af_plan_open_sink, p_.get(), &c,
                                                   observed ? &*observed : nullptr));
    }
    af_plan* get() const { return p_.get(); }

private:
    static std::optional<af_observer> to_c_observer(observer o) {
        if (!o.before_conversion && !o.after_conversion) return std::nullopt;
        af_observer c{};
        if (o.before_conversion)
            c.before_conversion = [](void* ctx, const af_run* run) {
                detail::shield([&] { static_cast<observer*>(ctx)->before_conversion(*run); });
            };
        if (o.after_conversion)
            c.after_conversion = [](void* ctx, const af_run* run) {
                detail::shield([&] { static_cast<observer*>(ctx)->after_conversion(*run); });
            };
        c.context = new observer(std::move(o));
        c.destroy = detail::destroy<observer>;
        return c;
    }
    handle p_;
};

// What a sample converter answers for one image. Untouched, it means unchanged.
class conversion {
public:
    explicit conversion(af_conversion* c) : c_(c) {}
    // Convert every sample with `f`, an `O(I)`, called through a pointer once per sample. It has an
    // answer for every value: there is no way to fail, and an exception ends the program, since
    // the library would otherwise go on to write a value nobody chose.
    template <class I, class O, class F> conversion& map(F f) {
        detail::call(af_conversion_map, c_, format_of<I>(), format_of<O>(),
                     static_cast<af_map_sample>([](void* ctx, const void* in, void* out) noexcept {
                         *static_cast<O*>(out) =
                             (*static_cast<F*>(ctx))(*static_cast<const I*>(in));
                     }),
                     static_cast<void*>(new F(std::move(f))), &detail::destroy<F>);
        return *this;
    }
    // As `map`, with `f` called once for each value of `I`, an 8- or 16-bit integer, rather than
    // for each sample: the faster form for an image of more samples than that.
    template <class I, class O, class F> conversion& map_table(F f) {
        static_assert(sizeof(I) <= 2, "a table needs 8- or 16-bit samples");
        std::vector<O> table;
        // The parentheses keep the `min` and `max` macros of <windows.h> out.
        for (int v = (std::numeric_limits<I>::min)(); v <= (std::numeric_limits<I>::max)(); ++v)
            table.push_back(f(static_cast<I>(v)));
        detail::call(af_conversion_map_table, c_, format_of<I>(),
                     static_cast<af_samples>(samples(table)));
        return *this;
    }
    conversion& bounds(double lo, double hi) {
        detail::call(af_conversion_set_bounds, c_, lo, hi);
        return *this;
    }
    af_conversion* get() const { return c_; }
    void decline(std::string_view reason) { detail::call(af_conversion_decline, c_, to_c(reason)); }

private:
    af_conversion* c_;
};

class options {
public:
    using handle = detail::handle<af_options, af_options_free>;
    explicit options(const af_write_settings& settings) {
        o_ = detail::make<handle>(af_options_new, &settings);
    }
    explicit options(af_format format) : options(default_settings(format)) {}

    using metadata_converter = std::function<void(document_ref, af_format target)>;
    options& add_metadata_converter(std::string_view name, metadata_converter f) {
        detail::call(
            af_options_add_metadata_converter, o_.get(), to_c(name),
            static_cast<af_convert_metadata>([](void* ctx, af_document* d, std::uint32_t target) {
                detail::shield([&] {
                    (*static_cast<metadata_converter*>(ctx))(document_ref(d),
                                                             static_cast<af_format>(target));
                });
            }),
            static_cast<void*>(new metadata_converter(std::move(f))),
            &detail::destroy<metadata_converter>);
        return *this;
    }
    // Told each image and the target, and answers through `answer`.
    using sample_converter = std::function<void(image_view, af_format target, conversion answer)>;
    options& add_sample_converter(std::string_view name, sample_converter f,
                                  bool where_refused = false) {
        detail::call(
            af_options_add_sample_converter, o_.get(), to_c(name),
            static_cast<af_prepare_conversion>(
                [](void* ctx, const af_image* i, std::uint32_t target, af_conversion* answer) {
                    detail::shield([&] {
                        (*static_cast<sample_converter*>(ctx))(
                            image_view(i), static_cast<af_format>(target), conversion(answer));
                    });
                }),
            static_cast<void*>(new sample_converter(std::move(f))),
            &detail::destroy<sample_converter>, where_refused);
        return *this;
    }
    options& add_builtin_converter(af_builtin_converter c, bool where_refused = false) {
        detail::call(af_options_add_builtin_converter, o_.get(), static_cast<std::uint32_t>(c),
                     where_refused);
        return *this;
    }
    astroframe::plan plan(const document_ref& d) const {
        return astroframe::plan(
            detail::make<astroframe::plan::handle>(af_options_plan, o_.get(), d.get()));
    }
    af_options* get() const { return o_.get(); }

private:
    handle o_;
};

}  // namespace astroframe

#endif  // ASTROFRAME_HPP
