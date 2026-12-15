# Contributing to astroframe

Thanks for looking at this. The crate is small and deliberately opinionated, so the most useful
thing you can read before changing behaviour is
[the design document](https://github.com/macourteau/astroframe-rs/blob/main/docs/design/2026-08-18-astroframe-library.md) — it is a decision record
rather than an interface listing, and it says why each rule is what it is.

## Read this first if you are about to simplify the arithmetic

[`docs/intentional-patterns.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/intentional-patterns.md) exists because parts of
`src/normalize.rs` look wrong and are not. The normalization form is
multiply-by-rounded-`f32`-reciprocal rather than the idiomatic division, and the two disagree
on 0.78% of 16-bit levels by one ULP. **The decoded bits are part of the public API**, so that
difference is a breaking change, not a cleanup.

## Run this before opening a pull request

Every one of these runs locally, and CI runs the same things. CI is confirmation, not
discovery.

```sh
# The default set is every feature but `libzstd`, the one that compiles C, so these commands
# name no feature. Turning every feature on would mean "and compile C", and only the
# `cargo deny` line below does it.
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

# `missing_docs` and broken intra-doc links are both errors in CI, and neither clippy nor the
# doctests reach them — only rustdoc does. Specification citations are what break this: a
# reference written `[23]` reads to rustdoc as a link to an item named `23`.
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps
```

For anything touching the zstd encoder, also run the `libzstd` lane, the only commands that
need a C compiler:

```sh
cargo clippy --locked --all-targets --features libzstd -- -D warnings
cargo test --locked --features libzstd

# The packages under `zstd`, every target and build edges included, must be exactly
# `cc cfg-if find-msvc-tools getrandom jobserver libc pkg-config r-efi shlex zstd zstd-safe
# zstd-sys`, and the default graph must print nothing for the second command.
cargo tree --locked --target all -e normal,build --features libzstd --prefix depth --no-dedupe \
  | awk '{ d = $0; sub(/[^0-9].*/, "", d); d += 0; line = $0; sub(/^[0-9]+/, "", line)
           split(line, f, " ") }
         inside && d <= depth { inside = 0 }
         f[1] == "zstd" && !inside { inside = 1; depth = d }
         inside { print f[1] }' | sort -u | tr '\n' ' '
cargo tree --locked --target all -e normal,build --prefix none \
  | awk '{print $1}' | grep -xE 'zstd|zstd-safe|zstd-sys'
```

For anything touching features, the numeric path, or packaging, also run:

```sh
# The feature powerset: every subset of `read write fits xisf checksum`, 32 combinations
# generated from a bit mask, none pruned. The empty set is a supported configuration: with no
# direction the crate is the shared types and the normalization primitive, and with `read`
# and no format every reader constructor returns Unsupported.
tools/feature-powerset.sh

# The tests whose subject is a configuration the default set does not build: no `checksum`,
# no `read`, and no format. The last runs by name, because the other test files build
# fixtures in a format and carry no gate for its absence.
cargo test --locked --no-default-features --features read,write,fits,xisf
cargo test --locked --no-default-features --features write,fits,xisf,checksum
cargo test --locked --no-default-features --features read,write \
  --test build_without_a_format --test shared_types --test normalization

# Documentation on an always-compiled item may link only to always-compiled items, and such a
# link breaks only with a direction off.
for d in read write; do
  RUSTDOCFLAGS='-D warnings' cargo doc --locked --no-deps --no-default-features \
    --features "$d,fits,xisf,checksum" || echo "FAILED: [$d]"
done

# The MSRV is reported, not targeted — the check exists so the declared number stays true.
#
# Invoke the toolchain's own cargo AND rustc by path. `rustup run 1.88 cargo …` is NOT
# enough: if another Rust is earlier on PATH (a Homebrew install, say), rustup's shim loses
# and the check silently runs on the wrong compiler. That is a *false pass*.
rustup toolchain install 1.88 --profile minimal
RT=~/.rustup/toolchains/1.88-$(rustc -vV | sed -n 's/^host: //p')/bin
RUSTC=$RT/rustc $RT/cargo check --locked --all-targets

cargo deny --all-features check licenses
cargo package --locked
```

For anything touching what the reader or the writer holds, also run the resident-memory forms
of the two peak-memory criteria. They read `/proc`, so they run on Linux only, and off Linux they
skip and still report `ok`: `--nocapture` prints the figures that tell a measurement from a
skip. Off Linux, run them in a container (`CLAUDE.md` has the `docker` recipe). The allocation
forms run on every push under `cargo test`.

```sh
cargo test --release --test peak_memory_resident -- --ignored --nocapture
# The write side's form: the 25 MP frame converted as the converter tool converts it, to FITS,
# to plain XISF and, with `libzstd`, to shuffled zstd XISF.
cargo test --release --features libzstd --test peak_memory_resident_write -- --ignored --nocapture
```

Before a release, the maintainer runs the five validators that cannot be CI criteria, once each
on `Strict` output, and records the date and result in the write design's § Local corpus
validation. Each is an installed tool used as a black box on output: its source is never
consulted, and none is a dependency of any lane. The units are synthetic and written to a
temporary directory; none is committed. The `#[ignore]`d tests of `local_validators` in
`tests/conformance_write.rs` write them.

```sh
# Schema validation: fetches the published XISF 1.0 schema into the gitignored `reference/`
# and runs `xmllint --schema` over the headers of the conformance fixtures.
tools/validate-xisf-schema.sh

d=$(mktemp -d)
ASTROFRAME_VALIDATION_DIR=$d cargo test --locked --test conformance_write -- --ignored local_validators
# fitsverify over written FITS, with `fits_checksum` off and on.
fitsverify -q "$d"/fitsverify/*.fits
# The zlib subblocks at levels 1, 6 and 9 through Python's `zlib` (the system's zlib), and the
# lz4 subblocks through the installed liblz4, each compared with the input.
python3 tools/independent-decode.py "$d"/decoders
rm -rf "$d"
```

The fifth is PixInsight: open the XISF units `12_multi_image` and `13_xisf_codecs` write
(`cargo run --example 12_multi_image -- DIR/multi`, and the same for `13_xisf_codecs` with
`--features libzstd` so that its zstd rows are written), and in the stronger form have
PixInsight save each image as FITS and compare the two with this crate's reader, native samples
bit for bit. PixInsight runs unattended with
`PixInsight -n --automation-mode --no-startup-scripts -r=SCRIPT.js --force-exit`, where the
script calls `ImageWindow.open` and `ImageWindow.saveAs` on each file.

## Tests and fixtures

Fixtures are built **byte by byte in the test source**, never checked in as opaque blobs. Two
reasons, and the second is the one that matters: a fixture nobody can read cannot be reasoned
about when an exhaustive bit-comparison fails, and a committed frame is how real observatory
coordinates and timestamps get published by accident. `test-data/` stays gitignored, and so
does anything derived from a real frame — a fuzz seed, a fixture, an issue report, a pasted
header.

Compare pixel buffers with `f32::to_bits()`, never `==`. `==` silently accepts sign-of-zero
differences, which is exactly the class of defect the endpoint tests exist to catch.
`tests/common/mod.rs::assert_same_bits` is the one copy of that comparison, and the `greps`
job fails the build on an `assert_eq!` over a float sample buffer anywhere under `tests/`.

Some tests are `#[ignore]`d and read a corpus of real frames through `ASTROFRAME_CORPUS`.
That corpus is not distributable — the frames carry observatory coordinates at full precision
— so those tests are maintainer-only and no CI lane may set the variable. Everything CI
grades is fixture-borne.

## Licensing

The crate is written from FITS Standard 4.0 and the XISF 1.0 specification alone, and verified
against real files. That is what keeps it permissively licensable, so please do not introduce
material derived from any other implementation. The XISF specification embeds a C++ reference
implementation of the byte-shuffling transform; a specification that ships sample code is
still someone's copyrighted code, and every algorithm here is written from the *described*
transform.

Contributions are taken under `MIT OR Apache-2.0`, matching the crate.

## Prose conventions

Documentation is written as if the code had always been this way — no "new" or "now" language.
Where history matters it belongs in a changelog section, not in the sentence describing the
behaviour. This is the convention most easily broken by accident.
