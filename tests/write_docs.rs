//! The caller-facing notes the write design requires, held where a caller or a maintainer
//! reads them. A note is prose on an item, so the grade is that the item's text still says it:
//! each check reads the source file, drops the comment markers and the line breaks, and looks
//! for the sentence's load-bearing phrases in the one item that owns them. Removing or
//! rewording a note fails the test that names it.

/// The doc comment of `item` in `source`, as one line of text: from the first line holding
/// `item` back to the doc block above it.
fn doc_of(source: &str, item: &str) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let at = lines
        .iter()
        .position(|line| line.contains(item))
        .unwrap_or_else(|| panic!("`{item}` is not in the source"));
    let mut block = Vec::new();
    for line in lines[..at].iter().rev() {
        let t = line.trim_start();
        if let Some(text) = t.strip_prefix("///") {
            block.push(text);
        } else if !t.starts_with("#[") {
            break;
        }
    }
    block.reverse();
    block
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn says(doc: &str, what: &str, phrases: &[&str]) {
    for phrase in phrases {
        assert!(doc.contains(phrase), "{what} no longer says: {phrase}");
    }
}

#[test]
fn bounded_memory_with_shuffled_xisf_is_stated_where_a_caller_reads_it() {
    let plan = include_str!("../src/write/plan.rs");
    let options = include_str!("../src/write/mod.rs");
    for (what, doc, bytes) in [
        (
            "WritePlan::residency",
            doc_of(plan, "pub fn residency("),
            "[`Subblocks::Bytes`]",
        ),
        (
            "Subblocks",
            doc_of(options, "pub enum Subblocks"),
            "states `Bytes(n)`",
        ),
    ] {
        says(
            &doc,
            what,
            &[
                "needs bounded memory with shuffled XISF",
                bytes,
                "supplies the image whole to a seekable sink",
                "only a Revision 2 decoder reads",
            ],
        );
    }
}

#[test]
fn seekable_truncates_nothing_and_a_tail_is_the_callers() {
    let doc = doc_of(
        include_str!("../src/write/writer.rs"),
        "pub fn seekable<W: Write + Seek>",
    );
    says(
        &doc,
        "WritePlan::seekable",
        &[
            "truncates nothing",
            "Bytes the sink already holds past the end of the unit are the caller's",
            "a FITS file with such a tail is not a FITS file (§3.1)",
        ],
    );
}

#[test]
fn a_shared_block_is_fetched_by_each_call_and_a_pipe_copy_clones_it() {
    let doc = doc_of(include_str!("../src/metadata.rs"), "pub fn with_bytes(self");
    says(
        &doc,
        "Property::with_bytes",
        &[
            "two lists share",
            "through `Reference`",
            "fetched by each `read_property_blocks` call that meets it",
            "two fetches, and two charges against `property_blocks_total_bytes`",
            "On a forward-only source the second fetch of an attachment lies behind the cursor and ends its call as `Unsupported`",
            "fetches the block once with `read_property_block`",
            "gives each property a clone of the `BlockBytes`",
            "the clone copies no bytes",
        ],
    );
}

#[test]
fn what_the_reader_never_surfaces_is_listed_in_full() {
    let doc = doc_of(
        include_str!("../src/spec.rs"),
        "pub fn push_header(&mut self",
    );
    says(
        &doc,
        "Document::push_header",
        &[
            "non-image HDUs, tile-compressed images, random groups and special records",
            "entirely blank cards",
            "the points where `CONTINUE` split a string",
            "the comments of intermediate `CONTINUE` records",
            "the column a value sat in",
            "the spacing of a folded `HIERARCH` name",
            "non-ASCII text in comments and commentary, decoded to U+FFFD",
            "the null string `''` and a string of blanks",
            "`Thumbnail`, `ICCProfile`, `RGBWorkingSpace`, `Table`, `Structure`, extension elements, unknown attributes and XML comments",
            "an XML signature",
            "root-level `Property` and `FITSKeyword` elements that no image references",
            "`FITSKeyword` elements inside `Metadata`",
            "the `Reference` structure",
            "the second and later `ColorFilterArray`, `Resolution` and `DisplayFunction` of one image",
            "a `DisplayFunction`'s `name`",
            "how a block was stored",
            "the spelling of anything parsed",
        ],
    );
}

#[test]
fn the_failed_check_difference_is_recorded_in_both_directions() {
    let patterns = flat(include_str!("../docs/intentional-patterns.md"));
    says(
        &patterns,
        "docs/intentional-patterns.md",
        &[
            "## A failed internal check panics in the reader and is `Io` in the writer",
            "The reader panics on a decoder-internal invariant",
            "The writer returns `Error::Io(std::io::Error::other(message))`",
            "Turning the reader's panics into errors",
            "turning the writer's errors into panics",
            "Change neither to match the other.",
        ],
    );
}

