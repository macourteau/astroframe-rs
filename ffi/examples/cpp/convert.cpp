// A converter between FITS and XISF: `astroframe convert` (`cli/src/convert.rs`) over the C++
// wrapper.
//
//     convert FRAME... --to fits|xisf [options]
//
// The options, the nine steps, the output and the exit status are the command's, whose
// opening comment explains them: 0 when every input converted, 1 when one was skipped, 2 for a
// wrong command line, 3 when the operating system failed, which stops the run. Nothing is
// written until the plan has decided everything that needs no pixel, and an output appears
// under its name only once it is complete and on the disk.

#include "astroframe.hpp"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <iostream>
#include <set>
#include <sstream>

#ifdef _WIN32
#include <process.h>
#define getpid _getpid
#else
#include <unistd.h>
#endif

namespace af = astroframe;
namespace fs = std::filesystem;
using std::string;
using std::string_view;

namespace {

const char* const USAGE =
    R"(usage: convert FRAME... --to fits|xisf [options]    frames and options in any order; `--` ends options
  --out-dir DIR | -o, --output FILE   where outputs go (default: beside each input; -o: one input)
  --force | -n, --dry-run             replace an existing output | print each report, write nothing
  --codec zlib|lz4|zstd [--shuffle]   XISF: compress blocks, byte-shuffled first
  --checksum NAME                     XISF: sha-1, sha-256, sha-512, sha3-256 or sha3-512
  --bounds LO:HI                      XISF: the range for images whose header reports no usable one
  --rgb                               XISF: RGB for images of 3+ channels that state no colour space
  --map ID=KEYWORD                    FITS: write property ID as keyword KEYWORD (repeatable)
  --strict | --lenient                refuse any loss | write what the specification forbids
  --lossy float32|float64             XISF: samples the target cannot hold become physical values
  -q, --quiet | -v, --verbose | -h, --help
)";

// What the reader never surfaces from an XISF file, so no plan can report it.
const char* const XISF_NOT_SURFACED =
    R"(note: an XISF reader never reports, so no conversion carries or reports: Thumbnail, ICCProfile,
  RGBWorkingSpace, Table, Structure, extension elements, unknown attributes and XML comments;
  a signature; root-level Property and FITSKeyword elements no image references, and FITSKeyword
  elements inside Metadata; the Reference structure (a shared element is written once per image);
  the second and later ColorFilterArray, Resolution and DisplayFunction of an image, and a
  DisplayFunction's name; how a block was stored; the spelling of anything parsed)";

struct usage_error {
    string message;
};
struct skip {
    string reason;
};  // This input is skipped, and the run goes on.

enum class verbosity { quiet, normal, verbose };

struct arguments {
    std::vector<fs::path> frames;
    af_format to = AF_FORMAT_FITS;
    std::optional<fs::path> out_dir, output;
    bool force = false, dry_run = false, shuffle = false, rgb = false, strict = false,
         lenient = false;
    std::uint32_t codec = 0, checksum = 0, lossy = 0;
    std::optional<std::pair<double, double>> bounds;
    std::vector<std::pair<string, string>> map;
    verbosity verbose = verbosity::normal;
};

std::optional<double> number(const string& text) {
    char* end = nullptr;
    const double v = std::strtod(text.c_str(), &end);
    if (text.empty() || std::isspace(static_cast<unsigned char>(text[0])) || *end) return {};
    return v;
}

// The code `value` names in a table of names, or 0.
std::uint32_t find(std::initializer_list<std::pair<const char*, std::uint32_t>> names,
                   const string& value) {
    for (const auto& [name, code] : names)
        if (value == name) return code;
    return 0;
}

