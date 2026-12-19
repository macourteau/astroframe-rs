#!/usr/bin/env bash
#
# Run `astroframe convert` and the C++ converter over the same inputs and options, and fail on any
# difference in exit status, standard output, standard error or written bytes, except these:
#
#   - the XISF creation time, read from the clock
#   - the application an XISF file says created it: `astroframe-cli VERSION` from the command,
#     the library's own `astroframe VERSION` from the C++ one. The two texts differ in length, so
#     what that moves is taken out of the numbers it moves: the header's length, the positions of
#     the blocks, the size of the file and the memory needed
#   - the wording of a usage error, which the command leaves to its argument parser
#
#     tools/compare-convert.sh FRAME...
#
# Build the command without its zstd encoder, which the C++ build leaves out as well:
#
#     cargo build --release --locked --no-default-features --manifest-path cli/Cargo.toml
#
# Outputs go to a scratch directory and are deleted as soon as they are compared.

set -euo pipefail
ffi="$(cd "$(dirname "$0")/.." && pwd)"
rust="$ffi/../cli/target/release/astroframe"
cpp="$ffi/build/convert"
# The command, the library and the C interface have one version.
read -r _ version <<<"$("$rust" --version)"
rust_creator="astroframe-cli $version"
cpp_creator="astroframe $version"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
same=0 differ=0 wrote=0
statuses=()

# A written file with what may differ taken out. An XISF file that does not name its own side's
# creator keeps the name it has, and so differs.
mask() {
    local creator="$1" file="$2"
    case "$file" in
    *.xisf) LC_ALL=C creator="$creator" perl -0777 -ne '
        my $length = unpack "V", substr($_, 8, 4);
        my $blocks = 16 + $length;
        my $header = substr $_, 16, $length;
        $header =~ s/(XISF:CreationTime"[^>]*value=")[^"]*/$1/;
        $header =~ s/(XISF:CreatorApplication" type="String">)\Q$ENV{creator}\E</$1</;
        $header =~ s/(location="attachment:)(\d+)/$1 . "+" . ($2 - $blocks)/ge;
        print substr($_, 0, 8), substr($_, 12, 4), $header, substr($_, $blocks)' "$file" ;;
    *) cat "$file" ;;
    esac
}

# What one side printed, without what its creator's text adds: to the size of an XISF file it wrote,
# by the length of the header, and to the memory of a plan for XISF, by the length of the text.
said() {
    local side="$1" creator="$2" header=0 text=0 file
    for file in "$scratch/$side/files"/*.xisf; do
        [ -e "$file" ] && header="$(perl -0777 -ne 'print unpack "V", substr($_, 8, 4)' "$file")"
    done
    if grep -q ': plan for XISF$' "$scratch/$side.out"; then text="${#creator}"; fi
    header="$header" text="$text" perl -pe '
        s/(converted, )(\d+)(?= bytes)/$1 . ($2 - $ENV{header})/e;
        s/(bytes: |at most )(\d+)/$1 . ($2 - $ENV{text})/ge if /^  residency: /' \
        "$scratch/$side.out"
}

compare() {
    local side status=() ok=1
    rm -rf "$scratch/out" "$scratch"/{rust,cpp}
    for side in rust cpp; do
        mkdir -p "$scratch/out" "$scratch/$side"
        local s=0 command=("$cpp")
        if [ "$side" = rust ]; then command=("$rust" convert); fi
        "${command[@]}" "$@" --out-dir "$scratch/out" \
            >"$scratch/$side.out" 2>"$scratch/$side.err" || s=$?
        status+=("$s")
        mv "$scratch/out" "$scratch/$side/files"
    done
    statuses+=("${status[0]}")
    [ "${status[0]}" = "${status[1]}" ] || ok=0
    cmp -s <(said rust "$rust_creator") <(said cpp "$cpp_creator") || ok=0
    if [ "${status[*]}" = "2 2" ]; then
        [ -s "$scratch/rust.err" ] && [ -s "$scratch/cpp.err" ] || ok=0
    else
        cmp -s "$scratch/rust.err" "$scratch/cpp.err" || ok=0
    fi
    [ "$(ls -A "$scratch/rust/files")" = "$(ls -A "$scratch/cpp/files")" ] || ok=0
    local f
    for f in "$scratch/rust/files"/*; do
        [ -e "$f" ] || continue
        wrote=$((wrote + 1))
        cmp -s <(mask "$rust_creator" "$f") \
            <(mask "$cpp_creator" "$scratch/cpp/files/${f##*/}") || ok=0
    done
    if [ "$ok" -eq 1 ]; then same=$((same + 1)); else
        differ=$((differ + 1))
        echo "DIFFER (exit ${status[*]}): convert $*" >&2
        diff <(said rust "$rust_creator") <(said cpp "$cpp_creator") | head -6 >&2 || true
        diff "$scratch/rust.err" "$scratch/cpp.err" | head -6 >&2 || true
    fi
}

# One frame under two names that lead to the same output, which is the second of them. Neither
# converter may write it, even with `--force`.
collide() {
    local side pair="$scratch/pair" ok=1
    for side in rust cpp; do
        local command=("$cpp")
        if [ "$side" = rust ]; then command=("$rust" convert); fi
        rm -rf "$pair" && mkdir "$pair"
        cp "$1" "$pair/frame.fit" && cp "$1" "$pair/frame.xisf"
        "${command[@]}" "$pair"/frame.* --to xisf --lossy float32 --force \
            >/dev/null 2>"$scratch/$side.err" && ok=0
        cmp -s "$1" "$pair/frame.xisf" || ok=0
    done
    cmp -s "$scratch/rust.err" "$scratch/cpp.err" || ok=0
    if [ "$ok" -eq 1 ]; then same=$((same + 1)); else
        differ=$((differ + 1))
        echo "DIFFER, or an input was replaced: convert frame.fit frame.xisf --force, from $1" >&2
        diff "$scratch/rust.err" "$scratch/cpp.err" | head -6 >&2 || true
    fi
}

for frame in "$@"; do
    collide "$frame"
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
