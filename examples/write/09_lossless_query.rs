//! Ask before you write. `WriteOptions::plan` answers what a write would do with a document,
//! every loss listed with its item and its cause, before a file exists. There is no sink in
//! this program: nothing is written, and nothing needs to be.
//!
//! ```text
//! cargo run --example 09_lossless_query
//! ```

use astroframe::{
    Cause, Codec, Compression, Document, Effect, Format, ImageSpec, Property, PropertyType,
    SampleFormat, SampleRange, SinkKind, Supply, WriteOptions, WritePlan,
};

fn main() {
    // 1. A float image for XISF with no `bounds`. XISF 1.0 requires a range on a float image,
    //    and the crate does not invent one, so under the default `Strict` the plan is refused.
    //    The finding names both ways out: state a range, or choose `Lenient`.
    let float = ImageSpec::new(64, 48, 1, SampleFormat::F32).expect("a small image sizes");
    let unbounded = WriteOptions::new(Format::Xisf).plan(&Document::from(float.clone()));
    if exit_if_unbuilt(&unbounded) {
        return;
    }
    show("float image for XISF, no bounds", &unbounded);

    // 2. The same image with the range stated: nothing is lost, and the plan says so.
    let mut bounded = float;
    bounded.bounds = SampleRange::new(0.0, 1.0);
    let bounded = Document::from(bounded);
    let lossless = WriteOptions::new(Format::Xisf).plan(&bounded);
    show("the same image, bounds stated", &lossless);

    // 3. An image with properties for FITS. FITS has no form for a property, so each one is
    //    left out: the plan is not refused, and is not metadata-lossless. Every loss is listed.
    let mut described = ImageSpec::new(64, 48, 1, SampleFormat::U16).expect("sizes");
    described.properties_mut().push(Property::new(
        "Instrument:Camera:Name",
        PropertyType::String,
        "a camera",
    ));
    described.properties_mut().push(Property::new(
        "Observation:Object:Name",
        PropertyType::String,
        "M 31",
    ));
    let lossy = WriteOptions::new(Format::Fits).plan(&Document::from(described));
    if exit_if_unbuilt(&lossy) {
        return;
    }
    show("image with properties for FITS", &lossy);
    println!("  lost:");
    for f in lossy.report().findings() {
        if f.effect() == Effect::NotWritten {
            println!("    {f}");
        }
    }

    // Residency is to a writer what `granularity()` is to a reader: what the write would hold,
    // asked of the plan before any sink exists. The answer depends on the sink: a compressed
    // block's size is known only once it is compressed, which a seekable sink can patch into
    // the header afterwards and a forward-only one cannot.
    let compressed = WriteOptions::new(Format::Xisf)
        .with_compression(Compression::new(Codec::Zlib))
        .plan(&bounded);
    for (what, plan) in [("uncompressed", &lossless), ("zlib", &compressed)] {
        for sink in [SinkKind::Sequential, SinkKind::Seekable] {
            let residency = plan.residency(sink, Supply::Runs);
            println!(
                "residency, {what} XISF to a {sink:?} sink: {residency:?}, at most {} bytes",
                residency.bytes()
            );
        }
    }

    // `require_lossless` is the strict form: it turns a plan that is not lossless into an
    // error naming the first loss, and hands a lossless plan back to write.
    match lossy.require_lossless() {
        Ok(_) => println!("require_lossless: the FITS plan is lossless"),
        Err(error) => println!("require_lossless: {error}"),
    }
    match lossless.require_lossless() {
        Ok(_) => println!("require_lossless: the XISF plan with bounds is lossless"),
        Err(error) => println!("require_lossless: {error}"),
    }
}

/// A plan's verdict: whether it is refused, and the four losslessness predicates.
fn show(what: &str, plan: &WritePlan) {
    println!("{what}:");
    println!("  is_refused        {}", plan.is_refused());
    println!("  samples_lossless  {}", plan.samples_lossless());
    println!("  metadata_lossless {}", plan.metadata_lossless());
    println!("  is_lossless       {}", plan.is_lossless());
    println!("  is_verbatim       {}", plan.is_verbatim());
    for f in plan.report().findings() {
        if f.effect() == Effect::Refused {
            println!("  refused: {f}");
        }
    }
}

/// A format compiled out of this build is a run-time answer, not a missing example: the plan is
/// refused with `Cause::Build`, and the finding says which feature to turn on. Print it and
/// stop, since nothing else this program asks is answerable.
fn exit_if_unbuilt(plan: &WritePlan) -> bool {
    let unbuilt = plan
        .report()
        .findings()
        .iter()
        .find(|f| f.cause() == Some(Cause::Build));
    match unbuilt {
        Some(finding) => {
            println!("{finding}");
            true
        }
        None => false,
    }
}
