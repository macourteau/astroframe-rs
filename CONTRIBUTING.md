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

Every one of these runs locally, and CI runs the same things, lane for lane: the `build-test`,
`build`, `libzstd`, `msrv`, `targets`, `deny`, `ffi` and `fuzz` lanes are the commands below. CI is
confirmation, not discovery. Only the `libzstd` commands need a C compiler.

```sh
# The default set is every feature but `libzstd`, the one that compiles C, so these commands
# name no feature. Turning every feature on would mean "and compile C", and only the
# `cargo deny` line below does it.
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

# The default set never runs the tests whose subject is a configuration it does not build.
# `tests/checksum_feature_off.rs` is one: §7 governs what a decoder does with a block whose
# checksum it cannot verify, which is only reachable with the feature off.
# `tests/write_validation.rs` is another: step 2b refuses a digest only with the feature off.
cargo test --locked --no-default-features --features read,write,fits,xisf

# With `read` off the reading API is not part of the crate, and the doctests on `ReadGate` in
# `src/lib.rs` grade exactly that. With no format every reader constructor returns
# `Unsupported`, and every plan is refused at step 1b, the one build that raises
# `Setting("format")`; that one runs by name, because the other test files build fixtures in a
# format and carry no gate for its absence.
cargo test --locked --no-default-features --features write,fits,xisf,checksum
cargo test --locked --no-default-features --features read,write \
  --test build_without_a_format --test shared_types --test normalization \
  --test write_validation

# An example built with a format off prints the `Cause::Build` finding and goes on, and
# `tests/write_examples.rs` runs it only in this set. Build the examples first: the test runs
# the binaries beside its own. No full-test lane fits here, since `tests/decode_options.rs`
# has ungated fits fixtures.
cargo build --locked --examples --no-default-features --features read,write,xisf
cargo test --locked --no-default-features --features read,write,xisf --test write_examples

# Every declared example builds, then the examples that need no frame and the converter tool
# over what they wrote, with no corpus variable set. The script builds the default set itself.
cargo build --locked --examples
tools/run-examples.sh --synthetic

# The criteria `build-test` runs by name. Each is a subset of `cargo test` above, named so that a
# failure says which criterion broke: the allocation halves of the two peak-memory criteria,
# the independent XML parser over every written header, and the fuzz corpus replay.
cargo test --locked --test peak_memory
cargo test --locked --test peak_memory_write --test peak_memory_compress
cargo test --locked --test write_xml_independent
cargo test --locked --test fuzz_replay

# `missing_docs` and broken intra-doc links are both errors in CI, and neither clippy nor the
# doctests reach them — only rustdoc does. Specification citations are what break this: a
# reference written `[23]` reads to rustdoc as a link to an item named `23`.
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps

# The `libzstd` lane, the only commands that need a C compiler. The packages under `zstd`,
# every target and build edges included, must be exactly `cc cfg-if find-msvc-tools getrandom
# jobserver libc pkg-config r-efi shlex zstd zstd-safe zstd-sys`, and the default graph must
# print nothing for the last command.
cargo clippy --locked --all-targets --features libzstd -- -D warnings
cargo test --locked --features libzstd
cargo tree --locked --target all -e normal,build --features libzstd --prefix depth --no-dedupe \
  | awk '{ d = $0; sub(/[^0-9].*/, "", d); d += 0; line = $0; sub(/^[0-9]+/, "", line)
           split(line, f, " ") }
         inside && d <= depth { inside = 0 }
         f[1] == "zstd" && !inside { inside = 1; depth = d }
         inside { print f[1] }' | sort -u | tr '\n' ' '
cargo tree --locked --target all -e normal,build --prefix none \
  | awk '{print $1}' | grep -xE 'zstd|zstd-safe|zstd-sys'

# Documentation on an always-compiled item may link only to always-compiled items, and such a
# link breaks only with a direction off.
for d in read write; do
  RUSTDOCFLAGS='-D warnings' cargo doc --locked --no-deps --no-default-features \
    --features "$d,fits,xisf,checksum" || echo "FAILED: [$d]"
done

# The feature powerset: every subset of `read write fits xisf checksum`, 32 combinations
# generated from a bit mask, none pruned. The empty set is a supported configuration: with no
# direction the crate is the shared types and the normalization primitive, and with `read`
# and no format every reader constructor returns Unsupported.
tools/feature-powerset.sh

# `write` turns on `lz4_flex`'s safe encoder through a weak dependency feature, and the
# dev-dependency hides a missing entry from every test build. The first command must list
# `lz4_flex feature "safe-encode"` and the second must not.
cargo tree --locked -e features,no-dev -i lz4_flex --no-default-features --features write,xisf
cargo tree --locked -e features,no-dev -i lz4_flex --no-default-features --features read,xisf

