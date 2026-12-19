// Every field, option and enumerator crosses the boundary as itself. What the library does with
// them is tested in the core: here each has a value of its own, so that one dropped, or taken for
// its neighbour, shows.

#include "support.hpp"

#include <cerrno>
#include <fstream>
#include <limits>
#include <sstream>

// --------------------------------------------------------------------------- structs as text

std::string show(af_str s) { return s.data ? "'" + std::string(af::text(s)) + "'" : "-"; }

std::string show(const af_image_attributes& a) {
    std::ostringstream o;
    o << "bounds " << a.has_bounds << ' ' << a.bounds_lo << ':' << a.bounds_hi << "\ncolor "
      << a.color_space << "\nstorage " << a.pixel_storage << "\noffset " << a.has_offset << ' '
      << a.offset << "\norientation " << show(a.orientation) << "\ntype " << show(a.image_type)
      << "\nid " << show(a.id) << "\nuuid " << show(a.uuid) << "\ncfa " << show(a.cfa_pattern)
      << ' ' << a.cfa_width << 'x' << a.cfa_height << ' ' << show(a.cfa_name) << "\nresolution "
      << a.has_resolution << ' ' << a.resolution_horizontal << ':' << a.resolution_vertical << ' '
      << show(a.resolution_unit) << "\ndisplay " << a.has_display_function;
    for (const auto& row : a.display_function)
        for (const double v : row) o << ' ' << v;
    return o.str();
}

std::string show(const af_keyword& k) {
    std::ostringstream o;
    o << "keyword " << k.kind << ' ' << show(k.name) << ' ' << show(k.value) << ' '
      << show(k.comment) << '\n';
    return o.str();
}

std::string show(const af_property& p) {
    std::ostringstream o;
    o << "property " << p.kind << ' ' << show(p.id) << ' ' << show(p.type_name) << ' '
      << show(p.text) << " [" << af::text({p.bytes, p.bytes_len}) << "] " << p.dimensions << ' '
      << p.rows << 'x' << p.columns << " order " << p.byte_order << ' ' << show(p.format) << ' '
      << show(p.comment) << '\n';
    return o.str();
}

// The lists of a document or an image. An XISF file has properties of the writer's beside these.
template <class Scope> std::string show_lists(const Scope& scope) {
    std::string all;
    for (const auto& k : scope.keywords()) all += show(k);
    for (const auto& p : scope.properties())
        if (af::text(p.id).substr(0, 2) == "T:") all += show(p);
    return all;
}

// ---------------------------------------------------------------------------------- metadata

af_property block(const char* id, const char* type, std::string_view data, af_dimensions dimensions,
                  std::uint64_t rows, std::uint64_t columns, af_byte_order order) {
    af_property p{};
    p.id = af::to_c(id);
    p.type_name = af::to_c(type);
    p.kind = AF_PROPERTY_VALUE_KIND_BYTES;
    p.bytes = reinterpret_cast<const std::uint8_t*>(data.data());
    p.bytes_len = data.size();
    p.dimensions = dimensions;
    p.rows = rows;
    p.columns = columns;
    p.byte_order = order;
    p.format = af::to_c("%d");
    p.comment = af::to_c("about it");
    return p;
}

af_image_attributes every_attribute() {
    af_image_attributes a{};
    a.has_bounds = true;
    a.bounds_lo = 1;
    a.bounds_hi = 60000;
    a.color_space = AF_COLOR_SPACE_RGB;
    a.pixel_storage = AF_PIXEL_STORAGE_PLANAR;
    a.has_offset = true;
    a.offset = 12;
    a.orientation = af::to_c("90;flip");
    a.image_type = af::to_c("Flat");
    a.id = af::to_c("an_id");
    a.uuid = af::to_c("01234567-89ab-4def-8123-456789abcdef");
    a.cfa_pattern = af::to_c("RGGBRG");
    a.cfa_width = 3;
    a.cfa_height = 2;
    a.cfa_name = af::to_c("odd");
    a.has_resolution = true;
    a.resolution_horizontal = 72;
    a.resolution_vertical = 96;
    a.resolution_unit = af::to_c("cm");
    a.has_display_function = true;
    const double display[5][4] = {{.1, .2, .3, .4},
                                  {.01, .02, .03, .04},
                                  {.91, .92, .93, .94},
                                  {-1, -2, -3, -4},
                                  {1.5, 2.5, 3.5, 4.5}};
    std::memcpy(a.display_function, display, sizeof display);
    return a;
}

