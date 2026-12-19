// A same-format copy that holds no image.
//
//     10_streamed_copy frame.fits
//     10_streamed_copy frame.xisf copy.xisf
//
// A reader and a writer compose from three calls, and the order is the point: the document is
// complete before the first byte is written.
//
// 1. The description: `document.push_header(reader.current_header())` for each image.
// 2. The block values: `fetch_properties(reader)` on the document and on each image, with the
//    reader that reported them. A plan works on bytes in memory and never fetches.
// 3. The samples: `writer.write_at(chunk.offset, chunk.samples)` for each chunk of a second
//    reader. One chunk is in memory at a time, and it is passed on without a copy.
//
// One image needs one reader, on a pipe too: that pass takes the three steps in order. Several
// images need a second reader for the pixels, as here, because the first has walked past them.
//
// The copy goes to a sink that discards it unless a path is given.

#include "astroframe.hpp"

#include <algorithm>
#include <iostream>

namespace af = astroframe;

namespace {

// Every image the first pass described, in the same order, chunk by chunk. A file and a sink of
// the caller's give the same type of writer, so one loop serves both.
af::report copy(af::reader reader, af::writer writer) {
    while (reader.next_image()) {
        const af::header header = reader.current_header();
        if (header.info().declined) continue;
        reader.for_each_chunk(
            [&](const af::chunk& chunk) { writer.write_at(chunk.offset, chunk.samples); });
    }
    return writer.finish();
}

// The findings by effect and never their text: a finding names a keyword or property of the
// frame, and what a frame says about itself is not for this program to print.
void summarize(const af::report& report) {
    const af_report_info info = report.info();
    std::cout << info.bytes_written << " bytes written, lossless " << std::boolalpha
              << info.is_lossless << "\n";
    const std::pair<af_effect, const char*> effects[] = {
        {AF_EFFECT_NOT_WRITTEN, "NotWritten"},
        {AF_EFFECT_ALTERED, "Altered"},
        {AF_EFFECT_CONVERTED, "Converted"},
        {AF_EFFECT_NON_CONFORMING, "NonConforming"},
        {AF_EFFECT_NOTE, "Note"}};
    const std::vector<af::finding> findings = report.findings();
    for (const auto& [effect, name] : effects) {
        const auto count =
            std::count_if(findings.begin(), findings.end(),
                          [e = effect](const af::finding& f) { return f.effect == e; });
        if (count) std::cout << "  " << count << " findings: " << name << "\n";
    }
}

}  // namespace

int main(int argc, char** argv) try {
    if (argc < 2) {
        std::cerr << "usage: 10_streamed_copy <frame> [out]\n";
        return 2;
    }

    // Pass one: the description, then every block value, then the plan.
    af::reader reader(argv[1]);
    const auto format = static_cast<af_format>(reader.format());
    af::document document;
    std::size_t positions = 0;
    while (reader.next_image()) {
        ++positions;
        // A position this version will not read is skipped, here and in the second pass.
        const af::header header = reader.current_header();
        if (!header.info().declined) document.push_header(header);
    }
    if (document.image_count() == 0) {
        std::cerr << af::format_name(format) << ": no position of " << positions
                  << " can be read, so there is nothing to copy\n";
        return 1;
    }
    document.fetch_properties(reader);
    for (std::size_t i = 0; i < document.image_count(); ++i)
        document.image(i).fetch_properties(reader);
    std::cout << af::format_name(format) << ": " << document.image_count() << " of " << positions
              << " positions copied\n";

    // What the write would hold, asked of the plan before any sink exists. The samples arrive
    // in runs, which is what `write_at` is.
    af::plan plan = af::options(format).plan(document);
    const char* const kinds[] = {"?", "Streaming", "Image", "Unit"};
    for (const af_sink_kind sink : {AF_SINK_KIND_SEQUENTIAL, AF_SINK_KIND_SEEKABLE}) {
        const auto [kind, bytes] = plan.residency(sink, AF_SUPPLY_RUNS);
        std::cout << "residency, " << (sink == AF_SINK_KIND_SEQUENTIAL ? "Sequential" : "Seekable")
                  << " sink: " << kinds[kind] << " { bytes: " << bytes << " }, at most " << bytes
                  << " bytes\n";
    }

    // Pass two: a second reader for the pixels. `CREATE_NEW` refuses a file that exists, which
    // also keeps a copy onto its own input from truncating it. A sink is a `write` function, and
    // one that also has a `seek` lets the writer patch what it learns late.
    af::sink discard;
    discard.write = [](const std::uint8_t*, std::size_t len) { return len; };
    af::reader pixels(argv[1]);
    summarize(copy(std::move(pixels), argc > 2 ? plan.open(argv[2], AF_OPEN_FLAGS_CREATE_NEW)
                                               : plan.open(std::move(discard))));
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
