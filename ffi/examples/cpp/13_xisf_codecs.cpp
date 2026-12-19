// The XISF storage options, one row each.
//
//     13_xisf_codecs
//     13_xisf_codecs out/codecs      keeps the files
//
// Every option of an XISF write is a field of `af_write_settings`, and none of them changes a
// sample: the codec, shuffling, the level, the subblock size, the checksum, the byte order and
// where the block is stored decide the bytes, and a reread gives the samples back. The table
// writes two images under each row, a smooth one and one of noise, and prints what the report
// says of the block: the compression the plan resolved, and the size of the block as stored.
//
// The noise image is the instructive one. No codec shortens it, so the writer stores its block
// as its plain bytes and says so in a note. A shuffled block that did not shrink is stored raw
// under the `compression` attribute instead.
//
// Writing zstd is a build option of the library. Without it the zstd rows print the refusal, and
// the finding says which feature to turn on: what a build lacks is an answer at run time.

#include "astroframe.hpp"

#include <algorithm>
#include <fstream>
#include <iomanip>
#include <iostream>

namespace af = astroframe;

namespace {

struct row {
    std::string name;
    af_write_settings settings = af::default_settings(AF_FORMAT_XISF);
    bool interleaved = false;
};

const char* codec_name(std::uint32_t codec) {
    const char* const names[] = {"none", "zlib", "lz4", "zstd"};
    return codec <= AF_CODEC_ZSTD ? names[codec] : "?";
}

std::vector<row> table() {
    std::vector<row> rows;
    rows.push_back({"plain"});
    for (const af_codec codec : {AF_CODEC_ZLIB, AF_CODEC_LZ4, AF_CODEC_ZSTD})
        for (const bool shuffle : {false, true}) {
            row r{std::string(codec_name(codec)) + (shuffle ? " shuffled" : " ")};
            r.settings.compression.codec = codec;
            r.settings.compression.shuffle = shuffle;
            rows.push_back(r);
        }

    // The rest vary one setting each on top of zlib.
    const auto zlib = [&rows](const char* name) -> row& {
        rows.push_back({name});
        rows.back().settings.compression.codec = AF_CODEC_ZLIB;
        return rows.back();
    };
    auto& level = zlib("zlib level 9").settings.compression;
    level.has_level = true;
    level.level = 9;
    auto& subblocks = zlib("zlib, subblocks of 4 KiB").settings.compression;
    subblocks.subblocks = AF_SUBBLOCKS_BYTES;
    subblocks.subblock_bytes = 4096;
    zlib("zlib, sha-256").settings.checksum = AF_CHECKSUM_SHA256;
    zlib("zlib, big-endian").settings.byte_order = AF_BYTE_ORDER_BIG;
    zlib("zlib, embedded in the header").settings.location = AF_BLOCK_LOCATION_EMBEDDED_BASE64;
    zlib("zlib, Normal storage").interleaved = true;
    return rows;
}

// What the report says of one block: the compression the plan resolved, and the stored size.
std::string cell(const af_image_report& image) {
    const std::string stored =
        image.has_stored_bytes ? std::to_string(image.stored_bytes) + " bytes" : "?";
    const af_compression& c = image.compression;
    if (!c.codec) return "stored plain, " + stored;
    std::string out = std::string(codec_name(c.codec)) + " shuffle " +
                      (c.shuffle ? "true" : "false") + " level " +
                      (c.has_level ? "Some(" + std::to_string(c.level) + ")" : "None");
    if (c.subblocks == AF_SUBBLOCKS_AUTO) out += " Auto";
    else if (c.subblocks == AF_SUBBLOCKS_WHOLE) out += " Whole";
    else out += " Bytes(" + std::to_string(c.subblock_bytes) + ")";
    return out + ", " + stored;
}

}  // namespace

int main(int argc, char** argv) try {
    const char* const stem = argc > 1 ? argv[1] : nullptr;

    // Three channels of 64 by 64: a smooth ramp, and noise from a fixed generator.
    const std::uint32_t width = 64, height = 64, channels = 3;
    std::vector<std::uint16_t> smooth(width * height * channels), noise(smooth.size());
    std::uint64_t state = 0x2545f4914f6cdd1d;
    for (std::uint32_t i = 0; i < smooth.size(); ++i) {
        smooth[i] = static_cast<std::uint16_t>((i % width) * 400 + (i / width % height) * 8);
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        noise[i] = static_cast<std::uint16_t>(state >> 24);
    }

    // Pixel storage is a fact of the image and not a setting of the write.
    af::document planar;
    planar.push_image(width, height, channels, AF_SAMPLE_FORMAT_U16);
    af::document interleaved = planar.clone();
    af::image_ref image = interleaved.image(0);
    auto attributes = image.attributes();
    attributes.pixel_storage = AF_PIXEL_STORAGE_NORMAL;
    image.set_attributes(attributes);

    std::cout << std::left << std::setw(28) << "row" << " " << std::setw(66) << "smooth image"
              << " noise image\n";
    int n = 0;
    for (const row& r : table()) {
        const std::string number = (n < 10 ? "0" : "") + std::to_string(n);
        ++n;
        const af::options options(r.settings);
        const af::document& document = r.interleaved ? interleaved : planar;
        std::cout << std::setw(28) << r.name << " ";

        // A refusal is an answer, and its first finding is the reason.
        if (const af::plan plan = options.plan(document); plan.is_refused()) {
            const af::report report = plan.report();
            const std::vector<af::finding> findings = report.findings();
            const auto refusal =
                std::find_if(findings.begin(), findings.end(),
                             [](const af::finding& f) { return f.effect == AF_EFFECT_REFUSED; });
            std::cout << "refused: " << refusal->sentence << "\n";
            continue;
        }

        // A plan is spent by opening it, so each image gets one of its own. The options are
        // reused.
        const auto write = [&](const std::vector<std::uint16_t>& samples, const char* what) {
            std::ofstream out;
            out.exceptions(std::ios::failbit | std::ios::badbit);
            if (stem)
                out.open(std::string(stem) + "_" + number + "_" + what + ".xisf", std::ios::binary);
            af::sink sink;
            sink.write = [&](const std::uint8_t* data, std::size_t len) {
                if (stem)
                    out.write(reinterpret_cast<const char*>(data),
                              static_cast<std::streamsize>(len));
                return len;
            };
            af::writer writer = options.plan(document).open(std::move(sink));
            writer.write_image(samples);
            const af::report report = writer.finish();
            if (stem) out.close();  // A destructor would keep a failed last write to itself.
            return cell(report.image(0));
        };
        std::cout << std::setw(66) << write(smooth, "smooth") << " ";
        std::cout << write(noise, "noise") << "\n";
    }
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