const std::vector<af_keyword> KEYWORDS = {
    af::keyword::string("OBJECT", "M 42").with_comment("a name"),
    af::keyword::literal("GAIN", "100").with_comment("e-"),
    af::keyword::commentary("HISTORY", "made here")};

std::vector<af_property> every_property() {
    af::property text = af::property::of_text("T:Text", "String", "text");
    text.comment = af::to_c("words");
    return {
        text,
        block("T:Vector", "UI16Vector", "abcdef", AF_DIMENSIONS_VECTOR, 3, 0, AF_BYTE_ORDER_BIG),
        block("T:Matrix", "UI16Matrix", "ABCDEFGHIJKL", AF_DIMENSIONS_MATRIX, 2, 3,
              AF_BYTE_ORDER_LITTLE),
        block("T:Empty", "UI8Vector", "", AF_DIMENSIONS_VECTOR, 0, 0, AF_BYTE_ORDER_LITTLE)};
}

// Insertion goes where it says, and removal takes what it names.
template <class Scope> void fill_lists(Scope& scope) {
    const auto properties = every_property();
    for (std::size_t i = KEYWORDS.size(); i-- > 0;) scope.insert_keyword(0, KEYWORDS[i]);
    for (std::size_t i = properties.size(); i-- > 0;) scope.insert_property(0, properties[i]);
    scope.insert_keyword(1, af::keyword::literal("EXTRA", "1"));
    scope.insert_property(1, af::property::of_text("T:Extra", "String", "x"));
    scope.remove_keyword(1);
    scope.remove_property(1);
    const std::size_t end = KEYWORDS.size();
    CHECK(status_of([&] { scope.insert_keyword(end + 1, KEYWORDS[0]); }) ==
          AF_STATUS_INVALID_REQUEST);
    CHECK(status_of([&] { scope.remove_keyword(end); }) == AF_STATUS_INVALID_REQUEST);
}

// `file` with one run of characters replaced by another no longer than it.
bytes patched(const bytes& file, const std::string& from, std::string to) {
    bytes out = file;
    const auto at = std::search(out.begin(), out.end(), from.begin(), from.end());
    CHECK(at != out.end() && to.size() <= from.size());
    to.resize(from.size(), ' ');
    std::copy(to.begin(), to.end(), at);
    return out;
}

// The properties of a file just read are blocks, until each is fetched from the reader.
void check_reread(const bytes& file, const std::string& stated, const std::string& lists,
                  bool one_at_a_time) {
    af::reader r(from_memory(file, true));
    CHECK(r.next_image());
    const af::header h = r.current_header();
    CHECK_SAME(show(h.info().attributes), stated);

    const auto matrix = h.find_property("T:Matrix"), vector = h.find_property("T:Vector");
    CHECK(matrix && matrix->is_block() && matrix->byte_order == AF_BYTE_ORDER_LITTLE);
    CHECK(matrix->has_position && matrix->position > 0);
    CHECK(vector && vector->byte_order == AF_BYTE_ORDER_BIG);
    bool image_scope = false, metadata_scope = false;
    for (const af::property& p : h.properties()) {
        image_scope |= p.scope == AF_PROPERTY_SCOPE_IMAGE;
        metadata_scope |= p.scope == AF_PROPERTY_SCOPE_METADATA;
        CHECK(p.scope == AF_PROPERTY_SCOPE_IMAGE || p.scope == AF_PROPERTY_SCOPE_METADATA);
    }
    CHECK(image_scope && metadata_scope);

    std::size_t at = 0;
    while (af::text(h.properties()[at].id) != "T:Vector") ++at;
    af_block* held = nullptr;
    CHECK(af_reader_read_property_block(r.get(), h.get(), at, &held, nullptr) == AF_STATUS_OK);
    const af_property view = af_block_view(held);
    CHECK(view.byte_order == AF_BYTE_ORDER_BIG && view.rows == 3);
    af_block_free(held);

    af::document d;
    d.push_header(h);
    af::image_ref image = d.image(0);
    const auto fetch = [&](auto& scope) {
        if (!one_at_a_time) return scope.fetch_properties(r);
        for (std::size_t i = 0; i < scope.properties().size(); ++i) scope.fetch_property(i, r);
    };
    fetch(d);
    fetch(image);
    CHECK_SAME(show_lists(image), lists);
    // An XISF file has no keywords of its own, so the document's were not written.
    for (const af_keyword& k : KEYWORDS) d.add_keyword(k);
    CHECK_SAME(show_lists(d), lists);
}

