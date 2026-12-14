//! A converter between FITS and XISF, and the proof that the pieces compose.
//!
//! ```text
//! cargo run --release --example convert -- FRAME... --to fits|xisf [options]
//! ```
//!
//! Each input goes through nine steps, and nothing is written until the first five have
//! decided everything that needs no pixel:
//!
//! 1. `Reader::open`, then a header pass: `document.push_header` for every position. A position
//!    the reader declines skips the whole input, and so does an input with no image.
//! 2. Every block-valued property, in either scope, is fetched one block at a time, so that one
//!    unreadable block leaves the rest carried. The plan reports the unreadable one.
//! 3. `options.plan(&document)`, with one options value built before the loop for every input.
//! 4. A refused plan skips the input; with `--strict`, so does any loss.
//! 5. The output path is resolved and checked: never the input, never an output this run
//!    already wrote, never an existing file unless `--force`.
//! 6. With `--dry-run`, stop: nothing has been created.
//! 7. A temporary file beside the output, created with `create_new`, goes to `plan.seekable`.
//! 8. A second reader, whose chunks go to `write_at`.
//! 9. `finish`, then a sync and a rename to the output name. `create` applies no temporary-file
//!    policy and `finish` flushes without syncing, so both are the tool's. On any failure after
//!    step 7 the temporary file is removed.
//!
//! Exit status: 0 when every input converted (or would, with `--dry-run`), 1 when an input was
//! skipped, 2 for a wrong command line, with nothing opened, and 3 when reading or writing
//! failed at the operating system, which stops the run. Reports go to standard output, refusals
//! and errors to standard error. What a frame says about itself is never printed: findings name
//! keywords and properties, and the counts say the rest.

use astroframe::{Bounds, BoundsUnavailable};
use astroframe::{
    Checksum, Codec, ColorSpace, Compression, Conformance, ConvertContext, Document, Effect, Error,
    Finding, Format, Header, Keyword, Property, PropertyType, Reader, SampleConverter,
    SampleFormat, SampleRange, SinkKind, Source, Subject, Supply, WriteOptions, WritePlan,
    WriteReport, Writer,
};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: convert FRAME... --to fits|xisf [options]    frames and options in any order; `--` ends options
  --out-dir DIR | -o, --output FILE   where outputs go (default: beside each input; -o: one input)
  --force | -n, --dry-run             replace an existing output | print each report, write nothing
  --codec zlib|lz4|zstd [--shuffle]   XISF: compress blocks, byte-shuffled first
  --checksum NAME                     XISF: sha-1, sha-256, sha-512, sha3-256 or sha3-512
  --bounds LO:HI                      XISF: the range for images whose header reports no usable one
  --rgb                               XISF: RGB for images of 3+ channels that state no colour space
  --map ID=KEYWORD                    FITS: write property ID as keyword KEYWORD (repeatable)
  --strict | --lenient                refuse any loss | write what the specification forbids
  --lossy float32|float64             XISF: samples the target cannot hold become physical values
  -q, --quiet | -v, --verbose | -h, --help
";

/// What the reader never surfaces from an XISF file, so no plan can report it (§ Format support
/// matrix of the write design). Printed once per run that reads XISF.
const XISF_NOT_SURFACED: &str = "\
note: an XISF reader never reports, so no conversion carries or reports: Thumbnail, ICCProfile,
  RGBWorkingSpace, Table, Structure, extension elements, unknown attributes and XML comments;
  a signature; root-level Property and FITSKeyword elements no image references, and FITSKeyword
  elements inside Metadata; the Reference structure (a shared element is written once per image);
  the second and later ColorFilterArray, Resolution and DisplayFunction of an image, and a
  DisplayFunction's name; how a block was stored; the spelling of anything parsed";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verbosity {
    Quiet,
    Normal,
    Verbose,
}

/// The command line, parsed and checked.
struct Args {
    frames: Vec<PathBuf>,
    to: Format,
    out_dir: Option<PathBuf>,
    output: Option<PathBuf>,
    force: bool,
    dry_run: bool,
    codec: Option<Codec>,
    shuffle: bool,
    checksum: Option<Checksum>,
    bounds: Option<SampleRange>,
    rgb: bool,
    map: Vec<(String, String)>,
    strict: bool,
    lenient: bool,
    lossy: Option<SampleFormat>,
    verbosity: Verbosity,
}

