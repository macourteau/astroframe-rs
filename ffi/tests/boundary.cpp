// What `convert` does not reach: callback sources and sinks, exceptions through callbacks,
// observers, custom converters, spent handles, stale cursors, bad arguments.
// With an argument, also times a 25 megapixel write through each kind of sample converter.

#include "support.hpp"

#include <algorithm>
#include <chrono>

std::vector<std::uint16_t> ramp(std::size_t n) {
    std::vector<std::uint16_t> v(n);
    for (std::size_t i = 0; i < n; ++i) v[i] = std::uint16_t(i * 37);
    return v;
}

// The pixels as the file holds them: FITS stores unsigned samples as signed ones with an offset.
void check_native(af::reader& r, const std::vector<std::uint16_t>& pixels) {
    if (r.format() == AF_FORMAT_XISF) {
        CHECK(r.read_samples<std::uint16_t>() == pixels);
        return;
    }
    const auto raw = r.read_samples<std::int16_t>();
    CHECK(raw.size() == pixels.size());
    for (std::size_t i = 0; i < raw.size(); ++i) CHECK(raw[i] + 32768 == pixels[i]);
}

void round_trips() {
    const auto pixels = ramp(64 * 32);
    for (af_format format : {AF_FORMAT_FITS, AF_FORMAT_XISF})
        for (bool seekable : {false, true}) {
            af::document d;
            auto image = d.push_image(64, 32, 1, AF_SAMPLE_FORMAT_U16);
            image.add_keyword(af::keyword::string("OBJECT", "M 42").with_comment("a name"));
            image.add_keyword(af::keyword::literal("GAIN", "100"));
            image.add_keyword(af::keyword::commentary("HISTORY", "made here"));
            const std::vector<double> matrix = {1, 2, 3, 4, 5, 6};
            if (format == AF_FORMAT_XISF) {
                af::property p;
                p.id = af::to_c("Test:Matrix");
                p.type_name = af::to_c("F64Matrix");
                p.kind = AF_PROPERTY_VALUE_KIND_BYTES;
                p.bytes = reinterpret_cast<const std::uint8_t*>(matrix.data());
                p.bytes_len = matrix.size() * sizeof(double);
                p.dimensions = AF_DIMENSIONS_MATRIX;
                p.rows = 2;
                p.columns = 3;
                p.byte_order = AF_BYTE_ORDER_LITTLE;
                image.add_property(p);
            }
            bytes file;
            auto writer = af::options(format).plan(d).open(to_memory(file, seekable));
            CHECK(writer.remaining() == pixels.size());
            writer.write_image(pixels);
            CHECK(!writer.image_index());
            CHECK(writer.finish().info().bytes_written == file.size());

            af::reader r(from_memory(file, seekable));
            CHECK(r.is_seekable() == seekable && r.format() == format);
            CHECK(r.next_image());
            const auto h = r.current_header();
            CHECK(af::text(h.find_keyword("OBJECT")->value) == "M 42");
            CHECK(af::text(h.find_keyword("OBJECT")->comment) == "a name");
            CHECK(!h.find_keyword("ABSENT"));
            CHECK(h.info().attributes.has_bounds && h.info().attributes.bounds_hi == 65535);
            if (format == AF_FORMAT_XISF) {
                const auto properties = h.properties();
                std::size_t i = 0;
                while (af::text(properties[i].id) != "Test:Matrix") ++i;
                CHECK(properties[i].is_block() && properties[i].columns == 3);
                af_block* block = nullptr;
                CHECK(af_reader_read_property_block(r.get(), h.get(), i, &block, nullptr) ==
                      AF_STATUS_OK);
                CHECK(std::memcmp(af_block_view(block).bytes, matrix.data(), 48) == 0);
                af_block_free(block);
            }
            // Whole-image and chunked normalization agree bit for bit.
            if (seekable) {
                check_native(r, pixels);
                CHECK(status_of([&] { r.read_samples<float>(); }) == AF_STATUS_INVALID_REQUEST);
                const auto whole = r.read_image();
                std::vector<float> chunked(whole.size());
                const auto normalize = r.normalizer();
                r.for_each_chunk(
                    [&](const af::chunk& c) { normalize(c.samples, chunked.data() + c.offset); });
                CHECK(std::memcmp(whole.data(), chunked.data(), whole.size() * 4) == 0);
            } else {
                check_native(r, pixels);
            }
            CHECK(!r.next_image());
        }
}