void metadata() {
    const af_image_attributes attributes = every_attribute();
    const std::string stated = show(attributes);
    std::string lists;
    for (const af_keyword& k : KEYWORDS) lists += show(k);
    for (const af_property& p : every_property()) lists += show(p);

    af::document d;
    af::image_ref image = d.push_image(4, 2, 3, AF_SAMPLE_FORMAT_U16);
    image.set_attributes(attributes);
    CHECK_SAME(show(image.attributes()), stated);
    CHECK(image.info().sample_count == 24);
    fill_lists(image);
    fill_lists(d);
    CHECK_SAME(show_lists(image), lists);
    CHECK_SAME(show_lists(d), lists);
    CHECK(af_document_image(d.get(), 0) == image.get() && !af_document_image(d.get(), 1));

    while (d.keywords().size()) d.remove_keyword(0);
    auto settings = af::default_settings(AF_FORMAT_XISF);
    settings.conformance = AF_CONFORMANCE_LENIENT;  // For the odd filter pattern.
    af::plan plan = af::options(settings).plan(d);
    CHECK(af_document_image_count(af_plan_document(plan.get())) == 1);
    bytes file;
    af::writer w = plan.open(to_memory(file, true));
    w.write_image(std::vector<std::uint16_t>(24, 7));
    w.finish();

    // The file's own words: two fields swapped on the way in, and again on the way out, come back
    // as they went.
    const std::string text(file.begin(), file.end());
    for (const char* words :
         {"offset=\"12\"", "imageType=\"Flat\"", "id=\"an_id\"",
          "pattern=\"RGGBRG\" width=\"3\" height=\"2\"", "horizontal=\"72\" vertical=\"96\"",
          "m=\"0.1:0.2:0.3:0.4\"", "s=\"0.01:0.02:0.03:0.04\"", "l=\"-1:-2:-3:-4\"",
          "rows=\"2\" columns=\"3\"", "byteOrder=\"big\""})
        CHECK_SAME(text.find(words) == text.npos ? "nothing" : words, words);

    check_reread(file, stated, lists, true);
    check_reread(file, stated, lists, false);

    // A block in another file, and one whose place cannot be read.
    const std::size_t from = text.find("location=", text.find("id=\"T:Vector\""));
    const std::string location = text.substr(from, text.find('"', from + 10) + 1 - from);
    const auto kind_at = [&](const char* place) {
        const bytes moved = patched(file, location, place);
        af::reader r(from_memory(moved, true));
        r.next_image();
        const af::header h = r.current_header();
        return h.find_property("T:Vector")->kind;
    };
    CHECK(kind_at("location=\"url(a)\"") == AF_PROPERTY_VALUE_KIND_UNAVAILABLE_EXTERNAL);
    CHECK(kind_at("location=\"bad\"") == AF_PROPERTY_VALUE_KIND_UNAVAILABLE_INVALID);
}

// ---------------------------------------------------------------------------------- settings

// Each setting, and the words a file has or lacks because of it.
struct setting {
    af_format format;
    void (*state)(af_write_settings&);
    const char* with;
    const char* without;
};
const setting SETTINGS[] = {
    {AF_FORMAT_XISF, [](auto& s) { s.creator_application = af::to_c("an app"); }, "an app",
     nullptr},
    {AF_FORMAT_XISF, [](auto& s) { s.creator_os = af::to_c("an os"); }, "an os", nullptr},
    {AF_FORMAT_XISF,
     [](auto& s) {
         s.has_creation_time = true;
         s.creation_time_seconds = 86400;
     },
     "1970-01-02T00:00:00", nullptr},
    // A second of nanoseconds carries, and the seconds are signed.
    {AF_FORMAT_XISF,
     [](auto& s) {
         s.has_creation_time = true;
         s.creation_time_seconds = -86401;
         s.creation_time_nanoseconds = 1000000000;
     },
     "1969-12-31T00:00:00", nullptr},
    {AF_FORMAT_XISF, [](auto& s) { s.max_inline_block_bytes = 64; }, "inline:", nullptr},
    {AF_FORMAT_XISF, [](auto& s) { s.max_inline_block_bytes = 0; }, nullptr, "inline:"},
    {AF_FORMAT_XISF, [](auto& s) { s.block_alignment = 8192; }, "attachment:8192:", nullptr},
    {AF_FORMAT_FITS, [](auto& s) { s.fits_string_padding = AF_FITS_STRING_PADDING_NATURAL; },
     "'M' ", nullptr},
    {AF_FORMAT_FITS, [](auto& s) { s.fits_string_padding = AF_FITS_STRING_PADDING_EIGHT; },
     "'M       '", nullptr},
    {AF_FORMAT_FITS, [](auto& s) { s.fits_checksum = true; }, "DATASUM", nullptr},
    {AF_FORMAT_FITS, [](auto& s) { s.fits_checksum = false; }, nullptr, "DATASUM"},
};

