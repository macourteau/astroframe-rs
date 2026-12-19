# astroframe — repository conventions

## The design document is the source of truth

[`docs/design/2026-08-18-astroframe-library.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/design/2026-08-18-astroframe-library.md)
(`Status: Implemented`) is the specification this crate is graded against, and it is a decision
record rather than an interface listing. Before changing behaviour, read the section that owns
the rule. The five load-bearing homes are § Normalization (the arithmetic and the range),
§ The organizing principle (report, don't interpret), § Errors → Validation order (order and
classes), § The caps (every limit), and § Deliberate divergences from prior art.

Choices the document leaves open, and the resolutions taken, are in
[`docs/implementation-decisions.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/implementation-decisions.md). Code that looks wrong
and is not is in [`docs/intentional-patterns.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/intentional-patterns.md) — read that
before "simplifying" anything in `src/normalize.rs`.

## Releases are driven by `Cargo.toml`, not by commit messages

**This repo does not use conventional-commit version computation.** The release workflow reads
`version` from `Cargo.toml` and creates `v$version` if that tag does not exist. Bumping the
version is the release action.

That inversion is deliberate, and the second reason is the decisive one:

1. A crate published to crates.io must carry the correct version in its manifest before it is
   published at all, so the manifest is authoritative whether or not CI agrees. Computing the
   version from commit messages instead needs a bump commit that races the pipeline.
2. **No commit-message convention can compute this crate's version.** The decoded bits are
   part of the public API: a release that changes one ULP of output for an input it previously
   decoded is a **breaking** change, which at `0.x` means `0.1 → 0.2` and never
   `0.1.0 → 0.1.1`. Whether a change moves a bit is a judgement about arithmetic, not a
   property of a `fix:` prefix.

So before bumping: if the change can alter a decoded sample for any input that decoded before,
it is a minor bump at `0.x` and a major after `1.0`. The exhaustive tests in
`tests/normalization.rs` are what tell you.

Written output has the same rule with a different subject. Its contract is what a file decodes
to and what the plan says, never the bytes: a change to what a reread reports for some document
and options (a sample bit, a keyword or property tuple, an attribute, a built-in converter's
output) or to a plan's verdict (what is refused, a finding's `Effect` or `Cause`, a finding
added or removed, `Note`s included, their order, a refusal's class, a `Subject` name) is
breaking. A change to the bytes alone, to `Finding::detail` or any text, or to a
`Residency::bytes` figure is not.

**The library, the C interface and the command have one version, and every release is of all three.**
Users then have one number to compare. Raise it with `tools/bump-version.py VERSION`, which writes the
three manifests, the version `cli/Cargo.toml` requires of the library (exactly that one, `=`), the
README's dependency line and the four lockfiles, and dates the changelog's `Unreleased` entry. CI's
`greps` job runs it with `--check` and fails when a place was left out, and the `ffi`, `cli` and
`msrv` lanes fail on a stale lockfile.

So a fix to one of the three, or to a dependency that only its packages carry, is a release of all,
and a breaking change to one is a breaking version of all. `cli/README.md` says what is breaking in
the command. The changelog entry says which of the three changed.

The three are released by a workflow each, which the same push starts:

- `release.yml` publishes the library to crates.io and tags `v$version`.
- `release-ffi.yml` attaches the prebuilt packages to a GitHub release tagged `ffi-v$version`. They are
  not published to crates.io.
- `release-cli.yml` waits for the library, then builds, signs and publishes the `astroframe` command,
  tagged `cli-v$version`, once the repository variable `CLI_RELEASE_ENABLED` is `true`.
  `docs/releasing-the-command.md` has the procedure, the credentials and how to resume a release that
  failed. Unlike the other two, an existing tag does not stop it, since its last step comes after the
  tag.

Conventional-commit prefixes (`feat:`, `fix:`, `chore:`, `docs:`) are still house style for
readability. They carry no release semantics here.

A bump also settles outstanding deprecations, and `tests/deprecations.rs` is what makes that
mechanical rather than remembered: each deprecated item has a test asserting the version has not
yet reached its removal line. Bumping past that line fails the suite with the item named. A
failure there is the mechanism working — delete the item, then delete its test.

Every entry in `CHANGELOG.md` states whether decoded output moved and what was compared to
establish it. It also states whether a reread of written output moved and whether a plan's
verdict moved; `tests/write_matrix.rs` and `tests/write_validation.rs` are what answer those
two. A release that cannot answer all three questions is not ready to be tagged.

## Local verification — run this before pushing

Every command below runs locally. None of them should be discovered by a red pipeline: CI is
confirmation, not discovery.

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

# Every declared example builds, then the examples that need no frame and `astroframe convert`
# over what they wrote, with no corpus variable set. The script builds the default sets itself, the
# command's included, which needs a C compiler.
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

# The `libzstd` lane, which needs a C compiler. The packages under `zstd`,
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
RUSTC=$RT/rustc $RT/cargo check --locked --manifest-path cli/Cargo.toml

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
cargo deny --manifest-path cli/Cargo.toml --config deny.toml check licenses

# The `cli` lane, for the `astroframe` command, with its zstd encoder and without it. On Windows
# the tests also run it from `cmd` and PowerShell.
(cd cli && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings \
  && cargo clippy --locked --all-targets --no-default-features -- -D warnings \
  && cargo test --locked && cargo test --locked --no-default-features)

# After a change to its arguments, the same tests fail until this has written the man pages and the
# completions again. They are committed, and the crate's package holds them.
(cd cli && ASTROFRAME_GENERATE=1 cargo test --locked generated)

# What `release-cli.yml` runs: the signature checks against unsigned, altered and forged programs,
# and a release that stops anywhere and is resumed, against stand-ins. The checks of Windows programs
# need osslsigncode 2.9 or later, and are skipped without it.
(cd cli && python3 -m unittest discover tools/tests && shellcheck tools/*.sh)
actionlint .github/workflows/release-cli.yml

# The `cli-packages` lane, which runs when `cli/` changes: the program with what its packages hold,
# then the packages, then each one unpacked or installed, and run. Signing a program comes between
# the first two. On Linux it needs Rust's musl target, `musl-gcc` and Docker, and there the second
# command writes a `.deb` and an `.rpm` as well. `build.py --source` builds an unpacked package of
# the crate instead of the checkout.
python3 cli/tools/build.py
python3 cli/tools/package.py cli/dist/astroframe-VERSION-TARGET
python3 cli/tools/check.py cli/dist/astroframe-VERSION-TARGET.tar.gz

# The `ffi` lane, for the C and C++ interface. It needs a C++17 compiler, CMake and Python 3.
# `check_coverage.py` fails when the crate has a public item the C interface has no place for:
# carry it in `ffi/src`, or say in `ffi/core-map.txt` why it does not cross. `package.py`
# builds the archive a user would download and runs the C++ tests against the unpacked copy.
# `compare-examples.sh` runs the Rust and C++ examples side by side, and `compare-convert.sh`
# `astroframe convert` and the C++ converter, over any frames they are given.
(cd ffi && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings \
  && cargo clippy --locked --features libzstd -- -D warnings \
  && RUSTDOCFLAGS='-D warnings' cargo doc --locked --no-deps \
  && python3 tools/check_coverage.py && python3 tools/package.py \
  && cmake -S . -B build && cmake --build build && ctest --test-dir build --output-on-failure)
cargo build --release --locked --examples && ffi/tools/compare-examples.sh
cargo package --locked

# The resident-memory half of § Streaming's peak-memory criterion. Maintainer-local rather
# than per-push: it reads `/proc`, so it is Linux-only, and it measures what the operating
# system actually holds, which needs a quiet machine to mean anything. Run it beside the
# corpus run below. The allocation half runs on every push and is covered by `cargo test`.
#
# `--nocapture` is load-bearing. Off Linux the test skips and still reports `ok`, so without
# the printed figures a skip and a measurement are indistinguishable — which is how this half
# of the criterion went unmeasured while appearing to pass.
cargo test --release --test peak_memory_resident -- --ignored --nocapture

# The write side's resident-memory form of *Peak write memory meets the stated target*, under
# the same terms: the 25 MP frame converted as `astroframe convert` converts it, to FITS, to
# plain XISF and to shuffled zstd XISF. The zstd half needs `libzstd` and says when it skips.
cargo test --release --features libzstd --test peak_memory_resident_write -- --ignored --nocapture
```

Off Linux, run it in a container rather than reading that skip as a pass. `git archive` rather
than a bind mount, so the tag is what gets measured and no target directory rides along:

```sh
git archive --format=tar HEAD > /tmp/astroframe-src.tar
docker run --rm -v /tmp/astroframe-src.tar:/src.tar:ro rust:1 bash -c '
  mkdir -p /work && tar xf /src.tar -C /work && cd /work
  cargo test --release --locked --features libzstd \
    --test peak_memory_resident --test peak_memory_resident_write -- --ignored --nocapture'
```

The grep-shaped checks in `.github/workflows/ci.yml`'s `greps` job are plain shell — read them
there and run them directly if you touched fixtures, the normalization module, or `reference/`.

## The maintainer-local validators

Five checks of the write design's § Independent validation cannot be CI criteria. Before a
release each runs once on `Strict` output, and its date, tool version and result go in that
design's § Local corpus validation. Every validator is an installed tool run on output as a
black box: never a dependency of any lane, and its source is never consulted (the licensing
rule). The units are synthetic, written by the `#[ignore]`d tests of `local_validators` in
`tests/conformance_write.rs` into the directory `ASTROFRAME_VALIDATION_DIR` names; unset, they
skip and say so. Nothing they write is committed.

```sh
# Schema validation. Fetches the published XISF 1.0 schema into the gitignored `reference/`
# (it is not redistributed), writes the headers of the conformance fixtures to a temporary
# directory, and runs `xmllint --schema` over each. Exit status 1 on any failure.
tools/validate-xisf-schema.sh

d=$(mktemp -d)
ASTROFRAME_VALIDATION_DIR=$d cargo test --locked --test conformance_write -- --ignored local_validators
# fitsverify over written FITS, each unit with `fits_checksum` off and on (`index.txt` says
# which). Warnings are read, not only errors.
fitsverify -q "$d"/fitsverify/*.fits
# The independent LZ4 and zlib decodes: every subblock through Python's `zlib` module (the
# system's zlib) at levels 1, 6 and 9, or through the installed liblz4 by `ctypes`, then
# unshuffled and compared with the input. Set LIBLZ4 if `ctypes` does not find the library.
python3 tools/independent-decode.py "$d"/decoders
rm -rf "$d"
```

PixInsight is the fifth. Open the XISF units `12_multi_image` and `13_xisf_codecs` write; build
the second with `--features libzstd` so that its zstd rows are units and not refusals. The
stronger form has PixInsight save each image it opened as FITS, and this crate's reader compare
the FITS with the XISF image, native samples bit for bit (a `UInt16` image comes back as
`BITPIX = 16` under `BZERO = 32768`, the Table 11 flip). PixInsight runs unattended:

```sh
/Applications/PixInsight/PixInsight.app/Contents/MacOS/PixInsight \
  -n --automation-mode --no-startup-scripts -r=SCRIPT.js --force-exit
```

where `SCRIPT.js` calls `ImageWindow.open` on each unit, records each window's geometry and
sample type, calls `saveAs` to FITS, and writes its log with `console.beginLog()`/`endLog()` so
read-side warnings are seen. The script and the comparison program are throwaway, and the
record names the PixInsight build they ran against.

## The corpus is never a CI dependency

The 84 GB local corpus lives outside the repository, is reached only through
`ASTROFRAME_CORPUS`, and backs `#[ignore]`d tests:

```sh
ASTROFRAME_CORPUS=/path/to/corpus cargo test --release -- --ignored

# The examples, which CI compiles with `-D warnings` and never runs — running one needs a
# frame. This is the other half of that contract: it sweeps every example over a spread of
# corpus frames and grades the exit status. Unset variable, and it skips and exits 0.
ASTROFRAME_CORPUS=/path/to/corpus tools/run-examples.sh

# The cross-revision half of "decoded output does not move". With `ASTROFRAME_DIGESTS` naming
# a file, `tests/corpus_digests.rs` writes one line per image position: a digest of the native
# and of the normalized samples, the granularity, and the class of anything refused. An XISF
# file is walked under each `EqualLengthSubblocks` reading. With that variable unset the test
# skips and says so, which is why the sweep above stays green on the corpus variable alone.
ASTROFRAME_CORPUS=/path/to/corpus ASTROFRAME_DIGESTS=/path/to/candidate.txt \
  cargo test --release --locked --test corpus_digests -- --ignored --nocapture

# The same test at the released tag, in a worktree beside the checkout. The file uses the
# reading API alone, so it compiles there; `sed` drops its `read` gate, because a release
# that has no such feature would compile the file to nothing and report a pass.
git worktree add --detach ../astroframe-released v0.4.1
sed '/^#!\[cfg(feature = "read")\]$/d' tests/corpus_digests.rs \
  > ../astroframe-released/tests/corpus_digests.rs
(cd ../astroframe-released && \
  ASTROFRAME_CORPUS=/path/to/corpus ASTROFRAME_DIGESTS=/path/to/released.txt \
  cargo test --release --locked --test corpus_digests -- --ignored --nocapture)

# An empty diff is the statement the changelog entry makes. `--nocapture` prints the file and
# line counts, which is what tells a run that wrote from one that skipped.
diff /path/to/released.txt /path/to/candidate.txt
```

No CI lane may set that variable — the `build-test` job fails if it is set. The corpus carries
observatory coordinates at full precision, and not all of the frames are the maintainer's own.

## Fixtures

Built **byte by byte in the test source**, never checked in as opaque blobs. A fixture nobody
can see cannot be reasoned about when an exhaustive bit-comparison fails, and a committed
frame is how real observatory coordinates and timestamps get published by accident. `test-data/`
stays gitignored.

Compare pixel buffers with `f32::to_bits()`, never `==` — `==` silently accepts sign-of-zero
differences, which is exactly the class of defect the endpoint tests exist to catch.

## Licensing discipline

The crate is written from FITS Standard 4.0 and the XISF 1.0 specification alone, and verified
against real files. That is what keeps it permissively licensable, so do not introduce material
derived from any other implementation. The converted XISF specification under `reference/` is
**not** redistributed and stays gitignored.

## Prose conventions

No "new"/"now" language: write as if the code has always been this way. Where history matters,
it belongs in a changelog section rather than in the sentence describing the behaviour. Every
document in this repository follows this, and it is the convention most easily broken by
accident.
