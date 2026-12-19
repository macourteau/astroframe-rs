//! `astroframe info`: what each frame holds, from its headers alone.
//!
//! [`read`] walks a frame and keeps its headers, whose texts are shared, not copied. [`Image`] is
//! what is said about one of them, and both the text and the JSON are written from it, straight to
//! standard output: a small header can refer to one large value thousands of times.
//!
//! A value appears only under `--metadata`. That covers the library's reasons, which quote the
//! text they object to: [`withhold`] takes it out. Text goes through [`Escaped`], and
//! [`Json`] does the same for what JSON itself leaves as it is.
//!
//! The JSON is documented in the README, field by field, and scripts depend on it: a field may be
//! added, and none renamed, removed or given another meaning. Every field is always there, `null`
//! when there is nothing to say.

use crate::streams::{self, Unwritable};
use crate::text::{self, Escaped};
use crate::{Outcome, frames};
use astroframe::{
    BlockDimensions, Bounds, BoundsUnavailable, ByteOrder, DeclineClass, Error, Header,
    KeywordOrigin, PropertyScope, PropertyUnavailable, PropertyValue, Reader, SampleFormat,
    ValueKind,
};
use serde::{Serialize, Serializer};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The version of the JSON document. It changes with a breaking change to the document.
const FORMAT_VERSION: u32 = 1;

/// Show what frames hold, without reading their pixels
///
/// For each image of a frame: its geometry, sample type, range, colour and storage, and how many
/// keywords and properties it has, or why it cannot be read. Values from the frame, which can
/// include where it was taken, are printed only with --metadata.
#[derive(clap::Args, Debug)]
#[command(after_help = "\
Exit status:
  0  every image of every input can be read
  1  at least one input or image was declined
  2  the command line is wrong, and nothing was opened
  3  the operating system failed, and the run stopped")]
#[command(args_override_self = true)]
pub struct Args {
    /// Frames to describe
    #[arg(value_name = "FRAME", required = true)]
    frames: Vec<PathBuf>,

    /// Print every keyword and property, with its value
    #[arg(long)]
    metadata: bool,

    /// Print one JSON document
    #[arg(long)]
    json: bool,
}

/// Describe every frame, or say what is wrong with the command line.
pub fn run(args: Args) -> Result<Outcome, String> {
    let frames = frames::resolve(args.frames)?;
    let described = if args.json {
        json(&frames, args.metadata)
    } else {
        text(&frames, args.metadata)
    };
    Ok(described.unwrap_or_else(|error| {
        streams::err(format_args!("stopping the run: {error}"));
        Outcome::Stopped
    }))
}

// ---------------------------------------------------------------- what a frame holds

/// One input: the headers of its images, and why there are no more of them.
struct Input<'a> {
    path: &'a Path,
    format: Option<astroframe::Format>,
    headers: Vec<Header>,
    error: Option<Failure>,
}

/// Why an input or an image is not read.
#[derive(Serialize)]
struct Failure {
    class: &'static str,
    reason: String,
}

/// The operating system failed, which stops the run.
const IO: &str = "io";
/// The run stopped before this input.
const NOT_READ: &str = "not_read";

impl Failure {
    /// Of a declined image, or an input that is.
    fn declined(class: DeclineClass, reason: &str, metadata: bool) -> Failure {
        Failure {
            class: match class {
                DeclineClass::Malformed => "malformed",
                DeclineClass::Unsupported => "unsupported",
                DeclineClass::LimitExceeded => "limit_exceeded",
                DeclineClass::ChecksumMismatch => "checksum_mismatch",
                _ => "other",
            },
            reason: if metadata {
                reason.to_owned()
            } else {
                withhold(reason)
            },
        }
    }

