//! Several images in one document: different geometry, different sample format, metadata for
//! the document as a whole and for each image.
//!
//! The document holds three images (a 16-bit frame, a float plane, an RGB thumbnail), two
//! keywords and a property of its own. The writer is opened once and asks which image it
//! wants next: `image_index` says which, `remaining` says how many samples it still owes, and
//! `None` says it is done. A caller driving a loop that way needs no count of its own.
//!
//! FITS has no document, so the layout follows from what the document states. With keywords
//! of its own they need a header to live in, and it is a primary HDU with no data followed by
//! one extension per image. Without them, the first image is the primary HDU. `FitsLayout`
//! overrides that, and `Extensions` is the one that gives every image the same kind of HDU.
//! The program prints the HDUs of each file it writes.
//!
//! ```text
//! cargo run --example 12_multi_image
//! cargo run --example 12_multi_image -- /tmp/multi      # keeps /tmp/multi_*.fits and .xisf
//! ```

use astroframe::{
    Cause, ColorSpace, Document, Effect, FitsLayout, Format, ImageSpec, Keyword, Property,
    PropertyType, SampleFormat, SampleRange, Samples, WriteOptions, WriteReport,
};

fn main() -> astroframe::Result<()> {
    let stem = std::env::args().nth(1);

    // The document scope: what is true of the file, not of one image.
    let mut document = Document::new();
    document
        .keywords_mut()
        .push(Keyword::string("OBSERVER", "an observer"));
    document
        .keywords_mut()
        .push(Keyword::literal("EQUINOX", "2000.0"));
    document.properties_mut().push(Property::new(
        "Observation:Object:Name",
        PropertyType::String,
        "a test field",
    ));

    // Three images, none like another. Each has its own keywords and properties.
    let mut frame = ImageSpec::new(64, 48, 1, SampleFormat::U16)?;
    frame
        .keywords_mut()
        .push(Keyword::literal("EXPTIME", "30.0").with_comment("[s] exposure"));
    let mut plane = ImageSpec::new(32, 32, 1, SampleFormat::F32)?;
    plane.bounds = SampleRange::new(0.0, 1.0);
    plane.properties_mut().push(Property::new(
        "Instrument:Camera:Name",
        PropertyType::String,
        "a camera",
    ));
    let mut thumbnail = ImageSpec::new(16, 16, 3, SampleFormat::U8)?;
    thumbnail.color_space = Some(ColorSpace::Rgb);
    for image in [frame, plane, thumbnail] {
        document.push(image);
    }
    let samples = [
        Samples::U16((0..64 * 48).map(|i| (i * 20) as u16).collect()),
        Samples::F32((0..32 * 32).map(|i| i as f32 / 1024.0).collect()),
        Samples::U8((0..16 * 16 * 3).map(|i| i as u8).collect()),
    ];

    // The same images without the document's own keywords.
    let mut bare = document.clone();
    bare.keywords_mut().clear();

    let xisf = WriteOptions::new(Format::Xisf);
    write(&xisf, &document, &samples, "xisf", stem.as_deref())?;

    for (what, document) in [("with document keywords", &document), ("without", &bare)] {
        for layout in [FitsLayout::Derived, FitsLayout::Extensions] {
            println!("\nFITS, {what}, {layout:?}");
            let options = WriteOptions::new(Format::Fits).with_fits_layout(layout);
            let label = format!(
                "fits_{}_{layout:?}",
                if what == "without" {
                    "bare"
                } else {
                    "keywords"
                }
            );
            write(&options, document, &samples, &label, stem.as_deref())?;
        }
    }
    Ok(())
}

/// One write of every image, driven by the writer's own count of what it still wants.
fn write(
    options: &WriteOptions,
    document: &Document,
    samples: &[Samples],
    label: &str,
    stem: Option<&str>,
) -> astroframe::Result<()> {
    let plan = options.plan(document);
    if let Some(unbuilt) = plan
        .report()
        .findings()
        .iter()
        .find(|f| f.cause() == Some(Cause::Build))
    {
        println!("{unbuilt}");
        return Ok(());
    }
    let mut writer = plan.sequential(Vec::new())?;
    while let Some(index) = writer.image_index() {
        println!(
            "  image {index}: the writer wants {} samples",
            writer.remaining()
        );
        writer.write_image(samples[index].as_slice())?;
    }
    let (bytes, report) = writer.finish()?;
    show(&report, &bytes, options.format);
    if let Some(stem) = stem {
        let extension = if options.format == Format::Fits {
            "fits"
        } else {
            "xisf"
        };
        std::fs::write(format!("{stem}_{label}.{extension}"), &bytes)?;
    }
    Ok(())
}

/// The bytes, the HDUs of a FITS file, and what the report says about the document as a whole.
fn show(report: &WriteReport, bytes: &[u8], format: Format) {
    println!("  {} bytes", bytes.len());
    if format == Format::Fits {
        // A FITS file is whole blocks of 2880 bytes, and an HDU's header begins its block with
        // `SIMPLE` or `XTENSION`. The samples here are not text, so no data block begins with
        // either.
        let hdus: Vec<&str> = bytes
            .chunks(2880)
            .filter_map(|block| match block.get(..8) {
                Some(b"SIMPLE  ") => Some("primary"),
                Some(b"XTENSION") => Some("extension"),
                _ => None,
            })
            .collect();
        println!("  HDUs: {}", hdus.join(", "));
    }
    for finding in report.findings() {
        if finding.image().is_none() && finding.effect() != Effect::Refused {
            println!("  {finding}");
        }
    }
}
