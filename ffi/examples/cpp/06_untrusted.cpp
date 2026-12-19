// Input you did not produce: the caps, and the classes of error.
//
//     06_untrusted suspect.fits
//
// Malformed input gives an `af::error`, never a crash, a hang or an unbounded allocation. The
// caps in `af_limits` bound what a valid header may ask for, and their defaults are sized for
// frames you produced yourself. Caps multiply: the most a header alone can make the library
// allocate at the defaults is about 1 GB, which is finite and far more than a service accepting
// uploads should hand an attacker. Lower them for a hostile source.
//
// What to take from it: start from the defaults and tighten, then act on `error::status()`,
// which says what to do next, and never on the message.

#include "astroframe.hpp"

#include <iostream>

namespace af = astroframe;

namespace {

af_decode_options tight() {
    // Always from the defaults: a zeroed struct would be caps of 0, which refuse every file.
    af_decode_options options = af::default_decode_options();
    af_limits& limits = options.limits;
    // Refuse a mosaic rather than walk 256 positions. Raise it if you have such files.
    limits.images_per_source = 8;
    // Bound the decode to something a request handler can afford. These are tight enough to
    // refuse real frames, mostly XISF masters whose compressed block must be held whole. A cap
    // nobody ever feels does nothing.
    limits.total_samples = 64 << 20;          // 64 megapixels
    limits.decoded_output_bytes = 256 << 20;  // the float destination
    limits.materialized_bytes = 256 << 20;    // what the library allocates for itself
    // The most effective against the 1 GB above, which is linear in it. Real long strings, a WCS
    // solution or a HISTORY trail, are kilobytes.
    limits.keyword_value_bytes = 64 << 10;
    limits.attribute_value_bytes = 64 << 10;
    return options;
}

const char* action(const af::error& e) {
    switch (e.status()) {
    case AF_STATUS_IO: return "the source could not be read — retry or report";
    case AF_STATUS_MALFORMED: return "the file is not valid — reject it";
    case AF_STATUS_UNSUPPORTED: return "valid, but this version does not read it — keep the file";
    case AF_STATUS_CHECKSUM_MISMATCH: return "the file says its own bytes are wrong — reject it";
    case AF_STATUS_LIMIT_EXCEEDED: return "a cap tripped — raise it deliberately, or refuse";
    case AF_STATUS_INVALID_REQUEST:
        return "this program asked for something impossible — a bug here";
    // A class added later, or a panic the library caught at its boundary. Refusing is the safe
    // answer to both.
    default: return "unrecognized class — refuse the source";
    }
}

std::size_t decode(const char* path) {
    af::reader reader(path, tight());
    std::size_t decoded = 0;
    std::vector<float> buffer;
    while (reader.next_image()) {
        // A decline is no error: this position is not one this version reads, and the others
        // may be. Treating it as a failure would throw away the images that do decode.
        const af::header header = reader.current_header();
        const af_header_info info = header.info();
        if (info.declined) {
            std::cerr << "  skipping a position: " << af::text(info.decline_reason) << "\n";
            continue;
        }
        // The size has passed the caps by now, which is what makes it safe to allocate.
        buffer.resize(reader.destination_len());
        try {
            reader.read_image_into(buffer.data(), buffer.size());
            ++decoded;
        } catch (const af::error& e) {
            // "Valid, but not read" gets the treatment of a decline: a FITS float master has no
            // range to normalize against, and is no attack. Anything else stops this source.
            if (e.status() != AF_STATUS_UNSUPPORTED) throw;
            std::cerr << "  skipping a position: " << e.what() << "\n";
        }
    }
    return decoded;
}

}  // namespace

int main(int argc, char** argv) {
    if (argc < 2) {
        std::cerr << "usage: 06_untrusted <frame>\n";
        return 2;
    }
    try {
        const std::size_t images = decode(argv[1]);
        std::cout << "decoded " << images << " image(s) from " << argv[1] << "\n";
    } catch (const af::error& e) {
        // The text already opens with the class.
        std::cerr << e.what() << "\n  -> " << action(e) << "\n";
        return 1;
    } catch (const std::exception& e) {
        // Not the library's answer: an allocation of this program's, for one.
        std::cerr << e.what() << "\n";
        return 1;
    }
}
