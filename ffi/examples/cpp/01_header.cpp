// Tier 1: everything there is to learn without decoding a pixel.
//
//     01_header frame.fits
//
// Opening a reader and reading a header reads no pixel byte. For a sweep over the metadata of a
// night's frames that is the whole job, and it is the same code for FITS and XISF.
//
// What to take from it: a file holds image positions, not one image; a position that cannot be
// decoded says why and the rest of the file still walks; and every field the file may leave out
// has a "not stated" value, 0 for a code and an absent string for text.

#include "astroframe.hpp"

#include <charconv>
#include <iomanip>
#include <iostream>

namespace af = astroframe;

namespace {

// The shortest decimal that reads back as `v`, without an exponent: a stream would round to six
// digits, and a bound is a number somebody may copy.
std::string number(double v) {
    char text[400];
    return {text, std::to_chars(text, text + sizeof text, v, std::chars_format::fixed).ptr};
}

// One line for a fact the file stated, and silence for one it did not. A FITS frame has no
// orientation to report, and that is no defect.
void report(const char* label, std::optional<std::string_view> value) {
    if (value) std::cout << "  " << std::left << std::setw(11) << label << " " << *value << "\n";
}

// The range normalized output is computed against, and where it came from, which lets a caller
// tell "the file said so" from "the format's default applied" from "there is none".
std::string bounds(const af_header_info& info) {
    const auto& a = info.attributes;
    const std::string range = number(a.bounds_lo) + ".." + number(a.bounds_hi);
    switch (info.bounds_state) {
    case AF_BOUNDS_STATE_FORMAT_DEFAULT: return range + " (format default)";
    case AF_BOUNDS_STATE_DECLARED: return range + " (declared by the file)";
    case AF_BOUNDS_STATE_CALLER_SUPPLIED: return range + " (supplied by a caller)";
    // No rejection: native samples still decode, as 03_native_samples shows.
    case AF_BOUNDS_STATE_NO_FORMAT_DEFAULT:
        return "unavailable (NoFormatDefault) — normalization is refused";
    case AF_BOUNDS_STATE_INVALID_DECLARED:
        return "unavailable (InvalidDeclared) — normalization is refused";
    }
    // Codes cross as plain integers, and a later library may have one this program does not know.
    return "unknown";
}

void describe(const af::header& header) {
    // Plain data. Its strings borrow from `header`, which is why the caller keeps that alive.
    const af_header_info info = header.info();

    // Check this before anything else: the geometry below may be 0 here.
    if (info.declined) {
        const char* const why = info.declined == AF_STATUS_MALFORMED           ? "malformed"
                                : info.declined == AF_STATUS_UNSUPPORTED       ? "unsupported"
                                : info.declined == AF_STATUS_LIMIT_EXCEEDED    ? "limit exceeded"
                                : info.declined == AF_STATUS_CHECKSUM_MISMATCH ? "checksum mismatch"
                                                                               : "declined";
        std::cout << "  declined    " << why << ": " << af::text(info.decline_reason) << "\n";
        return;
    }

    // The three axes are all known or all 0.
    if (info.width)
        std::cout << "  geometry    " << info.width << " x " << info.height << " x "
                  << info.channels << "\n";
    else std::cout << "  geometry    incomplete\n";
    if (info.sample_format)
        std::cout << "  samples     " << af::sample_format_name(info.sample_format) << " ("
                  << af::sample_size(info.sample_format) << " bytes each)\n";
    std::cout << "  bounds      " << bounds(info) << "\n";

    // How much of the input the decoder must hold before it can produce any sample. Worth
    // reading before deciding to stream, as 05_streaming does.
    std::cout << "  streaming   ";
    if (info.granularity == AF_GRANULARITY_ROWS) std::cout << "Rows\n";
    else if (info.granularity == AF_GRANULARITY_BLOCK)
        std::cout << "Block { subblocks: " << info.subblocks << " }\n";
    else std::cout << "WholeImage\n";

    // Text is in the file's own spelling, `BOTTOM-UP` and so on, since that is what a program
    // re-emitting the fact writes.
    const auto& a = info.attributes;
    report("row order", af::opt(info.row_order));
    report("orientation", af::opt(a.orientation));
    report("image type", af::opt(a.image_type));
    const char* const colors[] = {"?", "Gray", "RGB", "CIELab"};
    if (a.color_space) report("color", colors[a.color_space <= 3 ? a.color_space : 0]);
    if (a.pixel_storage)
        report("storage", a.pixel_storage == AF_PIXEL_STORAGE_PLANAR ? "Planar" : "Normal");
    if (const auto pattern = af::opt(a.cfa_pattern))
        std::cout << "  CFA         " << *pattern << " (" << a.cfa_width << "x" << a.cfa_height
                  << ")\n";

    std::cout << "  keywords    " << header.keywords().size() << "\n";
    std::cout << "  properties  " << header.properties().size() << "\n";
}

}  // namespace

int main(int argc, char** argv) try {
    if (argc < 2) {
        std::cerr << "usage: 01_header <frame.fits|frame.xisf>\n";
        return 2;
    }
    const char* const path = argv[1];

    af::reader reader(path);

    // Which container this is, decided by the leading bytes and not by the extension.
    std::cout << path << ": " << af::format_name(reader.format()) << "\n";

    // FITS calls the positions HDUs and XISF calls them <Image> elements. `next_image` walks
    // both and returns false at the end.
    int positions = 0;
    while (reader.next_image()) {
        std::cout << "--- position " << ++positions << " ---\n";
        describe(reader.current_header());
    }
    if (positions == 0) std::cout << "no image positions in " << path << "\n";
} catch (const std::exception& e) {
    // `af::error`, which carries a class as well as this text. 06_untrusted acts on the class.
    std::cerr << e.what() << "\n";
    return 1;
}
