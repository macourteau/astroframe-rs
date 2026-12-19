#!/usr/bin/env bash
#
# Run the Rust examples and the C++ ones over the same inputs, and fail on any difference in exit
# status, standard output or written bytes. Standard error is the wording of a refusal, which the
# two are free to phrase apart. `compare-convert.sh` compares the C++ converter with
# `astroframe convert`.
#
#     tools/compare-examples.sh FRAME...
#
# With no FRAME, only the writing examples that take none. Both sets must be built:
#
#     (cd .. && cargo build --release --examples)
#     cmake -S . -B build && cmake --build build
#
# Outputs go to a scratch directory and are deleted as soon as they are compared. A difference is
# printed, and may quote what a frame's header says.

set -euo pipefail
ffi="$(cd "$(dirname "$0")/.." && pwd)"
rust="${CARGO_TARGET_DIR:-$ffi/../target}/release/examples"
cpp="$ffi/build"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
same=0 differ=0 wrote=0
statuses=()

# What must differ in a written file: the XISF creation time, read from the clock.
mask() {
    case "$1" in
    *.xisf) LC_ALL=C perl -0777 -pe 's/(XISF:CreationTime"[^>]*value=")[^"]*/$1/' "$1" ;;
    *) cat "$1" ;;
    esac
}

# What must differ in the output:
#
# - The C ABI gives the reason of an error only after its class, where the Rust `02` prints it bare.
# - The C++ `14` goes on to converters of its own, whose lines count only when they hold.
# - Rust prints a double past 2^53 as its shortest digits filled up with zeros, and C++ in full.
#   On the lines that state a range, both become the double they stand for. `03` prints integers,
#   which must match to the last digit.
normalize() {
    LC_ALL=C perl -ne 's/no normalized output: unsupported: /no normalized output: /;
        s/\b\d{17,}\b/sprintf "%.0f", $&/ge if /^(  bounds |  normalizing against |native range:)/;
        print unless /^  the same through map(_table)?: identical file true$/' "$1"
}

# compare INPUT EXAMPLE ARGUMENT...: INPUT is the standard input, and `@out` in an argument is the
# directory for outputs, the same path for both sides.
compare() {
    local input="$1" example="$2" side status=() ok=1
    shift 2
    rm -rf "$scratch"/{rust,cpp}
    for side in rust cpp; do
        [ -x "${!side}/$example" ] || { echo "not built: ${!side}/$example" >&2; exit 1; }
        mkdir -p "$scratch/out" "$scratch/$side"
        local s=0
        "${!side}/$example" "${@/#@out/$scratch/out}" \
            <"$input" >"$scratch/$side.raw" 2>"$scratch/$side.err" || s=$?
        normalize "$scratch/$side.raw" >"$scratch/$side.out"
        status+=("$s")
        mv "$scratch/out" "$scratch/$side/files"
    done
    statuses+=("${status[0]}")
    [ "${status[0]}" = "${status[1]}" ] || ok=0
    # 0, 1 and 2 are all an example has to say. Anything else is a crash, on both sides or one.
    [ "${status[0]}" -le 2 ] || ok=0
    cmp -s "$scratch/rust.out" "$scratch/cpp.out" || ok=0
    [ "$(ls -A "$scratch/rust/files")" = "$(ls -A "$scratch/cpp/files")" ] || ok=0
    local f
    for f in "$scratch/rust/files"/*; do
        [ -e "$f" ] || continue
        wrote=$((wrote + 1))
        cmp -s <(mask "$f") <(mask "$scratch/cpp/files/${f##*/}") || ok=0
    done
    if [ "$ok" -eq 1 ]; then same=$((same + 1)); else
        differ=$((differ + 1))
        echo "DIFFER (exit ${status[*]}): $example $*" >&2
        diff "$scratch/rust.out" "$scratch/cpp.out" | head -6 >&2 || true
    fi
}

for frame in "$@"; do
    for example in 01_header 02_read_image 03_native_samples 04_metadata 05_streaming \
        06_untrusted 07_channels_and_bounds 10_streamed_copy 11_converters; do
        compare /dev/null "$example" "$frame"
    done
    compare /dev/null 04_metadata "$frame" DATE-OBS EXPTIME NAXIS1 Instrument:Camera:Name
    compare "$frame" 05_streaming
    compare /dev/null 07_channels_and_bounds "$frame" 0
    compare /dev/null 07_channels_and_bounds "$frame" 99
    compare /dev/null 10_streamed_copy "$frame" @out/copy.xisf
done
if [ "$#" -gt 0 ]; then
    for example in 01_header 02_read_image 03_native_samples 04_metadata 06_untrusted \
        07_channels_and_bounds 10_streamed_copy 11_converters; do
        compare /dev/null "$example"
        compare /dev/null "$example" no-such-file
    done
    compare /dev/null 05_streaming
    compare /dev/null 07_channels_and_bounds "$1" one
fi
compare /dev/null 08_write_image
compare /dev/null 08_write_image @out/08
compare /dev/null 09_lossless_query
compare /dev/null 12_multi_image
compare /dev/null 12_multi_image @out/12
compare /dev/null 13_xisf_codecs
compare /dev/null 13_xisf_codecs @out/13
compare /dev/null 14_sample_hooks

echo "$same runs identical, $differ different; $wrote files compared; exit statuses:" \
    "$(printf '%s\n' "${statuses[@]}" | sort | uniq -c | awk '{printf "%s x%s  ", $2, $1}')"
[ "$differ" -eq 0 ]
