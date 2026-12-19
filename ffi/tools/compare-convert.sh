#!/usr/bin/env bash
#
# Run the Rust converter and the C++ one over the same inputs and options, and fail on any
# difference in exit status, standard output, standard error or written bytes. Only the XISF
# creation time, read from the clock, is masked.
#
#     tools/compare-convert.sh FRAME...
#
# Outputs go to a scratch directory and are deleted as soon as they are compared.

set -euo pipefail
ffi="$(cd "$(dirname "$0")/.." && pwd)"
rust="$ffi/../target/release/examples/convert"
cpp="$ffi/build/convert"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
same=0 differ=0 wrote=0
statuses=()

mask() {
    case "$1" in
    *.xisf) LC_ALL=C perl -0777 -pe 's/(XISF:CreationTime"[^>]*value=")[^"]*/$1/' "$1" ;;
    *) cat "$1" ;;
    esac
}

compare() {
    local side status=() ok=1
    rm -rf "$scratch/out" "$scratch"/{rust,cpp}
    for side in rust cpp; do
        mkdir -p "$scratch/out" "$scratch/$side"
        local s=0
        "${!side}" "$@" --out-dir "$scratch/out" >"$scratch/$side.out" 2>"$scratch/$side.err" || s=$?
        status+=("$s")
        mv "$scratch/out" "$scratch/$side/files"
    done
    statuses+=("${status[0]}")
    [ "${status[0]}" = "${status[1]}" ] || ok=0
    cmp -s "$scratch/rust.out" "$scratch/cpp.out" || ok=0
    cmp -s "$scratch/rust.err" "$scratch/cpp.err" || ok=0
    [ "$(ls -A "$scratch/rust/files")" = "$(ls -A "$scratch/cpp/files")" ] || ok=0
    local f
    for f in "$scratch/rust/files"/*; do
        [ -e "$f" ] || continue
        wrote=$((wrote + 1))
        cmp -s <(mask "$f") <(mask "$scratch/cpp/files/${f##*/}") || ok=0
    done
    if [ "$ok" -eq 1 ]; then same=$((same + 1)); else
        differ=$((differ + 1))
        echo "DIFFER (exit ${status[*]}): convert $*" >&2
        diff "$scratch/rust.out" "$scratch/cpp.out" | head -6 >&2 || true
        diff "$scratch/rust.err" "$scratch/cpp.err" | head -6 >&2 || true
    fi
}

for frame in "$@"; do
    compare "$frame" -v --to fits
    compare "$frame" -v --to xisf
    compare "$frame" --to xisf --codec zlib --shuffle --checksum sha-1 --rgb --bounds 0:1
    compare "$frame" --to xisf --codec lz4 --lossy float32 --lenient
    compare "$frame" -v --to fits --lenient --map Instrument:Telescope:FocalLength=FOCALMM \
        --map Observation:Object:Name=OBJNAME
    compare "$frame" --to fits --strict
    compare "$frame" --to xisf --dry-run --codec zstd
done
compare "$1" --to bogus
compare "$1" --to fits --shuffle
compare "$1" --to xisf --strict --lossy float32
compare "$1" --to xisf --bounds 1:0
compare "$1" "$1" --to xisf
compare no-such-file --to fits

echo "$same runs identical, $differ different; $wrote files compared; exit statuses:" \
    "$(printf '%s\n' "${statuses[@]}" | sort | uniq -c | awk '{printf "%s x%s  ", $2, $1}')"
[ "$differ" -eq 0 ]
