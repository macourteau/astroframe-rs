//! The writing examples, graded: the manifest that builds them, the README that indexes them,
//! and what each one prints when it is run.
//!
//! CI compiles the examples and nothing runs them, and an example that compiles can still stop
//! telling the truth: a renamed method keeps it building while its output says something the
//! API no longer does. So each is run here, over frames built byte by byte in this file, and
//! its output is held to the claim its doc header makes. The corpus sweep
//! (`tools/run-examples.sh`) is the other half: real frames, and only the exit status.
//!
//! A test binary finds the example binaries beside its own, where `cargo test` builds them. A
//! single test target (`cargo test --test write_examples`) builds none, and the failure says so.

mod common;

use std::path::Path;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read_to_string(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(root().join(path)).expect("a repository file")
}

// ------------------------------------------------------------------ the manifest

/// One `[[example]]` table of `Cargo.toml`.
struct Table {
    name: String,
    path: String,
    features: Vec<String>,
}

/// The tables, read the way they are written: one `key = value` per line.
fn tables() -> Vec<Table> {
    let manifest = read_to_string("Cargo.toml");
    let text = |line: &str, key: &str| {
        line.strip_prefix(key)
            .and_then(|rest| rest.trim_start().strip_prefix('='))
            .map(|value| value.trim().to_owned())
    };
    manifest
        .split("\n[[example]]")
        .skip(1)
        .map(|table| {
            let table = table.split("\n[").next().expect("a table");
            let (mut name, mut path, mut features) = (None, None, None);
            for line in table.lines() {
                name = name.or_else(|| text(line, "name"));
                path = path.or_else(|| text(line, "path"));
                features = features.or_else(|| text(line, "required-features"));
            }
            let unquote = |s: String| s.trim_matches('"').to_owned();
            Table {
                name: unquote(name.expect("a name")),
                path: unquote(path.expect("a path")),
                features: features
                    .expect("required-features")
                    .trim_matches(['[', ']'])
                    .split(',')
                    .map(|f| f.trim().trim_matches('"').to_owned())
                    .filter(|f| !f.is_empty())
                    .collect(),
            }
        })
        .collect()
}

/// Every example file, as the path a table names it by.
fn example_files() -> Vec<String> {
    let mut files = Vec::new();
    for direction in ["read", "write"] {
        for entry in
            std::fs::read_dir(root().join("examples").join(direction)).expect("a directory")
        {
            let name = entry
                .expect("an entry")
                .file_name()
                .into_string()
                .expect("utf-8");
            if name.ends_with(".rs") {
                files.push(format!("examples/{direction}/{name}"));
            }
        }
    }
    files.sort();
    files
}

/// There is one table for each example file, with its path and the direction it needs, and
/// `examples/` ships in the package.
#[test]
fn each_example_file_has_one_table_naming_the_directions_it_needs() {
    let tables = tables();
    let mut paths: Vec<&str> = tables.iter().map(|t| t.path.as_str()).collect();
    paths.sort();
    assert_eq!(paths, example_files(), "one table per example file");
    for table in &tables {
        let stem = table.path.rsplit('/').next().expect("a file name");
        assert_eq!(format!("{}.rs", table.name), stem, "{}", table.path);
        let wanted: &[&str] = match table.name.as_str() {
            "10_streamed_copy" | "11_converters" | "convert" => &["read", "write"],
            name if name[..2] <= *"07" => &["read"],
            _ => &["write"],
        };
        assert_eq!(
            table.features, wanted,
            "required-features of {}",
            table.name
        );
    }
    let manifest = read_to_string("Cargo.toml");
    assert!(
        !manifest.contains("\"/examples\""),
        "`exclude` must not name examples/"
    );
}

/// The writing examples continue the numbering at `08`, beside the `09` of the first phase.
#[test]
fn the_writing_examples_continue_the_numbering() {
    let written: Vec<String> = example_files()
        .into_iter()
        .filter_map(|f| f.strip_prefix("examples/write/").map(str::to_owned))
        .collect();
    assert_eq!(
        written,
        [
            "08_write_image.rs",
            "09_lossless_query.rs",
            "10_streamed_copy.rs",
            "11_converters.rs",
            "12_multi_image.rs",
            "13_xisf_codecs.rs",
            "14_sample_hooks.rs",
            "convert.rs",
        ]
    );
}

/// The README indexes both ladders, and says what the writing set adds.
#[test]
fn the_readme_indexes_both_ladders_and_what_the_writing_set_adds() {
    let readme = read_to_string("examples/README.md");
    for table in tables() {
        assert!(
            readme.contains(&format!("| `{}` |", table.name)),
            "the README has no row for {}",
            table.name
        );
    }
    let flat = readme.split_whitespace().collect::<Vec<_>>().join(" ");
    for claim in [
        "the writer writes what the caller states",
        "`plan` answers before a file exists",
        "a loss is listed with its item and its cause",
        "policy is the caller's, and it lives in a converter",
        "`residency` is to a writer what `granularity()` is to a reader",
    ] {
        assert!(
            flat.to_lowercase().contains(claim),
            "the README does not say: {claim}"
        );
    }
}

/// The converters example attaches three converters, and they are short enough to be read as
/// the documentation of the hook.
#[test]
fn the_converters_example_attaches_three_converters_each_a_short_function() {
    let source = read_to_string("examples/write/11_converters.rs");
    assert_eq!(source.matches(".with_metadata_converter(").count(), 3);
    for name in ["property_to_keyword", "float_bounds", "imagetyp"] {
        let start = source
            .find(&format!("\nfn {name}("))
            .expect("a converter function");
        let body = source[start + 1..].split("\n}\n").next().expect("a body");
        assert!(
            body.lines().count() <= 30,
            "{name} is {} lines",
            body.lines().count()
        );
    }
}

/// A copy is the three calls of the design and no others, in the order that completes the
/// document before the first byte is written: the description, the block values of the
/// document's list and then of each image's, the samples.
#[test]
fn the_streamed_copy_composes_from_the_three_calls_in_order() {
    let source = read_to_string("examples/write/10_streamed_copy.rs");
    let at = |call: &str| {
        let hits: Vec<usize> = source.match_indices(call).map(|(i, _)| i).collect();
        assert_eq!(hits.len(), 1, "`{call}` appears {} times", hits.len());
        hits[0]
    };
    let positions = [
        at("document.push_header(&reader.current_header()?)?;"),
        at("reader.read_property_blocks(document.properties_mut())?;"),
        at("reader.read_property_blocks(image.properties_mut())?;"),
        at("writer.write_at(chunk.range().start, chunk.samples())?;"),
    ];
    assert!(positions.is_sorted(), "{positions:?}");
}

// ------------------------------------------------------------------ running them

#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
use std::path::PathBuf;
#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
use std::process::{Command, Output};

#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
#[allow(dead_code)] // the feature sets build different subsets of the tests
/// The example binary `cargo test` built. Where the test binary itself lives depends on the
/// cargo version, so the search walks up from it to the directory with an `examples/` beside it:
/// the profile directory of the target.
fn example(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("this binary's path");
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    exe.ancestors()
        .map(|dir| dir.join("examples").join(&file))
        .find(|path| path.exists())
        .unwrap_or_else(|| {
            panic!(
                "{file} is not built: `cargo test` builds the examples, a single test target \
                 does not; run `cargo build --examples`"
            )
        })
}

