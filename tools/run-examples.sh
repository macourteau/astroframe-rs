#!/usr/bin/env bash
#
# Run every example, and `astroframe convert`, against real frames and check that each one exits
# cleanly.
#
# CI compiles the examples with `-D warnings`, which is a contract on the public surface and
# nothing else: an example can compile and still be wrong the moment it meets a file. Running
# them needs frames, frames are never committed here, so this is the maintainer-local half —
# the same arrangement, and the same variable, as the `#[ignore]`d tests in `tests/corpus.rs`.
#
#     ASTROFRAME_CORPUS=/path/to/corpus tools/run-examples.sh
#
# Unset variable: skip and exit 0, so this is safe to leave in a local pre-push sweep. **No CI
# lane may set it** — the corpus carries observatory coordinates at full precision, and no path
# to it belongs in a committed file.
#
#     tools/run-examples.sh --synthetic
#
# The half CI runs, with no variable and no frame: the writing examples that take none, then
# `astroframe convert` over files they wrote, graded by exit status as below. It builds the
# default feature sets, writes only into a scratch directory removed on exit, and compares no
# output bytes: the frames are synthetic gradients with invented keywords, and written bytes are
# not API. The variable is not read in this mode, set or not.
#
# Both modes build the command in `cli/`, whose zstd encoder needs a C compiler.
#
# What counts as clean
# --------------------
#
# The exit status, never the printed text. Pinning the output would need fixtures encoding real
# frame metadata, which is exactly what must not enter this tree.
#
#   0            decoded, or reported what it found. A pass.
#   1            refused, with the reason on stderr. Counted and printed, not fatal: a corpus
#                of real frames contains files that are *supposed* to be refused — a block
#                whose digest disagrees with its header, a frame over the caps `06_untrusted`
#                deliberately sets tight — and an example that dies on those is behaving.
#   anything     a panic (101), an abort, or the runner calling the example wrong (2). Fatal.
#                The no-panic guarantee covers malformed input, so 101 here is a real defect.
#
# The one thing status alone cannot catch is an example broken against every frame, which would
# look like an unbroken row of orderly refusals. So each example must also come back 0 at least
# once over the pool; never succeeding is a failure however tidy the refusals were.
#
# Knobs, both with usable defaults:
#
#   ASTROFRAME_EXAMPLE_FRAMES      how many frames to sweep (default 32, about a minute)
#   ASTROFRAME_EXAMPLE_MAX_MIB     largest frame to consider, in MiB (default 256)

set -euo pipefail

synthetic=0
case "${1:-}" in
"") ;;
--synthetic) [ "$#" -eq 1 ] && synthetic=1 ;;
esac
if [ "$#" -gt 0 ] && [ "$synthetic" -eq 0 ]; then
    echo "usage: $0 [--synthetic]" >&2
    exit 2
fi

if [ "$synthetic" -eq 0 ]; then
    if [ -z "${ASTROFRAME_CORPUS:-}" ]; then
        echo "ASTROFRAME_CORPUS is unset; there are no frames to run against. Skipping."
        exit 0
    fi
    if [ ! -d "$ASTROFRAME_CORPUS" ]; then
        echo "ASTROFRAME_CORPUS is set but is not a directory: $ASTROFRAME_CORPUS" >&2
        exit 1
    fi
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
wanted="${ASTROFRAME_EXAMPLE_FRAMES:-32}"
max_mib="${ASTROFRAME_EXAMPLE_MAX_MIB:-256}"
frames=

# Always built here, never assumed: an example binary left over from an earlier checkout would
# run clean and grade nothing. Honouring CARGO_TARGET_DIR matters: a worktree sharing a target
# directory would otherwise build into one place and look for the binaries in another.
#
# The corpus sweep is `--release`, because the examples say so themselves: the debug profile
# decodes megapixel frames slowly enough to turn a sweep into an afternoon. The synthetic frames
# are a few hundred bytes, and the debug profile is the one the `build` job has already compiled.
if [ "$synthetic" -eq 1 ]; then
    cargo build --locked --examples --manifest-path "$root/Cargo.toml"
    cargo build --locked --manifest-path "$root/cli/Cargo.toml"
    profile=debug
