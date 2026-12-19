// Tier 2: decode a whole image to normalized `float`.
//
//     02_read_image frame.xisf
//
// `read_image()` allocates and returns a `std::vector<float>`, which is the one-frame shape.
// `read_image_into(pointer, count)` fills memory the caller owns, which is what a loop over many
// frames wants, and what a buffer of an image library wants too: there is no copy in between.
//
// What to take from it: one buffer serves every frame, and a frame that has no range to be
// normalized against is an answer to handle and not a reason to stop.

#include "astroframe.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <iostream>

namespace af = astroframe;

namespace {

struct summary {
    float min = std::numeric_limits<float>::infinity();
    float max = -std::numeric_limits<float>::infinity();
    double mean = 0;
    std::size_t nans = 0;
};

// Normalized output is within 0 to 1, so only NaN needs a decision. It is passed through from
// float sources and not repaired: count it, because a silent skip is how a bad frame looks fine.
summary summarize(const std::vector<float>& samples) {
    summary s;
    double sum = 0;
    for (const float v : samples) {
        if (std::isnan(v)) {
            ++s.nans;
            continue;
        }
        s.min = std::min(s.min, v);
        s.max = std::max(s.max, v);
        sum += v;
    }
    s.mean = sum / static_cast<double>(samples.size() - s.nans);
    return s;
}

}  // namespace

int main(int argc, char** argv) try {
    if (argc < 2) {
        std::cerr << "usage: 02_read_image <frame.fits|frame.xisf>\n";
        return 2;
    }
    af::reader reader(argv[1]);
    std::vector<float> buffer;

    while (reader.next_image()) {
        const af::header header = reader.current_header();
        const af_header_info info = header.info();
        if (info.declined) continue;

        // The destination must have exactly the size the reader states: another one is refused
        // and never truncated. `resize` allocates only when a frame is the largest so far.
        buffer.resize(reader.destination_len());

        // Not every frame has a representable range. A FITS float frame typically has none, and
        // normalized output is then refused, as unsupported, and not invented. That is a
        // property of the file: 03_native_samples reads such a frame, and
        // 07_channels_and_bounds supplies a range. Any other error is rethrown, since the
        // buffer then holds nothing worth a summary.
        try {
            reader.read_image_into(buffer.data(), buffer.size());
        } catch (const af::error& e) {
            if (e.status() != AF_STATUS_UNSUPPORTED) throw;
            std::printf("%ux%ux%u  no normalized output: %s\n", info.width, info.height,
                        info.channels, e.what());
            continue;
        }

        const summary s = summarize(buffer);
        std::printf("%ux%ux%u  min %.6f  max %.6f  mean %.6f  NaN %zu\n", info.width, info.height,
                    info.channels, s.min, s.max, s.mean, s.nans);
    }
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
