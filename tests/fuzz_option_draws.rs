//! The fuzz targets' option draws, which `fuzz/src/input.rs` holds and this file includes by
//! path as `tests/fuzz_replay.rs` does. It is a file of its own because the replay's counting
//! allocator measures the whole process, and a second test there would race it.

#![cfg(feature = "write")]

#[path = "../fuzz/src/input.rs"]
mod input;
/// Test-matrix rule 5 and criterion *Fuzzing*: the option draws the write targets share reach
/// every value of every `WriteOptions` setting, conformance included, each built-in converter
/// with and without `where_refused`, and a stated `Subblocks::Bytes(n)`. `write_options` under
/// `Draw::Anything` is what `write_structured` and the four tuple targets draw; under
/// `Draw::ForAFile`, what `transcode` draws; `copy_options`, what `copy_lenient` draws, whose
/// conformance and converters its definition fixes.
#[test]
fn the_option_draws_reach_every_setting() {
    use astroframe::{BlockLocation, Codec, Format, Subblocks, WriteOptions};
    use input::{Draw, Input, copy_options, write_options};
    use std::collections::BTreeSet;
    // A fixed-seed linear congruential stream: the same inputs on every run.
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as u8
    };
    type Draws = Vec<(&'static str, fn(&mut Input<'_>, Format) -> WriteOptions)>;
    let draws: Draws = vec![
        ("Anything", |i, f| write_options(i, f, Draw::Anything)),
        ("ForAFile", |i, f| write_options(i, f, Draw::ForAFile)),
        ("copy", |i, f| copy_options(i, f)),
    ];
    for (draw, options) in draws {
        for format in [Format::Fits, Format::Xisf] {
            let mut seen: BTreeSet<String> = BTreeSet::new();
            for _ in 0..20_000 {
                let bytes: Vec<u8> = (0..96).map(|_| next()).collect();
                let o = options(&mut Input::new(&bytes), format);
                let mut note = |field: &str, value: String| seen.insert(format!("{field}={value}"));
                note("conformance", format!("{:?}", o.conformance));
                note("checksum", format!("{:?}", o.checksum));
                note("byte_order", format!("{:?}", o.byte_order));
                note("location", format!("{:?}", o.location));
                note("aligned", (o.block_alignment != 0).to_string());
                note("inline", (o.max_inline_block_bytes != 0).to_string());
                note("application", o.creator_application.is_some().to_string());
                note("os", o.creator_os.is_some().to_string());
                note("time", format!("{:?}", o.creation_time));
                note("layout", format!("{:?}", o.fits_layout));
                note("padding", format!("{:?}", o.fits_string_padding));
                note("sums", o.fits_checksum.to_string());
                match o.compression {
                    None => note("codec", "none".to_owned()),
                    Some(c) => {
                        note("codec", format!("{:?}", c.codec));
                        note("shuffle", c.shuffle.to_string());
                        note("level", c.level.is_some().to_string());
                        note(
                            "subblocks",
                            match c.subblocks {
                                Subblocks::Bytes(_) => "Bytes".to_owned(),
                                other => format!("{other:?}"),
                            },
                        )
                    }
                };
                // The converter names, which `WriteOptions`' `Debug` prints in attachment order.
                let debug = format!("{o:?}");
                let list = |field: &str| -> Vec<String> {
                    let at =
                        debug.find(&format!("{field}: [")).expect("the field") + field.len() + 3;
                    let end = at + debug[at..].find(']').expect("the list's end");
                    debug[at..end]
                        .split(", ")
                        .filter(|s| !s.is_empty())
                        .map(|s| s.trim_matches('"').to_owned())
                        .collect()
                };
                note("metadata", list("metadata_converters").len().to_string());
                for name in list("sample_converters") {
                    note("sample", name);
                }
            }
            let want: Vec<String> = [
                "conformance=Strict",
                "conformance=Lenient",
                "checksum=None",
                "checksum=Some(Sha1)",
                "checksum=Some(Sha256)",
                "checksum=Some(Sha512)",
                "checksum=Some(Sha3_256)",
                "checksum=Some(Sha3_512)",
                "byte_order=Little",
                "byte_order=Big",
                "aligned=false",
                "aligned=true",
                "inline=false",
                "inline=true",
                "application=false",
                "application=true",
                "os=false",
                "os=true",
                "layout=Derived",
                "layout=PrimaryImage",
                "layout=Extensions",
                "padding=Eight",
                "padding=Natural",
                "sums=false",
                "sums=true",
                "codec=none",
                "codec=Zlib",
                "codec=Lz4",
                "shuffle=false",
                "shuffle=true",
                "level=false",
                "level=true",
                "subblocks=Auto",
                "subblocks=Whole",
                "subblocks=Bytes",
                "metadata=0",
                "metadata=1",
                "metadata=2",
                "sample=normalize",
                "sample=physical-f32",
                "sample=physical-f64",
            ]
            .iter()
            .map(|s| (*s).to_owned())
            .chain(
                [
                    BlockLocation::Attachment,
                    BlockLocation::EmbeddedBase64,
                    BlockLocation::EmbeddedBase16,
                ]
                .iter()
                .map(|l| format!("location={l:?}")),
            )
            .chain(
                // The fuzz build has no zstd encoder, and a copy is never drawn one it cannot
                // write; the general draws state it all the same, for the refusal at 2b.
                (draw != "copy" || cfg!(feature = "libzstd"))
                    .then(|| format!("codec={:?}", Codec::Zstd)),
            )
            .filter(|w| {
                // What the definitions fix: a copy is `Lenient`, has no converter, and with the
                // `checksum` feature off states no digest.
                let fixed = draw == "copy"
                    && (w == "conformance=Strict"
                        || w.starts_with("metadata=1")
                        || w.starts_with("metadata=2")
                        || w.starts_with("sample=")
                        || (!cfg!(feature = "checksum") && w.starts_with("checksum=Some")));
                // A draw for a file sets only the target's own settings: the other format's
                // are refused at step 1, a refusal no file causes. Only `Anything` states them.
                let fits_only = ["layout=", "padding=", "sums="]
                    .iter()
                    .any(|f| w.starts_with(f));
                let xisf_only = [
                    "checksum=",
                    "byte_order=",
                    "location=",
                    "aligned=",
                    "inline=",
                    "application=",
                    "os=",
                    "codec=",
                    "shuffle=",
                    "level=",
                    "subblocks=",
                ]
                .iter()
                .any(|f| w.starts_with(f) && *w != "codec=none" && *w != "checksum=None");
                let foreign = draw != "Anything"
                    && match format {
                        Format::Fits => xisf_only,
                        _ => {
                            fits_only
                                && !w.ends_with("=false")
                                && !w.ends_with("=Derived")
                                && !w.ends_with("=Eight")
                        }
                    };
                !fixed && !foreign
            })
            .collect();
            let missing: Vec<&String> = want.iter().filter(|w| !seen.contains(*w)).collect();
            assert!(
                missing.is_empty(),
                "{draw} draws for {format:?} never reach {missing:?}"
            );
            let times = seen.iter().filter(|s| s.starts_with("time=")).count();
            assert!(
                times >= 3,
                "{draw} draws for {format:?} reach {times} creation times"
            );
            // The caller converters, interpreted from the input, are `Anything`'s alone: a file
            // states no caller code.
            if draw == "Anything" {
                for name in ["decline", "unchanged", "bytes", "bounded", "widen"] {
                    assert!(
                        seen.contains(&format!("sample={name}")),
                        "{draw} draws for {format:?} never reach the caller converter {name}"
                    );
                }
            }
        }
    }
}