void settings() {
    const std::string small(64, 'x');
    for (const setting& row : SETTINGS) {
        af::document d;
        af::image_ref image = d.push_image(64, 32, 1, AF_SAMPLE_FORMAT_U16);
        image.add_keyword(af::keyword::string("OBJECT", "M"));
        if (row.format == AF_FORMAT_XISF)
            image.add_property(block("T:B", "UI8Vector", small, AF_DIMENSIONS_VECTOR, 64, 0,
                                     AF_BYTE_ORDER_LITTLE));
        af_write_settings s = af::default_settings(row.format);
        row.state(s);
        bytes file;
        af::writer w = af::options(s).plan(d).open(to_memory(file, true));
        w.write_image(std::vector<std::uint16_t>(64 * 32, 9));
        w.finish();
        const std::string text(file.begin(), file.end());
        if (row.with) CHECK_SAME(text.find(row.with) == text.npos ? "nothing" : row.with, row.with);
        if (row.without)
            CHECK_SAME(text.find(row.without) == text.npos ? "nothing" : row.without, "nothing");
    }

    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    af_write_settings s = af::default_settings(AF_FORMAT_XISF);
    s.limits.images_per_source = 0;
    const af::plan plan = af::options(s).plan(d);
    const af::report report = plan.report();
    const auto findings = report.findings();
    CHECK(std::any_of(findings.begin(), findings.end(),
                      [](const af::finding& f) { return f.cause == AF_CAUSE_READER_LIMITS; }));
}

// --------------------------------------------------------------------------- the sample types

// One type through every function that takes or gives samples, as the second image of a file and
// in two channels, so that a place reported as 0 shows.
template <class T> void samples_of(const char* name) {
    const auto format = static_cast<af_sample_format>(af::format_of<T>());
    CHECK_SAME(af::sample_format_name(format), name);

    const std::size_t plane = 64 * 600;
    std::vector<T> pixels(2 * plane);
    for (std::size_t i = 0; i < pixels.size(); ++i) pixels[i] = static_cast<T>(i % 113);
    if constexpr (std::is_integral_v<T>) {
        pixels[0] = (std::numeric_limits<T>::min)();
        pixels[1] = (std::numeric_limits<T>::max)();
    }

    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U8);
    d.push_image(64, 600, 2, format).set_bounds(0, 113);

    std::vector<T> before(pixels.size()), after(pixels.size());
    const auto copy_to = [&](std::vector<T>& into) {
        return [&](const af_run& run) {
            if (run.image != 1) return;
            const T* p = af::samples(run.samples).as<T>();
            CHECK(p && run.offset + run.samples.len <= into.size());
            CHECK(run.channel == run.offset / plane);
            std::copy_n(p, run.samples.len, into.data() + run.offset);
        };
    };
    af::observer watch;
    watch.before_conversion = copy_to(before);
    watch.after_conversion = copy_to(after);

    // XISF has no signed samples, and FITS stores the wider unsigned ones as signed.
    const bool xisf = std::is_unsigned_v<T>;
    bytes file;
    af::writer w = af::options(xisf ? AF_FORMAT_XISF : AF_FORMAT_FITS)
                       .plan(d)
                       .open(to_memory(file, true), watch);
    w.write_image(std::vector<std::uint8_t>(64, 1));
    w.write_at(0, af::samples(pixels.data(), plane));
    w.write_at(plane, af::samples(pixels.data() + plane, plane));
    w.finish();
    CHECK(before == pixels && after == pixels);

    af::reader r(from_memory(file, true));
    CHECK(r.next_image() && r.next_image());
    CHECK(r.read_samples<T>() == pixels);
    CHECK(std::get<std::vector<T>>(r.read_samples()) == pixels);
    std::vector<T> chunked(pixels.size());
    r.for_each_chunk([&](const af::chunk& c) {
        const T* p = c.samples.as<T>();
        CHECK(p && c.channel == c.offset / plane);
        std::copy_n(p, c.samples.len, chunked.data() + c.offset);
    });
    CHECK(chunked == pixels);
}