    fn of(error: Error, metadata: bool) -> Failure {
        let class = error.decline_class();
        match (error, class) {
            (
                Error::Malformed(reason)
                | Error::Unsupported(reason)
                | Error::LimitExceeded(reason)
                | Error::ChecksumMismatch(reason),
                Some(class),
            ) => Failure::declined(class, &reason, metadata),
            (Error::Io(error), _) => Failure {
                class: IO,
                reason: error.to_string(),
            },
            (error, _) => Failure {
                class: "other",
                reason: withhold(&error.to_string()),
            },
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let class = self.class.replace('_', " ");
        write!(f, "{class}: {}", Escaped(&self.reason))
    }
}

/// A reason with `…` for what it quotes from the frame. The library writes such text as `{:?}`
/// does, its XML parser between backticks, and a FITS card's name, which can be anything when the
/// header is out of step, in parentheses at the end. `--metadata` gives the reason whole.
///
/// Text between backticks is not escaped, so it runs to the last one: no text can end it early.
fn withhold(reason: &str) -> String {
    let mut kept = String::new();
    let mut rest = reason;
    while let Some(at) = rest.find(['"', '`']) {
        let quote = &rest[at..=at];
        kept += &format!("{}{quote}…{quote}", &rest[..at]);
        rest = &rest[at + 1..];
        let end = if quote == "`" {
            rest.rfind('`')
        } else {
            let mut escaped = false;
            rest.find(|c| {
                let ends = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                ends
            })
        };
        rest = end.map_or("", |end| &rest[end + 1..]);
    }
    kept += rest;
    if let Some((before, card)) = kept.split_once(" in card ")
        && let Some((ordinal, _)) = card.split_once(" (")
    {
        return format!("{before} in card {ordinal} (…)");
    }
    kept
}

impl Input<'_> {
    /// Walk the headers of a frame. A declined image is a header like another, and the walk goes
    /// on past it.
    fn read(path: &Path, metadata: bool) -> Input<'_> {
        let mut input = Input {
            path,
            format: None,
            headers: Vec::new(),
            error: None,
        };
        input.error = input.walk().err().map(|e| Failure::of(e, metadata));
        input
    }

    fn walk(&mut self) -> astroframe::Result<()> {
        let mut reader = Reader::open(self.path)?;
        self.format = Some(reader.format());
        while reader.next_image()? {
            self.headers.push(reader.current_header()?);
        }
        Ok(())
    }

    fn outcome(&self) -> Outcome {
        match &self.error {
            Some(failure) if failure.class == IO => Outcome::Stopped,
            Some(_) => Outcome::Skipped,
            None if self.headers.iter().any(|h| h.decline_reason().is_some()) => Outcome::Skipped,
            None => Outcome::Done,
        }
    }
}

/// What is said about one image, in the order the JSON has it.
#[derive(Serialize)]
struct Image<'a> {
    geometry: Option<Geometry>,
    sample_type: Option<String>,
    range: Option<Range>,
    color_space: Option<String>,
    cfa: Option<Cfa<'a>>,
    pixel_storage: Option<String>,
    keyword_count: usize,
    property_count: usize,
    declined: Option<Failure>,
    #[serde(serialize_with = "keywords")]
    keywords: Option<astroframe::Keywords<'a>>,
    #[serde(serialize_with = "properties")]
    properties: Option<astroframe::Properties<'a>>,
}

#[derive(Serialize)]
struct Geometry {
    width: u32,
    height: u32,
    channels: u32,
}

/// The physical values that stand for black and white. They are text, like every number here that
/// 32 bits do not hold, so that no reader rounds them.
#[derive(Serialize)]
struct Range {
    low: Option<String>,
    high: Option<String>,
    source: &'static str,
}

#[derive(Serialize)]
struct Cfa<'a> {
    width: u32,
    height: u32,
    pattern: Option<&'a str>,
}

impl Image<'_> {
    fn new(header: &Header, metadata: bool) -> Image<'_> {
        let declined = header
            .decline_reason()
            .map(|d| Failure::declined(d.class(), d.reason(), metadata));
        Image {
            geometry: header.geometry().map(|g| Geometry {
                width: g.width,
                height: g.height,
                channels: g.channels,
            }),
            sample_type: header.sample_format().map(sample_type),
            // No range is in force on an image that is not read.
            range: match &declined {
                Some(_) => None,
                None => range(header.bounds()),
            },
            color_space: header
                .color_space()
                .map(|c| c.as_str().to_ascii_lowercase()),
            cfa: header.cfa().map(|cfa| Cfa {
                width: cfa.width(),
                height: cfa.height(),
                // Any text can stand there, and only letters of XISF 1.0 Table 18 are a pattern.
                pattern: Some(cfa.pattern())
                    .filter(|p| metadata || p.chars().all(|c| "0RGBWCMY".contains(c))),
            }),
            pixel_storage: header
                .pixel_storage()
                .map(|s| s.as_str().to_ascii_lowercase()),
            keyword_count: header.keywords().len(),
            property_count: header.properties().len(),
            declined,
            keywords: metadata.then(|| header.keywords()),
            properties: metadata.then(|| header.properties()),
        }
    }
}

