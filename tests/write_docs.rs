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
