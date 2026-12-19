# The `astroframe` command

- **Status:** Approved
- **Date:** 2026-12-18

## Problem

The converter between FITS and XISF is a cargo example, so using it takes a Rust toolchain and a
checkout. People who have frames and no Rust have no way to install it. The tool also has gaps that
an example can live with and an installed program cannot: no `--version`, a panic on a file name
that is not UTF-8, no zstd output in the default build, and no expansion of `*.fits` on Windows,
whose shells leave that to the program.

**Goals:** one command, `astroframe`, installable from the package managers of macOS, Linux and
Windows; the same source and the same behaviour from every channel; releases that need no hand work
beyond a version bump, except where a channel's own review requires it.

**Non-goals:** image processing of any kind; packaging the C and C++ interface; a graphical tool.

**Done when**

- Each channel under § Channels installs a working `astroframe` on a clean machine or container,
  and upgrades it from the previous version.
- The macOS and Windows binaries carry a verified signature and timestamp, and Apple has notarized
  the macOS ones.
- `astroframe convert` writes what the example writes for the same input and options, except that
  an XISF file names `astroframe-cli` and its version as the application that created it, and that
  `--force` never replaces an input of the run.

## Approach

`cli/` holds a crate, `astroframe-cli`, with one binary, `astroframe`. It is a workspace of its own,
as `ffi/` and `fuzz/` are, so `clap` and the zstd encoder's C code never enter the library's
dependency graph or lockfile. It uses only the library's public API.

### Commands

| Command | Does |
| --- | --- |
| `astroframe convert FRAME... --to fits\|xisf [options]` | What the example does today, with the same options, rules and exit statuses |
| `astroframe info FRAME... [--metadata] [--json]` | Per image: geometry, sample type, range, colour, storage, and how many keywords and properties it has, or why the library declines it. `--metadata` adds their names and values. `--json` prints the same facts as JSON |
| `astroframe --version`, `--help` | The command's version and the library's; usage |

- Exit statuses are shared: 0 success, 1 at least one input was skipped or declined, 2 a wrong
  command line, 3 the operating system failed and the run stopped.
- File names need not be UTF-8. On Windows the command expands wildcards itself.
- `info` prints values only under `--metadata`, because headers hold observatory coordinates and
  people paste terminal output into forums.
- `--json` prints one document for the whole run, with a format version and an entry per input,
  declined ones and their reason included. Keyword and property values are strings, as the library
  reports them, so no reader rounds a 64-bit integer. Property data blocks are described, not dumped.
- Text taken from a frame is untrusted. Control characters in it are escaped before printing, so a
  file cannot drive the terminal.

### Package contents

The binary, a man page per command, completions for bash, zsh, fish and PowerShell, a short README,
and the licence texts of everything linked in. The man pages and completions are generated from the
argument definitions. Every published binary can write zstd.

### Versions and tags

The crate has its own version, starting at 0.1.0. Raising it in `cli/Cargo.toml` on `main` is the
release action, as for the library and `ffi/`, and the tag is `cli-v$version`. A change is breaking
when it alters or removes an option, an exit status or a JSON field, or when it alters what a written file decodes
to or which inputs are refused or lose metadata. The second half is the library's own rule, so
taking up a breaking library release is a breaking release of the command. The wording of messages
is not covered.

### Release artifacts

| Platform | Artifact | Signing |
| --- | --- | --- |
| macOS arm64, x86-64 | `.tar.gz` | Developer ID, hardened runtime, notarized |
| Windows x86-64, arm64 | `.zip` | Azure Artifact Signing, timestamped |
| Linux x86-64, arm64 | `.tar.gz`, `.deb`, `.rpm` | None |

All of them have checksums and a GitHub build attestation. Linux binaries are static, so one binary
serves every distribution. Two limits of signing are accepted: a notarization ticket cannot be
stapled to a bare binary, so a browser download run offline is refused on macOS; and Windows
SmartScreen can still warn about a signed file it has not seen often.

### Channels

| Channel | Installs | Updated by |
| --- | --- | --- |
| Homebrew tap `macourteau/homebrew-tap` (macOS, Linux) | Release binary: `brew install macourteau/tap/astroframe` | The release workflow |
| crates.io, `cargo install` and `cargo binstall` | Source; release binary | The release workflow |
| GitHub release | Archives, `.deb`, `.rpm` | The release workflow |
| winget | Release `.zip`, as a portable command | The release workflow opens the pull request; Microsoft reviews it |
| AUR `astroframe` | Built from the crates.io source | The release workflow |
| conda-forge `astroframe` | Built from the crates.io source | conda-forge's update bot, merged by the maintainer |

## Critical procedures

**Release order.** It protects two properties: nothing public exists until every artifact has
passed, and no channel points at something missing.

1. Package the crate as crates.io will receive it, with the library resolved from crates.io. Build
   every artifact from that package, so that a library change not yet released stops the release
   here rather than shipping in some channels.