/// `write_structured` feeds every surface caller text reaches: FITS cards and XML attributes
/// through keywords at both scopes and image attributes holding text, XML character data
/// through `String` properties, and the XML document's own structure through properties at
/// both scopes and several images.
#[test]
fn the_document_draw_reaches_every_surface() {
    use astroframe::PropertyType;
    use input::{Input, document};
    use std::collections::BTreeSet;
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as u8
    };
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for _ in 0..20_000 {
        let bytes: Vec<u8> = (0..256).map(|_| next()).collect();
        let d = document(&mut Input::new(&bytes));
        if !d.keywords().is_empty() {
            seen.insert("document keyword");
        }
        if !d.properties().is_empty() {
            seen.insert("document property");
        }
        if d.images().len() > 1 {
            seen.insert("several images");
        }
        let properties = d
            .properties()
            .iter()
            .chain(d.images().iter().flat_map(|i| i.properties()));
        for p in properties {
            if *p.property_type() == PropertyType::String {
                seen.insert("string property");
            }
        }
        for image in d.images() {
            if !image.keywords().is_empty() {
                seen.insert("image keyword");
            }
            if !image.properties().is_empty() {
                seen.insert("image property");
            }
            if image.id.is_some() {
                seen.insert("attribute text");
            }
        }
    }
    let want = [
        "document keyword",
        "document property",
        "several images",
        "string property",
        "image keyword",
        "image property",
        "attribute text",
    ];
    let missing: Vec<&&str> = want.iter().filter(|w| !seen.contains(**w)).collect();
    assert!(
        missing.is_empty(),
        "the document draw never reaches {missing:?}"
    );
}