void exceptions() {
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    const auto pixels = ramp(64);
    CHECK(throws_mine([&] {
        af::sink s;
        s.write = [](const std::uint8_t*, std::size_t) -> std::size_t { throw my_error{42}; };
        auto w = af::options(AF_FORMAT_FITS).plan(d).open(std::move(s));
        w.write_image(pixels);
        w.finish();
    }));
    CHECK(throws_mine([&] {
        af::source s;
        s.read = [](std::uint8_t*, std::size_t) -> std::size_t { throw my_error{42}; };
        af::reader r(std::move(s));
    }));
    CHECK(throws_mine([&] {
        af::options o(AF_FORMAT_FITS);
        o.add_metadata_converter("m", [](af::document_ref, af_format) { throw my_error{42}; });
        o.plan(d);
    }));
    CHECK(throws_mine([&] {
        af::options o(AF_FORMAT_FITS);
        o.add_sample_converter(
            "s", [](af::image_view, af_format, af::conversion) { throw my_error{42}; });
        o.plan(d);
    }));
    CHECK(throws_mine([&] {
        bytes out;
        af::observer watch;
        watch.before_conversion = [](const af_run&) { throw my_error{42}; };
        auto w = af::options(AF_FORMAT_FITS).plan(d).open(to_memory(out, true), watch);
        w.write_image(pixels);
    }));
    // Nothing is left pending for an unrelated call.
    const af::plan calm = af::options(AF_FORMAT_FITS).plan(d);
    CHECK(calm.report().info().is_lossless);
}

// The library goes on to the callbacks after one that threw, and what those do, calls that catch
// included, must not lose the exception.
void first_exception_wins() {
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    af::options o(AF_FORMAT_FITS);
    bool second_ran = false;
    o.add_metadata_converter("one", [](af::document_ref, af_format) { throw my_error{42}; });
    o.add_metadata_converter("two", [&](af::document_ref document, af_format) {
        second_ran = true;
        try {
            document.add_keyword(af::keyword::string("OBJECT", "x"));
        } catch (...) {
        }
    });
    CHECK(throws_mine([&] { o.plan(d); }));
    CHECK(!second_ran);
}

// An image reference stays good when a later image moves the list it is in, and a pass over
// chunks can stop early.
void references_and_stops() {
    af::document d;
    af::image_ref first = d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    for (int i = 0; i < 40; ++i) d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U8);
    first.add_keyword(af::keyword::string("OBJECT", "first"));
    first.set_bounds(0, 65535);
    CHECK(d.image(0).keywords().size() == 1 && d.image(1).keywords().size() == 0);
    CHECK(d.image(0).attributes().bounds_hi == 65535);

    af::document one;
    one.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    bytes file;
    auto w = af::options(AF_FORMAT_FITS).plan(one).open(to_memory(file, true));
    w.write_image(ramp(64));
    w.finish();
    af::reader r(from_memory(file, true));
    r.next_image();
    int seen = 0;
    r.for_each_chunk([&](const af::chunk&) { return ++seen < 2; });
    CHECK(seen == 2);

    // Whatever type an image has, what was read can be written. FITS stores `U16` as `I16`.
    const af::any_samples any = r.read_samples();
    CHECK(af::samples(any).as<std::int16_t>() && af::samples(any).len == 64);

    // What was moved from names nothing, and not the object it gave away.
    af::document moved = std::move(one);
    CHECK(moved.image_count() == 1 && one.get() == nullptr);
    one = std::move(moved);
    CHECK(one.image_count() == 1 && moved.get() == nullptr);

    const auto keywords = d.image(0).keywords();
    const auto object = std::find_if(keywords.begin(), keywords.end(), [](const af::keyword& k) {
        return af::text(k.name) == "OBJECT";
    });
    CHECK(object != keywords.end() && af::text(object->value) == "first");
}

