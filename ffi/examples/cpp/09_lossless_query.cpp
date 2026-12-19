// Ask before you write. `options.plan(document)` answers what a write would do, every loss
// listed with its item and its cause, before a file exists. Nothing in this program opens a
// file or supplies a sample.
//
//     09_lossless_query
//
// What to take from it: a plan is cheap and answers three questions. Would the write be refused,
// what would it lose, and how much would it hold in memory.

#include "astroframe.hpp"

#include <iostream>

namespace af = astroframe;

namespace {

template <class Which>
void print_findings(const af::report& report, const char* lead, Which which) {
    for (const af::finding& f : report.findings())
        if (which(f)) std::cout << lead << f.sentence << "\n";
}

// A plan's verdict: whether it is refused, and the four answers to "is it lossless".
void show(const char* what, const af::plan& plan) {
    const af::report report = plan.report();
    const af_report_info info = report.info();
    std::cout << what << ":\n"
              << "  is_refused        " << info.is_refused << "\n"
              << "  samples_lossless  " << info.samples_lossless << "\n"
              << "  metadata_lossless " << info.metadata_lossless << "\n"
              << "  is_lossless       " << info.is_lossless << "\n"
              << "  is_verbatim       " << info.is_verbatim << "\n";
    print_findings(
        report, "  refused: ", [](const af_finding& f) { return f.effect == AF_EFFECT_REFUSED; });
}

void show_residency(const char* what, const af::plan& plan) {
    const char* const kinds[] = {"?", "Streaming", "Image", "Unit"};
    for (const af_sink_kind sink : {AF_SINK_KIND_SEQUENTIAL, AF_SINK_KIND_SEEKABLE}) {
        const auto [kind, bytes] = plan.residency(sink, AF_SUPPLY_RUNS);
        std::cout << "residency, " << what << " XISF to a "
                  << (sink == AF_SINK_KIND_SEQUENTIAL ? "Sequential" : "Seekable")
                  << " sink: " << kinds[kind] << " { bytes: " << bytes << " }, at most " << bytes
                  << " bytes\n";
    }
}

// `require_lossless` is the strict form: it throws the first loss. A plan that passes is
// unchanged and can be opened, and one that fails is spent.
void require_lossless(af::plan& plan, const char* what) {
    try {
        plan.require_lossless();
        std::cout << "require_lossless: the " << what << " is lossless\n";
    } catch (const af::error& e) {
        std::cout << "require_lossless: " << e.what() << "\n";
    }
}

}  // namespace

int main() try {
    std::cout << std::boolalpha;
    const af::options xisf(AF_FORMAT_XISF);

    // 1. A float image for XISF with no bounds. XISF 1.0 requires a range on a float image and
    //    the library does not invent one, so the plan is refused. That is an answer and not an
    //    exception, and the finding names both ways out: state a range, or choose
    //    `AF_CONFORMANCE_LENIENT`.
    af::document document;
    af::image_ref image = document.push_image(64, 48, 1, AF_SAMPLE_FORMAT_F32);
    show("float image for XISF, no bounds", xisf.plan(document));

    // 2. The same image with the range stated: nothing is lost, and the plan says so. A plan
    //    works on its own copy of the document, so editing this one leaves the first plan be.
    image.set_bounds(0, 1);
    af::plan lossless = xisf.plan(document);
    show("the same image, bounds stated", lossless);

    // 3. An image with properties for FITS, which has no form for one. Each is left out: the
    //    plan is not refused, and is not metadata-lossless. Every loss is listed.
    af::document described;
    af::image_ref frame = described.push_image(64, 48, 1, AF_SAMPLE_FORMAT_U16);
    frame.add_property(af::property::of_text("Instrument:Camera:Name", "String", "a camera"));
    frame.add_property(af::property::of_text("Observation:Object:Name", "String", "M 31"));
    af::plan lossy = af::options(AF_FORMAT_FITS).plan(described);
    show("image with properties for FITS", lossy);
    std::cout << "  lost:\n";
    print_findings(lossy.report(), "    ",
                   [](const af_finding& f) { return f.effect == AF_EFFECT_NOT_WRITTEN; });

    // Residency is what the write would hold in memory, and it depends on the sink. The size of
    // a compressed block is known only once it is compressed, which a seekable sink can patch
    // into the header afterwards and a forward-only one cannot.
    af_write_settings settings = af::default_settings(AF_FORMAT_XISF);
    settings.compression.codec = AF_CODEC_ZLIB;
    show_residency("uncompressed", lossless);
    show_residency("zlib", af::options(settings).plan(document));

    require_lossless(lossy, "FITS plan");
    require_lossless(lossless, "XISF plan with bounds");
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
