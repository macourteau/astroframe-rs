//! `astroframe convert`: frames from FITS to XISF and back.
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
//! 5. The output path is resolved and checked: never an input of the run, never an output this
//!    run already wrote, never an existing file unless `--force`.
//! 6. With `--dry-run`, stop: nothing has been created.
//! 7. A temporary file beside the output, created with `create_new`, goes to `plan.seekable`.
//! 8. A second reader, whose chunks go to `write_at`.
//! 9. `finish`, then a sync and a rename to the output name. `create` applies no temporary-file
//!    policy and `finish` flushes without syncing, so both are the command's. On any failure after
//!    step 7 the temporary file is removed.
//!
//! Reports go to standard output, refusals and errors to standard error. Values are not
//! reported: findings name keywords and properties, and the counts say the rest. The one exception
//! is the reason an input is skipped or a property not carried, which can quote what is wrong.
//! Those names, and the library's errors, hold text from the frame, so both are printed through
//! [`Escaped`].

use crate::streams::{self, Unwritable};
use crate::text::{self, Escaped};
use crate::{Outcome, frames};
use astroframe::{Bounds, BoundsUnavailable};
use astroframe::{
    Checksum, Codec, ColorSpace, Compression, Conformance, ConvertContext, Document, Effect, Error,
    Finding, Format, Header, Keyword, Property, PropertyType, Reader, SampleConverter,
    SampleFormat, SampleRange, SinkKind, Source, Subject, Supply, WriteOptions, WritePlan,
    WriteReport, Writer,
};
use clap::builder::{PossibleValuesParser, TypedValueParser};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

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

/// Convert frames between FITS and XISF
///
/// Each output is named after its input, with the suffix of the target format, and is written
/// beside it. Every image of a frame is carried, with its keywords and properties, and each thing
/// the target format cannot hold is counted in the report. An input that cannot be converted is
/// skipped and the run goes on.
#[derive(clap::Args, Debug)]
#[command(after_help = "\
Exit status:
  0  every input was converted
  1  at least one input was skipped
  2  the command line is wrong, and nothing was opened
  3  the operating system failed, and the run stopped")]
// An option given twice takes its last value.
#[command(args_override_self = true)]
pub struct Args {
    /// Frames to convert
    #[arg(value_name = "FRAME", required = true)]
    frames: Vec<PathBuf>,

    /// Format to convert to
    #[arg(long, value_name = "FORMAT", required = true, value_parser = format())]
    to: Format,

    /// Put the outputs in this directory, which must exist
    #[arg(long, value_name = "DIR", allow_hyphen_values = true)]
    out_dir: Option<PathBuf>,

    /// Name the output of a single input
    #[arg(
        short,
        long,
        value_name = "FILE",
        allow_hyphen_values = true,
        conflicts_with = "out_dir"
    )]
    output: Option<PathBuf>,

    /// Replace outputs that exist, but never a frame given to this run
    #[arg(long)]
    force: bool,

    /// Print each report and write nothing
    #[arg(short = 'n', long)]
    dry_run: bool,

    /// XISF: compress data blocks
    #[arg(long, value_name = "CODEC", value_parser = codec())]
    codec: Option<Codec>,

    /// XISF: shuffle bytes before compressing them, which usually helps
    #[arg(long, requires = "codec")]
    shuffle: bool,

    /// XISF: store a checksum of each data block
    #[arg(long, value_name = "NAME", value_parser = checksum())]
    checksum: Option<Checksum>,

    /// XISF: range of the images that state no usable one, as two numbers
    #[arg(long, value_name = "LO:HI", allow_hyphen_values = true, value_parser = bounds)]
    bounds: Option<SampleRange>,

    /// XISF: mark images of three or more channels that state no colour space as RGB
    #[arg(long)]
    rgb: bool,

    /// FITS: write the property ID as the keyword KEYWORD (repeatable)
    #[arg(long, value_name = "ID=KEYWORD", allow_hyphen_values = true, value_parser = mapping)]
    map: Vec<(String, String)>,

    /// Skip an input that would lose anything
    #[arg(long)]
    strict: bool,

    /// Write items the format's specification forbids
    #[arg(long)]
    lenient: bool,

    /// XISF: convert samples the format cannot hold to physical values of this type
    #[arg(long, value_name = "TYPE", conflicts_with = "strict", value_parser = lossy())]
    lossy: Option<SampleFormat>,

    /// Print only the counts and the errors
    #[arg(short, long, conflicts_with = "verbose")]
    quiet: bool,

    /// Print every finding, the layout of each image and the memory used
    #[arg(short, long)]
    verbose: bool,
}