else
    cargo build --release --locked --examples --manifest-path "$root/Cargo.toml"
    cargo build --release --locked --manifest-path "$root/cli/Cargo.toml"
    profile=release
fi
examples="${CARGO_TARGET_DIR:-$root/target}/$profile/examples"
convert=("${CARGO_TARGET_DIR:-$root/cli/target}/$profile/astroframe" convert)

# Where the examples that write put their output, and the list of frames. Removed on any way out.
scratch="$(mktemp -d)"
list="$scratch/frames"
trap 'rm -rf "$scratch"' EXIT

failures=0
passed=0
refused=0
broke=0

# Grade one run and say what happened, loudly for the two outcomes that need reading.
record() {
    local status="$1" label="$2" frame="$3" output="$4"
    case "$status" in
    0) passed=$((passed + 1)) ;;
    1)
        refused=$((refused + 1))
        printf 'refused: %s — %s\n' "$label" "${frame#"${ASTROFRAME_CORPUS:-}"/}"
        printf '%s\n' "$output" | sed 's/^/    /'
        ;;
    *)
        broke=$((broke + 1))
        printf 'FAIL (exit %s): %s — %s\n' "$status" "$label" "${frame#"${ASTROFRAME_CORPUS:-}"/}" >&2
        printf '%s\n' "$output" | sed 's/^/    /' >&2
        ;;
    esac
}

# Close out one example's row and fold it into the totals.
tally() {
    local label="$1"
    if [ "$passed" -eq 0 ]; then
        printf 'FAIL: %s never succeeded%s\n' "$label" "${frames:+ on any of the $frames frames}" >&2
        broke=$((broke + 1))
    fi
    failures=$((failures + broke))
    printf '%-38s %3d ok  %3d refused  %3d failed\n' "$label" "$passed" "$refused" "$broke"
    passed=0
    refused=0
    broke=0
}

# Run one command, once: an example that builds what it writes, or the converter over what those
# wrote. Such an example takes no frame, and its first argument is an output stem, which a corpus
# path must never be: the sweep above would write beside the frame. A refusal is no pass here,
# since nothing in it is a frame that could be refused: the row fails unless the exit status is 0.
run_alone() {
    local label="$1"
    shift
    local status=0 output
    output="$("$@" 2>&1 </dev/null)" || status=$?
    record "$status" "$label" "$scratch" "$output"
    tally "$label"
}

# Grade a run whose exit status is the point: it must be exactly `want`, and a status that
# differs is fatal in either direction. Nothing about a refusal is lenient here, because the run
# was chosen to produce it.
expect() {
    local want="$1" label="$2"
    shift 2
    local status=0 output
    output="$("$@" 2>&1 </dev/null)" || status=$?
    if [ "$status" -eq "$want" ]; then
        passed=$((passed + 1))
    else
        printf 'FAIL (exit %s, wanted %s): %s\n' "$status" "$want" "$label" >&2
        printf '%s\n' "$output" | sed 's/^/    /' >&2
        broke=$((broke + 1))
    fi
}

# A directory that must hold nothing, hidden files included.
expect_empty() {
    local label="$1" dir="$2"
    if [ -n "$(ls -A "$dir")" ]; then
        printf 'FAIL: %s left files in %s\n' "$label" "$dir" >&2
        broke=$((broke + 1))
    else
        passed=$((passed + 1))
    fi
}

# A signed 16-bit FITS frame, 8 by 8, written byte by byte: a gradient across zero under invented
# keywords. No example writes one, and `--lossy` is graded on exactly this: BITPIX 16 with no
# BZERO is a signed image, which XISF cannot hold as stored.
write_signed_fits() {
    local path="$1" card x y value
    : >"$path"
    for card in "SIMPLE  =                    T" "BITPIX  =                   16" \
        "NAXIS   =                    2" "NAXIS1  =                    8" \
        "NAXIS2  =                    8" "OBJECT  = 'SYNTHETIC'" "END"; do
        printf '%-80s' "$card" >>"$path"
    done
    head -c "$((2880 - 7 * 80))" /dev/zero | tr '\0' ' ' >>"$path"
    for y in 0 1 2 3 4 5 6 7; do
        for x in 0 1 2 3 4 5 6 7; do
            value=$(((x + y * 8) * 1000 - 32000 + 65536))
            printf '%b' "$(printf '\\0%03o\\0%03o' $(((value >> 8) & 255)) $((value & 255)))" >>"$path"
        done
    done
    head -c "$((2880 - 128))" /dev/zero >>"$path"
}

