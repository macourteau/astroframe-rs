#!/bin/sh
# Validate written XISF headers against the published XISF 1.0 schema.
#
#     tools/validate-xisf-schema.sh
#
# Maintainer-local, and never a CI criterion (§ Independent validation in the write design). It
# fetches the schema into the gitignored `reference/`, runs the `#[ignore]`d test
# `local_validators::xisf_headers_for_the_schema` of `tests/conformance_write.rs` to write the
# headers of the conformance fixtures under `Strict` into a temporary directory, and runs
# `xmllint --schema` over each. The fixtures include the forms whose validity the
# specification's prose alone does not settle: an embedded image block and an embedded property
# block, each with a checksum, an inline property block, an empty vector and `offset="-0"`.
#
# The schema is Pleiades Astrophoto's and is not redistributed: it stays under `reference/`,
# which only its README leaves. `xmllint` is a black box run on output.
#
# Exit status 0 when every header validates, 1 otherwise.

set -eu

URL="https://pixinsight.com/xisf/xisf-1.0.xsd"
DIR="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
XSD="$DIR/reference/xisf-1.0.xsd"
TEST="local_validators::xisf_headers_for_the_schema"

command -v xmllint >/dev/null || { echo "xmllint is not installed" >&2; exit 1; }

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT INT TERM

# The server answers 406 to curl's default headers on its documentation, so send ones it
# accepts, as tools/fetch-xisf-spec.sh does.
UA="Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120 Safari/537.36"
mkdir -p "$DIR/reference"
echo "fetching $URL"
curl -fsSL --retry 3 --retry-delay 2 -H "User-Agent: $UA" -o "$WORK/schema.xsd" "$URL"
# The server labels the file text/html, so the content is what is checked.
xmllint --noout --nonet "$WORK/schema.xsd" && grep -q '<xs:schema' "$WORK/schema.xsd" \
    || { echo "the fetched file is not an XML schema" >&2; exit 1; }
mv "$WORK/schema.xsd" "$XSD"
echo "  schema: $XSD"
echo "  sha256: $(shasum -a 256 "$XSD" | cut -d' ' -f1)"

echo "writing the headers"
(cd "$DIR" && ASTROFRAME_VALIDATION_DIR="$WORK" \
    cargo test --locked --test conformance_write -- --ignored --exact "$TEST" --nocapture) \
    > "$WORK/cargo.log" 2>&1 || { cat "$WORK/cargo.log" >&2; exit 1; }

total=0
failed=0
for header in "$WORK"/schema/*.xml; do
    [ -e "$header" ] || break
    total=$((total + 1))
    if ! xmllint --noout --nonet --schema "$XSD" "$header" > "$WORK/xmllint.log" 2>&1; then
        failed=$((failed + 1))
        echo "FAILED $(basename "$header"): $(grep -F "$(basename "$header") " "$WORK/schema/index.txt" | cut -d' ' -f2-)"
        cat "$WORK/xmllint.log"
    fi
done

# No header is a skip, never a pass.
[ "$total" -gt 0 ] || { echo "the test wrote no header" >&2; cat "$WORK/cargo.log" >&2; exit 1; }
echo "$(xmllint --version 2>&1 | head -1)"
echo "$total headers, $failed failed to validate, $(date +%Y-%m-%d)"
[ "$failed" -eq 0 ]