/// `Ok(None)` is `--help`.
fn parse(mut argv: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut to = None;
    let mut args = Args {
        frames: Vec::new(),
        to: Format::Fits,
        out_dir: None,
        output: None,
        force: false,
        dry_run: false,
        codec: None,
        shuffle: false,
        checksum: None,
        bounds: None,
        rgb: false,
        map: Vec::new(),
        strict: false,
        lenient: false,
        lossy: None,
        verbosity: Verbosity::Normal,
    };
    let (mut quiet, mut verbose) = (false, false);
    while let Some(arg) = argv.next() {
        if arg == "--" {
            args.frames.extend(argv.by_ref().map(PathBuf::from));
            break;
        }
        if !arg.starts_with('-') {
            args.frames.push(PathBuf::from(arg));
            continue;
        }
        if arg == "-" {
            return Err("standard input is not accepted: a frame is read twice".to_owned());
        }
        // `--name=value` and `--name value` are the same option.
        let (name, mut inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => {
                (name.to_owned(), Some(value.to_owned()))
            }
            _ => (arg.clone(), None),
        };
        let mut value = |what: &str| {
            inline
                .take()
                .or_else(|| argv.next())
                .ok_or_else(|| format!("{name} needs {what}"))
        };
        match name.as_str() {
            "-h" | "--help" => return Ok(None),
            "--to" => {
                to = Some(match value("a format")?.as_str() {
                    "fits" => Format::Fits,
                    "xisf" => Format::Xisf,
                    other => return Err(format!("--to {other}: expected fits or xisf")),
                })
            }
            "--out-dir" => args.out_dir = Some(PathBuf::from(value("a directory")?)),
            "-o" | "--output" => args.output = Some(PathBuf::from(value("a file")?)),
            "--force" => args.force = true,
            "-n" | "--dry-run" => args.dry_run = true,
            "--codec" => {
                args.codec = Some(match value("a codec")?.as_str() {
                    "zlib" => Codec::Zlib,
                    "lz4" => Codec::Lz4,
                    "zstd" => Codec::Zstd,
                    other => return Err(format!("--codec {other}: expected zlib, lz4 or zstd")),
                })
            }
            "--shuffle" => args.shuffle = true,
            "--checksum" => {
                let name = value("an algorithm")?;
                let all = [
                    Checksum::Sha1,
                    Checksum::Sha256,
                    Checksum::Sha512,
                    Checksum::Sha3_256,
                    Checksum::Sha3_512,
                ];
                args.checksum = Some(all.into_iter().find(|c| c.as_str() == name).ok_or_else(
                    || {
                        format!(
                            "--checksum {name}: expected sha-1, sha-256, sha-512, sha3-256 or \
                             sha3-512"
                        )
                    },
                )?);
            }
            "--bounds" => {
                let text = value("a range")?;
                let range = text
                    .split_once(':')
                    .and_then(|(lo, hi)| Some((lo.parse().ok()?, hi.parse().ok()?)))
                    .and_then(|(lo, hi)| SampleRange::new(lo, hi));
                args.bounds = Some(range.ok_or_else(|| {
                    format!("--bounds {text}: expected LO:HI, two numbers with LO below HI")
                })?);
            }
            "--rgb" => args.rgb = true,
            "--map" => {
                let text = value("ID=KEYWORD")?;
                match text.split_once('=') {
                    Some((id, keyword)) if !id.is_empty() && !keyword.is_empty() => {
                        args.map.push((id.to_owned(), keyword.to_owned()))
                    }
                    _ => return Err(format!("--map {text}: expected ID=KEYWORD")),
                }
            }
            "--strict" => args.strict = true,
            "--lenient" => args.lenient = true,
            "--lossy" => {
                args.lossy = Some(match value("a type")?.as_str() {
                    "float32" => SampleFormat::F32,
                    "float64" => SampleFormat::F64,
                    other => return Err(format!("--lossy {other}: expected float32 or float64")),
                })
            }
            "-q" | "--quiet" => quiet = true,
            "-v" | "--verbose" => verbose = true,
            _ => return Err(format!("unknown option {arg}")),
        }
        if inline.is_some() {
            return Err(format!("{name} takes no value"));
        }
    }

    args.to = to.ok_or("--to fits|xisf is required")?;
    args.verbosity = match (quiet, verbose) {
        (true, true) => return Err("--quiet and --verbose ask for opposite things".to_owned()),
        (true, false) => Verbosity::Quiet,
        (false, true) => Verbosity::Verbose,
        (false, false) => Verbosity::Normal,
    };
    if args.frames.is_empty() {
        return Err("no FRAME given".to_owned());
    }
    // A setting of the other format would refuse every plan; say so once, here.
    let (other, misplaced) = match args.to {
        Format::Fits => (
            "XISF",
            [
                ("--codec", args.codec.is_some()),
                ("--shuffle", args.shuffle),
                ("--checksum", args.checksum.is_some()),
                ("--bounds", args.bounds.is_some()),
                ("--rgb", args.rgb),
                ("--lossy", args.lossy.is_some()),
            ]
            .to_vec(),
        ),
        _ => ("FITS", vec![("--map", !args.map.is_empty())]),
    };
    if let Some((flag, _)) = misplaced.iter().find(|(_, given)| *given) {
        return Err(format!(
            "{flag} is an {other} setting, and the target is {}",
            args.to
        ));
    }
    if args.shuffle && args.codec.is_none() {
        return Err("--shuffle needs --codec".to_owned());
    }
    if args.strict && args.lossy.is_some() {
        return Err("--strict refuses any loss and --lossy asks for one".to_owned());
    }
    if let Some(output) = &args.output {
        if args.frames.len() != 1 {
            return Err(format!(
                "-o names one output, and {} frames were given",
                args.frames.len()
            ));
        }
        if args.out_dir.is_some() {
            return Err("-o and --out-dir both say where the output goes".to_owned());
        }
        // XISF §9.6: a monolithic file has the `.xisf` suffix.
        if args.to == Format::Xisf && output.extension().is_none_or(|e| e != "xisf") {
            return Err(format!(
                "-o {}: an XISF file is named *.xisf",
                output.display()
            ));
        }
    }
    // A frame is a path to a file; anything else is a wrong command line.
    if let Some(frame) = args.frames.iter().find(|f| !f.is_file()) {
        return Err(format!("{}: not a file", frame.display()));
    }
    Ok(Some(args))
}