# `--synthetic`: the examples that take no frame, then the converter over what they wrote.
# Every row is graded by exit status. Nothing here reads a real frame or compares a byte against
# a reference; the test suite owns bit identity.
run_synthetic() {
    local written="$scratch/written" chain="$scratch/chain" file again before
    mkdir -p "$written/08" "$written/12" "$written/13" "$chain"/{xisf,fits,pair,lossy,dry,empty}

    # Step 1: the writing examples that take no frame.
    run_alone "08_write_image" "$examples/08_write_image" "$written/08/out"
    run_alone "09_lossless_query" "$examples/09_lossless_query"
    run_alone "12_multi_image" "$examples/12_multi_image" "$written/12/out"
    run_alone "13_xisf_codecs" "$examples/13_xisf_codecs" "$written/13/out"
    run_alone "14_sample_hooks" "$examples/14_sample_hooks"

    # Step 2: the converter, to the other format and back, over a pair of multi-image files,
    # and over a signed frame that only `--lossy` can write.
    write_signed_fits "$written/signed.fits"
    run_alone "convert fits -> xisf zlib+sh sha-1" "${convert[@]}" "$written/08/out.fits" -q \
        --to xisf --codec zlib --shuffle --checksum sha-1 --out-dir "$chain/xisf"
    run_alone "convert xisf -> fits" "${convert[@]}" "$chain/xisf/out.xisf" -q \
        --to fits --out-dir "$chain/fits"
    run_alone "convert the multi-image pair" "${convert[@]}" "$written/12/out_xisf.xisf" \
        "$written/12/out_fits_keywords_Extensions.fits" -q --to fits --out-dir "$chain/pair"
    run_alone "convert signed 16-bit --lossy float32" "${convert[@]}" "$written/signed.fits" -q \
        --to xisf --lossy float32 --out-dir "$chain/lossy"

    # Step 3: the exit statuses, on purpose.
    before="$(cksum <"$chain/xisf/out.xisf")"
    expect 1 "a repeat without --force" "${convert[@]}" "$written/08/out.fits" -q \
        --to xisf --codec zlib --shuffle --checksum sha-1 --out-dir "$chain/xisf"
    again="$(cksum <"$chain/xisf/out.xisf")"
    if [ "$before" = "$again" ]; then passed=$((passed + 1)); else
        echo "FAIL: a repeat without --force changed the output" >&2
        broke=$((broke + 1))
    fi
    tally "convert repeat, no --force"
    expect 0 "--dry-run" "${convert[@]}" "$written/08/out.fits" -q --dry-run --to xisf \
        --out-dir "$chain/dry"
    expect_empty "--dry-run" "$chain/dry"
    tally "convert --dry-run"
    expect 1 "--dry-run --strict over a loss" "${convert[@]}" "$written/12/out_xisf.xisf" -q \
        --dry-run --strict --to fits --out-dir "$chain/dry"
    expect_empty "--dry-run --strict" "$chain/dry"
    tally "convert --dry-run --strict, a loss"
    expect 2 "--strict --lossy float32" "${convert[@]}" "$written/08/out.fits" -q \
        --strict --lossy float32 --to xisf --out-dir "$chain/empty"
    expect 2 "an unknown target" "${convert[@]}" "$written/08/out.fits" -q --to bogus \
        --out-dir "$chain/empty"
    expect_empty "a usage error" "$chain/empty"
    tally "convert usage errors"
    expect 1 "an input that maps onto itself" "${convert[@]}" "$written/08/out.fits" -q --to fits
    tally "convert onto itself"

    # Step 4: everything the chain wrote, read again. An exit of 1 is a failure here, because
    # this crate wrote the file and then declined to read it.
    for file in "$chain"/xisf/* "$chain"/fits/* "$chain"/pair/* "$chain"/lossy/*; do
        for again in 01_header 03_native_samples 04_metadata; do
            expect 0 "$again of ${file#"$scratch"/}" "$examples/$again" "$file"
        done
    done
    tally "01, 03, 04 over the chain"
}

if [ "$synthetic" -eq 1 ]; then
    run_synthetic
    echo
    if [ "$failures" -eq 0 ]; then
        echo "all synthetic examples ran clean"
    else
        echo "$failures failed" >&2
    fi
    [ "$failures" -eq 0 ]
    exit
fi

# A directory named `negative/` holds files broken on purpose, and their whole value is that
# the decoder rejects them — so every example would refuse every one of them, every run, and
# the report would say nothing. Pruned by name, as the corpus-backed tests prune it.
find "$ASTROFRAME_CORPUS" -type d -name negative -prune -o -type f \
    \( -iname '*.fits' -o -iname '*.fit' -o -iname '*.fts' \
    -o -iname '*.xisf' -o -iname '*.xisb' \) \
    -size "-$((max_mib * 1024))k" -print | sort >"$list"

total="$(wc -l <"$list" | tr -d ' ')"
if [ "$total" -eq 0 ]; then
    echo "no frames under ${max_mib} MiB in $ASTROFRAME_CORPUS" >&2
    exit 1
fi

# An even spread through the sorted list rather than the first N. A corpus is organized by
# family — one directory of FITS variants, one of XISF codec permutations, one of integrated
# masters — so the head of it is a hundred near-identical files and proves almost nothing.
step="$(((total + wanted - 1) / wanted))"
[ "$step" -ge 1 ] || step=1
pool="$(awk -v step="$step" 'step == 1 || NR % step == 1' "$list")"
frames="$(printf '%s\n' "$pool" | wc -l | tr -d ' ')"

echo "$frames of $total frames under ${max_mib} MiB, from $ASTROFRAME_CORPUS"
echo

# One example over the whole pool. Every one swept here takes the frame first, so anything passed
# here follows it.
sweep() {
    local label="$1" example="$2"
    shift 2
    while IFS= read -r frame; do
        [ -n "$frame" ] || continue
        local status=0 output
        # `10_streamed_copy` refuses an output that exists, so each frame starts without one.
        rm -f "$scratch/copy"
        # stdin is closed rather than inherited: `05_streaming` reads a frame from it when
        # given no path, and one stray invocation would sit waiting on the terminal.
        output="$("$examples/$example" "$frame" "$@" 2>&1 </dev/null)" || status=$?
        record "$status" "$label" "$frame" "$output"
    done <<<"$pool"
    tally "$label"
}

# `astroframe convert`, over the whole pool. Its outputs go to a directory of their own under the
# scratch directory, never beside a frame, and each output is reread by `01_header` and
# `03_native_samples` and deleted as soon as it has been: converted corpus frames carry the
# coordinates their sources do. A reread that exits anything but 0 is fatal, since that is a file
# this crate wrote and then declined to read. `--dry-run` must leave the directory empty.
#
# `@same` stands for the input's own format, read from its signature as the command reads it. The
# range is a sweep fixture and not advice, and it is an XISF setting, so a FITS input copied to
# FITS goes without it.
converted="$scratch/convert"
mkdir -p "$converted"
sweep_convert() {
    local label="$1"
    shift
    while IFS= read -r frame; do
        [ -n "$frame" ] || continue
        local status=0 output args=() arg
        for arg in "$@"; do
            if [ "$arg" = "@same" ]; then
                if [ "$(head -c 8 "$frame")" = "XISF0100" ]; then
                    args+=(--to xisf --bounds 0:1)
                else
                    args+=(--to fits)
                fi
            else
                args+=("$arg")
            fi
        done
        output="$("${convert[@]}" "$frame" --out-dir "$converted" -q "${args[@]}" \
            2>&1 </dev/null)" || status=$?
        record "$status" "$label" "$frame" "$output"
        local written
        for written in "$converted"/* "$converted"/.[!.]*; do
            [ -e "$written" ] || continue
            if [ "$status" -ne 0 ] || [[ " $* " == *" --dry-run "* ]]; then
                printf 'FAIL: %s left %s behind — %s\n' "$label" "${written##*/}" \
                    "${frame#"$ASTROFRAME_CORPUS"/}" >&2
                broke=$((broke + 1))
            else
                local reread
                for reread in 01_header 03_native_samples; do
                    local again=0
                    output="$("$examples/$reread" "$written" 2>&1 </dev/null)" || again=$?
                    if [ "$again" -ne 0 ]; then
                        printf 'FAIL (exit %s): %s of the output of %s — %s\n' "$again" \
                            "$reread" "$label" "${frame#"$ASTROFRAME_CORPUS"/}" >&2
                        printf '%s\n' "$output" | sed 's/^/    /' >&2
                        broke=$((broke + 1))
                    fi
                done
            fi
            rm -f "$written"
        done
    done <<<"$pool"
    tally "$label"
}

