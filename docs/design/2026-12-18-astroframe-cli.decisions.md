| # | Decision | By | Why |
|---|----------|----|-----|
| 1 | Linux binaries target musl | design | Building on Ubuntu 22.04 needs glibc 2.35, which RHEL 9 (2.34) lacks. Check decode speed against a glibc build: musl's allocator is slower |
| 2 | Native runners for all six targets, as `release-ffi.yml` uses | design | Artifacts are run where they were built |
| 3 | macOS signing follows `subframe-selector-rs/scripts/sign-macos.sh`; GitHub secret names follow `frigate-viewer` | design | Proven on bare binaries; one naming scheme |
| 4 | Windows signing follows `nina-backup/scripts/sign-windows.sh` (jsign on Linux), with `stellar-sync-agent`'s verifier | design | `nina-backup`'s own verifier accepts a forged signature, per the infra-bootstrap reference |
| 5 | Hosted macOS runners | design | runnerd refuses public repositories |
| 6 | The Entra credential's subject is read from this repository's `sub_claim_prefix` (immutable form is already on) | design | A subject copied from another repository fails at login |
| 7 | `binstall` metadata names the `cli-v` tag | design | Its default looks for `v$version` |
| 8 | The creator application is set through `with_creator_application` | design | The document states the behaviour; this is the library option for it |
| 9 | AUR builds from source under the plain name | design | A `-bin` package can be added beside it |
| 10 | The tap credential is a deploy key on the tap repository | design | Scoped to one repository; `asiair-commander` already uses deploy keys |
| 11 | No ` (astroframe …)` suffix on the creator application | design | The library always writes its own name and version as `XISF:CreatorModule` |
| 12 | Wildcards expand through the `glob` crate, on FRAME arguments only, quoted or not; brackets are literal | implement, step 2 | `wild` also expands option values and reads `M31 [1].fits` as a pattern; no Windows name can hold `*` or `?` |
| 13 | `--version` prints `astroframe 0.1.0 (library 0.5.1)`, the library's read back from a 1-pixel XISF written to memory | implement, step 2 | The library exposes no version |
| 14 | The tests include the library's fixtures by path, and the published package leaves the tests out | implement, step 2 | No second copy of the fixtures |
| 15 | `cli/` holds copies of the licence files, compared with the originals in CI | implement, step 2 | A package cannot reach above its manifest |
| 16 | The `cli` lane lists the package and does not build it | implement, step 2 | Building resolves the library from crates.io, which fails beside an unreleased library change; the release does build it |
| 17 | `ffi/tools/compare-convert.sh` runs the command without zstd, compares usage errors by status, and takes out the creator's length | implement, step 2 | The C++ build has no zstd encoder, and the wording is clap's |
| 18 | `-nq` and `-oFILE` are accepted, an empty option value is a usage error, and `-` is refused even after `--` | implement, step 2 | clap's conventions; standard input is never a frame |
| 19 | A closed standard output stops the run with status 3 | implement, step 3 | It is the operating system failing; the example panicked |
| 20 | Without `--metadata`, `info` replaces what a decline reason quotes from the frame with `…`; `convert` prints its reasons whole | implement, step 3 | The library's reasons quote header values. The design's promise is `info`'s, and a user fixing a conversion needs the value |
| 21 | `info` exits 1 when any image is declined, and 0 for a frame that holds no image | implement, step 3 | Nothing was declined in the second case |
| 22 | In the JSON every field is always present, and range ends, block sizes and all metadata values are strings | implement, step 3 | Scripts need no existence checks, and no reader rounds a value |
| 23 | After an operating system failure, the JSON lists the remaining inputs as `not_read` | implement, step 3 | The document stays valid and covers every input |
| 24 | File names are printed with control characters escaped, and Windows paths without `\\?\` | implement, step 3 | Whoever made a file chose its name |
| 25 | musl's allocator stays, with no replacement (settles 1) | implement, step 4 | Pixel work runs at glibc's speed (0.99 to 1.01). Frames heavy in metadata take 0.05 to 0.35 ms longer each, which does not pay for another C dependency |
| 26 | The man pages and completions are committed, shipped in the crate, and compared with the argument definitions by a test | implement, step 4 | AUR and conda-forge can install them, and the signing jobs compile nothing |
| 27 | nFPM writes the `.deb` and the `.rpm`, as a container image pinned by digest in a Dockerfile | implement, step 4 | Dependabot can update it there |
| 28 | `build.py` compiles, `package.py` assembles, `check.py` grades the result; the licence collector is shared with `ffi/` in `tools/packaging_common.py` | implement, step 4 | Signing goes between the first two. The `ffi` archive is byte-identical after the move |
| 29 | CI builds the packages on pull requests that touch `cli/` or the packaging, and not on `main` | implement, step 4 | Six builds are too many for every change |
| 30 | The packages name `security@macourteau.dev` as their maintainer | implement, step 4 | `SECURITY.md` already publishes it |
| 31 | The command's releases have a switch of their own, not `RELEASE_ENABLED` | implement, step 5 | That one is on for the library, so merging `cli/` would start a release |
| 32 | The release's switch is the variable `CLI_RELEASE_ENABLED`; a run started by hand is a trial unless `publish` is chosen | implement, step 5 | Merging the workflow releases nothing |
| 33 | A version counts as published by this run when the checksum on crates.io is that of the run's `.crate`; without that file, when the published crate records this commit | implement, step 5 | It tells this package from another commit's |
| 34 | "Re-run all jobs" drops a run's files, so after crates.io it builds nothing and finishes from the draft | implement, step 5 | Building again could give other bytes than those published |
| 35 | Steps 5 to 7 are one job | implement, step 5 | Each checks again what the one before it left |
| 36 | The `.crate` is attached to the GitHub release as well | implement, step 5 | It ties the draft to the published package. One more public file than the design's table lists |
| 37 | The trial makes attestations, which are public | implement, step 5 | The design attests in step 4, before anything is published |
| 38 | The winget pull request is made with GitHub's API from manifests kept here, under the identifier `macourteau.astroframe` | implement, step 5 | No third-party tool sees that token |
| 39 | A resumed release never takes a channel back to an earlier version | implement, step 5 | A later release may be out by then |
| 40 | Run files are kept for 45 days, since GitHub allows re-runs for 30 | implement, step 5 | A resumed run needs them |
| 41 | jsign is pinned by checksum (7.7), which Dependabot cannot update | implement, step 5 | It is listed under what to update by hand in `docs/releasing-the-command.md` |
| 42 | `convert --force` never replaces a file that is also an input of the run; the input that would is skipped | user | It destroyed an original before it was read. The C++ example converter has the same rule |
| 43 | The macOS signing job checks the signed program without running it; the packaging job, which has no credential, runs it | review | A compromised dependency could read the Apple keys from the machine that signs |
| 44 | The macOS check requires the team as well as the name | review | Another developer can have the same name |
| 45 | Three environments, for Apple, for Azure with crates.io, and for the package managers | user | No job can be given a credential it does not use |
| 46 | Updates of actions and of the nFPM image still merge by themselves, seven days after their release | user | A person reading them would add work and find little; a tampered version is usually found within days |
| 47 | The command, the library and `ffi/` have one version, checked by CI. The command starts at 0.5.1, where the library is, and requires that exact library | user | Three numbers confuse users. The cost is that a breaking change to one of them is a breaking version of all |
| 48 | `--version` prints `astroframe 0.5.1` alone; replaces 13 | implement, step 6 | The library's version is the same |
| 49 | Step 1 waits up to 45 minutes for crates.io to have the library of the same version | implement, step 6 | One push starts both workflows, and the library's takes about 7 minutes |