/// The crate documentation is an overview and one chapter per direction, each a file under
/// `src/` included under its feature, so the chapter a build lacks is not rendered and its
/// links are never resolved.
#[test]
fn the_crate_documentation_is_an_overview_and_a_chapter_per_direction() {
    let lib = include_str!("../src/lib.rs");
    for (feature, file, heading) in [
        ("read", "reading.md", "# Reading\n"),
        ("write", "writing.md", "# Writing\n"),
    ] {
        let include =
            format!("#![cfg_attr(feature = \"{feature}\", doc = include_str!(\"{file}\"))]");
        assert!(
            lib.contains(&include),
            "src/lib.rs does not include {file} under {feature}"
        );
        let chapter = std::fs::read_to_string(format!("{}/src/{file}", env!("CARGO_MANIFEST_DIR")))
            .unwrap_or_else(|e| panic!("src/{file}: {e}"));
        assert!(
            chapter.starts_with(heading),
            "src/{file} does not open as its chapter"
        );
    }
    let overview: String = lib
        .lines()
        .map_while(|line| line.strip_prefix("//!"))
        .collect::<Vec<_>>()
        .join("\n");
    says(
        &flat(&overview),
        "the overview in src/lib.rs",
        &[
            "`astroframe` reads and writes FITS and XISF",
            "The default feature set is pure Rust",
            "For written output the contract is what a file decodes to and what the plan says, never the bytes",
        ],
    );
}

/// *Documentation*: the crate documentation states the write contract. The writer writes what
/// the caller states, the query and its report, the conformance setting and the residency
/// table, and its example is a doctest that runs.
#[test]
fn the_writing_chapter_states_the_write_contract() {
    let raw = include_str!("../src/writing.md");
    let chapter = flat(raw);
    says(
        &chapter,
        "src/writing.md",
        &[
            "**The writer writes what the caller states.**",
            "No sample is converted unless the caller attaches a [`SampleConverter`]",
            "## The losslessness query",
            "[`WriteOptions::plan`] never fails",
            "[`WritePlan::is_lossless`]",
            "[`WritePlan::require_lossless`] is the one strict form",
            "## Conformance: `Strict` and `Lenient`",
            "Under [`Conformance::Strict`], the default",
            "Under [`Conformance::Lenient`] it is written as stated when this crate's reader reads it back as stated",
            "## What the writer holds",
            "| Output | `Seekable`, `Supply::Whole` | `Seekable`, `Supply::Runs` | `Sequential` |",
            "| FITS | `Streaming`: `H + R` | the same | the same |",
            "| XISF, shuffled, `Auto` or `Whole` | `Image`: `H + S + B(S) + E` | the same | `Unit`: `H + ΣS + B(S) + E` |",
            "| Cause | Adds | Class |",
            "## Versioning of written output",
            "never the bytes",
            "[`Residency::bytes`] figure are not part of the contract",
        ],
    );
    // A bare fence is a doctest that compiles and runs; `ignore`, `no_run` or `text` would not
    // grade the example.
    let fence = raw
        .lines()
        .find(|line| line.starts_with("```"))
        .expect("src/writing.md has an example");
    assert_eq!(fence, "```", "the writing example is not a running doctest");
}

/// The README describes a reader and a writer, qualifies the pure-Rust claim to the default
/// set, has a writing section whose example is a doctest, and states the clause on written
/// output; the changelog's versioning section states that clause too.
#[test]
fn the_readme_describes_a_reader_and_a_writer() {
    let readme = include_str!("../README.md");
    says(
        &flat(readme),
        "README.md",
        &[
            "A Rust library that reads and writes **FITS** and **XISF**",
            "Its default feature set is pure Rust end to end",
            "For written output the contract is what a file decodes to and what the plan says, never the bytes",
        ],
    );
    let writing = readme
        .split("\n## Writing a frame\n")
        .nth(1)
        .expect("README.md has a writing section")
        .split("\n## ")
        .next()
        .expect("the section has a body");
    assert!(
        writing.contains("```rust\n") && writing.contains("WriteOptions::new("),
        "the README's writing section has no doctest that writes"
    );
    assert!(
        include_str!("../src/lib.rs").contains("doc = include_str!(\"../README.md\")"),
        "the README is not compiled as a doctest"
    );
    let changelog = include_str!("../CHANGELOG.md");
    let versioning = changelog
        .split("\n## How this crate versions\n")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("CHANGELOG.md has a versioning section");
    says(
        &flat(versioning),
        "CHANGELOG.md's versioning section",
        &[
            "For written output the contract is what a file decodes to and what the plan says, never the bytes",
        ],
    );
}

/// The dependency line in the README names the version being built, as `major.minor`. The release
/// workflow runs the tests before it tags, so a bump that leaves the README behind is not tagged.
#[test]
fn the_readme_depends_on_the_version_being_built() {
    let line = concat!(
        "astroframe = \"",
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR"),
        "\""
    );
    let readme = include_str!("../README.md");
    let found: Vec<&str> = readme
        .lines()
        .filter(|l| l.starts_with("astroframe = "))
        .collect();
    assert_eq!(
        found,
        [line],
        "README.md's dependency line does not match the version in Cargo.toml"
    );
}