// Nothing is `--help`.
std::optional<arguments> parse(const std::vector<string>& argv) {
    arguments a;
    std::uint32_t to = 0;
    bool quiet = false, verbose = false;
    for (std::size_t i = 0; i < argv.size(); ++i) {
        const string& arg = argv[i];
        if (arg == "--") {
            a.frames.insert(a.frames.end(), argv.begin() + i + 1, argv.end());
            break;
        }
        if (arg.empty() || arg[0] != '-') {
            a.frames.emplace_back(arg);
            continue;
        }
        if (arg == "-") throw usage_error{"standard input is not accepted: a frame is read twice"};
        // `--name=value` and `--name value` are the same option.
        string name = arg;
        std::optional<string> given;
        if (const auto eq = arg.find('='); arg.compare(0, 2, "--") == 0 && eq != string::npos) {
            name = arg.substr(0, eq);
            given = arg.substr(eq + 1);
        }
        const auto value = [&](const char* what) {
            if (given) return *std::exchange(given, std::nullopt);
            if (i + 1 == argv.size()) throw usage_error{name + " needs " + what};
            return argv[++i];
        };
        const auto choice = [&](const char* what, const char* expected, auto names) {
            const string v = value(what);
            const std::uint32_t code = find(names, v);
            if (!code) throw usage_error{name + " " + v + ": expected " + expected};
            return code;
        };
        using names = std::initializer_list<std::pair<const char*, std::uint32_t>>;

        if (name == "-h" || name == "--help") return std::nullopt;
        else if (name == "--to")
            to = choice("a format", "fits or xisf",
                        names{{"fits", AF_FORMAT_FITS}, {"xisf", AF_FORMAT_XISF}});
        else if (name == "--out-dir") a.out_dir = value("a directory");
        else if (name == "-o" || name == "--output") a.output = value("a file");
        else if (name == "--force") a.force = true;
        else if (name == "-n" || name == "--dry-run") a.dry_run = true;
        else if (name == "--codec")
            a.codec = choice(
                "a codec", "zlib, lz4 or zstd",
                names{{"zlib", AF_CODEC_ZLIB}, {"lz4", AF_CODEC_LZ4}, {"zstd", AF_CODEC_ZSTD}});
        else if (name == "--shuffle") a.shuffle = true;
        else if (name == "--checksum")
            a.checksum = choice("an algorithm", "sha-1, sha-256, sha-512, sha3-256 or sha3-512",
                                names{{"sha-1", AF_CHECKSUM_SHA1},
                                      {"sha-256", AF_CHECKSUM_SHA256},
                                      {"sha-512", AF_CHECKSUM_SHA512},
                                      {"sha3-256", AF_CHECKSUM_SHA3_256},
                                      {"sha3-512", AF_CHECKSUM_SHA3_512}});
        else if (name == "--bounds") {
            const string text = value("a range");
            const auto colon = text.find(':');
            const auto lo = number(text.substr(0, colon));
            const auto hi = colon == string::npos ? lo : number(text.substr(colon + 1));
            if (colon == string::npos || !lo || !hi || !(*lo < *hi))
                throw usage_error{"--bounds " + text +
                                  ": expected LO:HI, two numbers with LO below HI"};
            a.bounds = {*lo, *hi};
        } else if (name == "--rgb") a.rgb = true;
        else if (name == "--map") {
            const string text = value("ID=KEYWORD");
            const auto eq = text.find('=');
            if (eq == string::npos || eq == 0 || eq + 1 == text.size())
                throw usage_error{"--map " + text + ": expected ID=KEYWORD"};
            a.map.emplace_back(text.substr(0, eq), text.substr(eq + 1));
        } else if (name == "--strict") a.strict = true;
        else if (name == "--lenient") a.lenient = true;
        else if (name == "--lossy")
            a.lossy = choice("a type", "float32 or float64",
                             names{{"float32", AF_BUILTIN_CONVERTER_PHYSICAL_F32},
                                   {"float64", AF_BUILTIN_CONVERTER_PHYSICAL_F64}});
        else if (name == "-q" || name == "--quiet") quiet = true;
        else if (name == "-v" || name == "--verbose") verbose = true;
        else throw usage_error{"unknown option " + arg};
        if (given) throw usage_error{name + " takes no value"};
    }

    if (!to) throw usage_error{"--to fits|xisf is required"};
    a.to = static_cast<af_format>(to);
    if (quiet && verbose) throw usage_error{"--quiet and --verbose ask for opposite things"};
    a.verbose = quiet ? verbosity::quiet : verbose ? verbosity::verbose : verbosity::normal;
    if (a.frames.empty()) throw usage_error{"no FRAME given"};
    // A setting of the other format would refuse every plan; say so once, here.
    const std::vector<std::pair<const char*, bool>> misplaced =
        a.to == AF_FORMAT_FITS
            ? std::vector<std::pair<const char*, bool>>{{"--codec", a.codec != 0},
                                                        {"--shuffle", a.shuffle},
                                                        {"--checksum", a.checksum != 0},
                                                        {"--bounds", a.bounds.has_value()},
                                                        {"--rgb", a.rgb},
                                                        {"--lossy", a.lossy != 0}}
            : std::vector<std::pair<const char*, bool>>{{"--map", !a.map.empty()}};
    for (const auto& [flag, set] : misplaced)
        if (set)
            throw usage_error{string(flag) + " is an " +
                              (a.to == AF_FORMAT_FITS ? "XISF" : "FITS") +
                              " setting, and the target is " + af::format_name(a.to)};
    if (a.shuffle && !a.codec) throw usage_error{"--shuffle needs --codec"};
    if (a.strict && a.lossy)
        throw usage_error{"--strict refuses any loss and --lossy asks for one"};
    if (a.output) {
        if (a.frames.size() != 1)
            throw usage_error{"-o names one output, and " + std::to_string(a.frames.size()) +
                              " frames were given"};
        if (a.out_dir) throw usage_error{"-o and --out-dir both say where the output goes"};
        if (a.to == AF_FORMAT_XISF && a.output->extension() != ".xisf")
            throw usage_error{"-o " + a.output->string() + ": an XISF file is named *.xisf"};
    }
    for (const auto& frame : a.frames) {
        std::error_code ignored;
        if (!fs::is_regular_file(frame, ignored))
            throw usage_error{frame.string() + ": not a file"};
    }
    return a;
}