#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
#[allow(dead_code)] // the feature sets build different subsets of the tests
/// The standard output of a run that exited 0.
fn stdout(name: &str, args: &[&Path]) -> String {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(example(name))
        .args(args)
        .output()
        .expect("runs");
    assert!(
        status.success(),
        "{name} exited {status}: {}",
        String::from_utf8_lossy(&stderr)
    );
    String::from_utf8(stdout).expect("utf-8")
}

/// A path in the build's scratch directory, free of the other tests'.
#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
#[allow(dead_code)] // the feature sets build different subsets of the tests
fn scratch(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("write_examples_{name}"))
}

#[cfg(all(feature = "write", feature = "fits", feature = "xisf"))]
mod standalone {
    use super::*;

    /// One description to both formats; the `U16` image is `BITPIX = 16` in FITS with the sign
    /// flip, and each report is printed.
    #[test]
    fn write_image_writes_both_formats_from_one_description() {
        let dir = Dir::new("08");
        let stem = dir.join("out");
        let out = stdout("08_write_image", &[&stem]);
        assert!(out.contains("FITS: 11520 bytes"), "{out}");
        assert!(out.contains("stored I16, sign bit flipped true"), "{out}");
        assert!(out.contains("XISF: "), "{out}");
        let fits = std::fs::read(stem.with_extension("fits")).expect("the FITS file");
        let card = |n: usize| String::from_utf8_lossy(&fits[n * 80..(n + 1) * 80]).into_owned();
        assert!(card(0).starts_with("SIMPLE  ="), "{}", card(0));
        assert!(
            card(1).starts_with("BITPIX  =                   16"),
            "{}",
            card(1)
        );
        let xisf = std::fs::read(stem.with_extension("xisf")).expect("the XISF file");
        assert_eq!(&xisf[..8], b"XISF0100");
    }

    /// With no stem the files go to the temporary directory, under the program's process id,
    /// and are removed before it ends.
    #[test]
    fn write_image_leaves_nothing_behind_without_a_stem() {
        let mut child = Command::new(example("08_write_image"))
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("runs");
        let id = child.id();
        assert!(child.wait().expect("ends").success());
        for extension in ["fits", "xisf"] {
            let left = std::env::temp_dir().join(format!("astroframe_08_{id}.{extension}"));
            assert!(!left.exists(), "{} was left behind", left.display());
        }
    }

    /// The writer asks which image it wants and how many samples it owes; the layout follows
    /// the document, and `Extensions` gives the first image an extension too.
    #[test]
    fn multi_image_drives_the_loop_from_the_writer_and_shows_both_layouts() {
        let out = stdout("12_multi_image", &[]);
        for owed in [3072, 1024, 768] {
            assert!(
                out.contains(&format!("the writer wants {owed} samples")),
                "{out}"
            );
        }
        let hdus = |what: &str| -> String {
            let at = out
                .find(what)
                .unwrap_or_else(|| panic!("no section {what}: {out}"));
            let line = out[at..]
                .lines()
                .find(|l| l.contains("HDUs:"))
                .expect("an HDU line");
            line.trim().to_owned()
        };
        let all = "HDUs: primary, extension, extension, extension";
        assert_eq!(hdus("FITS, with document keywords, Derived"), all);
        assert_eq!(
            hdus("FITS, without, Derived"),
            "HDUs: primary, extension, extension"
        );
        assert_eq!(hdus("FITS, without, Extensions"), all);
    }

    /// Every codec is a row, and noise is stored as it is whatever the codec. Without `libzstd`
    /// the zstd rows print the build refusal.
    #[test]
    fn xisf_codecs_prints_a_row_per_option_and_the_noise_no_codec_shortens() {
        let out = stdout("13_xisf_codecs", &[]);
        let row = |name: &str| {
            out.lines()
                .find(|l| l.starts_with(name))
                .unwrap_or_else(|| panic!("no row {name}: {out}"))
                .to_owned()
        };
        for name in [
            "plain",
            "zlib ",
            "zlib shuffled",
            "lz4 ",
            "zlib level 9",
            "zlib, subblocks of 4 KiB",
            "zlib, sha-256",
            "zlib, big-endian",
            "zlib, embedded in the header",
            "zlib, Normal storage",
        ] {
            row(name);
        }
        // 64 * 64 * 3 samples of two bytes, stored as they are.
        assert!(row("zlib ").ends_with("stored plain, 24576 bytes"), "{out}");
        assert!(row("lz4 ").ends_with("stored plain, 24576 bytes"), "{out}");
        assert!(
            row("zlib shuffled").ends_with("Whole, 24576 bytes"),
            "{out}"
        );
        assert!(!row("zlib ").contains("zlib shuffle false level Some(1) Bytes(4194304), 24576"));
        let zstd = row("zstd ");
        if cfg!(feature = "libzstd") {
            assert!(zstd.contains("zstd shuffle false"), "{zstd}");
        } else {
            assert!(zstd.contains("refused (build)"), "{zstd}");
            assert!(zstd.contains("`libzstd` feature disabled"), "{zstd}");
        }
    }

    /// The converter turns the image into `f32`, the observer saw both extents, and the report
    /// holds the conversion.
    #[test]
    fn sample_hooks_report_the_extents_and_the_conversion() {
        let out = stdout("14_sample_hooks", &[]);
        assert!(
            out.contains("observed as supplied  (0.0, 40940.0)"),
            "{out}"
        );
        assert!(
            out.contains("observed as converted (0.0, 0.6247043609619141)"),
            "{out}"
        );
        assert!(out.contains("supplied U16, written F32"), "{out}");
        assert!(out.contains("samples lossless false"), "{out}");
        assert!(out.contains("converted by normalize"), "{out}");
    }
}

/// A fresh directory for one test, removed when the test ends.
#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
#[allow(dead_code)] // the feature sets build different subsets of the tests
struct Dir(PathBuf);