fn sample_type(format: SampleFormat) -> String {
    match format {
        SampleFormat::U8 => "uint8",
        SampleFormat::U16 => "uint16",
        SampleFormat::U32 => "uint32",
        SampleFormat::U64 => "uint64",
        SampleFormat::I16 => "int16",
        SampleFormat::I32 => "int32",
        SampleFormat::I64 => "int64",
        SampleFormat::F32 => "float32",
        SampleFormat::F64 => "float64",
        other => return format!("{other:?}").to_ascii_lowercase(),
    }
    .to_owned()
}

fn range(bounds: &Bounds) -> Option<Range> {
    let (range, source) = match bounds {
        Bounds::FormatDefault(range) => (Some(range), "format_default"),
        Bounds::Declared(range) => (Some(range), "declared"),
        Bounds::Unavailable(BoundsUnavailable::NoFormatDefault) => (None, "undefined"),
        Bounds::Unavailable(BoundsUnavailable::InvalidDeclared) => (None, "invalid"),
        _ => return None,
    };
    Some(Range {
        low: range.map(|r| r.lo().to_string()),
        high: range.map(|r| r.hi().to_string()),
        source,
    })
}

#[derive(Serialize)]
struct Keyword<'a> {
    name: &'a str,
    value: &'a str,
    comment: Option<&'a str>,
    kind: &'static str,
    origin: &'static str,
}

impl Keyword<'_> {
    fn new(keyword: &astroframe::Keyword) -> Keyword<'_> {
        Keyword {
            name: keyword.name(),
            value: keyword.value(),
            comment: keyword.comment(),
            kind: match keyword.value_kind() {
                ValueKind::CharacterString => "string",
                ValueKind::Commentary => "commentary",
                _ => "literal",
            },
            origin: match keyword.origin() {
                KeywordOrigin::Image => "image",
                KeywordOrigin::PrimaryHeader => "primary_header",
                KeywordOrigin::Reference => "reference",
                _ => "other",
            },
        }
    }
}

/// One property. Exactly one of `value`, `block` and `unavailable` is there.
#[derive(Serialize)]
struct Property<'a> {
    id: &'a str,
    r#type: &'a str,
    value: Option<&'a str>,
    block: Option<Block>,
    unavailable: Option<&'static str>,
    format: Option<&'a str>,
    comment: Option<&'a str>,
    scope: &'static str,
}

/// A value the file keeps as a data block, described and not read.
#[derive(Serialize)]
struct Block {
    length: Option<String>,
    rows: Option<String>,
    columns: Option<String>,
    byte_order: &'static str,
    position: Option<String>,
}

impl Property<'_> {
    fn new(property: &astroframe::Property) -> Property<'_> {
        let value = property.value();
        let block = value.as_block().map(|block| {
            let (length, rows, columns) = match block.dimensions() {
                BlockDimensions::Vector { length } => (Some(length), None, None),
                BlockDimensions::Matrix { rows, columns } => (None, Some(rows), Some(columns)),
                _ => (None, None, None),
            };
            Block {
                length: length.map(|n| n.to_string()),
                rows: rows.map(|n| n.to_string()),
                columns: columns.map(|n| n.to_string()),
                byte_order: match block.byte_order() {
                    ByteOrder::Big => "big",
                    _ => "little",
                },
                position: block.position().map(|n| n.to_string()),
            }
        });
        Property {
            id: property.id(),
            r#type: property.property_type().as_str(),
            value: value.as_str(),
            unavailable: match value {
                PropertyValue::Text(_) | PropertyValue::Block(_) => None,
                PropertyValue::Unavailable(PropertyUnavailable::External) => Some("external"),
                PropertyValue::Unavailable(PropertyUnavailable::InvalidDeclared) => Some("invalid"),
                _ => Some("other"),
            },
            block,
            format: property.format(),
            comment: property.comment(),
            scope: match property.scope() {
                PropertyScope::Image => "image",
                PropertyScope::Metadata => "metadata",
                _ => "other",
            },
        }
    }
}

// ---------------------------------------------------------------- JSON