// `--rgb`: an image of three or more channels that states no colour space is RGB.
void rgb(af::document_ref document, af_format) {
    for (std::size_t i = 0; i < document.image_count(); ++i) {
        auto image = document.image(i);
        const auto info = image.info();
        if (info.channels >= 3 && info.attributes.color_space == 0) {
            auto attributes = info.attributes;
            attributes.color_space = AF_COLOR_SPACE_RGB;
            image.set_attributes(attributes);
        }
    }
}

bool is_scalar(string_view type) {
    for (const char* t : {"Int8", "UInt8", "Int16", "UInt16", "Int32", "UInt32", "Int64", "UInt64",
                          "Float32", "Float64"})
        if (type == t) return true;
    return false;
}

// `--map`, for a document or an image: a scalar property becomes a keyword of the same scope,
// and leaves the property list. One that cannot stays where it is, and the plan reports it.
template <class Scope>
void move_to_keywords(Scope scope, const std::vector<std::pair<string, string>>& map) {
    for (const auto& [id, name] : map) {
        const auto keywords = scope.keywords();
        if (std::any_of(keywords.begin(), keywords.end(),
                        [&, &name = name](const auto& k) { return af::text(k.name) == name; }))
            continue;
        const auto properties = scope.properties();
        for (std::size_t at = 0; at < properties.size(); ++at) {
            const auto p = properties[at];
            if (af::text(p.id) != id) continue;
            const auto type = af::text(p.type_name);
            const bool quoted = type == "String" || type == "TimePoint";
            if (!p.is_text() || !(quoted || is_scalar(type))) break;
            const auto value = af::text(p.text);
            auto keyword =
                quoted ? af::keyword::string(name, value) : af::keyword::literal(name, value);
            keyword.comment = p.comment;
            // The keyword borrows the property's text, so it goes in before the property goes.
            scope.add_keyword(keyword);
            scope.remove_property(at);
            break;
        }
    }
}

