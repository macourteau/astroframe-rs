//! The two hooks on the samples: a converter that changes them on their way to the file, and an
//! observer that measures them without a second pass.
//!
//! `SampleConverter::normalize()` turns an integer image into `f32` between 0 and 1, which is
//! what a reader reports when asked for normalized samples. It is attached to the options,
//! asked once per image when the plan is made, and the plan says what it did: the image is
//! written as `F32`, the report holds a `Converted` finding on the samples, and the write is
//! no longer sample-lossless.
//!
//! A `SampleObserver` is shown every run twice, as supplied and as converted. This one keeps
//! the least and greatest value of each. The writer owns its observer, so the program lends
//! it with `&mut` and reads it once `finish` has returned.
//!
//! ```text
//! cargo run --example 14_sample_hooks
//! ```

use astroframe::{
    Cause, Document, Effect, Format, ImageSpec, SampleConverter, SampleFormat, SampleObserver,
    SampleRun, SampleSlice, WriteOptions,
};

/// The least and greatest value of the runs shown, NaN aside.
struct Extent {
    before: (f64, f64),
    after: (f64, f64),
}

impl Extent {
    fn new() -> Extent {
        let empty = (f64::INFINITY, f64::NEG_INFINITY);
        Extent {
            before: empty,
            after: empty,
        }
    }
}

/// Widen the run to `f64`, which every sample type does exactly enough for an extent.
fn widen(extent: (f64, f64), run: &SampleRun<'_>) -> (f64, f64) {
    run.samples()
        .iter_f64()
        .filter(|v| !v.is_nan())
        .fold(extent, |(lo, hi), v| (lo.min(v), hi.max(v)))
}

impl SampleObserver for Extent {
    fn before_conversion(&mut self, run: SampleRun<'_>) {
        self.before = widen(self.before, &run);
    }

    fn after_conversion(&mut self, run: SampleRun<'_>) {
        self.after = widen(self.after, &run);
    }
}

fn main() -> astroframe::Result<()> {
    // A synthetic 16-bit ramp that uses part of the range.
    let (width, height) = (64u32, 32u32);
    let image = ImageSpec::new(width, height, 1, SampleFormat::U16)?;
    let document = Document::from(image);
    let samples: Vec<u16> = (0..width * height).map(|i| (i * 20) as u16).collect();

    for format in [Format::Xisf, Format::Fits] {
        let options = WriteOptions::new(format).with_sample_converter(SampleConverter::normalize());
        let plan = options.plan(&document);
        if let Some(unbuilt) = plan
            .report()
            .findings()
            .iter()
            .find(|f| f.cause() == Some(Cause::Build))
        {
            println!("{unbuilt}");
            continue;
        }

        let mut extent = Extent::new();
        let mut writer = plan.sequential(Vec::new())?.with_observer(&mut extent);
        writer.write_image(SampleSlice::U16(&samples))?;
        let (bytes, report) = writer.finish()?;

        // Read once `finish` has consumed the writer: until then the writer holds the borrow.
        println!("{format}: {} bytes", bytes.len());
        println!("  observed as supplied  {:?}", extent.before);
        println!("  observed as converted {:?}", extent.after);
        let image = &report.images()[0];
        println!(
            "  supplied {:?}, written {:?}, stored {:?}",
            image.supplied_format(),
            image.written_format(),
            image.stored_format()
        );
        println!(
            "  samples lossless {}, metadata lossless {}",
            report.samples_lossless(),
            report.metadata_lossless()
        );
        for finding in report
            .findings()
            .iter()
            .filter(|f| f.effect() == Effect::Converted)
        {
            println!("  {finding}");
        }
    }
    Ok(())
}