void hooks() {
    const auto pixels = ramp(64);
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16).add_keyword(af::keyword::literal("GAIN", "100"));
    auto alive = std::make_shared<int>(0);
    {
        af::options o(AF_FORMAT_XISF);
        o.add_sample_converter(
            "halve", [alive](af::image_view i, af_format target, af::conversion answer) {
                CHECK(i.info().width == 8 && i.keywords().size() == 1 && target == AF_FORMAT_XISF);
                answer.map<std::uint16_t, float>([alive](std::uint16_t v) { return v / 2.0f; })
                    .bounds(0, 32767.5);
            });
        double before = 0, after = 0;
        af::observer watch;
        const auto sum = [](const af_run& run) {
            return af::samples(run.samples).visit([](auto p, std::size_t n) {
                double t = 0;
                for (std::size_t i = 0; i < n; ++i) t += double(p[i]);
                return t;
            });
        };
        watch.before_conversion = [&](const af_run& r) { before += sum(r); };
        watch.after_conversion = [&](const af_run& r) { after += sum(r); };
        bytes file;
        auto w = o.plan(d).open(to_memory(file, true), watch);
        w.write_image(pixels);
        const auto report = w.finish();
        CHECK(before > 0 && after == before / 2);
        CHECK(report.image(0).written_format == AF_SAMPLE_FORMAT_F32);
        CHECK(report.findings().at(0).effect == AF_EFFECT_CONVERTED);
        CHECK(af::text(report.findings().at(0).converter) == "halve");
        af::reader r(from_memory(file, true));
        CHECK(r.next_image() && r.read_samples<float>()[5] == pixels[5] / 2.0f);

        af::options refuse(AF_FORMAT_XISF);
        refuse.add_sample_converter("no", [](af::image_view, af_format, af::conversion answer) {
            answer.decline("because");
        });
        CHECK(refuse.plan(d).is_refused());
    }
    CHECK(alive.use_count() == 1);  // Every context was destroyed.
}

// A table gives what calling the function gives, for each input type it takes.
template <class I> void check_table() {
    std::vector<I> pixels;
    for (int v = std::numeric_limits<I>::min(); v <= std::numeric_limits<I>::max(); ++v)
        pixels.push_back(static_cast<I>(v));
    af::document d;
    d.push_image(256, std::uint32_t(pixels.size() / 256), 1, af_sample_format(af::format_of<I>()));
    const auto f = [](I v) { return v * 0.5; };
    af::options o(AF_FORMAT_FITS);
    o.add_sample_converter("t", [&](af::image_view, af_format, af::conversion answer) {
        answer.map_table<I, double>(f);
    });
    bytes file;
    auto w = o.plan(d).open(to_memory(file, true));
    w.write_image(pixels);
    w.finish();
    af::reader r(from_memory(file, true));
    r.next_image();
    const auto out = r.read_samples<double>();
    CHECK(out.size() == pixels.size());
    for (std::size_t i = 0; i < out.size(); ++i) CHECK(out[i] == f(pixels[i]));
}

void tables() {
    check_table<std::uint8_t>();
    check_table<std::uint16_t>();
    check_table<std::int16_t>();
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    const std::vector<float> small(256);
    af::options wrong(AF_FORMAT_FITS);
    wrong.add_sample_converter("t", [&](af::image_view, af_format, af::conversion answer) {
        const auto map = [&](af_sample_format input) {
            return af_conversion_map_table(answer.get(), input, af::samples(small), nullptr);
        };
        CHECK(map(AF_SAMPLE_FORMAT_U8) == AF_STATUS_OK);
        CHECK(map(AF_SAMPLE_FORMAT_U16) == AF_STATUS_INVALID_REQUEST);  // Too few entries.
        CHECK(map(AF_SAMPLE_FORMAT_U32) == AF_STATUS_INVALID_REQUEST);  // Too many values.
    });
    wrong.plan(d);
    CHECK(status_of([&] {
              af::options o(AF_FORMAT_FITS);
              o.add_sample_converter("t", [&](af::image_view, af_format, af::conversion answer) {
                  answer.map_table<std::uint8_t, float>([](std::uint8_t v) { return float(v); });
              });
              auto plan = o.plan(d);  // A U8 table for a U16 image: the converter's fault.
              CHECK(plan.is_refused());
              bytes file;
              plan.open(to_memory(file, true));
          }) == AF_STATUS_INVALID_REQUEST);
}