// The one options value every input is planned with.
af::options options(const arguments& a) {
    auto settings = af::default_settings(a.to);
    if (a.lenient) settings.conformance = AF_CONFORMANCE_LENIENT;
    settings.compression.codec = a.codec;
    settings.compression.shuffle = a.shuffle;
    settings.checksum = a.checksum;
    af::options options(settings);
    if (a.rgb) options.add_metadata_converter("--rgb", rgb);
    if (!a.map.empty())
        options.add_metadata_converter("--map", [map = a.map](af::document_ref d, af_format) {
            move_to_keywords(d, map);
            for (std::size_t i = 0; i < d.image_count(); ++i) move_to_keywords(d.image(i), map);
        });
    if (a.lossy) options.add_builtin_converter(static_cast<af_builtin_converter>(a.lossy), true);
    return options;
}

struct run_state {
    std::size_t converted = 0, skipped = 0;
    std::set<fs::path> inputs;   // Every frame given, canonical.
    std::set<fs::path> outputs;  // Every output this run wrote, or would write, canonical.
    bool noted_xisf = false;
};

// Whether `--bounds` states a range for this image: a float image with no usable range, or any
// image whose declared range the reader could not use.
bool wants_bounds(const af_header_info& h) {
    const bool is_float =
        h.sample_format == AF_SAMPLE_FORMAT_F32 || h.sample_format == AF_SAMPLE_FORMAT_F64;
    return h.bounds_state == AF_BOUNDS_STATE_INVALID_DECLARED ||
           (h.bounds_state == AF_BOUNDS_STATE_NO_FORMAT_DEFAULT && is_float);
}

// Replace every block description with its bytes. A block that cannot be read leaves the
// description, and the plan reports the property as not written.
template <class Scope>
void fetch_blocks(af::reader& reader, Scope& scope, const string& source) {
    for (std::size_t i = 0, n = scope.properties().size(); i < n; ++i) {
        if (!scope.properties()[i].is_block()) continue;
        try {
            scope.fetch_property(i, reader);
        } catch (const af::error& e) {
            if (!e.is_skippable()) throw;
            std::cerr << source << ": property " << af::text(scope.properties()[i].id)
                      << " is not carried: " << e.what() << "\n";
        }
    }
}

string counts(const af::report& report) {
    const char* const names[] = {"refused",   "not written",    "altered",
                                 "converted", "non-conforming", "note"};
    std::size_t by_effect[7] = {};
    for (const af::finding& f : report.findings())
        if (f.effect < 7) ++by_effect[f.effect];
    string out;
    for (std::uint32_t e = AF_EFFECT_REFUSED; e <= AF_EFFECT_NOTE; ++e)
        if (by_effect[e])
            out += (out.empty() ? "findings: " : ", ") + std::to_string(by_effect[e]) + " " +
                   names[e - 1];
    return out.empty() ? "no findings" : out;
}

template <class Which> void print_findings(const af::report& report, Which which) {
    for (const af::finding& f : report.findings())
        if (which(f)) std::cerr << "  " << f.sentence << "\n";
}

bool is_loss(const af_finding& f) {
    return f.effect == AF_EFFECT_NOT_WRITTEN || f.effect == AF_EFFECT_ALTERED ||
           (f.effect == AF_EFFECT_CONVERTED && f.subject == AF_SUBJECT_SAMPLES);
}

void print_verbose(const string& source, const af::plan& plan) {
    static const char* const codecs[] = {"none", "zlib", "lz4", "zstd"};
    static const char* const residencies[] = {"?", "Streaming", "Image", "Unit"};
    const auto report = plan.report();
    const auto info = report.info();
    std::cout << std::boolalpha << source << ": plan for " << af::format_name(info.target) << "\n";
    for (const af::finding& f : report.findings()) std::cout << "  " << f.sentence << "\n";
    for (std::size_t i = 0; i < info.image_count; ++i) {
        const auto image = report.image(i);
        std::cout << "  image " << i << ": supplied "
                  << af::sample_format_name(image.supplied_format) << ", written "
                  << af::sample_format_name(image.written_format) << ", stored "
                  << af::sample_format_name(image.stored_format) << ", scaled "
                  << image.scaling.present << ", unsigned offset " << image.unsigned_offset
                  << ", compression " << codecs[image.compression.codec];
        if (image.compression.codec) std::cout << " shuffle " << image.compression.shuffle;
        std::cout << ", stored bytes "
                  << (image.has_stored_bytes ? std::to_string(image.stored_bytes) : "unknown")
                  << "\n";
    }
    const auto [kind, bytes] = plan.residency(AF_SINK_KIND_SEEKABLE, AF_SUPPLY_RUNS);
    std::cout << "  residency: " << residencies[kind] << " { bytes: " << bytes << " }, at most "
              << bytes << " bytes\n";
}