/// The one options value every input is planned with.
fn options(args: &Args) -> WriteOptions {
    let mut options = WriteOptions::new(args.to);
    if args.lenient {
        options = options.with_conformance(Conformance::Lenient);
    }
    if let Some(codec) = args.codec {
        options = options.with_compression(Compression::new(codec).with_shuffle(args.shuffle));
    }
    if let Some(checksum) = args.checksum {
        options = options.with_checksum(checksum);
    }
    if args.rgb {
        options = options.with_metadata_converter("--rgb", rgb);
    }
    if !args.map.is_empty() {
        let map = args.map.clone();
        options = options.with_metadata_converter("--map", move |document, context| {
            map_properties(document, context, &map)
        });
    }
    match args.lossy {
        Some(SampleFormat::F32) => {
            options = options.with_sample_converter(SampleConverter::physical_f32().where_refused())
        }
        Some(_) => {
            options = options.with_sample_converter(SampleConverter::physical_f64().where_refused())
        }
        None => {}
    }
    options
}

/// `--rgb`: an image of three or more channels that states no colour space is RGB.
fn rgb(document: &mut Document, context: &ConvertContext) {
    if context.target() != Format::Xisf {
        return;
    }
    for image in document.images_mut() {
        if image.channels() >= 3 && image.color_space.is_none() {
            image.color_space = Some(ColorSpace::Rgb);
        }
    }
}

