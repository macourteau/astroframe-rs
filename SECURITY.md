# Security policy

## Reporting a vulnerability

Email **security@macourteau.dev**, or use GitHub's private vulnerability reporting on this
repository (Security → Report a vulnerability). Please do not open a public issue, pull request or
discussion for a suspected vulnerability.

A useful report names the version or commit, the feature set (`read`, `write`, `fits`, `xisf`,
`checksum`, `libzstd`), the entry point, what you expected and what happened instead.

Please do not attach a real frame: FITS and XISF files carry observatory coordinates and
timestamps, and a report should not have to publish them. Build the reproducer in Rust source,
byte by byte, the way this repository's own tests build their fixtures.

## Scope

astroframe treats every byte it reads as untrusted, in every format and through every entry
point. A frame that a converter copies stays untrusted on its way through the writer. The
[threat model](https://github.com/macourteau/astroframe-rs/blob/main/.oss-scanner/threat_model.md)
says what counts as a vulnerability, which parts of the repository are in scope, and how severity
is rated.

## Supported versions

Fixes are released on top of the latest published version. Some fixes are breaking changes under
this crate's versioning (see `CHANGELOG.md`): those that change decoded output for an input a
previous release decoded, what a reread of written output reports, or a write plan's verdict.
Below `1.0`, such a fix ships as a minor release and not as a patch.
