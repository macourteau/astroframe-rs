#!/usr/bin/env bash
#
# Lint every combination of the cargo features that gate something a caller can see.
#
#     tools/feature-powerset.sh
#
# The cargo features *are* the untested configuration unless something builds their powerset.
# Five features give 32 combinations, and none is pruned: the combinations that behave like
# another one are exactly where a wrong gate shows as a dead-code warning and nowhere else.
# The empty set is not a curiosity either. With no direction the crate is the shared types and
# the normalization primitive, and that is a documented, supported configuration.
#
# The subsets are enumerated from a bit mask over the one list below, so the count cannot
# drift from the list: add a name and the loop doubles. A feature that gates a public item
# belongs in it. One that supplies an implementation behind an unchanged API does not, and
# gets a lane of its own.
#
# Clippy rather than `cargo build`, and `--all-targets`: a lint that fires in one feature
# configuration and not another is invisible to the default lane, and `cargo build` never
# compiles the tests, so a per-configuration fault in them is invisible to both.

set -euo pipefail

features=(read write fits xisf checksum)

root="$(cd "$(dirname "$0")/.." && pwd)"
total=$((1 << ${#features[@]}))
failed=""

for ((mask = 0; mask < total; mask++)); do
    set=""
    for i in "${!features[@]}"; do
        if (((mask >> i) & 1)); then
            set="${set:+$set,}${features[$i]}"
        fi
    done
    echo "::group::features [$set]"
    cargo clippy --locked --all-targets --no-default-features --features "$set" \
        --manifest-path "$root/Cargo.toml" -- -D warnings || failed="${failed} [$set]"
    echo "::endgroup::"
done

if [ -n "$failed" ]; then
    echo "FAILED:${failed}" >&2
    exit 1
fi
echo "all $total feature combinations are clean"