# The MSRV is reported, not targeted — the job exists so the declared number stays true.
#
# Invoke the toolchain's own cargo AND rustc by path. `rustup run 1.88 cargo …` is NOT
# enough: if another Rust is earlier on PATH (a Homebrew install, say), rustup's shim loses
# and the check silently runs on the wrong compiler. That is a *false pass* — it let a
# let-chain through a 1.87 check locally and CI caught it instead.
rustup toolchain install 1.88 --profile minimal
RT=~/.rustup/toolchains/1.88-$(rustc -vV | sed -n 's/^host: //p')/bin
RUSTC=$RT/rustc $RT/cargo check --locked --all-targets
RUSTC=$RT/rustc $RT/cargo check --locked --manifest-path ffi/Cargo.toml

# The `targets` lane: the exhaustive numeric tests and the in-memory round trips on the
# architectures nothing else runs. `wasm32-unknown-unknown` has no clock and no runner, so it is
# checked without `--all-targets` and runs nothing; `wasm32-wasip1` runs under `wasmtime`. The
# `i686` half needs a 32-bit C runtime (`gcc-multilib`), so it runs on Linux; there the `usize`
# narrowing is not a no-op.
rustup target add wasm32-unknown-unknown wasm32-wasip1 i686-unknown-linux-gnu
cargo check --locked --target wasm32-unknown-unknown
cargo check --locked --all-targets --target wasm32-wasip1
CARGO_TARGET_WASM32_WASIP1_RUNNER=wasmtime cargo test --locked --target wasm32-wasip1 \
  --test normalization --test write_roundtrip_memory
cargo check --locked --all-targets --target i686-unknown-linux-gnu
cargo test --locked --target i686-unknown-linux-gnu \
  --test normalization --test fits_caps --test write_sizes --test write_roundtrip_memory

# `cargo fuzz` loses the same fight, and needs nightly for `-Zsanitizer`. Neither
# `rustup run nightly cargo fuzz` nor `RUSTUP_TOOLCHAIN=nightly cargo fuzz` survives a
# Homebrew Rust earlier on PATH: both run stable, and stable rejects the sanitizer flag, so
# this one costs an hour of reading the wrong error rather than passing falsely. Put the
# toolchain's own directory ahead of PATH instead.
NT=~/.rustup/toolchains/nightly-$(rustc -vV | sed -n 's/^host: //p')/bin
PATH=$NT:$PATH cargo fuzz run <target>

cargo deny --all-features check licenses
cargo deny --manifest-path ffi/Cargo.toml --config deny.toml check licenses

# The `ffi` lane, for the C and C++ interface. It needs a C++17 compiler, CMake and Python 3.
# `check_coverage.py` fails when the crate has a public item the C interface has no place for:
# carry it in `ffi/src`, or say in `ffi/core-map.txt` why it does not cross. `package.py`
# builds the archive a user would download and runs the C++ tests against the unpacked copy.
# `compare-examples.sh` and `compare-convert.sh` run the Rust and C++ examples side by side,
# over any frames they are given.
(cd ffi && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings \
  && cargo clippy --locked --features libzstd -- -D warnings \
  && RUSTDOCFLAGS='-D warnings' cargo doc --locked --no-deps \
  && python3 tools/check_coverage.py && python3 tools/package.py \
  && cmake -S . -B build && cmake --build build && ctest --test-dir build --output-on-failure)
cargo build --release --locked --examples && ffi/tools/compare-examples.sh
cargo package --locked
```

The `greps` and `deps-greps` jobs in `.github/workflows/ci.yml` are plain shell: read them there
and run them directly if you touched fixtures, the normalization module, the write modules,
`examples/` or `reference/`.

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

## Versioning

A version bump is the release: the release workflow tags `v$version` from `Cargo.toml`, and no
commit-message prefix decides the version. **The decoded bits are part of the public API**, so a
change that can alter a decoded sample for any input that decoded before is a minor bump at
`0.x` and a major one after `1.0`; the exhaustive tests in `tests/normalization.rs` are what
tell you. Written output has the same rule with a different subject: its contract is what a file
decodes to and what the plan says, never the bytes, so a change to what a reread reports or to a
plan's verdict is breaking, and a change to the bytes alone, to any text or to a
`Residency::bytes` figure is not. Every entry in `CHANGELOG.md` states whether decoded output
moved and what was compared to establish it, and whether a reread of written output moved and
whether a plan's verdict moved; `tests/write_matrix.rs` and `tests/write_validation.rs` are what
answer those two.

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
