// Tier 3: chunked delivery, and a forward-only source.
//
//     05_streaming frame.fits
//     cat frame.fits | 05_streaming
//
// What to take from it:
//
// - `granularity` says whether streaming buys anything, before a pixel is decoded. `ROWS` is the
//   win. `WHOLE_IMAGE` means the frame is held in memory either way and tier 2 is simpler: a
//   compressed single-block XISF image is one.
// - A chunk carries the file's own samples, and normalizing it is one call on the `normalizer`
//   of the image. The buffer assembled that way is bit for bit what `read_image_into` fills.
// - `af::source` reads from anything: two `std::function`s, and one of them may be left empty. A
//   source without `seek` is read forward only, as a pipe or a socket must be. What needs to
//   move backwards is refused there, and says so.

#include "astroframe.hpp"

#include <algorithm>
#include <charconv>
#include <cstdio>
#include <cstring>
#include <iostream>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

namespace af = astroframe;

namespace {

// The shortest decimal that reads back as `v`.
std::string number(double v) {
    char text[400];
    return {text, std::to_chars(text, text + sizeof text, v, std::chars_format::fixed).ptr};
}

// Standard input, forward only. The library buffers what it asks of a source, so the callback
// need not. A failure is reported by throwing: the exception crosses the library and comes out
// of the call on the reader that needed the bytes.
af::source standard_input() {
#ifdef _WIN32
    _setmode(_fileno(stdin), _O_BINARY);  // Text mode would translate line ends.
#endif
    af::source s;
    s.read = [](std::uint8_t* buffer, std::size_t len) {
        const std::size_t n = std::fread(buffer, 1, len, stdin);
        if (n == 0 && std::ferror(stdin)) throw std::runtime_error("standard input failed");
        return n;
    };
    return s;
}

void run(af::reader reader) {
    std::cout << af::format_name(reader.format()) << " frame, "
              << (reader.is_seekable() ? "seekable" : "forward-only") << " source\n";

    while (reader.next_image()) {
        const af::header header = reader.current_header();
        const af_header_info info = header.info();
        if (info.declined) continue;
        if (info.granularity == AF_GRANULARITY_ROWS)
            std::cout << "streams by rows — chunking is worth it\n";
        else if (info.granularity == AF_GRANULARITY_BLOCK)
            std::cout << "streams in " << info.subblocks
                      << " blocks — partial, but better than nothing\n";
        else std::cout << "WholeImage — the whole frame is held either way; tier 2 is simpler\n";

        // Asked for before the pixels, and after any `select_channel` or `set_bounds`, since it
        // describes what this reader will produce. An image with no usable range is refused
        // here and not normalized against an invented one.
        std::optional<af::normalizer> normalize;
        try {
            normalize = reader.normalizer();
        } catch (const af::error& e) {
            if (e.status() != AF_STATUS_UNSUPPORTED && e.status() != AF_STATUS_MALFORMED) throw;
            std::cout << "  no normalized output: " << e.what() << "\n";
            continue;
        }
        const auto [lo, hi] = normalize->range();
        std::cout << "  normalizing against " << number(lo) << ".." << number(hi) << "\n";

        std::vector<float> assembled(reader.destination_len());
        std::size_t chunks = 0, largest = 0;
        reader.for_each_chunk([&](const af::chunk& chunk) {
            ++chunks;
            largest = std::max(largest, chunk.samples.len);
            // `offset` is a place in the buffer being filled, so there is nothing to compute.
            // `channel` is the file's channel index, and the two disagree under
            // `select_channel`: do not derive one from the other.
            (*normalize)(chunk.samples, assembled.data() + chunk.offset);
        });
        std::cout << "  " << chunks << " chunks, " << assembled.size() << " samples, largest chunk "
                  << largest << " samples\n";

        // Decoding the image again moves backwards, so the cross-check needs a file. Compared as
        // bytes, because `==` on floats accepts a zero of the wrong sign.
        if (reader.is_seekable()) {
            const std::vector<float> whole = reader.read_image();
            const bool same =
                whole.size() == assembled.size() &&
                std::memcmp(whole.data(), assembled.data(), whole.size() * sizeof(float)) == 0;
            std::cout << "  bit-identical to read_image_into: " << std::boolalpha << same << "\n";
        }
    }
}

}  // namespace

int main(int argc, char** argv) try {
    if (argc > 1) {
        run(af::reader(argv[1]));
    } else {
        std::cerr << "(no path given: reading a frame from stdin, forward-only)\n";
        run(af::reader(standard_input()));
    }
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