// The output path, or the rule it breaks.
fs::path output_path(const arguments& a, const fs::path& input, const run_state& run) {
    fs::path wanted;
    if (a.output) {
        wanted = *a.output;
    } else {
        fs::path name = input.stem();
        name += a.to == AF_FORMAT_FITS ? ".fits" : ".xisf";
        if (a.out_dir && !fs::is_directory(*a.out_dir))
            throw skip{"--out-dir " + a.out_dir->string() + ": no such directory"};
        wanted = (a.out_dir ? *a.out_dir : input.parent_path()) / name;
    }
    if (!wanted.has_filename()) throw skip{"the output has no file name"};
    // Canonical through its directory, since the output need not exist yet.
    const fs::path dir = wanted.has_parent_path() ? wanted.parent_path() : fs::path(".");
    std::error_code failed;
    const fs::path canonical = fs::canonical(dir, failed);
    if (failed) throw skip{"the output directory " + dir.string() + ": " + failed.message()};
    const fs::path output = canonical / wanted.filename();
    // The file that has this name, if any, which a link or another case can spell differently.
    fs::path existing = fs::canonical(output, failed);
    if (failed) existing = output;
    if (fs::canonical(input, failed) == existing && !failed)
        throw skip{output.string() + " would be written over itself" +
                   (a.output || a.out_dir ? "" : "; give --out-dir to write it elsewhere")};
    if (run.inputs.count(existing))
        throw skip{output.string() +
                   " is an input of this run, and is never replaced; give --out-dir to write "
                   "elsewhere"};
    if (run.outputs.count(existing))
        throw skip{output.string() + " was written earlier in this run, and is never replaced"};
    if (fs::exists(output) && !a.force)
        throw skip{output.string() + " exists; --force replaces it"};
    return output;
}

// A path removed on the way out, unless it has become the output.
struct temporary {
    fs::path path;
    bool keep = false;
    ~temporary() {
        std::error_code ignored;
        if (!keep && !path.empty()) fs::remove(path, ignored);
    }
};

// A temporary path beside the output that no file has. Opening it with `CREATE_NEW` is what
// makes sure of that.
fs::path temporary_path(const fs::path& output) {
    for (int attempt = 0;; ++attempt) {
        fs::path path = output;
        path.replace_filename("." + output.filename().string() + ".convert-" +
                              std::to_string(getpid()) + "-" + std::to_string(attempt) + ".tmp");
        if (!fs::exists(path)) return path;
    }
}