/// `--map`: a scalar property becomes a keyword of the same scope, and leaves the property
/// list. A property whose list already has that keyword, or whose value is not text a FITS
/// card holds, stays where it is, and the plan reports it.
fn map_properties(document: &mut Document, context: &ConvertContext, map: &[(String, String)]) {
    if context.target() != Format::Fits {
        return;
    }
    fn move_to_keywords(
        properties: &mut Vec<Property>,
        keywords: &mut Vec<Keyword>,
        map: &[(String, String)],
    ) {
        for (id, name) in map {
            if keywords.iter().any(|k| k.name() == name) {
                continue;
            }
            let Some(at) = properties.iter().position(|p| p.id() == id) else {
                continue;
            };
            let property = &properties[at];
            let Some(text) = property.value().as_str() else {
                continue;
            };
            let keyword = match property.property_type() {
                PropertyType::String | PropertyType::TimePoint => Keyword::string(name, text),
                PropertyType::Int8
                | PropertyType::UInt8
                | PropertyType::Int16
                | PropertyType::UInt16
                | PropertyType::Int32
                | PropertyType::UInt32
                | PropertyType::Int64
                | PropertyType::UInt64
                | PropertyType::Float32
                | PropertyType::Float64 => Keyword::literal(name, text),
                _ => continue,
            };
            let keyword = match property.comment() {
                Some(comment) => keyword.with_comment(comment),
                None => keyword,
            };
            properties.remove(at);
            keywords.push(keyword);
        }
    }
    let mut keywords = std::mem::take(document.keywords_mut());
    move_to_keywords(document.properties_mut(), &mut keywords, map);
    *document.keywords_mut() = keywords;
    for image in document.images_mut() {
        let mut keywords = std::mem::take(image.keywords_mut());
        move_to_keywords(image.properties_mut(), &mut keywords, map);
        *image.keywords_mut() = keywords;
    }
}