// ------------------------------------------------------------------ files, sinks and contexts

void files() {
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    const std::vector<std::uint16_t> pixels(64, 3);
    const auto path = scratch_path();
    const auto open = [&](std::uint32_t flags, af::observer o = {}) {
        return af::options(AF_FORMAT_FITS).plan(d).open(path, flags, std::move(o));
    };
    std::ofstream(path) << std::string(100000, 'x');

    bool refused = false;
    try {
        open(AF_OPEN_FLAGS_CREATE_NEW);
    } catch (const af::error& e) {
        refused = true;
        CHECK(e.is_io() && !e.is_skippable() && e.os_code() != 0);
    }
    CHECK(refused && std::filesystem::file_size(path) == 100000);

    // Without the flag the longer file is replaced whole. The observer comes along.
    int seen = 0;
    af::observer watch;
    watch.after_conversion = [&](const af_run&) { ++seen; };
    {
        af::writer w = open(AF_OPEN_FLAGS_SYNC, watch);
        CHECK(af_report_get_info(af_writer_report(w.get())).image_count == 1);
        w.write_image(pixels);
        CHECK(w.finish().info().bytes_written == std::filesystem::file_size(path));
        CHECK(!af_writer_report(w.get()));
    }
    CHECK(seen > 0);
    std::filesystem::remove(path);

    // A refused plan creates nothing.
    af::options declines(AF_FORMAT_FITS);
    declines.add_sample_converter(
        "no", [](af::image_view, af_format, af::conversion a) { a.decline("because it is"); });
    af::plan plan = declines.plan(d);
    const af::report report = plan.report();
    const auto findings = report.findings();
    CHECK(std::any_of(findings.begin(), findings.end(), [](const af::finding& f) {
        return f.sentence.find("because it is") != std::string::npos;
    }));
    CHECK(status_of([&] { plan.open(path); }) != AF_STATUS_OK && !std::filesystem::exists(path));

    // `where_refused` leaves a converter out of what the target holds as it is.
    bool asked = false;
    af::options only(AF_FORMAT_FITS);
    only.add_sample_converter(
        "only", [&](af::image_view, af_format, af::conversion) { asked = true; }, true);
    only.plan(d);
    CHECK(!asked);
#ifndef _WIN32
    // Not UTF-8, and a path all the same.
    CHECK(af_reader_open(af::to_c("no/\xff"), nullptr, nullptr, nullptr) == AF_STATUS_IO);
#endif
}

void flushes() {
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    const std::vector<std::uint16_t> pixels(64, 3);
    const auto write = [&](std::function<void()> flush) {
        bytes file;
        af::sink s = to_memory(file, true);
        s.flush = std::move(flush);
        af::writer w = af::options(AF_FORMAT_FITS).plan(d).open(std::move(s));
        w.write_image(pixels);
        w.finish();
    };
    int flushed = 0;
    write([&] { ++flushed; });
    CHECK(flushed > 0);
    CHECK(throws_mine([&] { write([] { throw my_error{42}; }); }));
}

int destroyed = 0;
void count(void*) { ++destroyed; }

// The rules promise that a context is destroyed once, also when the call it came with is refused.
void contexts() {
    const auto refused = [](af_status s) {
        CHECK(s == AF_STATUS_INVALID_REQUEST && destroyed == 1);
        destroyed = 0;
    };
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    af::options options(AF_FORMAT_FITS);
    af::plan plan = options.plan(d);
    const af_str absent{};
    af_reader* reader = nullptr;
    af_writer* writer = nullptr;

    const af_source source{nullptr, nullptr, nullptr, count};
    refused(af_reader_open_source(&source, nullptr, &reader, nullptr));
    refused(af_options_add_metadata_converter(
        options.get(), absent, [](void*, af_document*, std::uint32_t) {}, nullptr, count, nullptr));
    refused(af_options_add_sample_converter(
        options.get(), absent, [](void*, const af_image*, std::uint32_t, af_conversion*) {},
        nullptr, count, false, nullptr));
    refused(af_conversion_map(
        nullptr, AF_SAMPLE_FORMAT_U8, AF_SAMPLE_FORMAT_U8, [](void*, const void*, void*) {},
        nullptr, count, nullptr));
    const af_sink sink{nullptr, nullptr, nullptr, nullptr, count};
    refused(af_plan_open_sink(plan.get(), &sink, nullptr, &writer, nullptr));
    const af_observer observer{nullptr, nullptr, nullptr, count};
    refused(af_plan_open_file(plan.get(), absent, 0, &observer, &writer, nullptr));

#ifndef _WIN32
    // What a C callback returns is an `errno`, and the error has it.
    const af_source full{nullptr,
                         [](void*, std::uint8_t*, std::size_t) -> std::int64_t { return -ENOSPC; },
                         nullptr, count};
    af_error* error = nullptr;
    CHECK(af_reader_open_source(&full, nullptr, &reader, &error) == AF_STATUS_IO);
    CHECK(af_error_status(error) == AF_STATUS_IO && af_error_os_code(error) == ENOSPC);
    CHECK(destroyed == 1);
    af_error_free(error);
#endif
}