// The nine steps, for one input.
void convert(const arguments& a, const af::options& options, const fs::path& path, run_state& run) {
    const string source = path.string();
    const bool talk = a.verbose != verbosity::quiet;

    // 1. The header pass. A declined position skips the whole input.
    af::document document;
    {
        af::reader reader(path);
        if (reader.format() == AF_FORMAT_XISF && !run.noted_xisf && talk) {
            std::cout << XISF_NOT_SURFACED << "\n";
            run.noted_xisf = true;
        }
        std::size_t stated = 0;
        while (reader.next_image()) {
            const std::size_t position = document.image_count();
            const auto header = reader.current_header();
            try {
                document.push_header(header);
            } catch (const af::error& e) {
                if (!e.is_skippable()) throw;
                throw skip{"position " + std::to_string(position) + " is declined: " + e.what()};
            }
            if (a.bounds && wants_bounds(header.info())) {
                auto image = document.image(position);
                image.set_bounds(a.bounds->first, a.bounds->second);
                ++stated;
            }
        }
        if (document.image_count() == 0) throw skip{"the input holds no image"};
        if (stated && talk)
            std::cout << source << ": --bounds stated on " << stated << " image(s)\n";

        // 2. Block values, one fetch per block, so that every block that can be read is carried.
        fetch_blocks(reader, document, source);
        for (std::size_t i = 0; i < document.image_count(); ++i) {
            auto image = document.image(i);
            fetch_blocks(reader, image, source);
        }
    }

    // 3. The plan.
    af::plan plan = options.plan(document);
    if (a.verbose == verbosity::verbose) print_verbose(source, plan);

    // 4. The verdict, read from the findings.
    if (plan.is_refused()) {
        const auto report = plan.report();
        print_findings(report, [](const auto& f) { return f.effect == AF_EFFECT_REFUSED; });
        throw skip{string("the plan for ") + af::format_name(a.to) + " is refused; " +
                   counts(report)};
    }
    if (a.strict && !plan.report().info().is_lossless) {
        const auto report = plan.report();
        print_findings(report, is_loss);
        throw skip{string("--strict, and the conversion to ") + af::format_name(a.to) +
                   " loses metadata; " + counts(report)};
    }

    // 5. The output, checked by the rules before anything exists.
    const fs::path output = output_path(a, path, run);

    // 6. With --dry-run, every decision that needs no pixel has been made.
    if (a.dry_run) {
        if (talk)
            std::cout << source << " -> " << output.string() << ": would convert; "
                      << counts(plan.report()) << "\n";
        run.outputs.insert(output);
        return;
    }

    // 7. A temporary file beside the output, removed unless it becomes the output.
    temporary file;
    const fs::path unfinished = temporary_path(output);
    auto writer = plan.open(unfinished, AF_OPEN_FLAGS_CREATE_NEW | AF_OPEN_FLAGS_SYNC);
    file.path = unfinished;

    // 8. and 9. The pixels from a second reader, then a sync and the rename.
    const auto report = [&] {
        try {
            af::reader reader(path);
            while (reader.next_image())
                reader.for_each_chunk(
                    [&](const af::chunk& c) { writer.write_at(c.offset, c.samples); });
            return writer.finish();
        } catch (const af::error& e) {
            if (!e.is_invalid_request()) throw;
            throw skip{string("the input changed during the run (or this tool is wrong): ") +
                       e.what()};
        }
    }();
    fs::rename(unfinished, output);
    file.keep = true;
    if (talk)
        std::cout << source << " -> " << output.string() << ": converted, "
                  << report.info().bytes_written << " bytes; " << counts(report) << "\n";
    run.outputs.insert(output);
}

}  // namespace

int main(int argc, char** argv) {
    std::optional<arguments> args;
    try {
        args = parse(std::vector<string>(argv + 1, argv + argc));
    } catch (const usage_error& e) {
        std::cerr << "convert: " << e.message << "\n" << USAGE << "\n";
        return 2;
    }
    if (!args) {
        std::cout << USAGE;
        return 0;
    }

    const af::options planned = options(*args);
    run_state run;
    for (const auto& frame : args->frames) {
        std::error_code failed;
        const fs::path canonical = fs::canonical(frame, failed);
        if (!failed) run.inputs.insert(canonical);
    }
    bool aborted = false;
    const auto skipped = [&](const fs::path& frame, const string& reason) {
        ++run.skipped;
        std::cerr << frame.string() << ": skipped: " << reason << "\n";
    };
    const auto stop = [&](const fs::path& frame, const string& reason) {
        aborted = true;
        std::cerr << frame.string() << ": stopping the run: " << reason << "\n";
    };
    for (const auto& frame : args->frames) {
        try {
            convert(*args, planned, frame, run);
            ++run.converted;
        } catch (const skip& s) {
            skipped(frame, s.reason);
        } catch (const af::error& e) {
            if (e.is_io()) stop(frame, e.what());
            else skipped(frame, e.what());
        } catch (const fs::filesystem_error& e) {
            stop(frame, e.what());
        }
        if (aborted) break;
    }
    std::cout << run.converted << (args->dry_run ? " would convert, " : " converted, ")
              << run.skipped << " skipped";
    if (aborted)
        std::cout << ", stopped with " << args->frames.size() - run.converted - run.skipped - 1
                  << " not attempted";
    std::cout << "\n";
    return aborted ? 3 : run.skipped ? 1 : 0;
}
