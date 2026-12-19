// The two hooks on the samples: a converter that changes them on their way to the file, and an
// observer that measures them without a second pass.
//
//     14_sample_hooks
//
// The library's own converter, `AF_BUILTIN_CONVERTER_NORMALIZE`, turns an integer image into
// `float` between 0 and 1, which is what a reader reports when asked for normalized samples. It
// is asked once per image when the plan is made, and the plan says what it did: the image is
// written as `F32`, the report holds a `Converted` finding on the samples, and the write is no
// longer sample-lossless.
//
// An `observer` is shown every run twice, as supplied and as converted. This one keeps the least
// and greatest value of each.
//
// The program then writes the same conversion as a converter of its own, in both forms there
// are. `map` takes a function of one sample and calls it for each one. `map_table` calls it once
// for each value an 8- or 16-bit sample can have and looks the answers up afterwards, which is
// the faster form for an image of more than 65536 samples. The two write the same file.

#include "astroframe.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <iostream>

namespace af = astroframe;

namespace {

struct extent {
    double lo = std::numeric_limits<double>::infinity();
    double hi = -lo;

    // Widen by a run of any sample type, NaN aside. `visit` gives the typed pointer.
    void add(const af::samples& run) {
        run.visit([this](const auto* data, std::size_t len) {
            for (std::size_t i = 0; i < len; ++i) {
                const double v = static_cast<double>(data[i]);
                if (std::isnan(v)) continue;
                lo = std::min(lo, v);
                hi = std::max(hi, v);
            }
        });
    }
};

struct written {
    std::vector<std::uint8_t> file;
    extent before, after;
    af::report report;
};

written write(const af::options& options, const af::document& document,
              const std::vector<std::uint16_t>& samples) {
    std::vector<std::uint8_t> file;
    af::sink memory;
    memory.write = [&](const std::uint8_t* data, std::size_t len) {
        file.insert(file.end(), data, data + len);
        return len;
    };
    // The writer keeps the observer's functions, so what they refer to must outlive it.
    extent before, after;
    af::observer watch;
    watch.before_conversion = [&](const af_run& run) { before.add(run.samples); };
    watch.after_conversion = [&](const af_run& run) { after.add(run.samples); };

    af::writer writer = options.plan(document).open(std::move(memory), std::move(watch));
    writer.write_image(samples);
    af::report report = writer.finish();
    return {std::move(file), before, after, std::move(report)};
}

// What the library's converter computes for a 16-bit sample, step for step: the reciprocal of
// the range is rounded to `float` before the product is.
float normalize(std::uint16_t v) { return std::min(v * (1.0f / 65535.0f), 1.0f); }

// A sample converter is asked about each image when the plan is made. Leaving `answer` alone
// means the image is written as it is, and `bounds` states the range of what comes out.
void by_map(af::image_view image, af_format, af::conversion answer) {
    if (image.info().sample_format != AF_SAMPLE_FORMAT_U16) return;
    answer.map<std::uint16_t, float>(normalize).bounds(0, 1);
}
void by_table(af::image_view image, af_format, af::conversion answer) {
    if (image.info().sample_format != AF_SAMPLE_FORMAT_U16) return;
    answer.map_table<std::uint16_t, float>(normalize).bounds(0, 1);
}

}  // namespace

int main() try {
    // A synthetic 16-bit ramp that uses part of the range.
    const std::uint32_t width = 64, height = 32;
    af::document document;
    document.push_image(width, height, 1, AF_SAMPLE_FORMAT_U16);
    std::vector<std::uint16_t> samples(width * height);
    for (std::size_t i = 0; i < samples.size(); ++i)
        samples[i] = static_cast<std::uint16_t>(i * 20);

    std::cout << std::boolalpha;
    for (const af_format format : {AF_FORMAT_XISF, AF_FORMAT_FITS}) {
        // An XISF file states when it was made. A fixed time lets the files below be compared.
        af_write_settings settings = af::default_settings(format);
        settings.has_creation_time = true;

        af::options builtin(settings);
        builtin.add_builtin_converter(AF_BUILTIN_CONVERTER_NORMALIZE);
        const written w = write(builtin, document, samples);

        std::cout << af::format_name(format) << ": " << w.file.size() << " bytes\n";
        std::printf("  observed as supplied  (%.1f, %.1f)\n", w.before.lo, w.before.hi);
        std::printf("  observed as converted (%.1f, %.16g)\n", w.after.lo, w.after.hi);
        const af_image_report image = w.report.image(0);
        std::cout << "  supplied " << af::sample_format_name(image.supplied_format) << ", written "
                  << af::sample_format_name(image.written_format) << ", stored "
                  << af::sample_format_name(image.stored_format) << "\n";
        const af_report_info info = w.report.info();
        std::cout << "  samples lossless " << info.samples_lossless << ", metadata lossless "
                  << info.metadata_lossless << "\n";
        for (const af::finding& f : w.report.findings())
            if (f.effect == AF_EFFECT_CONVERTED) std::cout << "  " << f.sentence << "\n";

        const std::pair<const char*, af::options::sample_converter> own[] = {
            {"map", by_map}, {"map_table", by_table}};
        for (const auto& [name, converter] : own) {
            af::options custom(settings);
            custom.add_sample_converter(name, converter);
            std::cout << "  the same through " << name << ": identical file "
                      << (write(custom, document, samples).file == w.file) << "\n";
        }
    }
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