// ----------------------------------------------------------------------------------- reading

// A value of the current header, which is gone with the header when it borrows.
template <class F> auto of_header(af::reader& r, F&& f) {
    const af::header h = r.current_header();
    return f(h.info());
}

void reading() {
    af::document d;
    d.push_image(64, 64, 2, AF_SAMPLE_FORMAT_F32).set_bounds(0, 1);
    const auto write = [&](std::uint32_t checksum) {
        af_write_settings s = af::default_settings(AF_FORMAT_XISF);
        s.compression.codec = AF_CODEC_LZ4;
        s.compression.subblocks = AF_SUBBLOCKS_BYTES;
        s.compression.subblock_bytes = 8192;
        s.checksum = checksum;
        bytes file;
        af::writer w = af::options(s).plan(d).open(to_memory(file, true));
        w.write_image(std::vector<float>(8192, 0.5f));
        w.finish();
        return file;
    };
    const bytes file = write(0);

    af::reader r(from_memory(file, true));
    r.next_image();
    of_header(r, [](const af_header_info& h) {
        CHECK(h.granularity == AF_GRANULARITY_BLOCK && h.subblocks == 4);
    });
    r.select_channel(1);
    of_header(r,
              [](const af_header_info& h) { CHECK(h.has_channel_index && h.channel_index == 1); });
    r.set_bounds(0.25, 1.25);
    of_header(r, [](const af_header_info& h) {
        CHECK(h.bounds_state == AF_BOUNDS_STATE_CALLER_SUPPLIED);
        CHECK_SAME(show(h.bounds_declared), "'0:1'");
        CHECK(h.attributes.bounds_lo == 0.25 && h.attributes.bounds_hi == 1.25);
    });
    CHECK(r.read_image().at(0) == 0.25f);

    // A null `out` is refused before the call takes effect.
    af_chunk c{};
    bool more = false;
    CHECK(af_reader_next_image(r.get(), nullptr, nullptr) == AF_STATUS_INVALID_REQUEST);
    CHECK(af_reader_start_chunks(r.get(), nullptr) == AF_STATUS_OK);
    CHECK(af_reader_next_chunk(r.get(), nullptr, &more, nullptr) == AF_STATUS_INVALID_REQUEST);
    CHECK(af_reader_next_chunk(r.get(), &c, &more, nullptr) == AF_STATUS_OK);
    CHECK(more && c.offset == 0);

    // The options reach the library by path and by source, and the error has its class.
    af_decode_options options = af::default_decode_options();
    options.limits.total_samples = 1;
    const auto path = scratch_path();
    std::ofstream(path, std::ios::binary)
        .write(reinterpret_cast<const char*>(file.data()),
               static_cast<std::streamsize>(file.size()));
    const auto decode = [](af::reader reader) {
        reader.next_image();
        reader.read_image();
    };
    const auto limit = AF_STATUS_LIMIT_EXCEEDED;
    CHECK(status_of([&] { decode(af::reader(path)); }) == AF_STATUS_OK);
    CHECK(status_of([&] { decode(af::reader(path, options)); }) == limit);
    CHECK(status_of([&] { decode(af::reader(from_memory(file, true), options)); }) == limit);
    std::filesystem::remove(path);

    bytes damaged = write(AF_CHECKSUM_SHA1);
    damaged[damaged.size() - 2] ^= 1;
    CHECK(status_of([&] { decode(af::reader(from_memory(damaged, true))); }) ==
          AF_STATUS_CHECKSUM_MISMATCH);

    const bytes inverted = patched(file, "bounds=\"0:1\"", "bounds=\"1:0\"");
    af::reader x(from_memory(inverted, true));
    x.next_image();
    of_header(x, [](const af_header_info& h) {
        CHECK(h.bounds_state == AF_BOUNDS_STATE_INVALID_DECLARED);
    });
    const bytes complex =
        patched(file, "sampleFormat=\"Float32\" bounds=\"0:1\"", "sampleFormat=\"Complex32\"");
    af::reader y(from_memory(complex, true));
    y.next_image();
    of_header(y, [](const af_header_info& h) {
        CHECK(h.declined == AF_STATUS_UNSUPPORTED && h.decline_reason.len > 0);
    });

    // A normalizer made apart from a reader: 2 * sample + 10, from 10..30.
    af_normalizer* n = nullptr;
    CHECK(af_normalizer_new({true, 2, 10}, 10, 30, &n, nullptr) == AF_STATUS_OK);
    const af::normalizer normalize{af::normalizer::handle(n)};
    float out[3];
    normalize(std::vector<std::int16_t>{0, 5, 10}, out);
    CHECK(out[0] == 0 && out[1] == 0.5f && out[2] == 1);
    normalize(af_samples{AF_SAMPLE_FORMAT_U8, nullptr, 0}, nullptr);  // An empty run needs none.

    CHECK(af::default_limits().images_per_source ==
          af::default_decode_options().limits.images_per_source);
    CHECK(af::text(af_version()).size() >= 5);
}

