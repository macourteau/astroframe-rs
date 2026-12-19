// Write one image to both formats from one description.
//
//     08_write_image
//     08_write_image out/pattern      keeps out/pattern.fits and out/pattern.xisf
//
// The writer writes what the caller states. A `document` describes the images, `options` says
// how to write, `plan` decides what that comes to, and `open` gives the writer that takes the
// samples. FITS and XISF come from the same document. The report of each write says what the
// file holds, and what it could not.
//
// The image is `uint16_t`. FITS has no unsigned 16-bit type, so it is stored as `BITPIX = 16`
// with the sign bit flipped and `BZERO = 32768` stated, which the report shows as an unsigned
// offset. Nobody asked for it: it is what FITS Table 11 says such an image is.
//
// With no stem the files go to the temporary directory and are removed before the program ends.

#include "astroframe.hpp"

#include <iomanip>
#include <iostream>
#include <random>

namespace af = astroframe;
namespace fs = std::filesystem;

namespace {

// The files written, removed on every way out unless the caller named a stem to keep them.
struct scratch {
    bool remove;
    std::vector<fs::path> paths;
    ~scratch() {
        std::error_code ignored;
        if (remove)
            for (const auto& path : paths) fs::remove(path, ignored);
    }
};

// What was written, in what form, and every finding.
void show(const af::report& report) {
    const af_report_info info = report.info();
    std::cout << std::boolalpha << af::format_name(info.target) << ": " << info.bytes_written
              << " bytes, lossless " << info.is_lossless << "\n";
    for (std::size_t n = 0; n < info.image_count; ++n) {
        const af_image_report image = report.image(n);
        std::cout << "  image " << n << ": supplied "
                  << af::sample_format_name(image.supplied_format) << ", written "
                  << af::sample_format_name(image.written_format) << ", stored "
                  << af::sample_format_name(image.stored_format) << ", sign bit flipped "
                  << image.unsigned_offset << ", scaling ";
        if (image.scaling.present)
            std::cout << std::fixed << std::setprecision(1)
                      << "Some(Fits { bscale: " << image.scaling.bscale
                      << ", bzero: " << image.scaling.bzero << " })\n";
        else std::cout << "None\n";
    }
    for (const af::finding& f : report.findings()) std::cout << "  " << f.sentence << "\n";
}

}  // namespace

int main(int argc, char** argv) try {
    const bool keep = argc > 1;
    const std::string unique = "astroframe_08_" + std::to_string(std::random_device()());
    const fs::path stem = keep ? fs::path(argv[1]) : fs::temp_directory_path() / unique;
    scratch written{!keep, {}};

    // The description. `push_image` fixes what the samples are. The rest is stated, and what is
    // not stated is not written.
    const std::uint32_t width = 64, height = 48;
    af::document document;
    af::image_ref image = document.push_image(width, height, 1, AF_SAMPLE_FORMAT_U16);
    image.set_bounds(0, 65535);
    // The three kinds of keyword. The kind chooses how a card is serialized, and nothing guesses
    // it from the text: a string is quoted, a literal is written as given, and commentary has no
    // value field.
    image.add_keyword(af::keyword::string("OBJECT", "a test pattern"));
    image.add_keyword(af::keyword::literal("EXPTIME", "30.0").with_comment("[s] exposure"));
    image.add_keyword(af::keyword::commentary("HISTORY", "written by 08_write_image"));

    // A diagonal ramp, whose every row differs.
    std::vector<std::uint16_t> samples(width * height);
    for (std::uint32_t i = 0; i < samples.size(); ++i)
        samples[i] = static_cast<std::uint16_t>((i % width + i / width) * 500);

    for (const af_format format : {AF_FORMAT_FITS, AF_FORMAT_XISF}) {
        fs::path path = stem;
        path += format == AF_FORMAT_FITS ? ".fits" : ".xisf";
        written.paths.push_back(path);
        // A refused plan creates no file: `open` throws the first reason.
        af::writer writer = af::options(format).plan(document).open(path);
        writer.write_image(samples);
        // The file is complete once `finish` has returned, and not when the writer goes away.
        show(writer.finish());
    }
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