/// A parser of these names, each standing for the value beside it.
fn named<T: Clone + Send + Sync + 'static>(
    values: &[(&'static str, T)],
) -> impl TypedValueParser<Value = T> + use<T> {
    let names = PossibleValuesParser::new(values.iter().map(|(name, _)| *name));
    let values = values.to_vec();
    names.try_map(move |given| {
        let found = values.iter().find(|(name, _)| *name == given);
        found.map(|(_, value)| value.clone()).ok_or("unknown value")
    })
}

fn format() -> impl TypedValueParser<Value = Format> {
    named(&[("fits", Format::Fits), ("xisf", Format::Xisf)])
}

fn codec() -> impl TypedValueParser<Value = Codec> {
    named(&[Codec::Zlib, Codec::Lz4, Codec::Zstd].map(|c| (c.as_str(), c)))
}

fn checksum() -> impl TypedValueParser<Value = Checksum> {
    let all = [
        Checksum::Sha1,
        Checksum::Sha256,
        Checksum::Sha512,
        Checksum::Sha3_256,
        Checksum::Sha3_512,
    ];
    named(&all.map(|c| (c.as_str(), c)))
}

fn lossy() -> impl TypedValueParser<Value = SampleFormat> {
    named(&[
        ("float32", SampleFormat::F32),
        ("float64", SampleFormat::F64),
    ])
}

fn bounds(text: &str) -> Result<SampleRange, &'static str> {
    text.split_once(':')
        .and_then(|(lo, hi)| SampleRange::new(lo.parse().ok()?, hi.parse().ok()?))
        .ok_or("expected two numbers with LO below HI")
}

fn mapping(text: &str) -> Result<(String, String), &'static str> {
    match text.split_once('=') {
        Some((id, keyword)) if !id.is_empty() && !keyword.is_empty() => {
            Ok((id.to_owned(), keyword.to_owned()))
        }
        _ => Err("expected a property and a keyword"),
    }
}

impl Args {
    fn verbosity(&self) -> Verbosity {
        match (self.quiet, self.verbose) {
            (true, _) => Verbosity::Quiet,
            (_, true) => Verbosity::Verbose,
            _ => Verbosity::Normal,
        }
    }

    /// The rules the argument definitions cannot state, and the frames resolved to files.
    fn check(mut self) -> Result<Args, String> {
        // A setting of the other format would refuse every plan; say so once, here.
        let (other, misplaced): (_, &[_]) = match self.to {
            Format::Fits => (
                "XISF",
                &[
                    ("--codec", self.codec.is_some()),
                    ("--checksum", self.checksum.is_some()),
                    ("--bounds", self.bounds.is_some()),
                    ("--rgb", self.rgb),
                    ("--lossy", self.lossy.is_some()),
                ],
            ),
            _ => ("FITS", &[("--map", !self.map.is_empty())]),
        };
        if let Some((flag, _)) = misplaced.iter().find(|(_, given)| *given) {
            return Err(format!(
                "{flag} is an {other} setting, and the target is {}",
                self.to
            ));
        }
        self.frames = frames::resolve(self.frames)?;
        if let Some(output) = &self.output {
            if self.frames.len() != 1 {
                return Err(format!(
                    "-o names one output, and {} frames were given",
                    self.frames.len()
                ));
            }
            // XISF §9.6: a monolithic file has the `.xisf` suffix.
            if self.to == Format::Xisf && output.extension().is_none_or(|e| e != "xisf") {
                return Err(format!(
                    "-o {}: an XISF file is named *.xisf",
                    output.display()
                ));
            }
        }
        Ok(self)
    }
}

/// The one options value every input is planned with.
fn options(args: &Args) -> WriteOptions {
    let mut options = WriteOptions::new(args.to)
        .with_creator_application(concat!("astroframe-cli ", env!("CARGO_PKG_VERSION")));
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
    Abort(String),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Stop {
        if error.is_io() {
            Stop::Abort(error.to_string())
        } else {
            Stop::Skip(error.to_string())
        }
    }
}

impl From<Unwritable> for Stop {
    fn from(error: Unwritable) -> Stop {
        Stop::Abort(error.to_string())
    }
}

/// What a run has done so far.
#[derive(Default)]
struct Run {
    /// Every frame given, canonical.
    inputs: HashSet<PathBuf>,
    converted: usize,
    skipped: usize,
    /// Every output this run wrote, or would write, canonical.
    outputs: HashSet<PathBuf>,
    noted_xisf: bool,
}