#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
#[allow(dead_code)] // the feature sets build different subsets of the tests
impl Dir {
    fn new(name: &str) -> Dir {
        let path = scratch(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        Dir(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// A file of these bytes in the directory.
    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.join(name);
        std::fs::write(&path, bytes).expect("writes");
        path
    }

    /// The names in the directory, hidden ones included, sorted.
    fn names(&self) -> Vec<String> {
        names(&self.0)
    }
}

#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
#[allow(dead_code)] // the feature sets build different subsets of the tests
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("a directory")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[cfg(all(
    feature = "read",
    feature = "write",
    feature = "fits",
    feature = "xisf"
))]
mod over_a_frame {
    use super::*;
    use astroframe::{BlockDimensions, PropertyValue, Reader, Samples};
    use common::roundtrip::assert_same_samples;
    use common::xisf::{PropertyBlock, Stored, Unit, le_f32, le_u16};
    use common::{Hdu, file};

    const BLOCK: [u8; 5] = [1, 2, 3, 4, 5];

    fn ramp() -> Vec<u16> {
        (0..12).map(|i| i * 1000).collect()
    }

    /// A 4 by 3 `U16` FITS frame.
    fn fits_frame() -> Vec<u8> {
        let data: Vec<u8> = ramp()
            .iter()
            .flat_map(|v| (v ^ 0x8000).to_be_bytes())
            .collect();
        file(&[Hdu::primary()
            .image_2d(16, 4, 3)
            .unsigned_convention(16)
            .data(data)])
    }

    /// A 4 by 3 `U16` XISF frame carrying a block-valued property.
    fn xisf_frame() -> Vec<u8> {
        let block = PropertyBlock::new(
            r#"id="Pipeline:State" type="UI8Vector" length="5""#,
            &BLOCK,
            Stored::Attachment,
        );
        Unit::new()
            .image_with_properties(
                r#"geometry="4:3:1" sampleFormat="UInt16""#,
                le_u16(&ramp()),
                &[block],
            )
            .build()
    }

    fn native(path: &Path) -> Samples {
        let mut reader = Reader::open(path).expect("opens");
        assert!(reader.next_image().expect("walks"));
        reader.read_samples().expect("samples")
    }

    /// The same-format copy of a FITS frame has the frame's samples, and the program
    /// prints the residency the plan promised for both kinds of sink.
    #[test]
    fn streamed_copy_of_a_fits_frame_is_the_frame() {
        let dir = Dir::new("10_fits");
        let (frame, copy) = (dir.join("frame.fits"), dir.join("copy.fits"));
        std::fs::write(&frame, fits_frame()).expect("writes");
        let out = stdout("10_streamed_copy", &[&frame, &copy]);
        assert!(
            out.contains("residency, Sequential sink: Streaming"),
            "{out}"
        );
        assert!(out.contains("residency, Seekable sink: Streaming"), "{out}");
        assert_same_samples(native(&copy), native(&frame), "the copy");
        // With no path the copy goes to a discarding sink and the program still reports it.
        assert!(stdout("10_streamed_copy", &[&frame]).contains("bytes written"));
    }

    /// The copy never opens a file that exists: given its own input as the output, it fails and
    /// the frame keeps its bytes.
    #[test]
    fn streamed_copy_refuses_to_overwrite_its_input() {
        let dir = Dir::new("10_same");
        let frame = dir.join("frame.fits");
        std::fs::write(&frame, fits_frame()).expect("writes");
        let run = Command::new(example("10_streamed_copy"))
            .args([&frame, &frame])
            .output()
            .expect("runs");
        assert_eq!(run.status.code(), Some(1));
        assert!(std::fs::read(&frame).expect("reads") == fits_frame());
    }

    /// A block-valued property is fetched before the plan is made, so the copy carries its
    /// bytes: the properties' reread is the source's.
    #[test]
    fn streamed_copy_carries_the_bytes_of_a_property_block() {
        let dir = Dir::new("10_xisf");
        let (frame, copy) = (dir.join("frame.xisf"), dir.join("copy.xisf"));
        std::fs::write(&frame, xisf_frame()).expect("writes");
        let out = stdout("10_streamed_copy", &[&frame, &copy]);
        assert!(!out.contains("NotWritten"), "{out}");
        assert_same_samples(native(&copy), native(&frame), "the copy");
        let mut reader = Reader::open(&copy).expect("opens");
        assert!(reader.next_image().expect("walks"));
        let header = reader.current_header().expect("a header");
        let property = header
            .properties()
            .iter()
            .find(|p| p.id() == "Pipeline:State")
            .expect("the property is carried");
        let PropertyValue::Block(description) = property.value() else {
            panic!("a block in the copy: {:?}", property.value());
        };
        assert_eq!(
            description.dimensions(),
            BlockDimensions::Vector { length: 5 }
        );
        let bytes = reader.read_property_block(description).expect("fetches");
        assert_eq!(bytes.as_slice(), BLOCK);
    }

    /// Each converter runs once per plan, and each states what it was attached for: the
    /// findings name the converter behind them, and without converters the XISF plan of a
    /// float image with no range is refused.
    #[test]
    fn converters_run_once_per_plan_and_each_finding_names_its_converter() {
        let dir = Dir::new("11");
        let frame = dir.join("frame.xisf");
        let unit = Unit::new()
            .image_with_children(
                r#"geometry="4:3:1" sampleFormat="Float32""#,
                r#"<FITSKeyword name="IMAGETYP" value="Light Frame" comment=""/>
                   <Property id="Instrument:Camera:Name" type="String" value="a camera"/>"#,
                le_f32(&[0.25; 12]),
                &[],
            )
            .build();
        std::fs::write(&frame, unit).expect("writes");
        let out = stdout("11_converters", &[&frame]);
        for name in ["property-to-keyword", "float-bounds", "imagetyp"] {
            // Once for each of the two targets.
            assert_eq!(
                out.matches(&format!("{name} ran 1 time(s)")).count(),
                2,
                "{out}"
            );
        }
        for finding in [
            "Added keyword INSTRUME by property-to-keyword",
            "Replaced attribute bounds by float-bounds",
            "Replaced attribute image_type by imagetyp",
        ] {
            assert!(out.contains(finding), "{finding}: {out}");
        }
        let (with, without) = out
            .rsplit_once("with none attached:")
            .expect("the plans without converters");
        assert!(with.contains("refused false"), "{out}");
        assert!(without.contains("refused true"), "{out}");
    }

    /// A frame whose only position the reader declines has nothing to copy or to plan: both
    /// programs say so on stderr and exit 1, the status of a frame they cannot take, and
    /// neither makes a plan of a document with no image.
    #[test]
    fn a_frame_whose_only_position_is_declined_is_refused_without_a_plan() {
        let dir = Dir::new("declined");
        let frame = dir.join("frame.xisf");
        // `CIELab` is recognized and declined: the position exists and cannot be read.
        let unit = Unit::new()
            .attached(
                r#"<Image geometry="4:3:3" sampleFormat="UInt16" colorSpace="CIELab" {loc}/>"#,
                le_u16(&[0; 36]),
            )
            .build();
        std::fs::write(&frame, unit).expect("writes");
        for name in ["10_streamed_copy", "11_converters"] {
            let run = Command::new(example(name))
                .arg(&frame)
                .output()
                .expect("runs");
            let (out, err) = (
                String::from_utf8_lossy(&run.stdout),
                String::from_utf8_lossy(&run.stderr),
            );
            assert_eq!(run.status.code(), Some(1), "{name}: {out}{err}");
            assert!(err.contains("no position"), "{name}: {err}");
            assert!(
                !out.contains("residency") && !err.contains("InvalidRequest"),
                "{name}: {out}{err}"
            );
        }
    }
}

/// A format compiled out of the build is an answer, not a failure: an example that plans for it
/// prints the `Cause::Build` finding and goes on to the format that is built.
#[cfg(all(
    feature = "read",
    feature = "write",
    feature = "xisf",
    not(feature = "fits")
))]
mod without_fits {
    use super::*;
    use common::xisf::{Unit, le_f32};