# The forward-only path, which is the one thing about `05_streaming` a path argument cannot
# reach: the frame arrives on stdin and the source refuses to seek.
sweep_stdin() {
    local label="$1" example="$2"
    while IFS= read -r frame; do
        [ -n "$frame" ] || continue
        local status=0 output
        output="$("$examples/$example" <"$frame" 2>&1)" || status=$?
        record "$status" "$label" "$frame" "$output"
    done <<<"$pool"
    tally "$label"
}

sweep "01_header" 01_header
sweep "02_read_image" 02_read_image
sweep "03_native_samples" 03_native_samples
# Both branches: the dump, and the named lookup that does not case-fold. A frame missing one of
# these names reports that it is missing rather than failing, which is the branch worth having.
sweep "04_metadata" 04_metadata
sweep "04_metadata DATE-OBS EXPTIME" 04_metadata DATE-OBS EXPTIME NAXIS1
sweep "05_streaming" 05_streaming
sweep_stdin "05_streaming <stdin" 05_streaming
sweep "06_untrusted" 06_untrusted
sweep "07_channels_and_bounds" 07_channels_and_bounds
# Channel 0 exists in every frame, so `select_channel` is exercised over the whole pool rather
# than only over the colour frames in it.
sweep "07_channels_and_bounds 0" 07_channels_and_bounds 0
# The copy to a discarding sink, and to a file: a seekable sink is a different writer.
sweep "10_streamed_copy" 10_streamed_copy
sweep "10_streamed_copy OUT" 10_streamed_copy "$scratch/copy"
sweep "11_converters" 11_converters
sweep_convert "convert --to fits" --to fits
sweep_convert "convert --to xisf --bounds 0:1" --to xisf --bounds 0:1
sweep_convert "convert --to xisf zlib+sh sha-1" \
    --to xisf --codec zlib --shuffle --checksum sha-1 --bounds 0:1
sweep_convert "convert --to xisf lz4+sh sha-1" \
    --to xisf --codec lz4 --shuffle --checksum sha-1 --bounds 0:1
sweep_convert "convert --lenient --to <same>" --lenient @same
sweep_convert "convert --to xisf --lossy float32" --to xisf --lossy float32 --bounds 0:1
sweep_convert "convert --dry-run --strict --to fits" --dry-run --strict --to fits
run_alone "08_write_image" "$examples/08_write_image" "$scratch/08"
run_alone "09_lossless_query" "$examples/09_lossless_query"
run_alone "12_multi_image" "$examples/12_multi_image" "$scratch/12"
run_alone "13_xisf_codecs" "$examples/13_xisf_codecs" "$scratch/13"
run_alone "14_sample_hooks" "$examples/14_sample_hooks"

echo
if [ "$failures" -eq 0 ]; then
    echo "all examples ran clean over $frames frames"
else
    echo "$failures failed" >&2
fi
[ "$failures" -eq 0 ]
