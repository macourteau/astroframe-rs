//! Policy is the caller's, and it lives in a converter.
//!
//! The writer writes what the document states and lists what it could not: a property FITS has
//! no form for, a float image XISF will not take without a range. Deciding what such a thing
//! should become is not the writer's business, and `with_metadata_converter` is where that
//! decision goes: a named closure that edits the document the plan works on, run once per
//! plan, with the original untouched. The plan compares the document before and after, so a
//! converter reports nothing: every change it made is a `Converted` finding that carries its
//! name.
//!
//! Three converters are attached to one options value per target. Each does one thing, and
//! each stands down unless it applies to the target it is run for:
//!
//! * `property-to-keyword` states a keyword for a property, for FITS, which has no properties.
//! * `float-bounds` states a range for a float image, for XISF, which requires one.
//! * `imagetyp` states an `image_type` from an `IMAGETYP` keyword, for XISF.
//!
//! The same plans are then made with no converter attached, to see what each would have done
//! without them. Property blocks are not fetched here: a converter works on what the document
//! holds, and `10_streamed_copy` shows a copy that fetches them first.
//!
//! ```text
//! cargo run --release --example 11_converters -- frame.fits
//! ```

use astroframe::{
    Cause, ConvertContext, Document, Effect, Finding, Format, ImageType, Keyword, Reader,
    SampleFormat, SampleRange, Subject, WriteOptions, WritePlan,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Which property becomes which keyword.
const KEYWORDS: [(&str, &str); 2] = [
    ("Instrument:Camera:Name", "INSTRUME"),
    ("Observation:Object:Name", "OBJECT"),
];

/// For FITS: a text property becomes a keyword of its own, unless the image states one.
fn property_to_keyword(document: &mut Document, context: &ConvertContext) {
    if context.target() != Format::Fits {
        return;
    }
    for image in document.images_mut() {
        for (id, name) in KEYWORDS {
            let text = image
                .properties()
                .iter()
                .find(|p| p.id() == id)
                .and_then(|p| p.value().as_str().map(str::to_owned));
            if let Some(text) = text
                && !image.keywords().iter().any(|k| k.name() == name)
            {
                image.keywords_mut().push(Keyword::string(name, &text));
            }
        }
    }
}

/// For XISF: a float image that states no range is stated as 0 to 1. That is a statement about
/// the caller's data, which is why the crate does not make it and a converter does.
fn float_bounds(document: &mut Document, context: &ConvertContext) {
    if context.target() != Format::Xisf {
        return;
    }
    for image in document.images_mut() {
        let float = matches!(image.sample_format(), SampleFormat::F32 | SampleFormat::F64);
        if float && image.bounds.is_none() {
            image.bounds = SampleRange::new(0.0, 1.0);
        }
    }
}

/// For XISF: an `IMAGETYP` keyword, in the spellings capture software writes, is the image's
/// `image_type`.
fn imagetyp(document: &mut Document, context: &ConvertContext) {
    if context.target() != Format::Xisf {
        return;
    }
    for image in document.images_mut() {
        let Some(keyword) = image.keywords().iter().find(|k| k.name() == "IMAGETYP") else {
            continue;
        };
        let kind = match keyword.value().trim().to_ascii_lowercase().as_str() {
            "light" | "light frame" => ImageType::Light,
            "dark" | "dark frame" => ImageType::Dark,
            "flat" | "flat frame" | "flat field" => ImageType::Flat,
            "bias" | "bias frame" | "zero" => ImageType::Bias,
            _ => continue,
        };
        image.image_type.get_or_insert(kind);
    }
}

fn main() -> astroframe::Result<()> {
    let Some(frame) = std::env::args().nth(1) else {
        eprintln!("usage: 11_converters <frame>");
        std::process::exit(2);
    };

    let mut reader = Reader::open(&frame)?;
    let frame_kind = reader.format();
    let mut document = Document::new();
    while reader.next_image()? {
        let header = reader.current_header()?;
        if header.decline_reason().is_none() {
            document.push_header(&header)?;
        }
    }
    // A frame whose every position is declined has nothing to plan: an outcome, not a call.
    if document.images().is_empty() {
        eprintln!("no position of {frame_kind} can be read, so there is nothing to plan");
        std::process::exit(1);
    }
    println!("{} images described", document.images().len());

    for format in [Format::Fits, Format::Xisf] {
        println!("\ntarget {format}");
        let ran: [Arc<AtomicUsize>; 3] = Default::default();
        let options = WriteOptions::new(format)
            .with_metadata_converter(
                "property-to-keyword",
                counting(&ran[0], property_to_keyword),
            )
            .with_metadata_converter("float-bounds", counting(&ran[1], float_bounds))
            .with_metadata_converter("imagetyp", counting(&ran[2], imagetyp));

        let plan = options.plan(&document);
        // A format compiled out of this build is a run-time answer: the plan is refused with
        // `Cause::Build`, and the finding says which feature to turn on. No converter runs for
        // it, so there is nothing to report.
        if let Some(unbuilt) = plan
            .report()
            .findings()
            .iter()
            .find(|f| f.cause() == Some(Cause::Build))
        {
            println!("{unbuilt}");
            continue;
        }
        println!("with the converters:");
        report(&plan);
        for (name, runs) in ["property-to-keyword", "float-bounds", "imagetyp"]
            .iter()
            .zip(&ran)
        {
            println!("  {name} ran {} time(s)", runs.load(Ordering::Relaxed));
        }

        println!("with none attached:");
        report(&WriteOptions::new(format).plan(&document));
    }
    Ok(())
}

/// A converter that counts its calls. The plan calls each converter once, however many images
/// the document holds: the counter is what shows it.
fn counting(
    runs: &Arc<AtomicUsize>,
    convert: fn(&mut Document, &ConvertContext),
) -> impl Fn(&mut Document, &ConvertContext) + Send + Sync + 'static {
    let runs = Arc::clone(runs);
    move |document, context| {
        runs.fetch_add(1, Ordering::Relaxed);
        convert(document, context);
    }
}

/// The verdict and the `Converted` findings, each with the converter that made it. What a
/// keyword or property says is the frame's, so only the name of the item is printed.
fn report(plan: &WritePlan) {
    println!(
        "  refused {}, samples lossless {}, metadata lossless {}",
        plan.is_refused(),
        plan.samples_lossless(),
        plan.metadata_lossless()
    );
    for finding in plan
        .report()
        .findings()
        .iter()
        .filter(|f| f.effect() == Effect::Converted)
    {
        let image = finding.image().map_or("-".to_owned(), |i| i.to_string());
        let change = finding
            .change()
            .map_or("-".to_owned(), |c| format!("{c:?}"));
        println!(
            "  image {image}: {change} {} by {}",
            subject(finding),
            finding.converter().unwrap_or("-")
        );
    }
}

/// What a finding is about, by name.
fn subject(finding: &Finding) -> String {
    match finding.subject() {
        Subject::Keyword(keyword) => format!("keyword {}", keyword.name()),
        Subject::Property(property) => format!("property {}", property.id()),
        Subject::Attribute(name) => format!("attribute {name}"),
        other => format!("{other:?}"),
    }
}