    #[test]
    fn converters_print_the_build_finding_for_the_format_that_is_off() {
        let dir = Dir::new("no_fits");
        let frame = dir.join("frame.xisf");
        let unit = Unit::new()
            .image_with_children(
                r#"geometry="4:3:1" sampleFormat="Float32""#,
                "",
                le_f32(&[0.25; 12]),
                &[],
            )
            .build();
        std::fs::write(&frame, unit).expect("writes");
        let out = stdout("11_converters", &[&frame]);
        let (fits, xisf) = out.split_once("target XISF").expect("both targets");
        assert!(fits.contains("(build)"), "{out}");
        assert!(!fits.contains("ran 0 time(s)"), "{out}");
        assert!(!xisf.contains("(build)"), "{out}");
    }
}

// ------------------------------------------------------------------ the converter tool

/// The converter is an example: no binary target installs it, and it parses its own command
/// line with nothing but the crate and `std`.
#[test]
fn the_converter_is_an_example_with_no_dependency_of_its_own() {
    let manifest = read_to_string("Cargo.toml");
    assert!(
        !manifest.contains("[[bin]]"),
        "a binary target would be installed"
    );
    assert!(
        !manifest.contains("[workspace]"),
        "the crate is no workspace"
    );
    assert!(
        !root().join("src/main.rs").exists() && !root().join("src/bin").exists(),
        "a binary target would be installed"
    );
    let source = read_to_string("examples/write/convert.rs");
    for line in source.lines().filter(|l| l.starts_with("use ")) {
        assert!(
            line.starts_with("use astroframe::") || line.starts_with("use std::"),
            "convert uses only the crate and std: {line}"
        );
    }
    assert!(
        source.contains("std::env::args()"),
        "the arguments are parsed by hand"
    );
}

/// One options value serves every input: it is built once, before the loop, and each input is
/// planned with it. The temporary file is created with `create_new` and handed to `seekable`,
/// a second reader supplies the pixels, and the file is synced before it is renamed.
#[test]
fn the_converter_plans_with_one_options_value_and_syncs_before_the_rename() {
    let source = read_to_string("examples/write/convert.rs");
    let at = |call: &str| {
        let hits: Vec<usize> = source.match_indices(call).map(|(i, _)| i).collect();
        assert_eq!(hits.len(), 1, "`{call}` appears {} times", hits.len());
        hits[0]
    };
    let main = at("fn main()");
    let built = at("let options = options(&args);");
    let looped = at("for frame in &args.frames {");
    assert!(
        main < built && built < looped,
        "the options are built before the loop"
    );
    // The nine steps, in order, in the function that converts one input.
    let steps = [
        at("Reader::open(path)?;"),
        at("document.push_header(&header)"),
        at("fetch_blocks(&mut reader, document.properties_mut()"),
        at("let plan = options.plan(&document);"),
        at("plan.require_lossless()"),
        at("let output = output(args, path, run)"),
        at("// 6. With --dry-run"),
        at("temporary(&output)?"),
        at("plan.seekable(file)?"),
        at("copy(Reader::open(path)?, writer)"),
        at("file.sync_all()"),
        at("std::fs::rename(&temporary.0, &output)"),
    ];
    assert!(steps.is_sorted(), "{steps:?}");
    // One fetch per block, so that one unreadable block does not end the list's.
    at("reader.read_property_block(block)");
    assert!(!source.contains("read_property_blocks("));
    // The temporary file is beside the output, so that the rename stays in one directory.
    at(".create_new(true)");
    at("let path = output.with_file_name(format!(");
    assert!(
        source.contains("writer.write_at(chunk.range().start, chunk.samples())?;"),
        "every chunk goes to write_at"
    );
    assert!(
        source.contains("SampleConverter::physical_f32().where_refused()")
            && source.contains("SampleConverter::physical_f64().where_refused()"),
        "--lossy is the built-in physical-value converter, narrowed"
    );
}

#[cfg(all(
    feature = "read",
    feature = "write",
    feature = "fits",
    feature = "xisf"
))]
mod convert_tool {
    use super::*;
    use astroframe::{Bounds, ColorSpace, PropertyValue, Reader, SampleFormat, Samples};
    use common::roundtrip::{Native, assert_crossed_samples, assert_same_samples};
    use common::xisf::{PropertyBlock, Stored, Unit, le_u16};
    use common::{Hdu, file};
    use std::ffi::OsStr;

    /// One run of the tool.
    struct Ran {
        code: Option<i32>,
        out: String,
        err: String,
    }

