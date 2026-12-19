// What the tests share: a check that ends the program, and files in memory.
#ifndef ASTROFRAME_TESTS_SUPPORT_HPP
#define ASTROFRAME_TESTS_SUPPORT_HPP

#include "astroframe.hpp"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <random>

namespace af = astroframe;

#define CHECK(c)                                                                \
    do {                                                                        \
        if (!(c)) {                                                             \
            std::fprintf(stderr, "%s:%d: CHECK(%s)\n", __FILE__, __LINE__, #c); \
            std::exit(1);                                                       \
        }                                                                       \
    } while (0)

template <class F> af_status status_of(F&& f) {
    try {
        f();
    } catch (const af::error& e) {
        CHECK(e.what()[0] != '\0');
        return e.status();
    }
    return AF_STATUS_OK;
}

struct my_error {
    int n;
};
template <class F> bool throws_mine(F&& f) {
    try {
        f();
    } catch (const my_error& e) {
        return e.n == 42;
    }
    return false;
}

using bytes = std::vector<std::uint8_t>;

inline af::sink to_memory(bytes& out, bool seekable) {
    auto at = std::make_shared<std::size_t>(0);
    af::sink s;
    s.write = [&out, at](const std::uint8_t* p, std::size_t n) {
        if (*at + n > out.size()) out.resize(*at + n);
        std::memcpy(out.data() + *at, p, n);
        *at += n;
        return n;
    };
    if (seekable)
        s.seek = [&out, at](std::int64_t offset, int whence) {
            *at = static_cast<std::size_t>((whence == 0   ? 0
                                            : whence == 1 ? std::int64_t(*at)
                                                          : std::int64_t(out.size())) +
                                           offset);
            return std::uint64_t(*at);
        };
    return s;
}

inline af::source from_memory(const bytes& in, bool seekable) {
    auto at = std::make_shared<std::size_t>(0);
    af::source s;
    s.read = [&in, at](std::uint8_t* p, std::size_t n) {
        n = std::min(n, in.size() - std::min(*at, in.size()));
        if (n) std::memcpy(p, in.data() + *at, n);
        *at += n;
        return n;
    };
    if (seekable)
        s.seek = [&in, at](std::int64_t offset, int whence) {
            *at = static_cast<std::size_t>((whence == 0   ? 0
                                            : whence == 1 ? std::int64_t(*at)
                                                          : std::int64_t(in.size())) +
                                           offset);
            return std::uint64_t(*at);
        };
    return s;
}

// The text of both when they differ, which for a struct shown as text says where.
#define CHECK_SAME(a, b) check_same(__FILE__, __LINE__, a, b)
inline void check_same(const char* file, int line, const std::string& got,
                       const std::string& want) {
    if (got == want) return;
    std::fprintf(stderr, "%s:%d: got\n%s\nand not\n%s\n", file, line, got.c_str(), want.c_str());
    std::exit(1);
}

// A path nothing is at. The letter outside ASCII is there for Windows, whose own paths are not
// UTF-8.
inline std::filesystem::path scratch_path() {
    auto path = std::filesystem::temp_directory_path() / u8"astroframe_\u00e9_";
    path += std::to_string(std::random_device()());
    return path;
}

#endif