/// Convert every frame, or say what is wrong with the command line.
pub fn run(args: Args) -> Result<Outcome, String> {
    let args = args.check()?;
    let options = options(&args);
    let mut run = Run {
        inputs: args
            .frames
            .iter()
            .filter_map(|frame| frame.canonicalize().ok())
            .collect(),
        ..Run::default()
    };
    let mut aborted = false;
    for frame in &args.frames {
        match convert(&args, &options, frame, &mut run) {
            Ok(()) => run.converted += 1,
            Err(Stop::Skip(reason)) => {
                run.skipped += 1;
                streams::err(format_args!(
                    "{}: skipped: {}",
                    text::path(frame),
                    Escaped(reason)
                ));
            }
            Err(Stop::Abort(error)) => {
                streams::err(format_args!(
                    "{}: stopping the run: {}",
                    text::path(frame),
                    Escaped(error)
                ));
                aborted = true;
                break;
            }
        }
    }
    let left = args.frames.len() - run.converted - run.skipped - usize::from(aborted);
    let counts = streams::out(format_args!(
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
    ));
    if let Err(error) = counts
        && !aborted
    {
        streams::err(format_args!("stopping the run: {error}"));
        aborted = true;
    }
    Ok(if aborted {
        Outcome::Stopped
    } else if run.skipped > 0 {
        Outcome::Skipped
    } else {
        Outcome::Done
    })
}

/// The nine steps, for one input.
fn convert(args: &Args, options: &WriteOptions, path: &Path, run: &mut Run) -> Result<(), Stop> {
    let source = text::path(path);

    // 1. The header pass. A declined position skips the whole input: an output without one of
    // its images would claim to be the input in another format, with no finding to say not.
    let mut reader = Reader::open(path)?;
    if reader.format() == Format::Xisf && !run.noted_xisf && args.verbosity() != Verbosity::Quiet {
        streams::out(format_args!("{XISF_NOT_SURFACED}"))?;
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
    if stated > 0 && args.verbosity() != Verbosity::Quiet {
        streams::out(format_args!(
            "{source}: --bounds stated on {stated} image(s)"
        ))?;
    }

    // 2. Block values, one fetch per block, so that every block that can be read is carried.
    fetch_blocks(&mut reader, document.properties_mut(), &source)?;
    for image in document.images_mut() {
        fetch_blocks(&mut reader, image.properties_mut(), &source)?;
    }
    drop(reader);

    // 3. The plan.
    let plan = options.plan(&document);
    if args.verbosity() == Verbosity::Verbose {
        verbose(&source, &plan)?;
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
        if args.verbosity() != Verbosity::Quiet {
            streams::out(format_args!(
                "{source} -> {}: would convert; {}",
                text::path(&output),
                counts(plan.report())
            ))?;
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
    if args.verbosity() != Verbosity::Quiet {
        streams::out(format_args!(
            "{source} -> {}: converted, {} bytes; {}",
            text::path(&output),
            report.bytes_written().unwrap_or(0),
            counts(&report)
        ))?;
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
                streams::err(format_args!(
                    "{source}: property {} is not carried: {}",
                    Escaped(property.id()),
                    Escaped(error)
                ));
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
    // The file that has this name, if any, which a link or another case can spell differently.
    let existing = output.canonicalize().unwrap_or_else(|_| output.clone());
    if input.canonicalize().is_ok_and(|input| input == existing) {
        return Err(if args.output.is_none() && args.out_dir.is_none() {
            format!(
                "{} would be written over itself; give --out-dir to write it elsewhere",
                text::path(&output)
            )
        } else {
            format!("{} would be written over itself", text::path(&output))
        });
    }
    if run.inputs.contains(&existing) {
        return Err(format!(
            "{} is an input of this run, and is never replaced; give --out-dir to write elsewhere",
            text::path(&output)
        ));
    }
    if run.outputs.contains(&existing) {
        return Err(format!(
            "{} was written earlier in this run, and is never replaced",
            text::path(&output)
        ));
    }
    if output.exists() && !args.force {
        return Err(format!(
            "{} exists; --force replaces it",
            text::path(&output)
        ));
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
    let mut attempt = 0u32;
    loop {
        let mut name = OsString::from(".");
        name.push(output.file_name().unwrap_or_default());
        name.push(format!(".convert-{}-{attempt}.tmp", std::process::id()));
        let path = output.with_file_name(name);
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
        streams::err(format_args!("  {}", Escaped(finding)));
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
fn verbose(source: &impl std::fmt::Display, plan: &WritePlan) -> Result<(), Unwritable> {
    streams::out(format_args!(
        "{source}: plan for {}",
        plan.report().target()
    ))?;
    for finding in plan.report().findings() {
        streams::out(format_args!("  {}", Escaped(finding)))?;
    }
    for (index, image) in plan.report().images().iter().enumerate() {
        streams::out(format_args!(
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
        ))?;
    }
    let residency = plan.residency(SinkKind::Seekable, Supply::Runs);
    streams::out(format_args!(
        "  residency: {residency:?}, at most {} bytes",
        residency.bytes()
    ))?;
    Ok(())
}