// ----------------------------------------------------------------------------------- reports

void image_setters() {
    af::document d;
    af::image_ref image = d.push_image(8, 4, 2, AF_SAMPLE_FORMAT_U16);
    image.set_sample_format(AF_SAMPLE_FORMAT_I16);
    image.set_fits_scaling(2, 5);
    image.set_feed_order(AF_FEED_ORDER_ROW_INTERLEAVED);
    const af_image_info info = image.info();
    CHECK(info.sample_format == AF_SAMPLE_FORMAT_I16);
    CHECK(info.scaling.present && info.scaling.bscale == 2 && info.scaling.bzero == 5);
    CHECK(info.feed_order == AF_FEED_ORDER_ROW_INTERLEAVED);
    image.add_keyword(af::keyword::string("ROWORDER", "BOTTOM-UP"));

    bytes file;
    af::writer w = af::options(AF_FORMAT_FITS).plan(d).open(to_memory(file, true));
    w.write_image(std::vector<std::int16_t>(64, 1));
    w.finish();
    af::reader r(from_memory(file, true));
    r.next_image();
    of_header(r, [](const af_header_info& h) {
        CHECK(h.scaling.bscale == 2 && h.scaling.bzero == 5);
        CHECK_SAME(show(h.row_order), "'BOTTOM-UP'");
    });

    af::options physical(AF_FORMAT_XISF);
    physical.add_builtin_converter(AF_BUILTIN_CONVERTER_PHYSICAL_F32);
    const af::plan plan = physical.plan(d);
    CHECK(plan.report().image(0).written_format == AF_SAMPLE_FORMAT_F32);
}

// A report field by field. Notes are left out: what the library remarks on is the core's matter.
std::string show(const af::plan& plan) {
    const af::report report = plan.report().clone();
    CHECK(report.get() != af_plan_report(plan.get()));
    const af_report_info info = report.info();
    std::ostringstream o;
    o << "refused " << info.is_refused << " lossless " << info.samples_lossless
      << info.metadata_lossless << info.is_lossless << " verbatim " << info.is_verbatim
      << " conforming " << info.is_conforming << " written " << info.has_bytes_written << "\n";
    for (const af::finding& f : report.findings()) {
        CHECK(f.detail.len > 0 && f.sentence.find(af::text(f.detail)) != std::string::npos);
        if (f.effect == AF_EFFECT_NOTE) continue;
        o << "image " << (f.has_image ? std::to_string(f.image) : "-") << " subject " << f.subject
          << ' ' << show(f.subject_name) << show(f.keyword.name) << show(f.property.id) << " at "
          << (f.has_position ? std::to_string(f.position) : "-") << " effect " << f.effect
          << " cause " << f.cause << " change " << f.change << " by " << show(f.converter) << "\n";
    }
    return o.str();
}

// The codes of one line of `show`, by their names.
std::string line(const char* image, af_subject subject, const char* names, const char* at,
                 af_effect effect, std::uint32_t cause, std::uint32_t change, const char* by) {
    std::ostringstream o;
    o << "image " << image << " subject " << subject << ' ' << names << " at " << at << " effect "
      << effect << " cause " << cause << " change " << change << " by " << by << "\n";
    return o.str();
}