    impl std::fmt::Display for Ran {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "exit {:?}\nstdout:\n{}\nstderr:\n{}",
                self.code, self.out, self.err
            )
        }
    }

    fn convert(args: &[&dyn AsRef<OsStr>]) -> Ran {
        convert_in(Path::new(env!("CARGO_TARGET_TMPDIR")), args)
    }

    /// A run in `dir`, so that a frame can be named by a relative path.
    fn convert_in(dir: &Path, args: &[&dyn AsRef<OsStr>]) -> Ran {
        let run = Command::new(example("convert"))
            .current_dir(dir)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("runs");
        Ran {
            code: run.status.code(),
            out: String::from_utf8_lossy(&run.stdout).into_owned(),
            err: String::from_utf8_lossy(&run.stderr).into_owned(),
        }
    }

    // ---------------------------------------------------------------- frames

    fn ramp() -> Vec<u16> {
        (0..12).map(|i| i * 1000).collect()
    }

    /// A 4 by 3 `U16` FITS frame under the unsigned convention.
    fn fits_u16() -> Vec<u8> {
        let stored: Vec<i16> = ramp().iter().map(|v| (v ^ 0x8000) as i16).collect();
        file(&[Hdu::primary()
            .image_2d(16, 4, 3)
            .unsigned_convention(16)
            .data_i16(&stored)])
    }

    /// A 4 by 3 signed 16-bit FITS frame, which XISF has no form for.
    fn fits_i16() -> Vec<u8> {
        file(&[Hdu::primary()
            .image_2d(16, 4, 3)
            .data_i16(&[-3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8])])
    }

    /// A 4 by 3 float FITS frame, which states no range.
    fn fits_f32() -> Vec<u8> {
        file(&[Hdu::primary().image_2d(-32, 4, 3).data_f32(&[0.5; 12])])
    }

    /// A 4 by 3 by 3 `U8` FITS cube.
    fn fits_cube() -> Vec<u8> {
        file(&[Hdu::primary()
            .image_3d(8, 4, 3, 3)
            .data_u8(&(0..36).collect::<Vec<u8>>())])
    }

    /// A `U16` primary and a float extension.
    fn fits_two_images() -> Vec<u8> {
        let stored: Vec<i16> = ramp().iter().map(|v| (v ^ 0x8000) as i16).collect();
        file(&[
            Hdu::primary()
                .image_2d(16, 4, 3)
                .unsigned_convention(16)
                .card("EXTEND", "T")
                .data_i16(&stored),
            Hdu::extension("IMAGE")
                .image_2d(-32, 4, 3)
                .card("PCOUNT", "0")
                .card("GCOUNT", "1")
                .data_f32(&[0.25; 12]),
        ])
    }

    /// A 4 by 3 `U16` XISF frame with the children given.
    fn xisf_u16(children: &str, blocks: &[PropertyBlock]) -> Vec<u8> {
        Unit::new()
            .image_with_children(
                r#"geometry="4:3:1" sampleFormat="UInt16""#,
                children,
                le_u16(&ramp()),
                blocks,
            )
            .build()
    }

    const OBJECT: &str =
        r#"<Property id="Observation:Object:Name" type="String" value="a nebula"/>"#;

    fn samples(path: &Path) -> Samples {
        let mut reader = Reader::open(path).expect("opens");
        assert!(reader.next_image().expect("walks"));
        reader.read_samples().expect("samples")
    }

    fn header(path: &Path) -> astroframe::Header {
        let mut reader = Reader::open(path).expect("opens");
        assert!(reader.next_image().expect("walks"));
        reader.current_header().expect("a header")
    }

    /// The output holds the input's samples, across formats under the Table 11 pair.
    #[track_caller]
    fn same(got: &Path, want: &Path, what: &str) {
        assert_crossed_samples(
            &Native::from(samples(got)),
            &Native::from(samples(want)),
            what,
        );
    }

    /// The XML header of an XISF file, as text.
    fn xml(path: &Path) -> String {
        let bytes = std::fs::read(path).expect("reads");
        let len = u32::from_le_bytes(bytes[8..12].try_into().expect("four bytes")) as usize;
        String::from_utf8_lossy(&bytes[16..16 + len]).into_owned()
    }

    // ---------------------------------------------------------------- the command line

    /// `--help` prints the usage and exits 0; a wrong command line exits 2 and opens nothing;
    /// no flag drops an image or verifies an output.
    #[test]
    fn a_wrong_command_line_exits_2_with_nothing_written() {
        let dir = Dir::new("usage");
        let frame = dir.put("a.fits", &fits_u16());
        let help = convert(&[&"--help"]);
        assert_eq!(help.code, Some(0), "{help}");
        for flag in [
            "--out-dir DIR",
            "-o, --output FILE",
            "--force",
            "-n, --dry-run",
            "--codec zlib|lz4|zstd [--shuffle]",
            "--checksum NAME",
            "--bounds LO:HI",
            "--rgb",
            "--map ID=KEYWORD",
            "--strict | --lenient",
            "--lossy float32|float64",
            "-q, --quiet | -v, --verbose | -h, --help",
        ] {
            assert!(help.out.contains(flag), "{flag}: {help}");
        }
        assert!(
            !help.out.contains("--verify") && !help.out.contains("--skip"),
            "{help}"
        );
        let two = dir.put("b.fits", &fits_u16());
        let wrong: [&[&dyn AsRef<OsStr>]; 18] = [
            &[&frame],
            &[&"--to", &"xisf"],
            &[&frame, &"--to", &"tiff"],
            &[&frame, &"--to", &"xisf", &"--verify"],
            &[&frame, &"--to", &"xisf", &"--skip-declined"],
            &[&frame, &"--to", &"fits", &"--codec", &"zlib"],
            &[&frame, &"--to", &"fits", &"--checksum", &"sha-1"],
            &[&frame, &"--to", &"fits", &"--bounds", &"0:1"],
            &[&frame, &"--to", &"fits", &"--rgb"],
            &[&frame, &"--to", &"fits", &"--lossy", &"float32"],
            &[&frame, &"--to", &"xisf", &"--map", &"A=B"],
            &[&frame, &"--to", &"xisf", &"--checksum", &"md5"],
            &[&frame, &"--to", &"xisf", &"--bounds", &"1:0"],
            &[
                &frame,
                &"--to",
                &"xisf",
                &"--strict",
                &"--lossy",
                &"float32",
            ],
            &[&frame, &two, &"--to", &"xisf", &"-o", &dir.join("c.xisf")],
            &[&frame, &"--to", &"xisf", &"-o", &dir.join("c.fits")],
            &[&frame, &"--to", &"xisf", &"-"],
            &[&dir.join("missing.fits"), &"--to", &"xisf"],
        ];
        for args in wrong {
            let ran = convert(args);
            assert_eq!(ran.code, Some(2), "{ran}");
            assert!(ran.out.is_empty(), "{ran}");
        }
        assert_eq!(dir.names(), ["a.fits", "b.fits"], "nothing was written");
    }

    /// Frames and options in any order, `--` ending options; the format is the reader's sniff,
    /// so a FITS file with another name converts; the output is the stem with the target's
    /// suffix, beside the input or in `--out-dir`, or what `-o` names.
    #[test]
    fn frames_and_options_mix_and_the_output_goes_where_it_is_told() {
        let dir = Dir::new("order");
        let frame = dir.put("-n.dat", &fits_u16());
        // After `--`, `-n.dat` is a frame and not the dry-run flag.
        let ran = convert_in(&dir.0, &[&"--to", &"xisf", &"--", &"-n.dat"]);
        assert_eq!(ran.code, Some(0), "{ran}");
        same(&dir.join("-n.xisf"), &frame, "beside");

        let out = Dir::new("order_out");
        let frame = dir.put("a.fits", &fits_u16());
        let ran = convert(&[&frame, &"--out-dir", &out.0, &"--to", &"xisf", &"-q"]);
        assert_eq!(ran.code, Some(0), "{ran}");
        assert_eq!(out.names(), ["a.xisf"]);

        let named = out.join("named.fits");
        let ran = convert(&[&"-o", &named, &"--to", &"fits", &dir.join("-n.xisf")]);
        assert_eq!(ran.code, Some(0), "{ran}");
        same(&named, &frame, "-o");
        assert_eq!(out.names(), ["a.xisf", "named.fits"]);
    }

    // ---------------------------------------------------------------- the output rules

    /// An existing output is kept unless `--force`; an output is never its input, and a
    /// same-format conversion with no `--out-dir` says so; an output written earlier in the
    /// run is never replaced; `--out-dir` must exist.
    #[test]
    fn the_output_rules_skip_the_input_and_keep_what_exists() {
        let dir = Dir::new("rules");
        let frame = dir.put("a.fits", &fits_u16());
        assert_eq!(convert(&[&frame, &"--to", &"xisf"]).code, Some(0));
        let before = std::fs::read(dir.join("a.xisf")).expect("the output");

        let again = convert(&[&frame, &"--to", &"xisf"]);
        assert_eq!(again.code, Some(1), "{again}");
        assert!(again.err.contains("--force"), "{again}");
        assert_eq!(std::fs::read(dir.join("a.xisf")).expect("kept"), before);
        let dry = convert(&[&frame, &"--to", &"xisf", &"--dry-run"]);
        assert_eq!(
            dry.code,
            Some(1),
            "the dry run skips what the run would: {dry}"
        );

        std::fs::write(dir.join("a.xisf"), b"not a frame").expect("writes");
        let forced = convert(&[&frame, &"--to", &"xisf", &"--force"]);
        assert_eq!(forced.code, Some(0), "{forced}");
        same(&dir.join("a.xisf"), &frame, "replaced");

        let itself = convert(&[&frame, &"--to", &"fits"]);
        assert_eq!(itself.code, Some(1), "{itself}");
        assert!(itself.err.contains("--out-dir"), "{itself}");
        let itself = convert(&[&frame, &"--to", &"fits", &"-o", &frame, &"--force"]);
        assert_eq!(itself.code, Some(1), "{itself}");

        let fit = dir.put("a.fit", &fits_u16());
        let out = Dir::new("rules_out");
        let both = convert(&[
            &fit,
            &frame,
            &"--to",
            &"xisf",
            &"--out-dir",
            &out.0,
            &"--force",
        ]);
        assert_eq!(both.code, Some(1), "{both}");
        assert!(both.err.contains("written earlier in this run"), "{both}");
        assert!(both.out.contains("1 converted, 1 skipped"), "{both}");

        let missing = convert(&[&frame, &"--to", &"xisf", &"--out-dir", &dir.join("none")]);
        assert_eq!(missing.code, Some(1), "{missing}");
        assert!(!dir.join("none").exists(), "no directory is created");
        assert_eq!(dir.names(), ["a.fit", "a.fits", "a.xisf"]);
    }

    /// `--dry-run` prints each report and creates nothing; with `--strict` it answers which
    /// inputs convert without loss.
    #[test]
    fn a_dry_run_writes_nothing_and_answers_the_strict_question() {
        let dir = Dir::new("dry");
        let out = Dir::new("dry_out");
        let fits = dir.put("a.fits", &fits_u16());
        let xisf = dir.put("b.xisf", &xisf_u16(OBJECT, &[]));
        let ran = convert(&[&fits, &xisf, &"--to", &"fits", &"-n", &"--out-dir", &out.0]);
        assert_eq!(ran.code, Some(0), "{ran}");
        assert!(ran.out.contains("would convert"), "{ran}");
        assert!(ran.out.contains("1 not written"), "{ran}");
        assert!(out.names().is_empty(), "nothing exists");
        let strict = convert(&[
            &fits,
            &xisf,
            &"--to",
            &"fits",
            &"-n",
            &"--strict",
            &"--out-dir",
            &out.0,
        ]);
        assert_eq!(strict.code, Some(1), "{strict}");
        assert!(
            strict.err.contains("property Observation:Object:Name"),
            "{strict}"
        );
        assert!(
            strict.out.contains("1 would convert, 1 skipped"),
            "{strict}"
        );
        assert!(out.names().is_empty(), "nothing exists");
    }

    // ---------------------------------------------------------------- the settings

    /// `--codec` and `--shuffle` compress the XISF blocks, `--checksum` digests them, and the
    /// output reads back as the input.
    #[test]
    fn codec_shuffle_and_checksum_reach_the_output() {
        let dir = Dir::new("codec");
        let frame = dir.put("a.fits", &fits_u16());
        let ran = convert(&[
            &frame,
            &"--to",
            &"xisf",
            &"--codec",
            &"zlib",
            &"--shuffle",
            &"--checksum",
            &"sha-256",
        ]);
        // A digest the build lacks is the plan's to refuse, as a codec is.
        if !cfg!(feature = "checksum") {
            assert_eq!(ran.code, Some(1), "{ran}");
            assert!(ran.err.contains("(build)"), "{ran}");
            return;
        }
        assert_eq!(ran.code, Some(0), "{ran}");
        let text = xml(&dir.join("a.xisf"));
        assert!(text.contains(r#"compression="zlib+sh:"#), "{text}");
        assert!(text.contains(r#"checksum="sha-256:"#), "{text}");
        same(&dir.join("a.xisf"), &frame, "zlib");

        // Back to FITS, the other way round.
        let out = Dir::new("codec_out");
        let back = convert(&[&dir.join("a.xisf"), &"--to", &"fits", &"--out-dir", &out.0]);
        assert_eq!(back.code, Some(0), "{back}");
        same(&out.join("a.fits"), &frame, "back");

        // A codec the build lacks is the plan's to refuse, naming the feature.
        let zstd = convert(&[&frame, &"--to", &"xisf", &"--codec", &"zstd", &"--force"]);
        if cfg!(feature = "libzstd") {
            assert_eq!(zstd.code, Some(0), "{zstd}");
        } else {
            assert_eq!(zstd.code, Some(1), "{zstd}");
            assert!(zstd.err.contains("(build)"), "{zstd}");
        }
    }

    /// `--bounds` states a range on a float image that has none, and says so; a signed integer
    /// image is left alone and stays refused.
    #[test]
    fn bounds_is_stated_on_a_float_image_and_never_on_a_signed_one() {
        let dir = Dir::new("bounds");
        let float = dir.put("f.fits", &fits_f32());
        let refused = convert(&[&float, &"--to", &"xisf"]);
        assert_eq!(refused.code, Some(1), "{refused}");
        assert!(refused.err.contains("attribute bounds"), "{refused}");
        let ran = convert(&[&float, &"--to", &"xisf", &"--bounds", &"0:1"]);
        assert_eq!(ran.code, Some(0), "{ran}");
        assert!(ran.out.contains("--bounds stated on 1 image(s)"), "{ran}");
        match header(&dir.join("f.xisf")).bounds() {
            Bounds::Declared(range) => assert_eq!((range.lo(), range.hi()), (0.0, 1.0)),
            other => panic!("{other:?}"),
        }

        let signed = dir.put("s.fits", &fits_i16());
        let ran = convert(&[&signed, &"--to", &"xisf", &"--bounds", &"0:1"]);
        assert_eq!(ran.code, Some(1), "{ran}");
        assert!(!ran.out.contains("--bounds stated"), "{ran}");
        assert!(ran.err.contains("samples: refused"), "{ran}");
    }

    /// `--lossy float32` converts the signed image to physical values under the range the
    /// converter states, with no `--bounds`; an image the target holds is written exactly with
    /// the flag present.
    #[test]
    fn lossy_converts_only_what_the_target_cannot_hold() {
        let dir = Dir::new("lossy");
        let signed = dir.put("s.fits", &fits_i16());
        let ran = convert(&[&signed, &"--to", &"xisf", &"--lossy", &"float32", &"-v"]);
        assert_eq!(ran.code, Some(0), "{ran}");
        assert!(
            ran.out.contains("samples: converted by physical-f32"),
            "{ran}"
        );
        let written = dir.join("s.xisf");
        assert_eq!(header(&written).sample_format(), Some(SampleFormat::F32));
        assert_same_samples(
            samples(&written),
            Native::f32s([-3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8].map(|v: i16| f32::from(v))),
            "physical values",
        );

        let unsigned = dir.put("u.fits", &fits_u16());
        let ran = convert(&[&unsigned, &"--to", &"xisf", &"--lossy", &"float64"]);
        assert_eq!(ran.code, Some(0), "{ran}");
        assert_eq!(
            header(&dir.join("u.xisf")).sample_format(),
            Some(SampleFormat::U16)
        );
        same(&dir.join("u.xisf"), &unsigned, "exact");
    }

    /// `--rgb` and `--map` are metadata converters, each change reported under the flag's name.
    #[test]
    fn rgb_and_map_are_converters_reported_under_their_flags() {
        let dir = Dir::new("converters");
        let cube = dir.put("c.fits", &fits_cube());
        let ran = convert(&[&cube, &"--to", &"xisf", &"--rgb", &"-v"]);
        assert_eq!(ran.code, Some(0), "{ran}");
        assert!(
            ran.out
                .contains("attribute color_space: converted by --rgb"),
            "{ran}"
        );
        assert_eq!(
            header(&dir.join("c.xisf")).color_space(),
            Some(ColorSpace::Rgb)
        );
        let plain = convert(&[&cube, &"--to", &"xisf", &"--force"]);
        assert_eq!(plain.code, Some(0), "{plain}");
        assert_ne!(
            header(&dir.join("c.xisf")).color_space(),
            Some(ColorSpace::Rgb)
        );

        let frame = dir.put("o.xisf", &xisf_u16(OBJECT, &[]));
        let ran = convert(&[
            &frame,
            &"--to",
            &"fits",
            &"--map",
            &"Observation:Object:Name=OBJECT",
            &"-v",
        ]);
        assert_eq!(ran.code, Some(0), "{ran}");
        assert!(
            ran.out.contains("keyword OBJECT: converted by --map"),
            "{ran}"
        );
        let written = header(&dir.join("o.fits"));
        assert!(written.keywords().iter().any(|k| k.name() == "OBJECT"));
    }

    /// `--strict` refuses any loss and `--lenient` writes what the specification forbids; they
    /// are independent, a mapping that moves an item does not fail `--strict`, and a
    /// non-conforming item does not change the exit status.
    #[test]
    fn strict_and_lenient_are_independent() {
        let dir = Dir::new("strict");
        let frame = dir.put("o.xisf", &xisf_u16(OBJECT, &[]));
        let lossy = convert(&[&frame, &"--to", &"fits"]);
        assert_eq!(
            lossy.code,
            Some(0),
            "metadata loss alone is no skip: {lossy}"
        );
        assert!(lossy.out.contains("1 not written"), "{lossy}");
        std::fs::remove_file(dir.join("o.fits")).expect("removes");
        let strict = convert(&[&frame, &"--to", &"fits", &"--strict"]);
        assert_eq!(strict.code, Some(1), "{strict}");
        assert!(
            strict.err.contains("property Observation:Object:Name"),
            "{strict}"
        );
        let mapped = convert(&[
            &frame,
            &"--to",
            &"fits",
            &"--strict",
            &"--map",
            &"Observation:Object:Name=OBJECT",
        ]);
        assert_eq!(mapped.code, Some(0), "{mapped}");

        let float = dir.put("f.fits", &fits_f32());
        let lenient = convert(&[&float, &"--to", &"xisf", &"--lenient", &"--strict", &"-v"]);
        assert_eq!(lenient.code, Some(0), "{lenient}");
        assert!(lenient.out.contains("non-conforming"), "{lenient}");
        assert_eq!(
            header(&dir.join("f.xisf")).sample_format(),
            Some(SampleFormat::F32)
        );
    }

    // ---------------------------------------------------------------- the nine steps

    /// Every block-valued property is fetched one at a time and carried; one whose fetch is
    /// refused is reported as not written, and the rest still cross.
    #[test]
    fn every_readable_block_is_carried_and_an_unreadable_one_is_reported() {
        let dir = Dir::new("blocks");
        let out = Dir::new("blocks_out");
        let good = PropertyBlock::new(
            r#"id="A:Good" type="UI8Vector" length="3""#,
            &[1, 2, 3],
            Stored::Attachment,
        );
        let bad = PropertyBlock::new(
            r#"id="A:Bad" type="UI8Vector" length="3" checksum="sha-1:0000000000000000000000000000000000000000""#,
            &[4, 5, 6],
            Stored::Attachment,
        );
        let frame = dir.put("p.xisf", &xisf_u16("", &[bad, good]));
        let ran = convert(&[&frame, &"--to", &"xisf", &"--out-dir", &out.0, &"-v"]);
        if !cfg!(feature = "checksum") {
            return;
        }
        assert_eq!(ran.code, Some(0), "{ran}");
        assert!(ran.err.contains("property A:Bad is not carried"), "{ran}");
        assert!(
            ran.out
                .contains("property A:Bad #0: not written (value unavailable)"),
            "{ran}"
        );
        let mut reader = Reader::open(out.join("p.xisf")).expect("opens");
        assert!(reader.next_image().expect("walks"));
        let header = reader.current_header().expect("a header");
        let property = header
            .properties()
            .iter()
            .find(|p| p.id() == "A:Good")
            .expect("carried");
        let PropertyValue::Block(block) = property.value() else {
            panic!("{:?}", property.value());
        };
        assert_eq!(
            reader
                .read_property_block(block)
                .expect("fetches")
                .as_slice(),
            [1, 2, 3]
        );
        assert!(!header.properties().iter().any(|p| p.id() == "A:Bad"));
    }

    /// An input that is not a frame, holds no image, or has a declined position is skipped
    /// with the reason; so is one whose plan refuses any image; the run goes on, in command-line
    /// order, and ends with the counts.
    #[test]
    fn an_input_that_cannot_convert_is_skipped_and_the_run_goes_on() {
        let dir = Dir::new("skips");
        let noise = dir.put("noise.fits", &[0x55; 2880]);
        let empty = dir.put("empty.fits", &file(&[common::empty_primary()]));
        let declined = dir.put(
            "lab.xisf",
            &Unit::new()
                .attached(
                    r#"<Image geometry="4:3:3" sampleFormat="UInt16" colorSpace="CIELab" {loc}/>"#,
                    le_u16(&[0; 36]),
                )
                .build(),
        );
        let two = dir.put("two.fits", &fits_two_images());
        let good = dir.put("good.fits", &fits_u16());
        let ran = convert(&[&noise, &empty, &declined, &two, &good, &"--to", &"xisf"]);
        assert_eq!(ran.code, Some(1), "{ran}");
        assert!(ran.err.contains("noise.fits: skipped: malformed"), "{ran}");
        assert!(
            ran.err
                .contains("empty.fits: skipped: the input holds no image"),
            "{ran}"
        );
        assert!(
            ran.err
                .contains("lab.xisf: skipped: position 0 is declined"),
            "{ran}"
        );
        assert!(
            ran.err
                .contains("two.fits: skipped: the plan for XISF is refused"),
            "{ran}"
        );
        assert!(
            ran.err.contains("image 1: attribute bounds: refused"),
            "{ran}"
        );
        let lines: Vec<&str> = ran.out.lines().collect();
        assert!(
            lines[lines.len() - 2].starts_with(&format!("{} -> ", good.display())),
            "{ran}"
        );
        assert_eq!(lines[lines.len() - 1], "1 converted, 4 skipped", "{ran}");
        assert_eq!(
            dir.names(),
            [
                "empty.fits",
                "good.fits",
                "good.xisf",
                "lab.xisf",
                "noise.fits",
                "two.fits"
            ]
        );
    }

    /// A pixel read that fails mid-copy skips the input and leaves no temporary file.
    #[test]
    fn a_pixel_read_that_fails_mid_copy_leaves_nothing_behind() {
        if !cfg!(feature = "checksum") {
            return;
        }
        let dir = Dir::new("mid_copy");
        let out = Dir::new("mid_copy_out");
        let unit = Unit::new()
            .attached(
                r#"<Image geometry="4:3:1" sampleFormat="UInt16" checksum="sha-1:0000000000000000000000000000000000000000" {loc}/>"#,
                le_u16(&ramp()),
            )
            .build();
        let frame = dir.put("bad.xisf", &unit);
        let ran = convert(&[&frame, &"--to", &"fits", &"--out-dir", &out.0]);
        assert_eq!(ran.code, Some(1), "{ran}");
        assert!(ran.err.contains("checksum mismatch"), "{ran}");
        assert!(out.names().is_empty(), "{:?}", out.names());
    }

    /// A file replaced between the two passes is found out by the writer, and the tool says
    /// the input changed. The tool is held between its passes by a full pipe: `--verbose`
    /// prints a finding per property, after the header pass and before the second open, more
    /// than a pipe buffers, and the file is replaced while the tool waits on its standard
    /// output.
    #[cfg(unix)]
    #[test]
    fn an_input_changed_between_the_passes_is_skipped_as_changed() {
        use std::io::{BufRead, BufReader, Read};
        let dir = Dir::new("changed");
        let out = Dir::new("changed_out");
        let properties: String = (0..4000)
            .map(|i| format!(r#"<Property id="Filler:P{i:04}" type="String" value="x"/>"#))
            .collect();
        let frame = dir.put("in.xisf", &xisf_u16(&properties, &[]));
        let other = Unit::new().image_u16(2, 2, 1, &[1, 2, 3, 4]).build();
        let replacement = dir.put("other.xisf", &other);

        let mut child = Command::new(example("convert"))
            .args([
                frame.as_os_str(),
                OsStr::new("--to"),
                OsStr::new("fits"),
                OsStr::new("-v"),
            ])
            .arg("--out-dir")
            .arg(&out.0)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("runs");
        // Standard error is drained beside, so that only a full standard output holds the tool.
        let mut stderr = child.stderr.take().expect("piped");
        let errors = std::thread::spawn(move || {
            let mut err = String::new();
            stderr.read_to_string(&mut err).expect("reads");
            err
        });
        let mut stdout = BufReader::new(child.stdout.take().expect("piped"));
        let mut line = String::new();
        // The first finding: the header pass is over and the first reader is done.
        while !line.contains("Filler:P0000") {
            line.clear();
            assert!(
                stdout.read_line(&mut line).expect("reads") > 0,
                "no finding printed"
            );
        }
        std::fs::rename(&replacement, &frame).expect("replaces the input");
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).expect("reads");
        let err = errors.join().expect("drained");
        let status = child.wait().expect("ends");
        assert_eq!(status.code(), Some(1), "{err}");
        assert!(err.contains("the input changed during the run"), "{err}");
        assert!(out.names().is_empty(), "{:?}", out.names());
    }

    /// The operating system failing stops the run with 3: the output directory refuses the
    /// temporary file, and the input after it is never attempted.
    #[cfg(unix)]
    #[test]
    fn an_operating_system_failure_stops_the_run() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("io");
        let out = Dir::new("io_out");
        let first = dir.put("a.fits", &fits_u16());
        let second = dir.put("b.fits", &fits_u16());
        std::fs::set_permissions(&out.0, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        // A process that may write into a read-only directory anyway (root, or a capability
        // such as CAP_DAC_OVERRIDE) never sees the failure this test is about, so the premise
        // is probed rather than assumed.
        let probe = out.join("probe");
        if std::fs::write(&probe, b"").is_ok() {
            let _ = std::fs::remove_file(&probe);
            std::fs::set_permissions(&out.0, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
            eprintln!("skipping: this process can write into a read-only directory");
            return;
        }
        let ran = convert(&[&first, &second, &"--to", &"xisf", &"--out-dir", &out.0]);
        std::fs::set_permissions(&out.0, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(ran.code, Some(3), "{ran}");
        assert!(ran.err.contains("a.fits: stopping the run"), "{ran}");
        assert!(!ran.err.contains("b.fits"), "{ran}");
        assert!(
            ran.out
                .contains("0 converted, 0 skipped, stopped with 1 not attempted"),
            "{ran}"
        );
        assert!(out.names().is_empty(), "{:?}", out.names());
    }

    // ---------------------------------------------------------------- what is printed

    /// One line per input by default; `--verbose` adds every finding, a line per image and the
    /// residency; `--quiet` prints only the counts; refusals go to standard error; the XISF
    /// note is printed once per run that reads XISF.
    #[test]
    fn the_output_is_one_line_per_input_at_the_chosen_verbosity() {
        let dir = Dir::new("print");
        let out = Dir::new("print_out");
        let a = dir.put("a.xisf", &xisf_u16(OBJECT, &[]));
        let b = dir.put("b.xisf", &xisf_u16("", &[]));
        let ran = convert(&[&a, &b, &"--to", &"fits", &"--out-dir", &out.0]);
        assert_eq!(ran.code, Some(0), "{ran}");
        assert_eq!(
            ran.out
                .matches("note: an XISF reader never reports")
                .count(),
            1,
            "{ran}"
        );
        let lines: Vec<&str> = ran.out.lines().filter(|l| l.contains(" -> ")).collect();
        assert_eq!(lines.len(), 2, "{ran}");
        assert!(
            lines[0].starts_with(&format!(
                "{} -> {}: converted,",
                a.display(),
                out.join("a.fits").display()
            )),
            "{ran}"
        );
        assert!(lines[0].contains("1 not written"), "{ran}");
        assert!(!ran.out.contains("residency"), "{ran}");
        assert!(ran.err.is_empty(), "{ran}");
        assert!(
            !ran.out.contains("a nebula") && !ran.err.contains("a nebula"),
            "no value is printed"
        );

        let verbose = convert(&[
            &a,
            &"--to",
            &"fits",
            &"--out-dir",
            &out.0,
            &"--force",
            &"-v",
        ]);
        assert_eq!(verbose.code, Some(0), "{verbose}");
        assert!(
            verbose
                .out
                .contains("property Observation:Object:Name #0: not written (target format)"),
            "{verbose}"
        );
        assert!(
            verbose
                .out
                .contains("image 0: supplied U16, written U16, stored I16"),
            "{verbose}"
        );
        assert!(verbose.out.contains("residency: "), "{verbose}");

        let quiet = convert(&[
            &a,
            &"--to",
            &"fits",
            &"--out-dir",
            &out.0,
            &"--force",
            &"-q",
        ]);
        assert_eq!(quiet.code, Some(0), "{quiet}");
        assert_eq!(quiet.out, "1 converted, 0 skipped\n", "{quiet}");

        let fits = dir.put("c.fits", &fits_u16());
        let ran = convert(&[&fits, &"--to", &"xisf", &"--out-dir", &out.0]);
        assert!(
            !ran.out.contains("note:"),
            "only a run that reads XISF: {ran}"
        );
        assert!(ran.err.is_empty() && !ran.out.is_empty(), "{ran}");
        let refused = convert(&[&fits, &"--to", &"xisf", &"--out-dir", &out.0]);
        assert!(
            refused.err.contains("exists") && !refused.out.contains("exists"),
            "{refused}"
        );
    }
}
