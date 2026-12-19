//! `astroframe convert`, run as a user runs it: the real binary over frames built byte by byte in
//! this file, graded by its exit status, its two streams and the files it leaves.

mod support;

use astroframe::{Bounds, ColorSpace, PropertyValue, Reader, SampleFormat, Samples};
use common::roundtrip::{Native, assert_crossed_samples, assert_same_samples};
use common::{Hdu, file};
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use support::*;
use xisf::{PropertyBlock, Stored, Unit, le_u16};

/// One options value serves every input: it is built once, before the loop, and each input is
/// planned with it. The temporary file is created with `create_new` and handed to `seekable`,
/// a second reader supplies the pixels, and the file is synced before it is renamed.
#[test]
fn the_command_plans_with_one_options_value_and_syncs_before_the_rename() {
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/convert.rs"))
        .expect("the source");
    let at = |call: &str| {
        let hits: Vec<usize> = source.match_indices(call).map(|(i, _)| i).collect();
        assert_eq!(hits.len(), 1, "`{call}` appears {} times", hits.len());
        hits[0]
    };
    let main = at("pub fn run(");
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
    at("let path = output.with_file_name(name);");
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

fn convert(args: &[&dyn AsRef<OsStr>]) -> Ran {
    convert_in(Path::new(env!("CARGO_TARGET_TMPDIR")), args)
}

/// A run in `dir`, so that a frame can be named by a relative path.
fn convert_in(dir: &Path, args: &[&dyn AsRef<OsStr>]) -> Ran {
    astroframe()
        .current_dir(dir)
        .arg("convert")
        .args(args)
        .output()
        .expect("runs")
        .into()
}

// ---------------------------------------------------------------- frames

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

/// `--help` names every option and exits 0; a wrong command line exits 2 and opens nothing; no
/// flag drops an image or verifies an output.
#[test]
fn a_wrong_command_line_exits_2_with_nothing_written() {
    let dir = Dir::new("usage");
    let frame = dir.put("a.fits", &fits_u16());
    let help = convert(&[&"--help"]);
    assert_eq!(help.code, Some(0), "{help}");
    for flag in [
        "--to <FORMAT>",
        "--out-dir <DIR>",
        "-o, --output <FILE>",
        "--force",
        "-n, --dry-run",
        "--codec <CODEC>",
        "[possible values: zlib, lz4, zstd]",
        "--shuffle",
        "--checksum <NAME>",
        "--bounds <LO:HI>",
        "--rgb",
        "--map <ID=KEYWORD>",
        "--strict",
        "--lenient",
        "--lossy <TYPE>",
        "[possible values: float32, float64]",
        "-q, --quiet",
        "-v, --verbose",
        "-h, --help",
    ] {
        assert!(help.out.contains(flag), "{flag}: {help}");
    }
    assert!(
        !help.out.contains("--verify") && !help.out.contains("--skip"),
        "{help}"
    );
    let two = dir.put("b.fits", &fits_u16());
    let wrong: [&[&dyn AsRef<OsStr>]; 25] = [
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
        &[&frame, &"--to", &"xisf", &"--shuffle"],
        &[&frame, &"--to", &"xisf", &"--quiet", &"--verbose"],
        &[&frame, &"--to", &"xisf", &"--lossy", &"int16"],
        &[&frame, &"--to", &"xisf", &"--codec", &"lz4hc"],
        &[&frame, &"--to", &"fits", &"--map", &"=B"],
        &[&frame, &"--to", &"fits", &"--map", &"A="],
        &[
            &frame,
            &"--to",
            &"xisf",
            &"--out-dir",
            &dir.0,
            &"-o",
            &dir.join("c.xisf"),
        ],
    ];
    for args in wrong {
        let ran = convert(args);
        assert_eq!(ran.code, Some(2), "{ran}");
        assert!(ran.out.is_empty() && !ran.err.is_empty(), "{ran}");
    }
    assert_eq!(dir.names(), ["a.fits", "b.fits"], "nothing was written");
}

/// No subcommand is a wrong command line, and `--version` names the command's version and the
/// version of the library it is linked with.
#[test]
fn the_command_says_its_version_and_the_librarys() {
    let bare: Ran = astroframe().output().expect("runs").into();
    assert_eq!(bare.code, Some(2), "{bare}");
    assert!(bare.out.is_empty(), "{bare}");
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.toml"))
        .expect("the library's manifest");
    let library = manifest
        .lines()
        .find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("a version");
    for flag in ["--version", "-V"] {
        let ran: Ran = astroframe().arg(flag).output().expect("runs").into();
        assert_eq!(ran.code, Some(0), "{ran}");
        let want = format!(
            "astroframe {} (library {library})\n",
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(ran.out, want, "{ran}");
    }
}

/// `--name=value` is `--name value`; an option given twice takes its last value, except `--map`,
/// which collects; and a value may start with a hyphen, as a negative range does.
#[test]
fn an_option_takes_its_value_in_every_form() {
    let dir = Dir::new("forms");
    dir.put("f.fits", &fits_f32());
    let ran = convert_in(
        &dir.0,
        &[
            &"f.fits",
            &"--to=fits",
            &"--to=xisf",
            &"--bounds",
            &"0:1",
            &"--bounds",
            &"-1:1",
            &"-q",
            &"-q",
            &"-o",
            &"-f.xisf",
        ],
    );
    assert_eq!(ran.code, Some(0), "{ran}");
    match header(&dir.join("-f.xisf")).bounds() {
        Bounds::Declared(range) => assert_eq!((range.lo(), range.hi()), (-1.0, 1.0)),
        other => panic!("{other:?}"),
    }

    let both = format!(r#"{OBJECT}<Property id="A:B" type="String" value="c"/>"#);
    dir.put("o.xisf", &xisf_u16(&both, &[]));
    let ran = convert_in(
        &dir.0,
        &[
            &"o.xisf",
            &"--to",
            &"fits",
            &"--map",
            &"Observation:Object:Name=OBJECT",
            &"--map=A:B=AB",
            &"--strict",
        ],
    );
    assert_eq!(ran.code, Some(0), "{ran}");
    let written = header(&dir.join("o.fits"));
    for name in ["OBJECT", "AB"] {
        assert!(
            written.keywords().iter().any(|k| k.name() == name),
            "{name}"
        );
    }
}

// ---------------------------------------------------------------- names

/// A name that is not UTF-8 converts, and the output keeps its bytes. Some file systems have no
/// such names (APFS is one), and there only an input that does not exist can be tried.
#[cfg(unix)]
#[test]
fn a_name_that_is_not_utf_8_is_a_name() {
    use std::os::unix::ffi::OsStrExt;
    let dir = Dir::new("bytes");
    let name = |suffix: &[u8]| {
        dir.0
            .join(OsStr::from_bytes(&[b"caf\xe9.", suffix].concat()))
    };
    let missing = convert(&[&name(b"fits"), &"--to", &"xisf"]);
    assert_eq!(missing.code, Some(2), "{missing}");
    assert!(missing.err.contains("not a file"), "{missing}");

    if let Err(error) = std::fs::write(name(b"fits"), fits_u16()) {
        if !cfg!(target_os = "macos") {
            panic!("{error}");
        }
        eprintln!("skipping: this file system has no such names: {error}");
        return;
    }
    let ran = convert(&[&name(b"fits"), &"--to", &"xisf"]);
    assert_eq!(ran.code, Some(0), "{ran}");
    same(&name(b"xisf"), &name(b"fits"), "beside");
    let ran = convert(&[&name(b"xisf"), &"--to", &"fits", &"-o", &name(b"out")]);
    assert_eq!(ran.code, Some(0), "{ran}");
    same(&name(b"out"), &name(b"fits"), "-o");
}

/// Neither `cmd` nor PowerShell expands a wildcard, so the command does. A pattern that matches
/// nothing is a frame that does not exist.
#[cfg(windows)]
#[test]
fn wildcards_expand_in_cmd_and_in_powershell() {
    use std::os::windows::process::CommandExt;
    let exe = env!("CARGO_BIN_EXE_astroframe");
    let dir = Dir::new("wild cards");
    for name in ["b.fits", "a.FITS", "[c].fits", "d.fit"] {
        dir.put(name, &fits_u16());
    }
    let in_cmd = |line: &str| -> Ran {
        let mut shell = Command::new("cmd");
        // `/S` with the outer quotes passes the rest of the line through as it is.
        shell.raw_arg(format!(r#"/D /S /C ""{exe}" convert {line}""#));
        shell.current_dir(&dir.0).output().expect("runs").into()
    };
    let in_powershell = |line: &str| -> Ran {
        let mut shell = Command::new("powershell");
        shell.args(["-NoProfile", "-NonInteractive", "-Command"]);
        shell.arg(format!("& '{exe}' convert {line}; exit $LASTEXITCODE"));
        shell.current_dir(&dir.0).output().expect("runs").into()
    };
    let check = |shell: &str, run: &dyn Fn(&str) -> Ran| {
        let out = Dir::new(&format!("wild_{shell}"));
        let to = format!("--to xisf --force --out-dir \"{}\"", out.0.display());
        let ran = run(&format!("*.fits {to}"));
        assert_eq!(ran.code, Some(0), "{shell}: {ran}");
        assert_eq!(out.names(), ["[c].xisf", "a.xisf", "b.xisf"], "{shell}");
        // A quoted pattern under a directory whose name has a space.
        let ran = run(&format!("\"{}\\?.fit\" {to}", dir.0.display()));
        assert_eq!(ran.code, Some(0), "{shell}: {ran}");
        assert!(out.names().contains(&"d.xisf".to_owned()), "{shell}: {ran}");
        let ran = run(&format!("*.none {to}"));
        assert_eq!(ran.code, Some(2), "{shell}: {ran}");
        assert!(ran.err.contains("*.none"), "{shell}: {ran}");
    };
    check("cmd", &in_cmd);
    check("powershell", &in_powershell);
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

/// An output that is also an input of the run is never written, `--force` or not, whichever of the
/// two comes first and however the file is named.
#[test]
fn an_input_of_the_run_is_never_replaced() {
    let dir = Dir::new("inputs");
    let fits = dir.put("b.fits", &fits_u16());
    let other = dir.put("a.fits", &fits_i16());
    let xisf = dir.join("b.xisf");
    let made = convert(&[
        &other, &"--to", &"xisf", &"--lossy", &"float32", &"-o", &xisf,
    ]);
    assert_eq!(made.code, Some(0), "{made}");
    let before = std::fs::read(&xisf).expect("the input");
    let out = Dir::new("inputs_out");

    for frames in [[&fits, &xisf], [&xisf, &fits]] {
        for force in [&["--force"][..], &[], &["--force", "--dry-run"]] {
            let mut args: Vec<&dyn AsRef<OsStr>> = vec![&frames[0], &frames[1], &"--to", &"xisf"];
            args.extend(force.iter().map(|f| f as &dyn AsRef<OsStr>));
            let ran = convert(&args);
            assert_eq!(ran.code, Some(1), "{ran}");
            assert!(ran.err.contains("is an input of this run"), "{ran}");
            assert_eq!(std::fs::read(&xisf).expect("kept"), before, "{ran}");
        }
    }

    // Where the file system ignores case, another spelling is the same file.
    let upper = dir.join("B.FITS");
    if upper.exists() {
        let ran = convert(&[&upper, &"--to", &"fits", &"--force"]);
        assert_eq!(ran.code, Some(1), "{ran}");
        assert!(ran.err.contains("written over itself"), "{ran}");
        let ran = convert(&[&fits, &dir.join("B.XISF"), &"--to", &"xisf", &"--force"]);
        assert!(ran.err.contains("is an input of this run"), "{ran}");
        assert_eq!(std::fs::read(&xisf).expect("kept"), before, "{ran}");
    }

    // Through a link, the input is the file the link names.
    #[cfg(unix)]
    {
        let link = dir.join("c.xisf");
        std::os::unix::fs::symlink(&xisf, &link).expect("links");
        let same_name = dir.put("c.fits", &fits_u16());
        let ran = convert(&[&same_name, &link, &"--to", &"xisf", &"--force"]);
        assert!(ran.err.contains("is an input of this run"), "{ran}");
        assert!(link.is_symlink(), "{ran}");
    }

    let elsewhere = convert(&[&fits, &"--to", &"xisf", &"--out-dir", &out.0, &"--force"]);
    assert_eq!(elsewhere.code, Some(0), "{elsewhere}");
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
    if cfg!(feature = "zstd") {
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

/// A file replaced between the two passes is found out by the writer, and the command says
/// the input changed. It is held between its passes by a full pipe: `--verbose`
/// prints a finding per property, after the header pass and before the second open, more
/// than a pipe buffers, and the file is replaced while the command waits on its standard
/// output.
#[cfg(unix)]
#[test]
fn an_input_changed_between_the_passes_is_skipped_as_changed() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    let dir = Dir::new("changed");
    let out = Dir::new("changed_out");
    let properties: String = (0..4000)
        .map(|i| format!(r#"<Property id="Filler:P{i:04}" type="String" value="x"/>"#))
        .collect();
    let frame = dir.put("in.xisf", &xisf_u16(&properties, &[]));
    let other = Unit::new().image_u16(2, 2, 1, &[1, 2, 3, 4]).build();
    let replacement = dir.put("other.xisf", &other);

    let mut child = astroframe()
        .arg("convert")
        .args([
            frame.as_os_str(),
            OsStr::new("--to"),
            OsStr::new("fits"),
            OsStr::new("-v"),
        ])
        .arg("--out-dir")
        .arg(&out.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("runs");
    // Standard error is drained beside, so that only a full standard output holds the command.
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
        std::fs::set_permissions(&out.0, std::fs::Permissions::from_mode(0o755)).expect("chmod");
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
            shown(&out.0.canonicalize().expect("exists").join("a.fits"))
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

/// An XISF file names this command and its version as the application that created it.
#[test]
fn an_xisf_file_names_the_command_that_created_it() {
    let dir = Dir::new("creator");
    let frame = dir.put("a.fits", &fits_u16());
    assert_eq!(convert(&[&frame, &"--to", &"xisf"]).code, Some(0));
    let written = header(&dir.join("a.xisf"));
    let creator = written
        .properties()
        .iter()
        .find(|p| p.id() == "XISF:CreatorApplication")
        .expect("the property");
    assert_eq!(
        creator.value().as_str(),
        Some(concat!("astroframe-cli ", env!("CARGO_PKG_VERSION")))
    );
}

/// Control characters in what a frame says are escaped wherever they are printed: in a finding,
/// in the reason a block is not carried and in the reason an input is skipped.
#[test]
fn a_frame_cannot_send_control_characters_to_the_terminal() {
    let dir = Dir::new("control");
    let bad = PropertyBlock::new(
        "id=\"a:\u{9b}31m\" type=\"UI8Vector\" length=\"3\" \
         checksum=\"sha-1:0000000000000000000000000000000000000000\"",
        &[4, 5, 6],
        Stored::Attachment,
    );
    let frame = dir.put("p.xisf", &xisf_u16("", &[bad]));
    let skipped = dir.put(
        "s.xisf",
        &Unit::new()
            .attached(
                "<Image geometry=\"4:3:1\" sampleFormat=\"UInt\u{9b}16\" {loc}/>",
                le_u16(&ramp()),
            )
            .build(),
    );
    let ran = convert(&[&frame, &skipped, &"--to", &"fits", &"-v"]);
    assert_eq!(ran.code, Some(1), "{ran}");
    assert!(
        ran.err.contains(r"property a:\u{9b}31m is not carried"),
        "{ran}"
    );
    assert!(ran.out.contains(r"property a:\u{9b}31m #0"), "{ran}");
    assert!(ran.err.contains("s.xisf: skipped"), "{ran}");
    let printed = format!("{}{}", ran.out, ran.err);
    assert!(
        !printed.contains(|c: char| c.is_control() && c != '\n'),
        "{printed:?}"
    );
}

// ---------------------------------------------------------------- closed streams

/// `astroframe convert` with these arguments, not yet run.
fn converting(args: &[&dyn AsRef<OsStr>]) -> Command {
    let mut command = astroframe();
    command.arg("convert").args(args);
    command
}

/// A standard output that cannot be written stops the run with 3: before a file is created when
/// the report comes first, and after the rename when it comes last. Either way there is no
/// temporary file and no output that is not whole.
#[test]
fn a_closed_standard_output_stops_the_run() {
    let dir = Dir::new("closed_out");
    let out = Dir::new("closed_out_to");
    let a = dir.put("a.fits", &fits_u16());
    let b = dir.put("b.fits", &fits_u16());
    let stops = |flags: &[&dyn AsRef<OsStr>]| {
        let mut args: Vec<&dyn AsRef<OsStr>> = vec![&a, &b, &"--to", &"xisf", &"--out-dir", &out.0];
        args.extend(flags);
        let ran = with_closed_stdout(converting(&args));
        assert_eq!(ran.code, Some(3), "{ran}");
        assert!(
            ran.err.contains("stopping the run: standard output: "),
            "{ran}"
        );
        assert_eq!(ran.err.lines().count(), 1, "said once: {ran}");
        out.names()
    };
    assert!(stops(&[&"-n"]).is_empty());
    assert!(stops(&[&"-v", &"-n"]).is_empty());
    assert!(stops(&[&"-v"]).is_empty(), "the plan is printed first");
    assert_eq!(
        stops(&[]),
        ["a.xisf"],
        "the input after it is not attempted"
    );
    same(&out.join("a.xisf"), &a, "whole");
    assert_eq!(
        stops(&[&"-q", &"--force"]),
        ["a.xisf", "b.xisf"],
        "only the counts are printed"
    );
    same(&out.join("b.xisf"), &b, "whole");

    for flag in ["--version", "--help"] {
        let mut command = astroframe();
        command.arg(flag);
        let ran = with_closed_stdout(command);
        assert_eq!(ran.code, Some(3), "{flag}: {ran}");
        assert!(ran.err.contains("standard output: "), "{flag}: {ran}");
    }
}

/// A standard error that cannot be written changes nothing: the run goes on and its status says
/// what happened.
#[test]
fn a_closed_standard_error_changes_nothing() {
    let dir = Dir::new("closed_err");
    let noise = dir.put("noise.fits", &[0x55; 2880]);
    let good = dir.put("good.fits", &fits_u16());
    let ran = with_closed_stderr(converting(&[&noise, &good, &"--to", &"xisf"]));
    assert_eq!(ran.code, Some(1), "{ran}");
    assert!(ran.out.ends_with("1 converted, 1 skipped\n"), "{ran}");
    let ran = with_closed_stderr(converting(&[&good, &"--to", &"fits", &"--rgb"]));
    assert_eq!(ran.code, Some(2), "{ran}");
}