void reports() {
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    af::image_ref second = d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_F32);
    for (const char* name : {"A", "B"}) second.add_keyword(af::keyword::literal(name, "1"));
    for (const char* id : {"T:A", "T:B"})
        second.add_property(af::property::of_text(id, "String", "x"));
    const std::string no_form = line("1", AF_SUBJECT_PROPERTY, "--'T:A'", "0",
                                     AF_EFFECT_NOT_WRITTEN, AF_CAUSE_TARGET_FORMAT, 0, "-") +
                                line("1", AF_SUBJECT_PROPERTY, "--'T:B'", "1",
                                     AF_EFFECT_NOT_WRITTEN, AF_CAUSE_TARGET_FORMAT, 0, "-");

    // FITS has no form for a property, and no compression.
    CHECK_SAME(show(af::options(AF_FORMAT_FITS).plan(d)),
               "refused 0 lossless 100 verbatim 0 conforming 1 written 0\n" + no_form);
    af_write_settings settings = af::default_settings(AF_FORMAT_FITS);
    settings.compression.codec = AF_CODEC_ZLIB;
    CHECK_SAME(show(af::options(settings).plan(d)),
               "refused 1 lossless 000 verbatim 0 conforming 1 written 0\n" +
                   line("-", AF_SUBJECT_SETTING, "'compression'--", "-", AF_EFFECT_REFUSED,
                        AF_CAUSE_INVALID, 0, "-") +
                   no_form);

    // A converter that reorders both lists, and a float image with no bounds.
    af::options swap(AF_FORMAT_XISF);
    swap.add_metadata_converter("swap", [](af::document_ref document, af_format) {
        af::image_ref image = document.image(1);
        image.add_keyword(image.keywords()[0]);
        image.remove_keyword(0);
        image.add_property(image.properties()[0]);
        image.remove_property(0);
    });
    CHECK_SAME(show(swap.plan(d)), "refused 1 lossless 000 verbatim 0 conforming 1 written 0\n" +
                                       line("1", AF_SUBJECT_KEYWORDS, "---", "-",
                                            AF_EFFECT_CONVERTED, 0, AF_CHANGE_REORDERED, "'swap'") +
                                       line("1", AF_SUBJECT_PROPERTIES, "---", "-",
                                            AF_EFFECT_CONVERTED, 0, AF_CHANGE_REORDERED, "'swap'") +
                                       line("1", AF_SUBJECT_ATTRIBUTE, "'bounds'--", "-",
                                            AF_EFFECT_REFUSED, AF_CAUSE_CONFORMANCE, 0, "-"));

    // A value outside the specification, which `Lenient` writes, and a keyword added.
    af::document odd;
    af::image_ref image = odd.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    af_image_attributes attributes = image.attributes();
    attributes.uuid = af::to_c("x");
    image.set_attributes(attributes);
    settings = af::default_settings(AF_FORMAT_XISF);
    settings.conformance = AF_CONFORMANCE_LENIENT;
    const std::string uuid = line("0", AF_SUBJECT_ATTRIBUTE, "'uuid'--", "-",
                                  AF_EFFECT_NON_CONFORMING, AF_CAUSE_CONFORMANCE, 0, "-");
    af::options lenient(settings);
    CHECK_SAME(show(lenient.plan(odd)),
               "refused 0 lossless 111 verbatim 1 conforming 0 written 0\n" + uuid);
    lenient.add_metadata_converter("adds", [](af::document_ref document, af_format) {
        document.image(0).add_keyword(af::keyword::literal("ADDED", "1"));
    });
    CHECK_SAME(show(lenient.plan(odd)),
               "refused 0 lossless 111 verbatim 0 conforming 0 written 0\n" +
                   line("0", AF_SUBJECT_KEYWORD, "-'ADDED'-", "-", AF_EFFECT_CONVERTED, 0,
                        AF_CHANGE_ADDED, "'adds'") +
                   uuid);
}

int main() {
    metadata();
    settings();
    samples_of<std::uint8_t>("U8");
    samples_of<std::uint16_t>("U16");
    samples_of<std::uint32_t>("U32");
    samples_of<std::uint64_t>("U64");
    samples_of<std::int16_t>("I16");
    samples_of<std::int32_t>("I32");
    samples_of<std::int64_t>("I64");
    samples_of<float>("F32");
    samples_of<double>("F64");
    files();
    flushes();
    contexts();
    reading();
    image_setters();
    reports();
    std::puts("ok");
}