void misuse() {
    const auto pixels = ramp(64);
    af::document d;
    d.push_image(8, 8, 1, AF_SAMPLE_FORMAT_U16);
    auto plan = af::options(AF_FORMAT_FITS).plan(d);
    bytes file;
    auto w = plan.open(to_memory(file, true));
    CHECK(status_of([&] { plan.open(to_memory(file, true)); }) == AF_STATUS_INVALID_REQUEST);
    CHECK(status_of([&] { w.write_at(3, pixels); }) == AF_STATUS_INVALID_REQUEST);
    w.write_image(pixels);
    w.finish();
    CHECK(status_of([&] { w.finish(); }) == AF_STATUS_INVALID_REQUEST);

    af::reader r(from_memory(file, true));
    r.next_image();
    af_chunk c;
    bool more;
    CHECK(af_reader_next_chunk(r.get(), &c, &more, nullptr) == AF_STATUS_INVALID_REQUEST);
    CHECK(af_reader_start_chunks(r.get(), nullptr) == AF_STATUS_OK);
    CHECK(af_reader_next_chunk(r.get(), &c, &more, nullptr) == AF_STATUS_OK && more);
    r.current_header();  // Ends the pass.
    CHECK(af_reader_next_chunk(r.get(), &c, &more, nullptr) == AF_STATUS_INVALID_REQUEST);

    CHECK(af_reader_open(af::to_c("/no/such/file"), nullptr, nullptr, nullptr) == AF_STATUS_IO);
    CHECK(af_reader_next_image(nullptr, &more, nullptr) == AF_STATUS_INVALID_REQUEST);
    CHECK(status_of([&] { d.push_image(1, 1, 1, static_cast<af_sample_format>(77)); }) ==
          AF_STATUS_INVALID_REQUEST);
    CHECK(status_of([&] { d.add_keyword(af::keyword::string("A", "\xff\xfe")); }) ==
          AF_STATUS_INVALID_REQUEST);
    alignas(8) char raw[16] = {};
    af_samples odd{AF_SAMPLE_FORMAT_U16, raw + 1, 4};
    float out[4];
    CHECK(status_of([&] { r.normalizer()(odd, out); }) == AF_STATUS_INVALID_REQUEST);

    // A refused call has no effect: the plan is not spent and the sink is not called.
    auto fresh = af::options(AF_FORMAT_FITS).plan(d);
    af_writer* none = nullptr;
    const auto path = scratch_path();
    const std::string name = af::detail::utf8(path);
    CHECK(af_plan_open_file(fresh.get(), af::to_c(name), 0x80, nullptr, &none, nullptr) ==
          AF_STATUS_INVALID_REQUEST);
    CHECK(af_plan_open_file(fresh.get(), af::to_c(name), 0, nullptr, nullptr, nullptr) ==
          AF_STATUS_INVALID_REQUEST);
    CHECK(!none && !std::filesystem::exists(path));
    fresh.open(to_memory(file, true));

    // A callback that claims more than it was asked for.
    af::source liar;
    liar.read = [](std::uint8_t*, std::size_t n) { return n + 1; };
    CHECK(status_of([&] { af::reader broken(std::move(liar)); }) == AF_STATUS_IO);
}

void timings() {
    const std::uint32_t side = 5000;
    const auto pixels = ramp(std::size_t(side) * side);
    af::document d;
    d.push_image(side, side, 1, AF_SAMPLE_FORMAT_U16);
    const auto time = [&](const char* what, const af::options& o) {
        double best = 1e9;
        for (int i = 0; i < 5; ++i) {
            af::sink null;
            null.write = [](const std::uint8_t*, std::size_t n) { return n; };
            const auto start = std::chrono::steady_clock::now();
            auto w = o.plan(d).open(std::move(null));
            w.write_image(pixels);
            w.finish();
            best = std::min(best, std::chrono::duration<double, std::milli>(
                                      std::chrono::steady_clock::now() - start)
                                      .count());
        }
        std::printf("%-44s %7.1f ms, best of 5\n", what, best);
    };
    time("no converter", af::options(AF_FORMAT_XISF));
    af::options builtin(AF_FORMAT_XISF);
    builtin.add_builtin_converter(AF_BUILTIN_CONVERTER_NORMALIZE);
    time("the library's normalize", builtin);
    af::options custom(AF_FORMAT_XISF);
    custom.add_sample_converter("mine", [](af::image_view, af_format, af::conversion a) {
        a.map<std::uint16_t, float>([](std::uint16_t v) {
             return v * (1.0f / 65535.0f);
         }).bounds(0, 1);
    });
    time("a C++ converter, one call per sample", custom);
    af::options table(AF_FORMAT_XISF);
    table.add_sample_converter("mine", [](af::image_view, af_format, af::conversion a) {
        a.map_table<std::uint16_t, float>([](std::uint16_t v) {
             return v * (1.0f / 65535.0f);
         }).bounds(0, 1);
    });
    time("the same function as a table", table);
}

int main(int argc, char**) {
    round_trips();
    exceptions();
    hooks();
    tables();
    first_exception_wins();
    references_and_stops();
    misuse();
    if (argc > 1) timings();
    std::puts("ok");
}
