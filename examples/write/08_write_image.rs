//! Write one image to both formats from one description.
//!
//! The writer writes what the caller states. An `ImageSpec` is built by hand, becomes a
//! `Document` with `From`, and `WriteOptions::new(format).write_file(path, &document, samples)`
//! writes it: FITS and XISF from the same two values, one options value per target. The
//! `WriteReport` each call returns says what the file holds, and what it could not.
//!
//! The image is `U16`. FITS has no unsigned 16-bit type, so it is stored as `BITPIX = 16` with
//! the sign bit flipped and `BZERO = 32768` stated, which the report shows as an unsigned
//! offset. Nobody asked for it: it is what FITS Table 11 says a `U16` image is.
//!
//! ```text
//! cargo run --example 08_write_image
//! cargo run --example 08_write_image -- /tmp/pattern     # keeps /tmp/pattern.fits and .xisf
//! ```
//!
//! With no stem the files go to the temporary directory and are removed before the program
//! ends.

use astroframe::{
    Cause, Document, Format, ImageSpec, Keyword, SampleFormat, SampleRange, SampleSlice,
    WriteOptions, WritePlan, WriteReport,
};
use std::path::PathBuf;

fn main() -> astroframe::Result<()> {
    let (stem, scratch) = match std::env::args().nth(1) {
        Some(stem) => (PathBuf::from(stem), false),
        None => (
            std::env::temp_dir().join(format!("astroframe_08_{}", std::process::id())),
            true,
        ),
    };
    // Removes the files when the program ends, by any path out of `main`, when no stem was
    // given.
    let mut written = Scratch {
        paths: Vec::new(),
        remove: scratch,
    };

    // The description. `ImageSpec::new` fixes what the samples are (geometry and format); the
    // rest is stated by assignment, and what is not stated is not written.
    let (width, height) = (64u32, 48u32);
    let mut image = ImageSpec::new(width, height, 1, SampleFormat::U16)?;
    image.bounds = SampleRange::new(0.0, 65535.0);
    // The three kinds of keyword. The kind chooses how a card is serialized, and nothing
    // guesses it from the text: a string is quoted, a literal is written as given, and
    // commentary has no value field.
    image
        .keywords_mut()
        .push(Keyword::string("OBJECT", "a test pattern"));
    image
        .keywords_mut()
        .push(Keyword::literal("EXPTIME", "30.0").with_comment("[s] exposure"));
    image
        .keywords_mut()
        .push(Keyword::commentary("HISTORY", "written by 08_write_image"));
    let document = Document::from(image);

    // A diagonal ramp, whose every row differs.
    let samples: Vec<u16> = (0..width * height)
        .map(|i| ((i % width + i / width) * 500) as u16)
        .collect();

    for (format, extension) in [(Format::Fits, "fits"), (Format::Xisf, "xisf")] {
        let options = WriteOptions::new(format);
        // A format compiled out of this build is a run-time answer: the plan is refused with
        // `Cause::Build`, and the finding says which feature to turn on.
        if let Some(unbuilt) = unbuilt(&options.plan(&document)) {
            println!("{format}: {unbuilt}");
            continue;
        }
        let mut path = stem.clone().into_os_string();
        path.push(format!(".{extension}"));
        let path = PathBuf::from(path);
        written.paths.push(path.clone());
        let (_file, report) = options.write_file(&path, &document, SampleSlice::U16(&samples))?;
        show(format, &report);
    }
    Ok(())
}

/// The finding that says this build lacks the format, if the plan is refused for that.
fn unbuilt(plan: &WritePlan) -> Option<String> {
    plan.report()
        .findings()
        .iter()
        .find(|f| f.cause() == Some(Cause::Build))
        .map(|f| f.to_string())
}

/// The report: what was written, in what form, and every finding.
fn show(format: Format, report: &WriteReport) {
    println!(
        "{format}: {} bytes, lossless {}",
        report.bytes_written().unwrap_or(0),
        report.is_lossless()
    );
    for (n, image) in report.images().iter().enumerate() {
        println!(
            "  image {n}: supplied {:?}, written {:?}, stored {:?}, sign bit flipped {}, \
             scaling {:?}",
            image.supplied_format(),
            image.written_format(),
            image.stored_format(),
            image.unsigned_offset(),
            image.scaling(),
        );
    }
    for finding in report.findings() {
        println!("  {finding}");
    }
}

/// The files written, removed on drop unless the caller named a stem to keep them.
struct Scratch {
    paths: Vec<PathBuf>,
    remove: bool,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.remove {
            for path in &self.paths {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}