/// One document for the run, an input to a line, each written as soon as it is read. It ends
/// well formed whatever fails but standard output: the inputs after a failure of the operating
/// system are said to be unread.
fn json(frames: &[PathBuf], metadata: bool) -> Result<Outcome, Unwritable> {
    let mut out = streams::buffered();
    writeln!(out, r#"{{"format_version":{FORMAT_VERSION},"inputs":["#)?;
    let mut outcome = Outcome::Done;
    for (index, path) in frames.iter().enumerate() {
        let input = if matches!(outcome, Outcome::Stopped) {
            Input {
                path,
                format: None,
                headers: Vec::new(),
                error: Some(Failure {
                    class: NOT_READ,
                    reason: "the run stopped before this input".to_owned(),
                }),
            }
        } else {
            let input = Input::read(path, metadata);
            outcome = outcome.then(input.outcome());
            input
        };
        JsonInput::new(&input, metadata)
            .serialize(&mut serde_json::Serializer::with_formatter(&mut out, Json))
            .map_err(io::Error::from)?;
        writeln!(out, "{}", if index + 1 < frames.len() { "," } else { "" })?;
        out.flush()?;
        complain(&input);
    }
    writeln!(out, "]}}")?;
    out.flush()?;
    Ok(outcome)
}

#[derive(Serialize)]
struct JsonInput<'a> {
    path: std::borrow::Cow<'a, str>,
    format: Option<String>,
    error: Option<&'a Failure>,
    #[serde(serialize_with = "images")]
    images: (&'a [Header], bool),
}

impl<'a> JsonInput<'a> {
    fn new(input: &'a Input<'a>, metadata: bool) -> JsonInput<'a> {
        JsonInput {
            path: input.path.to_string_lossy(),
            format: input.format.map(|f| f.as_str().to_ascii_lowercase()),
            error: input.error.as_ref(),
            images: (&input.headers, metadata),
        }
    }
}

fn images<S: Serializer>(
    (headers, metadata): &(&[Header], bool),
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(headers.iter().map(|h| Image::new(h, *metadata)))
}

fn keywords<S: Serializer>(
    keywords: &Option<astroframe::Keywords<'_>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match keywords {
        Some(keywords) => serializer.collect_seq(keywords.iter().map(Keyword::new)),
        None => serializer.serialize_none(),
    }
}

fn properties<S: Serializer>(
    properties: &Option<astroframe::Properties<'_>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match properties {
        Some(properties) => serializer.collect_seq(properties.iter().map(Property::new)),
        None => serializer.serialize_none(),
    }
}

/// Compact JSON in which every control character is escaped. JSON asks for that below U+0020
/// alone, and a terminal obeys the ones at U+007F to U+009F as well.
struct Json;

impl serde_json::ser::Formatter for Json {
    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let mut rest = fragment;
        while let Some(c) = rest.chars().find(|c| c.is_control()) {
            let (before, after) = rest.split_once(c).expect("found");
            write!(writer, "{before}\\u{:04x}", u32::from(c))?;
            rest = after;
        }
        writer.write_all(rest.as_bytes())
    }
}

// ---------------------------------------------------------------- text

/// A few lines per image, and nothing for an input that gave none.
fn text(frames: &[PathBuf], metadata: bool) -> Result<Outcome, Unwritable> {
    let mut out = streams::buffered();
    let mut outcome = Outcome::Done;
    for path in frames {
        let input = Input::read(path, metadata);
        if input.error.is_none() || !input.headers.is_empty() {
            describe(&mut out, &input, metadata)?;
            out.flush()?;
        }
        complain(&input);
        outcome = outcome.then(input.outcome());
        if matches!(outcome, Outcome::Stopped) {
            break;
        }
    }
    Ok(outcome)
}

/// Say on standard error why an input was not read, or not to its end.
fn complain(input: &Input<'_>) {
    let Some(failure) = &input.error else { return };
    let path = text::path(input.path);
    match failure.class {
        NOT_READ => {}
        IO => streams::err(format_args!("{path}: stopping the run: {failure}")),
        _ if input.headers.is_empty() => streams::err(format_args!("{path}: declined: {failure}")),
        _ => streams::err(format_args!(
            "{path}: declined after image {}: {failure}",
            input.headers.len() - 1
        )),
    }
}

fn describe(out: &mut impl Write, input: &Input<'_>, metadata: bool) -> io::Result<()> {
    let format = input.format.map_or("", |f| f.as_str());
    let count = match input.headers.len() {
        0 => "no image".to_owned(),
        n => plural(n, "image"),
    };
    writeln!(out, "{}: {format}, {count}", text::path(input.path))?;
    for (index, header) in input.headers.iter().enumerate() {
        writeln!(out, "  image {index}")?;
        describe_image(out, &Image::new(header, metadata))?;
    }
    Ok(())
}

