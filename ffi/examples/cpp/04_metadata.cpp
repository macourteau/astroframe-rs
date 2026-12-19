// Keywords and properties: the metadata surface.
//
//     04_metadata frame.xisf
//     04_metadata frame.xisf DATE-OBS EXPTIME
//
// The organizing rule is report, don't interpret. The library hands over what the file said, in
// the file's own spelling, and making a number or a time of it is the caller's step. So a FITS
// `DATE-OBS` is the text on the card.
//
// What to take from it: both lists are reported for both formats, so a program that knows FITS
// keywords alone also works on an XISF file that carries them; and every string is a view into
// the header, so the header outlives whatever is read from it.

#include "astroframe.hpp"

#include <algorithm>
#include <iomanip>
#include <iostream>

namespace af = astroframe;

namespace {

// How many entries to print before counting the rest. A processed frame carries hundreds of
// `HISTORY` cards, which would bury everything else.
constexpr std::size_t PREVIEW = 20;

// Text in quotes and on one line, whatever it holds.
std::string quoted(std::string_view text) {
    std::string out = "\"";
    for (const char c : text) {
        if (c == '\n') out += "\\n";
        else if (c == '\r') out += "\\r";
        else if (c == '\t') out += "\\t";
        else if (c == '"' || c == '\\') (out += '\\') += c;
        else out += c;
    }
    return out + "\"";
}

// A property's value as one line. `kind` says which fields hold something. A block-valued
// property describes its block, and the header holds none of the bytes: 10_streamed_copy shows
// how they are fetched.
std::string rendered(const af::property& p) {
    switch (p.kind) {
    case AF_PROPERTY_VALUE_KIND_TEXT: return quoted(af::text(p.text));
    case AF_PROPERTY_VALUE_KIND_BLOCK: {
        std::string out = "(a data block, ";
        out += p.has_position ? "attached at byte " + std::to_string(p.position)
                              : "held in the header";
        if (p.dimensions == AF_DIMENSIONS_VECTOR)
            out += ": Vector { length: " + std::to_string(p.rows) + " }";
        else if (p.dimensions == AF_DIMENSIONS_MATRIX)
            out += ": Matrix { rows: " + std::to_string(p.rows) +
                   ", columns: " + std::to_string(p.columns) + " }";
        else out += ": Unspecified";
        return out + (p.byte_order == AF_BYTE_ORDER_BIG ? ", Big)" : ", Little)");
    }
    case AF_PROPERTY_VALUE_KIND_UNAVAILABLE_EXTERNAL:
        return "(a data block this library does not read: External)";
    case AF_PROPERTY_VALUE_KIND_UNAVAILABLE_INVALID:
        return "(a data block this library does not read: InvalidDeclared)";
    }
    return "(a value this program does not know)";
}

void print_elided(std::size_t total) {
    if (total > PREVIEW) std::cout << "  ... " << total - PREVIEW << " more\n";
}

// Everything the header reports, cut to something readable.
void dump(const af::header& header) {
    // In file order, duplicates and all: each `HISTORY` card is an entry of its own.
    const auto keywords = header.keywords();
    std::cout << std::left << "keywords (" << keywords.size() << "):\n";
    for (std::size_t i = 0; i < std::min(keywords.size(), PREVIEW); ++i) {
        const af::keyword k = keywords[i];
        // Where the keyword was reached from: the image, the file's root or a reference.
        const char* const origins[] = {"?", "Image", "PrimaryHeader", "Reference"};
        std::cout << "  " << std::setw(10) << af::text(k.name) << " = " << std::setw(28)
                  << af::text(k.value) << " " << origins[k.origin <= 3 ? k.origin : 0];
        // Absent on a card that has none, which is not the same as empty.
        if (const auto comment = af::opt(k.comment)) std::cout << "  / " << *comment;
        std::cout << "\n";
    }
    print_elided(keywords.size());

    // XISF properties are typed, in `type_name`, where a FITS keyword is all text.
    const auto properties = header.properties();
    std::cout << "properties (" << properties.size() << "):\n";
    for (std::size_t i = 0; i < std::min(properties.size(), PREVIEW); ++i) {
        const af::property p = properties[i];
        std::cout << "  " << std::setw(34) << af::text(p.id) << " " << rendered(p) << "\n";
    }
    print_elided(properties.size());
}

// Lookup is exact and does not fold case: FITS names are upper-case by convention, and the
// library does not repair a file that disagrees. A name may repeat, and the first one answers.
void look_up(const af::header& header, const std::string& name) {
    if (const auto keyword = header.find_keyword(name))
        std::cout << name << " = " << af::text(keyword->value) << "\n";
    else if (const auto property = header.find_property(name))
        std::cout << name << " = " << rendered(*property) << "\n";
    else std::cout << name << " is not present\n";
}

}  // namespace

int main(int argc, char** argv) try {
    if (argc < 2) {
        std::cerr << "usage: 04_metadata <frame> [name...]\n";
        return 2;
    }
    af::reader reader(argv[1]);
    if (!reader.next_image()) {
        std::cout << "no image positions in " << argv[1] << "\n";
        return 0;
    }
    // A named object and not a temporary: the views read from it die with it.
    const af::header header = reader.current_header();
    if (argc == 2) dump(header);
    for (int i = 2; i < argc; ++i) look_up(header, argv[i]);
} catch (const std::exception& e) {
    std::cerr << e.what() << "\n";
    return 1;
}
