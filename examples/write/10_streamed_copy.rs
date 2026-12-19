//! A same-format copy that holds no image.
//!
//! A reader and a writer compose from three calls, and the order is the point: the document is
//! complete before the first byte is written.
//!
//! 1. The description: `document.push_header(&reader.current_header()?)?` for each image.
//! 2. The block values: `reader.read_property_blocks(document.properties_mut())?` for the
//!    document's list and one call for each image's list, on the reader that reported them.
//!    The plan and its converters work on bytes in memory and never fetch, so this comes first.
//! 3. The samples: `writer.write_at(chunk.range().start, chunk.samples())?` for each chunk of
//!    a second reader. Only one chunk is in memory at a time.
//!
//! One image needs one pass and one reader, on a pipe too: that pass takes the three steps in
//! order. Several images from a seekable source need a second reader for the pixels, as here,
//! because the first has walked past them; on a pipe the caller holds or spools them.
//!
//! The residency the plan promises is printed for both kinds of sink before anything is written.
//! The copy goes to a discarding sink unless a path is given, which must not exist yet.
//!
//! ```text
//! cargo run --release --example 10_streamed_copy -- frame.fits
//! cargo run --release --example 10_streamed_copy -- frame.xisf copy.xisf
//! ```

use astroframe::{
    Cause, Document, Effect, Reader, SinkKind, Source, Supply, WriteOptions, WriteReport, Writer,
};
use std::fs::File;
use std::io::Write;

fn main() -> astroframe::Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(frame) = args.next() else {
        eprintln!("usage: 10_streamed_copy <frame> [out]");
        std::process::exit(2);
    };
    let out = args.next();

    // Pass one: the description, then every block value, then the plan.
    let mut reader = Reader::open(&frame)?;
    let format = reader.format();
    let mut document = Document::new();
    let mut positions = 0usize;
    while reader.next_image()? {
        positions += 1;
        // A position this version will not read is skipped, here and in the second pass.
        if reader.current_header()?.decline_reason().is_some() {
            continue;
        }
        document.push_header(&reader.current_header()?)?;
    }
    // A frame whose every position is declined is a frame this version cannot copy, which is
    // an outcome and not a call to refuse: there is no document to plan.
    if document.images().is_empty() {
        eprintln!("{format}: no position of {positions} can be read, so there is nothing to copy");
        std::process::exit(1);
    }
    reader.read_property_blocks(document.properties_mut())?;
    for image in document.images_mut() {
        reader.read_property_blocks(image.properties_mut())?;
    }
    println!(
        "{format}: {} of {positions} positions copied",
        document.images().len()
    );

    let plan = WriteOptions::new(format).plan(&document);
    if let Some(unbuilt) = plan
        .report()
        .findings()
        .iter()
        .find(|f| f.cause() == Some(Cause::Build))
    {
        println!("{unbuilt}");
        return Ok(());
    }
    // What the write would hold, asked of the plan before any sink exists. The samples arrive
    // in runs, which is what `write_at` is.
    for sink in [SinkKind::Sequential, SinkKind::Seekable] {
        let residency = plan.residency(sink, Supply::Runs);
        println!(
            "residency, {sink:?} sink: {residency:?}, at most {} bytes",
            residency.bytes()
        );
    }

    // Pass two: a second reader for the pixels. The writer is generic in its sink, so one copy
    // loop serves a discarding sink and a file. `create_new` refuses a file that exists, where
    // `plan.create` would truncate it: the output may be the very frame being read. A refused
    // plan takes the other arm, whose opener returns the refusal, so it leaves no file behind.
    let pixels = Reader::open(&frame)?;
    let report = match out {
        Some(path) if !plan.is_refused() => copy(pixels, plan.seekable(File::create_new(path)?)?)?,
        _ => copy(pixels, plan.sequential(std::io::sink())?)?,
    };
    summarize(&report);
    Ok(())
}

/// Every image the first pass described, in the same order, chunk by chunk.
fn copy<S: Source, W: Write>(
    mut reader: Reader<S>,
    mut writer: Writer<W>,
) -> astroframe::Result<WriteReport> {
    while reader.next_image()? {
        if reader.current_header()?.decline_reason().is_some() {
            continue;
        }
        let mut chunks = reader.chunks();
        while let Some(chunk) = chunks.next_chunk()? {
            writer.write_at(chunk.range().start, chunk.samples())?;
        }
    }
    let (_sink, report) = writer.finish()?;
    Ok(report)
}

/// The findings by effect, never their text: a finding names a keyword or property of the
/// frame, and what a frame says about itself is not for this program to print.
fn summarize(report: &WriteReport) {
    println!(
        "{} bytes written, lossless {}",
        report.bytes_written().unwrap_or(0),
        report.is_lossless()
    );
    for effect in [
        Effect::NotWritten,
        Effect::Altered,
        Effect::Converted,
        Effect::NonConforming,
        Effect::Note,
    ] {
        let count = report
            .findings()
            .iter()
            .filter(|f| f.effect() == effect)
            .count();
        if count > 0 {
            println!("  {count} findings: {effect:?}");
        }
    }
}
