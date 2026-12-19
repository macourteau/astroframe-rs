// Several images in one document: different geometry, different sample type, metadata for the
// document as a whole and for each image.
//
//     12_multi_image
//     12_multi_image out/multi      keeps out/multi_*.fits and out/multi_xisf.xisf
//
// The document holds three images (a 16-bit frame, a float plane, an RGB thumbnail), and two
// keywords and a property of its own. The writer is opened once and asks which image it wants
// next: `image_index` says which, `remaining` says how many samples it still owes, and an empty
// `image_index` says it is done. A loop driven that way needs no count of its own.
//
// FITS has no document, so the layout follows from what the document states. Keywords of its own
// need a header to live in, and it is a primary HDU with no data followed by one extension per
// image. Without them, the first image is the primary HDU. `fits_layout` overrides that, and
// `AF_FITS_LAYOUT_EXTENSIONS` gives every image the same kind of HDU. The program prints the
// HDUs of each file it writes.

#include "astroframe.hpp"

#include <algorithm>
#include <fstream>
#include <iostream>

namespace af = astroframe;

namespace {

using bytes = std::vector<std::uint8_t>;

// The size, the HDUs of a FITS file, and what the report says about the document as a whole.
void show(const af::report& report, const bytes& file) {
    const af_report_info info = report.info();
    std::cout << "  " << file.size() << " bytes\n";
    if (info.target == AF_FORMAT_FITS) {
        // A FITS file is whole blocks of 2880 bytes, and an HDU's header begins its block with
        // `SIMPLE` or `XTENSION`. The samples here are not text, so no data block begins so.
        std::string hdus;
        for (std::size_t at = 0; at + 8 <= file.size(); at += 2880) {
            const std::string_view start(reinterpret_cast<const char*>(file.data()) + at, 8);
            if (start == "SIMPLE  ") hdus += hdus.empty() ? "primary" : ", primary";
            if (start == "XTENSION") hdus += hdus.empty() ? "extension" : ", extension";
        }
        std::cout << "  HDUs: " << hdus << "\n";
    }
    for (const af::finding& f : report.findings())
        if (!f.has_image && f.effect != AF_EFFECT_REFUSED) std::cout << "  " << f.sentence << "\n";
}

// One write of every image, driven by the writer's own count of what it still wants.
void write(const af_write_settings& settings, const af::document& document,
           const std::vector<af::samples>& samples, const std::string& label, const char* stem) {
    // A sink in memory. It is given no `seek`, so the writer goes forward only.
    bytes file;
    af::sink memory;
    memory.write = [&file](const std::uint8_t* data, std::size_t len) {
        file.insert(file.end(), data, data + len);
        return len;
    };
    af::writer writer = af::options(settings).plan(document).open(std::move(memory));
    while (const auto index = writer.image_index()) {
        std::cout << "  image " << *index << ": the writer wants " << writer.remaining()
                  << " samples\n";
        writer.write_image(samples[*index]);
    }
    show(writer.finish(), file);

    if (stem) {
        std::ofstream out;
        out.exceptions(std::ios::failbit | std::ios::badbit);
        out.open(std::string(stem) + "_" + label +
                     (settings.format == AF_FORMAT_FITS ? ".fits" : ".xisf"),
                 std::ios::binary);
        out.write(reinterpret_cast<const char*>(file.data()),
                  static_cast<std::streamsize>(file.size()));
        out.close();
    }
}

}  // namespace

int main(int argc, char** argv) try {
    const char* const stem = argc > 1 ? argv[1] : nullptr;

    // The document scope: what is true of the file, not of one image.
    af::document document;
    document.add_keyword(af::keyword::string("OBSERVER", "an observer"));
    document.add_keyword(af::keyword::literal("EQUINOX", "2000.0"));
    document.add_property(
        af::property::of_text("Observation:Object:Name", "String", "a test field"));

    // Three images, none like another. A reference names its image by position, so it stays good
    // when others are pushed.
    {
        af::image_ref frame = document.push_image(64, 48, 1, AF_SAMPLE_FORMAT_U16);
        frame.add_keyword(af::keyword::literal("EXPTIME", "30.0").with_comment("[s] exposure"));

        af::image_ref plane = document.push_image(32, 32, 1, AF_SAMPLE_FORMAT_F32);
        plane.set_bounds(0, 1);
        plane.add_property(af::property::of_text("Instrument:Camera:Name", "String", "a camera"));

        af::image_ref thumbnail = document.push_image(16, 16, 3, AF_SAMPLE_FORMAT_U8);
        auto attributes = thumbnail.attributes();
        attributes.color_space = AF_COLOR_SPACE_RGB;
        thumbnail.set_attributes(attributes);
    }

    std::vector<std::uint16_t> frame(64 * 48);
    std::vector<float> plane(32 * 32);
    std::vector<std::uint8_t> thumbnail(16 * 16 * 3);
    for (std::size_t i = 0; i < frame.size(); ++i) frame[i] = static_cast<std::uint16_t>(i * 20);
    for (std::size_t i = 0; i < plane.size(); ++i) plane[i] = static_cast<float>(i) / 1024.0f;
    for (std::size_t i = 0; i < thumbnail.size(); ++i) thumbnail[i] = static_cast<std::uint8_t>(i);
    // `af::samples` is a view that remembers its type, so one list holds all three.
    const std::vector<af::samples> samples{frame, plane, thumbnail};

    // The same images without the document's own keywords. A document is moved and never copied
    // by accident: `clone` is how a copy is asked for.
    af::document bare = document.clone();
    while (bare.keywords().size()) bare.remove_keyword(0);

    write(af::default_settings(AF_FORMAT_XISF), document, samples, "xisf", stem);

    const std::pair<af_fits_layout, std::string> layouts[] = {
        {AF_FITS_LAYOUT_DERIVED, "Derived"}, {AF_FITS_LAYOUT_EXTENSIONS, "Extensions"}};
    for (const bool keywords : {true, false})
        for (const auto& [layout, name] : layouts) {
            std::cout << "\nFITS, " << (keywords ? "with document keywords" : "without") << ", "
                      << name << "\n";
            af_write_settings settings = af::default_settings(AF_FORMAT_FITS);
            settings.fits_layout = layout;
            write(settings, keywords ? document : bare, samples,
                  (keywords ? "fits_keywords_" : "fits_bare_") + name, stem);
        }
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