2. Build and test on each target platform.
3. Sign, notarize and verify. A missing credential or a failed check stops the release; there is no
   unsigned fallback.
4. Make the final archives and packages, and run the command from each on its own platform: signing
   changed the files that step 2 tested. Then compute checksums and attest.
5. Upload everything to a draft GitHub release.
6. Publish to crates.io. This is the one step that cannot be undone.
7. Publish the draft, which creates the tag.
8. Update the tap, winget and the AUR from the published checksums, each independently of the
   others.

A failed release is resumed by re-running the same workflow run, which keeps its commit and its
built artifacts. Each of steps 5 to 8 checks whether it is already done and skips only itself, so an
existing tag does not skip step 8. A different commit whose version is already on crates.io
releases nothing.

**Credential isolation.** It protects the signing identity, since the repository is public. All
release credentials live in GitHub environments that only `main` can use. Only the jobs that sign or
publish name one, and those jobs compile nothing and never run the program. Windows signing uses a short-lived token under
an Entra identity of this repository's own. The tap credential can write to the tap and nothing else. winget needs a
classic GitHub token, which can write to every public repository of its account, so it belongs to a
separate GitHub account that owns only a fork of `winget-pkgs`. The AUR key is used for nothing
else.

## Decisions

| Decision | Rejected | Reason |
| --- | --- | --- |
| A separate crate in `cli/` | A `[[bin]]` in the library; another repository | A binary in the library puts its dependencies on every library user. Another repository cannot test a library change against the command |
| Binary and packages named `astroframe` | `afconvert`; `astroframe-convert` | macOS ships an `afconvert`. One command has room for `info` |
| The example moves into `cli/` with its tests | Keep both | Two copies of 800 lines would drift. The library's other examples still show the API |
| `clap` | The example's hand-written parser | It generates the man pages and completions from one definition, and it stays out of the library |
| Extend the release pattern of `ffi/` | `cargo-dist` | `cargo-dist` starts from a pushed tag and covers neither winget, `.deb` nor `.rpm` |
| The tap installs the release binary | Build from source in the formula | Building needs a Rust toolchain and minutes of compiling on the user's machine |
| zstd output on by default in the crate, and can be turned off | Off, as in the library | `cargo install` then behaves like every other channel. It needs a C compiler |
| winget and AUR updates run in CI | One command each, run by the maintainer | No hand work per release |
| The winget token belongs to a separate account | The maintainer's own token | A leak of the maintainer's could push to this repository and start a release |

## Test plan

| File or area | Unit tests cover | Target |
| --- | --- | --- |
| `cli/` argument definitions | Every accepted and refused combination in the example's tests | Every option |
| `cli/` convert | Output naming and overwrite rules, including names that are not UTF-8 | Every rule |
| `cli/` info | Each field, a declined image, escaping of control characters | Every field |

| Scenario | Proves | Real or faked |
| --- | --- | --- |
| The example's tool tests, run against `astroframe convert` | The move changed no behaviour | Real binary, synthetic frames |
| `info` over FITS and XISF frames, with and without `--metadata` | Structure is right; values appear only when asked for; the JSON parses and says what the text says | Real |
| Wildcards on Windows, in `cmd` and PowerShell | Expansion | Real Windows runner |
| Each archive unpacked and run on its own platform | No file missing, nothing linked from the build machine | Real |
| Every channel installed, then upgraded from the previous version, on clean runners or containers; AUR and conda-forge from their recipes before submission | The commands users type, `binstall`'s download address included | Real |
| Signature checks against an unsigned and an altered file | The checks can fail | Real tools |
| Release workflow run by hand, stopping before step 5 | Every build and signing step | Real credentials, nothing published |
| A release failed on purpose after each of steps 5, 6 and 7, then resumed | It completes, and nothing is built twice or skipped | Real workflow, stand-in registry and tap |

**Manual checks:** browser downloads opened on a Mac and a Windows machine; the first installation
from winget, AUR and conda-forge once each has accepted the package.

## Build order

1. The `ffi/` branch merges. It touches the same tests, scripts and CI files, and its release
   workflow is the pattern for this one.
2. `cli/` with `convert`, the moved tests, a CI lane and Dependabot coverage. The write design,
   `README.md` and `examples/README.md` stop describing the converter as an example, and the `ffi/`
   comparison script compares its C++ converter with the command.
3. `info`.
4. Man pages, completions and the packages, unsigned, as CI artifacts.
5. Signing, and the release workflow.
6. First release. crates.io takes a new crate only with a token, so the run stops at step 6, the
   maintainer publishes that run's package by hand, and the run is resumed.
7. The first winget, AUR and conda-forge submissions, by hand; then the workflow takes over the first
   two.

## Out of scope

- homebrew-core, Scoop's main bucket, Debian and nixpkgs ask for an established user base, or for
  every dependency to be packaged separately.
- The C and C++ library has an unstable interface. It gets packages of its own later.
- Hosted apt and dnf repositories are a service to run and a key to guard, and nobody has asked.