/// Why an input did not convert.
enum Stop {
    /// Skip this input, for this reason (exit 1).
    Skip(String),
    /// Stop the run (exit 3): the operating system failed, and the next input would too.
    Abort(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Stop {
        if error.is_io() {
            Stop::Abort(error)
        } else {
            Stop::Skip(error.to_string())
        }
    }
}

/// What a run has done so far.
#[derive(Default)]
struct Run {
    converted: usize,
    skipped: usize,
    /// Every output this run wrote, or would write, canonical.
    outputs: HashSet<PathBuf>,
    noted_xisf: bool,
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("convert: {message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let options = options(&args);
    let mut run = Run::default();
    let mut aborted = false;
    for frame in &args.frames {
        match convert(&args, &options, frame, &mut run) {
            Ok(()) => run.converted += 1,
            Err(Stop::Skip(reason)) => {
                run.skipped += 1;
                eprintln!("{}: skipped: {reason}", frame.display());
            }
            Err(Stop::Abort(error)) => {
                eprintln!("{}: stopping the run: {error}", frame.display());
                aborted = true;
                break;
            }
        }
    }
    let left = args.frames.len() - run.converted - run.skipped - usize::from(aborted);
    println!(
        "{} {}, {} skipped{}",
        run.converted,
        if args.dry_run {
            "would convert"
        } else {
            "converted"
        },
        run.skipped,
        if aborted {
            format!(", stopped with {left} not attempted")
        } else {
            String::new()
        }
    );
    if aborted {
        ExitCode::from(3)
    } else if run.skipped > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// The nine steps, for one input.
fn convert(args: &Args, options: &WriteOptions, path: &Path, run: &mut Run) -> Result<(), Stop> {
    let source = path.display();

    // 1. The header pass. A declined position skips the whole input: an output without one of
    // its images would claim to be the input in another format, with no finding to say not.
    let mut reader = Reader::open(path)?;
    if reader.format() == Format::Xisf && !run.noted_xisf && args.verbosity != Verbosity::Quiet {
        println!("{XISF_NOT_SURFACED}");
        run.noted_xisf = true;
    }
    let mut document = Document::new();
    let mut stated = 0;
    while reader.next_image()? {
        let position = document.images().len();
        let header = reader.current_header()?;
        if let Err(error) = document.push_header(&header) {
            return Err(match error.decline_class() {
                Some(_) => Stop::Skip(format!("position {position} is declined: {error}")),
                None => error.into(),
            });
        }
        if let Some(range) = args.bounds
            && wants_bounds(&header)
            && let Some(image) = document.images_mut().last_mut()
        {
            image.bounds = Some(range);
            stated += 1;
        }
    }
    if document.images().is_empty() {
        return Err(Stop::Skip("the input holds no image".to_owned()));
    }
    if stated > 0 && args.verbosity != Verbosity::Quiet {
        println!("{source}: --bounds stated on {stated} image(s)");
    }

    // 2. Block values, one fetch per block, so that every block that can be read is carried.
    fetch_blocks(&mut reader, document.properties_mut(), &source)?;
    for image in document.images_mut() {
        fetch_blocks(&mut reader, image.properties_mut(), &source)?;
    }
    drop(reader);

    // 3. The plan.
    let plan = options.plan(&document);
    if args.verbosity == Verbosity::Verbose {
        verbose(&source, &plan);
    }

    // 4. The verdict, read from the findings.
    if plan.is_refused() {
        print_findings(plan.report(), |f| f.effect() == Effect::Refused);
        return Err(Stop::Skip(format!(
            "the plan for {} is refused; {}",
            args.to,
            counts(plan.report())
        )));
    }
    let plan = if args.strict {
        let report = plan.report().clone();
        match plan.require_lossless() {
            Ok(plan) => plan,
            Err(_) => {
                print_findings(&report, is_loss);
                return Err(Stop::Skip(format!(
                    "--strict, and the conversion to {} loses metadata; {}",
                    args.to,
                    counts(&report)
                )));
            }
        }
    } else {
        plan
    };

    // 5. The output, checked by the rules before anything exists.
    let output = output(args, path, run).map_err(Stop::Skip)?;

    // 6. With --dry-run, every decision that needs no pixel has been made.
    if args.dry_run {
        if args.verbosity != Verbosity::Quiet {
            println!(
                "{source} -> {}: would convert; {}",
                output.display(),
                counts(plan.report())
            );
        }
        run.outputs.insert(output);
        return Ok(());
    }

    // 7. A temporary file beside the output, removed unless it becomes the output.
    let (temporary, file) = temporary(&output)?;
    let writer = plan.seekable(file)?;

    // 8. and 9. The pixels from a second reader, then a sync and the rename.
    let (file, report) = copy(Reader::open(path)?, writer).map_err(|error| match error {
        Error::InvalidRequest(_) => Stop::Skip(format!(
            "the input changed during the run (or this tool is wrong): {error}"
        )),
        other => other.into(),
    })?;
    file.sync_all().map_err(Error::from)?;
    drop(file);
    std::fs::rename(&temporary.0, &output).map_err(Error::from)?;
    temporary.keep();
    if args.verbosity != Verbosity::Quiet {
        println!(
            "{source} -> {}: converted, {} bytes; {}",
            output.display(),
            report.bytes_written().unwrap_or(0),
            counts(&report)
        );
    }
    run.outputs.insert(output);
    Ok(())
}

/// Whether `--bounds` states a range for this image: a float image with no usable range, or
/// any image whose declared range the reader could not use. A signed or scaled integer image
/// never stated one, and `--lossy` states the range of what it converts.
fn wants_bounds(header: &Header) -> bool {
    let float = matches!(
        header.sample_format(),
        Some(SampleFormat::F32 | SampleFormat::F64)
    );
    match header.bounds() {
        Bounds::Unavailable(BoundsUnavailable::InvalidDeclared) => true,
        Bounds::Unavailable(_) => float,
        _ => false,
    }
}

/// Replace every block description in `properties` with its bytes. A fetch refused with a skip
/// class leaves the description, and the plan reports the property as not written.
fn fetch_blocks<S: Source>(
    reader: &mut Reader<S>,
    properties: &mut [Property],
    source: &impl std::fmt::Display,
) -> Result<(), Stop> {
    for property in properties.iter_mut() {
        let Some(block) = property.value().as_block() else {
            continue;
        };
        match reader.read_property_block(block) {
            Ok(bytes) => *property = property.clone().with_bytes(bytes),
            Err(error) if error.decline_class().is_some() => {
                eprintln!(
                    "{source}: property {} is not carried: {error}",
                    property.id()
                )
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// The output path, or the rule it breaks.
fn output(args: &Args, input: &Path, run: &Run) -> Result<PathBuf, String> {
    let wanted = match &args.output {
        Some(output) => output.clone(),
        None => {
            let extension = match args.to {
                Format::Fits => "fits",
                _ => "xisf",
            };
            let stem = input.file_stem().ok_or("the input has no file name")?;
            let mut name = stem.to_owned();
            name.push(".");
            name.push(extension);
            match &args.out_dir {
                Some(dir) if !dir.is_dir() => {
                    return Err(format!("--out-dir {}: no such directory", dir.display()));
                }
                Some(dir) => dir.join(name),
                None => input.with_file_name(name),
            }
        }
    };
    // Canonical through its directory, since the output need not exist yet.
    let name = wanted.file_name().ok_or("the output has no file name")?;
    let dir = match wanted.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("the output directory {}: {e}", dir.display()))?;
    let output = dir.join(name);
    let same = input.canonicalize().is_ok_and(|input| input == output);
    if same {
        return Err(if args.output.is_none() && args.out_dir.is_none() {
            format!(
                "{} would be written over itself; give --out-dir to write it elsewhere",
                output.display()
            )
        } else {
            format!("{} would be written over itself", output.display())
        });
    }
    if run.outputs.contains(&output) {
        return Err(format!(
            "{} was written earlier in this run, and is never replaced",
            output.display()
        ));
    }
    if output.exists() && !args.force {
        return Err(format!("{} exists; --force replaces it", output.display()));
    }
    Ok(output)
}

/// A temporary file that is removed when dropped, unless it is kept.
struct Temporary(PathBuf);

impl Temporary {
    fn keep(self) {
        std::mem::forget(self);
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A file of a fresh name in the output's directory. `create_new` never opens a file that
/// exists, so the name is advanced past any that do.
fn temporary(output: &Path) -> Result<(Temporary, File), Error> {
    let name = output.file_name().unwrap_or_default().to_string_lossy();
    let mut attempt = 0u32;
    loop {
        let path = output.with_file_name(format!(
            ".{name}.convert-{}-{attempt}.tmp",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((Temporary(path), file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists && attempt < 100 => attempt += 1,
            Err(error) => return Err(error.into()),
        }
    }
}

/// Every image the header pass described, chunk by chunk. A position the second reader
/// declines, or one it walks past, is a file that is not the one the plan was made for.
fn copy<S: Source>(
    mut reader: Reader<S>,
    mut writer: Writer<File>,
) -> astroframe::Result<(File, WriteReport)> {
    while reader.next_image()? {
        if let Some(decline) = reader.current_header()?.decline_reason() {
            return Err(Error::InvalidRequest(format!(
                "a position the header pass read is declined: {}",
                decline.reason()
            )));
        }
        let mut chunks = reader.chunks();
        while let Some(chunk) = chunks.next_chunk()? {
            writer.write_at(chunk.range().start, chunk.samples())?;
        }
    }
    writer.finish()
}

fn is_loss(finding: &Finding) -> bool {
    matches!(finding.effect(), Effect::NotWritten | Effect::Altered)
        || (finding.effect() == Effect::Converted && finding.subject() == Subject::Samples)
}

/// The findings `which` selects, one line each, to standard error.
fn print_findings(report: &WriteReport, which: impl Fn(&Finding) -> bool) {
    for finding in report.findings().iter().filter(|f| which(f)) {
        eprintln!("  {finding}");
    }
}

/// The findings by effect.
fn counts(report: &WriteReport) -> String {
    let counted: Vec<String> = [
        (Effect::Refused, "refused"),
        (Effect::NotWritten, "not written"),
        (Effect::Altered, "altered"),
        (Effect::Converted, "converted"),
        (Effect::NonConforming, "non-conforming"),
        (Effect::Note, "note"),
    ]
    .into_iter()
    .filter_map(|(effect, name)| {
        let n = report
            .findings()
            .iter()
            .filter(|f| f.effect() == effect)
            .count();
        (n > 0).then(|| format!("{n} {name}"))
    })
    .collect();
    if counted.is_empty() {
        "no findings".to_owned()
    } else {
        format!("findings: {}", counted.join(", "))
    }
}

/// `--verbose`: every finding, a line per image and the residency.
fn verbose(source: &impl std::fmt::Display, plan: &WritePlan) {
    println!("{source}: plan for {}", plan.report().target());
    for finding in plan.report().findings() {
        println!("  {finding}");
    }
    for (index, image) in plan.report().images().iter().enumerate() {
        println!(
            "  image {index}: supplied {:?}, written {:?}, stored {:?}, scaled {}, \
             unsigned offset {}, compression {}, stored bytes {}",
            image.supplied_format(),
            image.written_format(),
            image.stored_format(),
            image.scaling().is_some(),
            image.unsigned_offset(),
            image.compression().map_or("none".to_owned(), |c| format!(
                "{} shuffle {}",
                c.codec.as_str(),
                c.shuffle
            )),
            image
                .stored_bytes()
                .map_or("unknown".to_owned(), |n| n.to_string()),
        );
    }
    let residency = plan.residency(SinkKind::Seekable, Supply::Runs);
    println!(
        "  residency: {residency:?}, at most {} bytes",
        residency.bytes()
    );
}
