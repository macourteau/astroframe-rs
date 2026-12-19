// `select_channel` and `set_bounds`: narrowing a decode, and supplying a range the file lacks.
//
//     07_channels_and_bounds frame.fits
//     07_channels_and_bounds frame.fits 1
//
// `set_bounds` is the way out for a frame with no usable range. A FITS float frame states none,
// so normalized output is refused and not invented. A caller who knows the range says so, and
// the frame normalizes.
//
// This program measures the frame's own range from native samples and normalizes against it.
// That is an autostretch, and it is this program's policy and not the library's.
//
// What to take from it: both settings apply to the current image alone, and `next_image` resets
// them, so a file of several images needs them stated for each.

#include "astroframe.hpp"

#include <algorithm>
#include <charconv>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <iostream>

namespace af = astroframe;

namespace {

// The shortest decimal that reads back as `v`.
std::string number(double v) {
    char text[400];
    return {text, std::to_chars(text, text + sizeof text, v, std::chars_format::fixed).ptr};
}

// The first image's least and greatest sample, NaN aside, read natively because that works for
// a frame with no range too.
std::optional<std::pair<double, double>> measure_range(const char* path) {
    af::reader reader(path);
    if (!reader.next_image()) return std::nullopt;
    const af::header header = reader.current_header();
    if (header.info().declined) return std::nullopt;

    // `double` is what the normalization itself widens every sample to, so it is the right type
    // to state a range in.
    double lo = std::numeric_limits<double>::infinity(), hi = -lo;
    std::visit(
        [&](const auto& samples) {
            for (const auto sample : samples) {
                const double v = static_cast<double>(sample);
                if (std::isnan(v)) continue;
                lo = std::min(lo, v);
                hi = std::max(hi, v);
            }
        },
        reader.read_samples());
    if (!std::isfinite(lo) || !std::isfinite(hi)) return std::nullopt;
    return std::pair(lo, hi);
}

}  // namespace

int main(int argc, char** argv) try {
    if (argc < 2) {
        std::cerr << "usage: 07_channels_and_bounds <frame> [channel]\n";
        return 2;
    }
    // Parsed whole or refused: a typo read as "every channel" would be a silent wrong answer.
    std::optional<std::uint32_t> channel;
    if (argc > 2) {
        const char* const end = argv[2] + std::strlen(argv[2]);
        std::uint32_t k = 0;
        const auto [stop, failed] = std::from_chars(argv[2], end, k);
        if (failed != std::errc() || stop != end) {
            std::cerr << "channel: " << argv[2] << " is not a channel number\n";
            return 2;
        }
        channel = k;
    }

    const auto range = measure_range(argv[1]);
    if (!range) {
        std::cout << "nothing to measure in " << argv[1] << "\n";
        return 0;
    }
    const auto [lo, hi] = *range;
    std::cout << "native range: " << number(lo) << " .. " << number(hi) << "\n";

    // The second pass opens the file again, because a reader walks forward only.
    af::reader reader(argv[1]);
    reader.next_image();
    const af::header header = reader.current_header();
    const af_header_info info = header.info();

    // Only where the file has none. Overriding a declared range would rescale a frame whose
    // author already said what its range was.
    if (!info.attributes.has_bounds) {
        std::cout << "the file states no range; supplying the measured one\n";
        reader.set_bounds(lo, hi);
    }

    // This narrows the decode itself: the channels not wanted are skipped where the file stores
    // them apart, so it reads less and needs a smaller buffer.
    if (channel) {
        if (*channel >= info.channels) {
            std::cerr << "channel " << *channel << " is beyond the frame's " << info.channels
                      << "\n";
            return 1;
        }
        reader.select_channel(*channel);
        std::cout << "decoding channel " << *channel << " of " << info.channels << "\n";
    }

    // Sized after both settings, which `read_image` does: the reader knows what it will produce.
    const std::vector<float> image = reader.read_image();
    float min = std::numeric_limits<float>::infinity(), max = -min;
    for (const float v : image) {
        if (std::isnan(v)) continue;
        min = std::min(min, v);
        max = std::max(max, v);
    }
    std::cout << image.size() << " samples normalized, ";
    std::printf("min %.6f max %.6f\n", min, max);
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
