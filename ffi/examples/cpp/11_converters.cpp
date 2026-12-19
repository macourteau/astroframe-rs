// Policy is the caller's, and it lives in a converter.
//
//     11_converters frame.fits
//
// The writer writes what the document states and lists what it could not: a property FITS has no
// form for, a float image XISF will not take without a range. What such a thing should become is
// decided in `add_metadata_converter`: a named function that edits the document the plan works
// on, run once per plan, with the original untouched. The plan compares the document before and
// after, so a converter reports nothing: every change it made is a `Converted` finding that
// carries its name.
//
// Three converters are attached to one options value per target. Each does one thing, and stands
// down unless it applies to the target:
//
// - `property-to-keyword` states a keyword for a property, for FITS, which has no properties.
// - `float-bounds` states a range for a float image, for XISF, which requires one.
// - `imagetyp` states an image type from an `IMAGETYP` keyword, for XISF.
//
// The same plans are then made with none attached, to see what each would have done without.
// Property blocks are not fetched here: 10_streamed_copy shows a copy that fetches them first.

#include "astroframe.hpp"

#include <algorithm>
#include <cctype>
#include <iostream>

namespace af = astroframe;

namespace {

// Which property becomes which keyword.
constexpr std::pair<std::string_view, std::string_view> KEYWORDS[] = {
    {"Instrument:Camera:Name", "INSTRUME"}, {"Observation:Object:Name", "OBJECT"}};

std::optional<af::keyword> find_keyword(const af::image_ref& image, std::string_view name) {
    for (const af::keyword& k : image.keywords())
        if (af::text(k.name) == name) return k;
    return std::nullopt;
}

// For FITS: a text property becomes a keyword of its own, unless the image states one.
void property_to_keyword(af::document_ref document, af_format target) {
    if (target != AF_FORMAT_FITS) return;
    for (std::size_t i = 0; i < document.image_count(); ++i) {
        af::image_ref image = document.image(i);
        for (const auto& [id, name] : KEYWORDS) {
            if (find_keyword(image, name)) continue;
            for (const af::property& p : image.properties()) {
                if (af::text(p.id) != id) continue;
                if (p.is_text()) image.add_keyword(af::keyword::string(name, af::text(p.text)));
                break;
            }
        }
    }
}

// For XISF: a float image that states no range is stated as 0 to 1. That is a statement about
// the caller's data, which is why a converter makes it and the library does not.
void float_bounds(af::document_ref document, af_format target) {
    if (target != AF_FORMAT_XISF) return;
    for (std::size_t i = 0; i < document.image_count(); ++i) {
        af::image_ref image = document.image(i);
        const af_image_info info = image.info();
        const bool is_float = info.sample_format == AF_SAMPLE_FORMAT_F32 ||
                              info.sample_format == AF_SAMPLE_FORMAT_F64;
        if (is_float && !info.attributes.has_bounds) image.set_bounds(0, 1);
    }
}

std::string trimmed_lower(std::string_view text) {
    const auto first = text.find_first_not_of(" \t");
    if (first == text.npos) return {};
    std::string out(text.substr(first, text.find_last_not_of(" \t") - first + 1));
    for (char& c : out) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return out;
}

// For XISF: an `IMAGETYP` keyword, in the spellings capture software writes, is the image type.
void imagetyp(af::document_ref document, af_format target) {
    if (target != AF_FORMAT_XISF) return;
    const std::pair<std::string_view, const char*> types[] = {
        {"light", "Light"},     {"light frame", "Light"}, {"dark", "Dark"},
        {"dark frame", "Dark"}, {"flat", "Flat"},         {"flat frame", "Flat"},
        {"flat field", "Flat"}, {"bias", "Bias"},         {"bias frame", "Bias"},
        {"zero", "Bias"}};
    for (std::size_t i = 0; i < document.image_count(); ++i) {
        af::image_ref image = document.image(i);
        const auto keyword = find_keyword(image, "IMAGETYP");
        auto attributes = image.attributes();
        if (!keyword || af::opt(attributes.image_type)) continue;
        const std::string value = trimmed_lower(af::text(keyword->value));
        for (const auto& [spelling, type] : types) {
            if (value != spelling) continue;
            attributes.image_type = af::to_c(type);
            image.set_attributes(attributes);
        }
    }
}

// What a finding is about, by name. What the keyword or property says is the frame's, and not
// for this program to print.
std::string subject(const af_finding& f) {
    switch (f.subject) {
    case AF_SUBJECT_KEYWORD: return "keyword " + std::string(af::text(f.keyword.name));
    case AF_SUBJECT_PROPERTY: return "property " + std::string(af::text(f.property.id));
    case AF_SUBJECT_ATTRIBUTE: return "attribute " + std::string(af::text(f.subject_name));
    case AF_SUBJECT_SAMPLES: return "Samples";
    case AF_SUBJECT_KEYWORDS: return "Keywords";
    case AF_SUBJECT_PROPERTIES: return "Properties";
    case AF_SUBJECT_DOCUMENT: return "Document";
    }
    return "?";
}

// The verdict and the `Converted` findings, each with the converter that made it.
void report(const af::plan& plan) {
    const af::report report = plan.report();
    const af_report_info info = report.info();
    std::cout << "  refused " << info.is_refused << ", samples lossless " << info.samples_lossless
              << ", metadata lossless " << info.metadata_lossless << "\n";
    const char* const changes[] = {"-", "Removed", "Added", "Replaced", "Reordered"};
    for (const af::finding& f : report.findings()) {
        if (f.effect != AF_EFFECT_CONVERTED) continue;
        std::cout << "  image " << (f.has_image ? std::to_string(f.image) : "-") << ": "
                  << changes[f.change <= 4 ? f.change : 0] << " " << subject(f) << " by "
                  << af::opt(f.converter).value_or("-") << "\n";
    }
}

}  // namespace

int main(int argc, char** argv) try {
    if (argc < 2) {
        std::cerr << "usage: 11_converters <frame>\n";
        return 2;
    }
    std::cout << std::boolalpha;

    af::reader reader(argv[1]);
    af::document document;
    while (reader.next_image()) {
        const af::header header = reader.current_header();
        if (!header.info().declined) document.push_header(header);
    }
    if (document.image_count() == 0) {
        std::cerr << "no position of " << af::format_name(reader.format())
                  << " can be read, so there is nothing to plan\n";
        return 1;
    }
    std::cout << document.image_count() << " images described\n";

    for (const af_format format : {AF_FORMAT_FITS, AF_FORMAT_XISF}) {
        std::cout << "\ntarget " << af::format_name(format) << "\n";

        struct named {
            const char* name;
            void (*convert)(af::document_ref, af_format);
            int runs = 0;
        };
        named converters[] = {{"property-to-keyword", property_to_keyword},
                              {"float-bounds", float_bounds},
                              {"imagetyp", imagetyp}};
        // A converter is any callable, with state if it likes. This one counts its calls, which
        // shows that a plan makes one however many images there are. The options keep the
        // callable, so what it refers to must outlive them, and a program that plans from
        // several threads at once would need an atomic count.
        af::options options(format);
        for (named& c : converters)
            options.add_metadata_converter(c.name, [&c](af::document_ref d, af_format target) {
                ++c.runs;
                c.convert(d, target);
            });

        const af::plan plan = options.plan(document);
        std::cout << "with the converters:\n";
        report(plan);
        for (const named& c : converters)
            std::cout << "  " << c.name << " ran " << c.runs << " time(s)\n";

        std::cout << "with none attached:\n";
        report(af::options(format).plan(document));
    }
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