fn describe_image(out: &mut impl Write, image: &Image<'_>) -> io::Result<()> {
    let mut fact = |label: &str, value: std::fmt::Arguments<'_>| -> io::Result<()> {
        writeln!(out, "    {label:<11} {value}")
    };
    if let Some(declined) = &image.declined {
        fact("declined", format_args!("{declined}"))?;
    }
    if let Some(g) = &image.geometry {
        let channels = plural(g.channels as usize, "channel");
        fact(
            "geometry",
            format_args!("{} x {}, {channels}", g.width, g.height),
        )?;
    }
    if let Some(samples) = &image.sample_type {
        fact("samples", format_args!("{samples}"))?;
    }
    if let Some(range) = &image.range {
        match (&range.low, &range.high) {
            (Some(low), Some(high)) => {
                let source = match range.source {
                    "declared" => "stated by the file",
                    _ => "the format's default",
                };
                fact("range", format_args!("{low} to {high} ({source})"))?;
            }
            _ => {
                let why = match range.source {
                    "invalid" => "the file states none that can be used",
                    _ => "the format defines none for these samples",
                };
                fact("range", format_args!("unknown ({why})"))?;
            }
        }
    }
    if let Some(space) = &image.color_space {
        fact("colour", format_args!("{space}"))?;
    }
    if let Some(cfa) = &image.cfa {
        let pattern = Escaped(cfa.pattern.unwrap_or("not a valid pattern"));
        fact(
            "mosaic",
            format_args!("{pattern} ({} x {})", cfa.width, cfa.height),
        )?;
    }
    if let Some(storage) = &image.pixel_storage {
        fact("storage", format_args!("{storage}"))?;
    }
    fact("keywords", format_args!("{}", image.keyword_count))?;
    for keyword in image.keywords.iter().flat_map(|list| list.iter()) {
        writeln!(out, "      {}", Escaped(Keyword::new(keyword)))?;
    }
    writeln!(out, "    {:<11} {}", "properties", image.property_count)?;
    for property in image.properties.iter().flat_map(|list| list.iter()) {
        writeln!(out, "      {}", Escaped(Property::new(property)))?;
    }
    Ok(())
}

fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// As a FITS card reads, and where it came from when that is not the image itself.
impl std::fmt::Display for Keyword<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Keyword { name, value, .. } = self;
        let comment = self.comment.unwrap_or_default();
        match self.kind {
            "commentary" => write!(f, "{name} {comment}")?,
            "string" => write!(f, "{name} = '{value}'")?,
            _ => write!(f, "{name} = {value}")?,
        }
        if self.kind != "commentary" && !comment.is_empty() {
            write!(f, " / {comment}")?;
        }
        if self.origin != "image" {
            write!(f, " [{}]", self.origin.replace('_', " "))?;
        }
        Ok(())
    }
}

impl std::fmt::Display for Property<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}) = ", self.id, self.r#type)?;
        match (self.value, &self.block) {
            (Some(value), _) => write!(f, "{value}")?,
            (None, Some(block)) => {
                write!(f, "data block")?;
                match (&block.length, &block.rows, &block.columns) {
                    (Some(length), ..) => write!(f, ", {length} items")?,
                    (_, Some(rows), Some(columns)) => write!(f, ", {rows} x {columns} items")?,
                    _ => {}
                }
                write!(f, ", {}-endian", block.byte_order)?;
                match &block.position {
                    Some(position) => write!(f, ", at byte {position}")?,
                    None => write!(f, ", in the header")?,
                }
            }
            (None, None) => match self.unavailable {
                Some("external") => write!(f, "data block outside the file, not read")?,
                _ => write!(f, "data block whose description is invalid, not read")?,
            },
        }
        if let Some(comment) = self.comment.filter(|c| !c.is_empty()) {
            write!(f, " / {comment}")?;
        }
        if let Some(format) = self.format {
            write!(f, " [format {format}]")?;
        }
        if self.scope != "image" {
            write!(f, " [{}]", self.scope)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_keeps_everything_but_what_it_quotes() {
        for (reason, kept) in [
            ("no quotes: BITPIX = 17", "no quotes: BITPIX = 17"),
            (r#"a "b" is, "c""#, r#"a "…" is, "…""#),
            (r#"a "b\"c\\" d"#, r#"a "…" d"#),
            (r#"a "never closed"#, r#"a "…""#),
            ("a `b` c `d` e", "a `…` e"),
            (r#"a `b"c` d"#, "a `…` d"),
            (r#"a "b`c" d"#, r#"a "…" d"#),
            ("a `never closed", "a `…`"),
            ("a value in card 7 (NAME (X))", "a value in card 7 (…)"),
            ("é \"漢\" é", "é \"…\" é"),
        ] {
            assert_eq!(withhold(reason), kept);
        }
    }
}
