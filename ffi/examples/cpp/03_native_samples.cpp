// Native samples: decoding without normalizing.
//
//     03_native_samples frame.fits
//
// Two reasons to prefer this over tier 2. Some frames have no representable range, so normalized
// output is refused, and native samples still decode: this is the path that reads every file.
// And some programs want the file's own integers, not a rescaling of them.
//
// What to take from it: the file chooses the sample type. A program that expects one type calls
// `read_samples<std::uint16_t>()`, which refuses any other and never converts. One that takes
// what comes calls `read_samples()`, a `std::variant` of nine vectors, and visits it.

#include "astroframe.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <iostream>

namespace af = astroframe;

namespace {

// The extent in the file's own units. The visitor is instantiated for each of the nine types, so
// no integer is widened to a type that cannot hold it: no single one holds every `uint64_t` and
// every `int64_t`.
template <class T> void print_range(const std::vector<T>& samples) {
    if constexpr (std::is_floating_point_v<T>) {
        // NaN is passed through and not repaired, so it is counted and kept out of the range.
        T min = std::numeric_limits<T>::infinity(), max = -min;
        std::size_t nans = 0;
        for (const T v : samples) {
            if (std::isnan(v)) {
                ++nans;
                continue;
            }
            min = std::min(min, v);
            max = std::max(max, v);
        }
        std::printf("min %.6f  max %.6f  NaN %zu\n", double(min), double(max), nans);
    } else {
        const auto [min, max] = std::minmax_element(samples.begin(), samples.end());
        // `+` prints a byte as a number and not as a letter.
        std::cout << "min " << +*min << "  max " << +*max << "\n";
    }
}

}  // namespace

int main(int argc, char** argv) try {
    if (argc < 2) {
        std::cerr << "usage: 03_native_samples <frame.fits|frame.xisf>\n";
        return 2;
    }
    af::reader reader(argv[1]);

    while (reader.next_image()) {
        const af::header header = reader.current_header();
        const af_header_info info = header.info();
        if (info.declined) continue;

        const af::any_samples samples = reader.read_samples();
        std::cout << info.width << "x" << info.height << "x" << info.channels << "  "
                  << af::sample_format_name(info.sample_format) << "  ";
        std::visit([](const auto& typed) { print_range(typed); }, samples);
    }
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
