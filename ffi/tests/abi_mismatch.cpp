// A program whose header has another ABI version than the library is refused before any struct
// crosses, whichever call it makes first.
#include "astroframe.h"
#undef AF_ABI_VERSION
#define AF_ABI_VERSION 0
#include "astroframe.hpp"

#include <cstdio>

namespace af = astroframe;

template <class F> bool refused(const char* what, F first_call) {
    try {
        first_call();
    } catch (const af::error&) {
        // The library's own error: the call reached it.
    } catch (const std::runtime_error&) {
        return true;
    }
    std::fprintf(stderr, "not refused: %s\n", what);
    return false;
}

int main() {
    bool ok = refused("default_limits", [] { af::default_limits(); });
    ok &= refused("default_decode_options", [] { af::default_decode_options(); });
    ok &= refused("default_settings", [] { af::default_settings(AF_FORMAT_FITS); });
    ok &= refused("options", [] { af::options o(AF_FORMAT_FITS); });
    ok &= refused("document", [] { af::document d; });
    ok &= refused("a fallible call",
                  [] { af::detail::call(af_reader_next_image, nullptr, nullptr); });
    if (ok) std::puts("ok");
    return ok ? 0 : 1;
}
