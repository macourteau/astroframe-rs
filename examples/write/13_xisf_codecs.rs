//! The XISF storage options, one row each.
//!
//! Every option of an XISF write is a setting on `WriteOptions` and none of them changes a
//! sample: the codec, shuffling, the level, the subblock size, the checksum, the byte order and
//! where the block is stored decide the bytes, and a reread gives the samples back. The table
//! writes two images under each row, a smooth one and one of noise, and prints what the report
//! says of the block: `ImageReport::compression()` is the compression the plan resolved, and
//! `stored_bytes()` is the size of the block as stored.
//!
//! The noise image is the instructive one. No codec shortens it, so the writer stores its
//! block as its plain bytes, with no `compression` attribute, and says so in a `Note`. A
//! shuffled block that did not shrink is stored raw under the attribute instead.
//!
//! Zstd is behind the `libzstd` feature, which supplies the encoder. Without it the zstd rows
//! print the refusal, `Cause::Build`, and the finding says which feature to turn on; with it
//! they are rows like the others. The same goes for the checksum row and the `checksum`
//! feature.
//!
//! ```text
//! cargo run --example 13_xisf_codecs
//! cargo run --example 13_xisf_codecs --features libzstd -- /tmp/codecs   # keeps the files
//! ```

use astroframe::{
    BlockLocation, ByteOrder, Cause, Checksum, Codec, Compression, Document, Effect, Format,
    ImageReport, ImageSpec, PixelStorage, SampleFormat, Samples, Subblocks, WriteOptions,
};

/// One row: a name, the options, and whether the image is stored interleaved.
struct Row {
    name: String,
    options: WriteOptions,
    normal: bool,
}

fn main() -> astroframe::Result<()> {
    let stem = std::env::args().nth(1);

    // Three channels of 64 by 64: a smooth ramp, and noise from a fixed generator.
    let (width, height, channels) = (64u32, 64u32, 3u32);
    let count = (width * height * channels) as usize;
    let smooth = Samples::U16(
        (0..count)
            .map(|i| ((i as u32 % width) * 400 + (i as u32 / width % height) * 8) as u16)
            .collect(),
    );
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let noise = Samples::U16(
        (0..count)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u16
            })
            .collect(),
    );
    let image = ImageSpec::new(width, height, channels, SampleFormat::U16)?;
    let planar = Document::from(image.clone());
    let mut interleaved = image;
    interleaved.pixel_storage = Some(PixelStorage::Normal);
    let interleaved = Document::from(interleaved);

    println!("{:<28} {:<66} noise image", "row", "smooth image");
    for (n, row) in rows().into_iter().enumerate() {
        let document = if row.normal { &interleaved } else { &planar };
        let plan = row.options.plan(document);
        // A refusal is an answer: the finding names the cause, and a build that lacks the
        // codec or the digest says so here.
        if let Some(refusal) = plan
            .report()
            .findings()
            .iter()
            .find(|f| f.effect() == Effect::Refused)
        {
            let why = if refusal.cause() == Some(Cause::Build) {
                "refused, this build lacks the feature".to_owned()
            } else {
                format!("refused: {refusal}")
            };
            println!("{:<28} {why}", row.name);
            continue;
        }
        let mut cells = Vec::new();
        for (what, samples) in [("smooth", &smooth), ("noise", &noise)] {
            let (bytes, report) = row
                .options
                .write(Vec::new(), document, samples.as_slice())?;
            cells.push(cell(&report.images()[0]));
            if let Some(stem) = &stem {
                std::fs::write(format!("{stem}_{n:02}_{what}.xisf"), &bytes)?;
            }
        }
        println!("{:<28} {:<66} {}", row.name, cells[0], cells[1]);
    }
    Ok(())
}

/// The table.
fn rows() -> Vec<Row> {
    let xisf = || WriteOptions::new(Format::Xisf);
    let mut rows = vec![Row {
        name: "plain".to_owned(),
        options: xisf(),
        normal: false,
    }];
    for codec in [Codec::Zlib, Codec::Lz4, Codec::Zstd] {
        for shuffle in [false, true] {
            rows.push(Row {
                name: format!(
                    "{} {}",
                    codec.as_str(),
                    if shuffle { "shuffled" } else { "" }
                ),
                options: xisf().with_compression(Compression::new(codec).with_shuffle(shuffle)),
                normal: false,
            });
        }
    }
    let zlib = Compression::new(Codec::Zlib);
    let more = [
        ("zlib level 9", xisf().with_compression(zlib.with_level(9))),
        (
            "zlib, subblocks of 4 KiB",
            xisf().with_compression(zlib.with_subblocks(Subblocks::Bytes(4096))),
        ),
        (
            "zlib, sha-256",
            xisf()
                .with_compression(zlib)
                .with_checksum(Checksum::Sha256),
        ),
        (
            "zlib, big-endian",
            xisf()
                .with_compression(zlib)
                .with_byte_order(ByteOrder::Big),
        ),
        (
            "zlib, embedded in the header",
            xisf()
                .with_compression(zlib)
                .with_location(BlockLocation::EmbeddedBase64),
        ),
    ];
    for (name, options) in more {
        rows.push(Row {
            name: name.to_owned(),
            options,
            normal: false,
        });
    }
    rows.push(Row {
        name: "zlib, Normal storage".to_owned(),
        options: xisf().with_compression(zlib),
        normal: true,
    });
    rows
}

/// What the report says of one block: the compression the plan resolved, and the stored size.
fn cell(image: &ImageReport) -> String {
    let stored = image
        .stored_bytes()
        .map_or("?".to_owned(), |n| format!("{n} bytes"));
    match image.compression() {
        None => format!("stored plain, {stored}"),
        Some(c) => format!(
            "{} shuffle {} level {:?} {:?}, {stored}",
            c.codec.as_str(),
            c.shuffle,
            c.level,
            c.subblocks,
        ),
    }
}
