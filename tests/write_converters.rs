//! Steps 3a and 3b of the write validation order: the metadata converters, what the plan finds
//! each one changed, the sample converters and their three answers, what the plan does with a
//! conversion, the keyword edit that follows one, and the three converters the crate ships.
//!
//! A plan reads no sample, so everything here is graded on the plan: its findings, its
//! document, its image reports and its residency. What a conversion function returns is graded
//! sample by sample beside the plan, in `src/write/sample_convert.rs`.

#![cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use astroframe::{
    BlockBytes, BlockDimensions, ByteOrder, Cause, Cfa, ColorSpace, Conversion, ConvertContext,
    DisplayFunction, Document, Effect, FeedOrder, Finding, Format, ImageSpec, ImageType, Keyword,
    Orientation, PixelStorage, Property, PropertyType, Resolution, ResolutionUnit, SampleConverter,
    SampleFormat, SampleRange, Subject, WriteOptions, WritePlan,
};
use common::kind;

/// A target this build writes: FITS where it can, else XISF.
fn target() -> Format {
    if cfg!(feature = "fits") {
        Format::Fits
    } else {
        Format::Xisf
    }
}

/// The targets this build writes.
fn targets() -> Vec<Format> {
    let mut out = Vec::new();
    if cfg!(feature = "fits") {
        out.push(Format::Fits);
    }
    if cfg!(feature = "xisf") {
        out.push(Format::Xisf);
    }
    out
}

fn image(format: SampleFormat) -> ImageSpec {
    ImageSpec::new(4, 3, 1, format).expect("sizes")
}

fn range(lo: f64, hi: f64) -> SampleRange {
    SampleRange::new(lo, hi).expect("a range")
}

/// What a finding is about, compactly.
fn subject(f: &Finding) -> String {
    match f.subject() {
        Subject::Samples => "samples".to_owned(),
        Subject::Attribute(name) => format!("attribute {name}"),
        Subject::Keyword(k) => format!("keyword {}={}", k.name(), k.value()),
        Subject::Property(p) => format!("property {}", p.id()),
        Subject::Keywords => "keywords".to_owned(),
        Subject::Properties => "properties".to_owned(),
        Subject::Setting(name) => format!("setting {name}"),
        Subject::Document => "document".to_owned(),
        other => format!("{other:?}"),
    }
}

/// A finding as one line: image, effect, cause or change, subject, converter.
fn line(f: &Finding) -> String {
    let image = f.image().map_or("-".to_owned(), |i| i.to_string());
    let why = match (f.cause(), f.change()) {
        (Some(cause), _) => format!("{cause:?}"),
        (None, Some(change)) => format!("{change:?}"),
        (None, None) => "-".to_owned(),
    };
    format!(
        "{image} {:?} {why} {} by {}",
        f.effect(),
        subject(f),
        f.converter().unwrap_or("-")
    )
}

/// The findings a converter is behind, as lines, after checking the shape every one has: a
/// `Converted` finding has no position and no cause, a change and a converter; a refusal a
/// converter caused has a cause and a converter, and no change.
#[track_caller]
fn by_converters(plan: &WritePlan) -> Vec<String> {
    let mut out = Vec::new();
    for f in plan.report().findings() {
        if f.effect() == Effect::Converted {
            assert_eq!(f.position(), None, "{}", line(f));
            assert_eq!(f.cause(), None, "{}", line(f));
            assert!(f.change().is_some(), "{}", line(f));
            assert!(f.converter().is_some(), "{}", line(f));
            out.push(line(f));
        } else if matches!(f.cause(), Some(Cause::Converter | Cause::Declined)) {
            assert_eq!(f.effect(), Effect::Refused, "{}", line(f));
            assert_eq!(f.change(), None, "{}", line(f));
            assert!(f.converter().is_some(), "{}", line(f));
            out.push(line(f));
        } else {
            assert_eq!(f.converter(), None, "{}", line(f));
            assert_eq!(f.change(), None, "{}", line(f));
        }
    }
    out
}

/// The class a refused plan's error has.
fn class(plan: WritePlan) -> &'static str {
    assert!(plan.is_refused());
    kind(&plan.require_lossless().expect_err("a refused plan"))
}

// ------------------------------------------------------------------ step 3a

/// A metadata converter edits the plan's copy, with the API that builds a document, and the
/// caller's document is untouched; the plan's document is the one place the result is read.
#[test]
fn a_metadata_converter_edits_the_plans_copy_and_not_the_callers() {
    let mut document = Document::new();
    for _ in 0..3 {
        let mut i = image(SampleFormat::U16);
        i.keywords_mut()
            .push(Keyword::string("OBSERVER", "someone"));
        document.push(i);
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let options = WriteOptions::new(target()).with_metadata_converter(
        "scrub",
        move |document: &mut Document, _: &ConvertContext| {
            counted.fetch_add(1, Ordering::Relaxed);
            for image in document.images_mut() {
                image.keywords_mut().retain(|k| k.name() != "OBSERVER");
            }
            document
                .keywords_mut()
                .push(Keyword::string("ORIGIN", "pipeline"));
        },
    );
    let plan = options.plan(&document);
    // One hook over the whole document: once per call to `plan`, however many images.
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        by_converters(&plan),
        [
            "- Converted Added keyword ORIGIN=pipeline by scrub",
            "0 Converted Removed keyword OBSERVER=someone by scrub",
            "1 Converted Removed keyword OBSERVER=someone by scrub",
            "2 Converted Removed keyword OBSERVER=someone by scrub",
        ]
    );
    assert_eq!(plan.document().keywords().len(), 1);
    assert!(
        plan.document()
            .images()
            .iter()
            .all(|i| i.keywords().is_empty())
    );
    assert!(document.keywords().is_empty());
    assert!(document.images().iter().all(|i| i.keywords().len() == 1));
    // A removal is a `Converted` finding: it counts against `is_verbatim()` alone.
    assert!(plan.metadata_lossless() && plan.samples_lossless() && plan.is_lossless());
    assert!(!plan.is_verbatim());
    let _ = options.plan(&document);
    assert_eq!(calls.load(Ordering::Relaxed), 2, "once per call");
    let _ = plan.require_lossless().expect("a removal is not a loss");
}

/// What a converter produces is judged exactly as the caller's input is, by every rule after
/// it: here a keyword the rules refuse to carry, added by the converter.
#[test]
fn a_metadata_converter_runs_before_every_rule() {
    for target in targets() {
        let options = WriteOptions::new(target).with_metadata_converter("bad", |d, _| {
            d.images_mut()[0]
                .keywords_mut()
                .push(Keyword::string("OBJECT", "caf\u{e9}"));
        });
        let plan = options.plan(&Document::from(image(SampleFormat::U16)));
        let judged: Vec<String> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| f.effect() != Effect::Converted && subject(f).starts_with("keyword OBJECT"))
            .map(line)
            .collect();
        assert!(!judged.is_empty(), "{target:?}: {}", plan.report());
    }
}

/// A converter with nothing to do leaves the document alone, and the ordinary rules give the
/// verdict: a bounds supplier that finds no range leaves the float image refused for exactly
/// that, and one that finds a range lifts the refusal.
#[cfg(feature = "xisf")]
#[test]
fn a_bounds_supplier_is_judged_by_the_ordinary_rules() {
    let float = Document::from(image(SampleFormat::F32));
    let supplier = |found: Option<SampleRange>| {
        WriteOptions::new(Format::Xisf).with_metadata_converter("bounds", move |d, context| {
            assert_eq!(context.target(), Format::Xisf);
            if let Some(found) = found {
                d.images_mut()[0].bounds = Some(found);
            }
        })
    };
    let none = supplier(None).plan(&float);
    let refused: Vec<String> = none
        .report()
        .findings()
        .iter()
        .filter(|f| f.effect() == Effect::Refused)
        .map(line)
        .collect();
    assert_eq!(refused, ["0 Refused Conformance attribute bounds by -"]);
    assert!(by_converters(&none).is_empty());
    let found = supplier(Some(range(0.0, 1.0))).plan(&float);
    assert!(!found.is_refused(), "{}", found.report());
    assert_eq!(
        by_converters(&found),
        ["0 Converted Replaced attribute bounds by bounds"]
    );
}

/// Each converter sees the document as the previous one left it, in attachment order, and the
/// metadata converters attached after a sample converter still run before it.
#[test]
fn each_metadata_converter_sees_the_previous_ones_result() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (first, second) = (Arc::clone(&seen), Arc::clone(&seen));
    let sample_saw = Arc::new(std::sync::Mutex::new(None));
    let saw = Arc::clone(&sample_saw);
    let options = WriteOptions::new(target())
        .with_metadata_converter("first", move |d, _| {
            first.lock().unwrap().push(d.keywords().len());
            d.keywords_mut().push(Keyword::literal("FIRST", "1"));
        })
        .with_sample_converter(SampleConverter::new("sees", move |image, _| {
            *saw.lock().unwrap() = Some((image.sample_format(), image.keywords().len()));
            Conversion::unchanged()
        }))
        .with_metadata_converter("second", move |d, _| {
            second.lock().unwrap().push(d.keywords().len());
            d.images_mut()[0]
                .keywords_mut()
                .push(Keyword::literal("SECOND", "2"));
        });
    let plan = options.plan(&Document::from(image(SampleFormat::U16)));
    assert_eq!(*seen.lock().unwrap(), [0, 1]);
    // `prepare` receives the image as the metadata converters left it.
    assert_eq!(*sample_saw.lock().unwrap(), Some((SampleFormat::U16, 1)));
    assert_eq!(
        by_converters(&plan),
        [
            "- Converted Added keyword FIRST=1 by first",
            "0 Converted Added keyword SECOND=2 by second",
        ]
    );
}

/// A name is a label: two converters may share one and both run, and every change each makes
/// is reported under it, a rewrite of a value's spelling included.
#[test]
fn a_converters_name_labels_its_changes_and_may_repeat() {
    let mut i = image(SampleFormat::U16);
    i.keywords_mut().push(Keyword::literal("EXPTIME", "3.0e2"));
    let upper = |d: &mut Document, _: &ConvertContext| {
        for k in d.images_mut()[0].keywords_mut() {
            if k.value().contains('e') {
                *k = Keyword::literal(k.name(), &k.value().to_uppercase());
            }
        }
    };
    let options = WriteOptions::new(target())
        .with_metadata_converter("same", upper)
        .with_metadata_converter("same", |d, _| {
            d.keywords_mut().push(Keyword::literal("X", "1"));
        });
    let plan = options.plan(&Document::from(i));
    assert_eq!(
        by_converters(&plan),
        [
            "0 Converted Removed keyword EXPTIME=3.0e2 by same",
            "0 Converted Added keyword EXPTIME=3.0E2 by same",
            "- Converted Added keyword X=1 by same",
        ]
    );
    let debug = format!("{options:?}");
    assert!(
        debug.contains(r#"metadata_converters: ["same", "same"]"#),
        "{debug}"
    );
}

/// The comparison: surplus occurrences of a tuple, its last ones, are `Removed` or `Added`
/// holding the item, and the list is `Reordered` once when what remains is out of order.
#[test]
fn the_comparison_finds_surplus_occurrences_and_one_reordering() {
    let k = |name: &str| Keyword::literal(name, "1");
    let p = |id: &str| Property::new(id, PropertyType::String, "v");
    let mut i = image(SampleFormat::U16);
    *i.keywords_mut() = vec![k("A"), k("B"), k("A"), k("C")];
    *i.properties_mut() = vec![p("P:a"), p("P:b")];
    let options = WriteOptions::new(target()).with_metadata_converter("shuffle", move |d, _| {
        let image = &mut d.images_mut()[0];
        *image.keywords_mut() = vec![k("C"), k("A"), k("B"), k("D")];
        *image.properties_mut() = vec![p("P:b"), p("P:a"), p("P:a")];
    });
    let plan = options.plan(&Document::from(i));
    assert_eq!(
        by_converters(&plan),
        [
            "0 Converted Removed keyword A=1 by shuffle",
            "0 Converted Added keyword D=1 by shuffle",
            "0 Converted Reordered keywords by shuffle",
            "0 Converted Added property P:a by shuffle",
            "0 Converted Reordered properties by shuffle",
        ]
    );
    // The surplus `A` is the last one before, so what remains of `A B A` beside `B A` is out
    // of order. The finding holds the item, never a position.
    let mut j = image(SampleFormat::U16);
    *j.keywords_mut() = vec![k("A"), k("B"), k("A")];
    let last = WriteOptions::new(target())
        .with_metadata_converter("drop", move |d, _| {
            *d.images_mut()[0].keywords_mut() = vec![k("B"), k("A")];
        })
        .plan(&Document::from(j));
    assert_eq!(
        by_converters(&last),
        [
            "0 Converted Removed keyword A=1 by drop",
            "0 Converted Reordered keywords by drop",
        ]
    );
    let removed = plan
        .report()
        .findings()
        .iter()
        .find(|f| f.change() == Some(astroframe::Change::Removed))
        .expect("a removal");
    assert_eq!(removed.position(), None);
}

/// A list a converter only reached through its `_mut` accessor, rewriting nothing, is compared
/// and found equal: no finding.
#[test]
fn a_list_reached_and_left_equal_is_no_finding() {
    let mut i = image(SampleFormat::U16);
    i.keywords_mut().push(Keyword::literal("A", "1"));
    let options = WriteOptions::new(target()).with_metadata_converter("touch", |d, _| {
        let list = d.images_mut()[0].keywords_mut();
        let k = list.pop().expect("one");
        list.push(k);
    });
    let plan = options.plan(&Document::from(i));
    assert!(by_converters(&plan).is_empty(), "{}", plan.report());
    assert!(plan.is_verbatim());
}

/// Each of the eleven fields that differs is one `Replaced` on the attribute, in declaration
/// order; floating-point fields compare by bit pattern.
#[test]
fn each_differing_field_is_one_replaced_attribute() {
    let mut i = image(SampleFormat::U16);
    i.offset = Some(0.0);
    i.bounds = Some(range(0.0, 1.0));
    let options = WriteOptions::new(target()).with_metadata_converter("fields", |d, _| {
        let i = &mut d.images_mut()[0];
        i.bounds = Some(range(0.0, 1.0)); // equal by bits: no finding
        i.color_space = Some(ColorSpace::Gray);
        i.pixel_storage = Some(PixelStorage::Planar);
        i.offset = Some(-0.0); // equal by `==`, not by bits
        i.orientation = Some(Orientation::Flip);
        i.image_type = Some(ImageType::Dark);
        i.id = Some(Arc::from("id"));
        i.uuid = Some(Arc::from("uuid"));
        i.cfa = Some(Cfa::new("RGGB", 2, 2));
        i.resolution = Some(Resolution::new(2.0, 2.0, ResolutionUnit::Centimetre));
        i.display_function = Some(DisplayFunction::default());
    });
    let plan = options.plan(&Document::from(i));
    let replaced: Vec<String> = by_converters(&plan)
        .into_iter()
        .filter(|l| l.contains("attribute"))
        .collect();
    let names = [
        "color_space",
        "pixel_storage",
        "offset",
        "orientation",
        "image_type",
        "id",
        "uuid",
        "cfa",
        "resolution",
        "display_function",
    ];
    let want: Vec<String> = names
        .iter()
        .map(|n| format!("0 Converted Replaced attribute {n} by fields"))
        .collect();
    assert_eq!(replaced, want);
    let bounds = WriteOptions::new(target())
        .with_metadata_converter("bounds", |d, _| {
            d.images_mut()[0].bounds = Some(range(0.0, 2.0))
        })
        .plan(&Document::from(image(SampleFormat::U16)));
    assert_eq!(
        by_converters(&bounds),
        ["0 Converted Replaced attribute bounds by bounds"]
    );
}

/// A block value is read with `as_bytes()` and replaced with `with_bytes`. Two values are equal
/// when their dimensions, byte order and contents are, whatever allocation holds them.
#[test]
fn block_values_compare_by_contents() {
    let block = |bytes: Vec<u8>| {
        BlockBytes::new(
            bytes,
            BlockDimensions::Vector { length: 4 },
            ByteOrder::Little,
        )
    };
    let mut i = image(SampleFormat::U16);
    i.properties_mut().push(Property::block(
        "P:blob",
        PropertyType::UI8Vector,
        block(vec![1, 2, 3, 4]),
    ));
    let rewrite = |bytes: Vec<u8>| {
        WriteOptions::new(target()).with_metadata_converter("blocks", move |d, _| {
            for p in d.images_mut()[0].properties_mut() {
                let copy = p.value().as_bytes().expect("bytes").as_slice().to_vec();
                assert_eq!(copy, [1, 2, 3, 4]);
                *p = p.clone().with_bytes(block(bytes.clone()));
            }
        })
    };
    let document = Document::from(i);
    let same = rewrite(vec![1, 2, 3, 4]).plan(&document);
    assert!(by_converters(&same).is_empty(), "{}", same.report());
    let other = rewrite(vec![1, 2, 3, 5]).plan(&document);
    assert_eq!(
        by_converters(&other),
        [
            "0 Converted Removed property P:blob by blocks",
            "0 Converted Added property P:blob by blocks",
        ]
    );
}

/// A converter that leaves another image count, or another geometry, sample format, scaling or
/// feed order at an index, refuses the plan once, `Converter`, on the document, under its
/// name; the class is `InvalidRequest`. Its edits are not kept.
#[test]
fn a_converter_that_changes_what_the_samples_are_refuses_the_plan() {
    type Edit = fn(&mut Document);
    let edits: [(&str, Edit); 6] = [
        ("count", |d| d.push(image(SampleFormat::U16))),
        ("geometry", |d| {
            d.images_mut()[0] = ImageSpec::new(4, 4, 1, SampleFormat::U16).expect("sizes")
        }),
        ("format", |d| {
            let i = &mut d.images_mut()[0];
            *i = i
                .clone()
                .with_sample_format(SampleFormat::F32)
                .expect("sizes");
        }),
        ("scaling", |d| {
            let i = &mut d.images_mut()[0];
            *i = i.clone().with_fits_scaling(1.0, 32768.0).expect("a pair");
        }),
        ("feed", |d| {
            let i = &mut d.images_mut()[0];
            *i = i.clone().with_feed_order(FeedOrder::RowInterleaved);
        }),
        ("emptied", |d| *d = Document::new()),
    ];
    for (name, edit) in edits {
        let options = WriteOptions::new(target())
            .with_metadata_converter(name, move |d, _| {
                d.keywords_mut().push(Keyword::literal("EDITED", "T"));
                edit(d);
            })
            .with_metadata_converter("after", |d, _| {
                assert!(
                    d.keywords().is_empty(),
                    "the faulty converter's edits are gone"
                );
            });
        let plan = options.plan(&Document::from(image(SampleFormat::U16)));
        assert_eq!(
            by_converters(&plan),
            [format!("- Refused Converter document by {name}")],
            "{name}"
        );
        assert!(plan.document().keywords().is_empty(), "{name}");
        assert_eq!(class(plan), "InvalidRequest", "{name}");
    }
}

/// The check is per index and on those four facts: two images of equal shape swapped pass it,
/// and show as the changes that turn one image's metadata into the other's.
#[test]
fn swapping_two_images_of_equal_shape_passes_the_check() {
    let mut a = image(SampleFormat::U16);
    a.keywords_mut().push(Keyword::literal("NAME", "'a'"));
    let mut b = image(SampleFormat::U16);
    b.keywords_mut().push(Keyword::literal("NAME", "'b'"));
    let mut document = Document::from(a);
    document.push(b);
    let options = WriteOptions::new(target())
        .with_metadata_converter("swap", |d, _| d.images_mut().swap(0, 1));
    let plan = options.plan(&document);
    assert!(!plan.is_refused(), "{}", plan.report());
    assert_eq!(
        by_converters(&plan),
        [
            "0 Converted Removed keyword NAME='a' by swap",
            "0 Converted Added keyword NAME='b' by swap",
            "1 Converted Removed keyword NAME='b' by swap",
            "1 Converted Added keyword NAME='a' by swap",
        ]
    );
}

/// A panic in a metadata converter or in a sample converter's `prepare` unwinds through `plan`,
/// which holds no sink, and the options value stays usable.
#[test]
fn a_panicking_converter_unwinds_and_the_options_stay_usable() {
    let document = Document::from(image(SampleFormat::U16));
    let calls = Arc::new(AtomicUsize::new(0));
    let (meta, sample) = (Arc::clone(&calls), Arc::clone(&calls));
    let options = WriteOptions::new(target())
        .with_metadata_converter("once", move |_, _| {
            if meta.fetch_add(1, Ordering::Relaxed) == 0 {
                panic!("first call");
            }
        })
        .with_sample_converter(SampleConverter::new("twice", move |_, _| {
            if sample.fetch_add(1, Ordering::Relaxed) == 2 {
                panic!("third call");
            }
            Conversion::unchanged()
        }));
    assert!(catch_unwind(AssertUnwindSafe(|| options.plan(&document))).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| options.plan(&document))).is_err());
    let plan = options.plan(&document);
    assert!(plan.is_verbatim(), "{}", plan.report());
}

/// The options are shared by reference across threads with converters attached, and a clone
/// carries them.
#[test]
fn options_with_converters_serve_a_batch_across_threads() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let options = WriteOptions::new(target())
        .with_metadata_converter("count", move |_, _| {
            counted.fetch_add(1, Ordering::Relaxed);
        })
        .with_sample_converter(SampleConverter::normalize());
    let clone = options.clone();
    std::thread::scope(|scope| {
        for options in [&options, &clone, &options, &clone] {
            scope.spawn(move || {
                let plan = options.plan(&Document::from(image(SampleFormat::U8)));
                assert!(!plan.samples_lossless());
            });
        }
    });
    assert_eq!(calls.load(Ordering::Relaxed), 4);
    let debug = format!("{clone:?}");
    assert!(
        debug.contains(r#"metadata_converters: ["count"], sample_converters: ["normalize"]"#),
        "{debug}"
    );
}

/// A pushed header's array-describing primary list is recorded on the caller's document, and
/// the plan reads the record there: a converter that rebuilds the document cannot clear it.
#[cfg(all(feature = "read", feature = "fits"))]
#[test]
fn the_left_out_primary_record_is_read_from_the_callers_document() {
    use astroframe::Reader;
    use common::{Hdu, file};
    let bytes = file(&[
        Hdu::primary().image_2d(8, 2, 2).data_u8(&[9; 4]),
        Hdu::extension("IMAGE")
            .image_2d(8, 2, 2)
            .card("PCOUNT", "0")
            .card("GCOUNT", "1")
            .data(vec![1; 4]),
    ]);
    let mut reader = Reader::seekable(std::io::Cursor::new(bytes)).expect("a source");
    let mut document = Document::new();
    reader.next_image().expect("advances");
    reader.next_image().expect("advances");
    document
        .push_header(&reader.current_header().expect("a header"))
        .expect("one source");
    let note = |plan: &WritePlan| {
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.subject() == Subject::Document && f.effect() == Effect::Note)
            .any(|f| {
                f.detail()
                    .starts_with("the source's primary HDU held an array")
            })
    };
    let options = WriteOptions::new(Format::Fits).with_metadata_converter("rebuild", |d, _| {
        let images = d.images().to_vec();
        *d = Document::new();
        for image in images {
            d.push(image);
        }
    });
    assert!(note(&WriteOptions::new(Format::Fits).plan(&document)));
    let plan = options.plan(&document);
    assert!(note(&plan), "{}", plan.report());
}

/// The library ships no metadata converter: a property and a keyword that some policy would
/// map are carried as stated, with no `Converted` finding.
#[test]
fn no_metadata_converter_is_attached_by_default() {
    let mut i = image(SampleFormat::U16);
    i.keywords_mut()
        .push(Keyword::string("IMAGETYP", "Dark Frame"));
    i.keywords_mut().push(Keyword::string("BAYERPAT", "RGGB"));
    for target in targets() {
        let plan = WriteOptions::new(target).plan(&Document::from(i.clone()));
        assert!(by_converters(&plan).is_empty(), "{target:?}");
        assert_eq!(plan.document().images()[0].image_type, None);
        assert_eq!(plan.document().images()[0].cfa, None);
    }
}

// ------------------------------------------------------------------ step 3b

/// A caller's own converter, as sketched: `decline` takes a formatted `String`, and `Debug`
/// prints the name.
fn high_byte() -> SampleConverter {
    SampleConverter::new("high-byte", |image, _context| match image.sample_format() {
        SampleFormat::U8 => Conversion::unchanged(),
        SampleFormat::U16 => Conversion::map(|v: u16| (v >> 8) as u8),
        other => Conversion::decline(format!("{other:?} samples have no high byte to keep")),
    })
}

#[test]
fn a_callers_own_converter_compiles_as_sketched() {
    let converter = high_byte();
    assert_eq!(format!("{converter:?}"), r#"SampleConverter("high-byte")"#);
    for (format, want) in [
        (SampleFormat::U8, vec![]),
        (
            SampleFormat::U16,
            vec!["0 Converted Replaced samples by high-byte"],
        ),
        (
            SampleFormat::I32,
            vec!["0 Refused Declined samples by high-byte"],
        ),
    ] {
        let plan = WriteOptions::new(target())
            .with_sample_converter(converter.clone())
            .plan(&Document::from(image(format)));
        assert_eq!(by_converters(&plan), want, "{format:?}");
        if format == SampleFormat::I32 {
            let declined = &plan.report().findings()[0];
            assert_eq!(declined.detail(), "I32 samples have no high byte to keep");
            assert_eq!(class(plan), "Unsupported");
        }
    }
}

/// Each converter is asked per image in attachment order, and the first answer other than
/// `unchanged` decides: no later converter is asked for that image, after a `map` or a
/// `decline`. `prepare` is called at most once per image per plan.
#[test]
fn the_first_answer_other_than_unchanged_decides() {
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let converter = |name: &'static str, answer: fn(SampleFormat) -> Option<Conversion>| {
        let asked = Arc::clone(&asked);
        SampleConverter::new(name, move |image, _| {
            asked.lock().unwrap().push((name, image.sample_format()));
            answer(image.sample_format()).unwrap_or_else(Conversion::unchanged)
        })
    };
    let options = WriteOptions::new(target())
        .with_sample_converter(converter("u8-only", |f| {
            (f == SampleFormat::U8).then(|| Conversion::map(|v: u8| f32::from(v)))
        }))
        .with_sample_converter(converter("declines-i16", |f| {
            (f == SampleFormat::I16).then(|| Conversion::decline("no"))
        }))
        .with_sample_converter(converter("everything", |f| {
            Some(match f {
                SampleFormat::I16 => Conversion::map(|v: i16| f64::from(v)),
                _ => Conversion::map(|v: u16| f32::from(v)),
            })
        }));
    let mut document = Document::from(image(SampleFormat::U8));
    document.push(image(SampleFormat::I16));
    document.push(image(SampleFormat::U16));
    let plan = options.plan(&document);
    assert_eq!(
        *asked.lock().unwrap(),
        [
            ("u8-only", SampleFormat::U8),
            ("u8-only", SampleFormat::I16),
            ("declines-i16", SampleFormat::I16),
            ("u8-only", SampleFormat::U16),
            ("declines-i16", SampleFormat::U16),
            ("everything", SampleFormat::U16),
        ]
    );
    assert_eq!(
        by_converters(&plan),
        [
            "0 Converted Replaced samples by u8-only",
            "1 Refused Declined samples by declines-i16",
            "2 Converted Replaced samples by everything",
        ]
    );
    let formats: Vec<_> = plan
        .document()
        .images()
        .iter()
        .map(ImageSpec::sample_format)
        .collect();
    assert_eq!(
        formats,
        [SampleFormat::F32, SampleFormat::I16, SampleFormat::F32]
    );
}

/// An image every attached converter answers `unchanged` for has no finding and is lossless:
/// the verdict follows the conversion that applies, never the converter attached.
#[test]
fn no_conversion_applies_when_every_converter_answers_unchanged() {
    let options = WriteOptions::new(target())
        .with_sample_converter(SampleConverter::new("never", |_, _| {
            Conversion::unchanged().with_bounds(range(0.0, 1.0))
        }))
        .with_sample_converter(SampleConverter::physical_f32().where_refused());
    let plan = options.plan(&Document::from(image(SampleFormat::U16)));
    assert!(by_converters(&plan).is_empty(), "{}", plan.report());
    assert!(plan.is_verbatim());
    let _ = plan.require_lossless().expect("lossless");
}

/// A conversion the caller makes by hand, describing the result with `with_sample_format`, is
/// not reported: the plan is shown that image alone.
#[test]
fn a_conversion_made_by_hand_is_not_reported() {
    let mut by_hand = image(SampleFormat::U16)
        .with_sample_format(SampleFormat::F32)
        .expect("sizes");
    by_hand.bounds = Some(range(0.0, 1.0));
    let plan = WriteOptions::new(target()).plan(&Document::from(by_hand));
    assert!(by_converters(&plan).is_empty());
    assert!(plan.samples_lossless(), "{}", plan.report());
}

/// A `map` whose input type is not the image's format is the converter's fault: refused,
/// `Converter`, on the samples, under its name, and the class is `InvalidRequest`.
#[test]
fn a_map_of_another_input_type_is_the_converters_fault() {
    let options = WriteOptions::new(target())
        .with_sample_converter(SampleConverter::new("wrong", |_, _| {
            Conversion::map(|v: u8| f32::from(v))
        }));
    let plan = options.plan(&Document::from(image(SampleFormat::U16)));
    assert_eq!(
        by_converters(&plan),
        ["0 Refused Converter samples by wrong"]
    );
    assert_eq!(
        plan.document().images()[0].sample_format(),
        SampleFormat::U16
    );
    assert_eq!(class(plan), "InvalidRequest");
}

/// The converted image is the described one with three facts replaced: its format is `O`, it
/// states no scaling, and its `bounds` is what the conversion stated. The findings come in
/// order: the samples, the range when it changed, then the keyword edit. The report states the
/// written format, the plan's document's, and the format supplied.
#[test]
fn a_conversion_replaces_three_facts_and_is_recorded_in_order() {
    let mut i = ImageSpec::new(5, 2, 3, SampleFormat::I16)
        .expect("sizes")
        .with_fits_scaling(1.0, 32768.0)
        .expect("a pair")
        .with_feed_order(FeedOrder::RowInterleaved);
    i.bounds = Some(range(0.0, 65535.0));
    i.keywords_mut().push(Keyword::literal("BLANK", "-32768"));
    i.keywords_mut().push(Keyword::string("BUNIT", "ADU"));
    let mut document = Document::from(i.clone());
    document
        .keywords_mut()
        .push(Keyword::literal("BLANK", "-1"));
    for target in targets() {
        let plan = WriteOptions::new(target)
            .with_sample_converter(SampleConverter::new("halve", |_, _| {
                Conversion::map(|v: i16| f64::from(v) / 2.0)
            }))
            .plan(&document);
        assert_eq!(
            by_converters(&plan),
            [
                "0 Converted Replaced samples by halve",
                "0 Converted Replaced attribute bounds by halve",
                "0 Converted Removed keyword BLANK=-32768 by halve",
            ],
            "{target:?}"
        );
        let written = &plan.document().images()[0];
        assert_eq!(written.sample_format(), SampleFormat::F64);
        assert_eq!(written.scaling(), None);
        assert_eq!(written.bounds.map(|r| (r.lo(), r.hi())), None);
        assert_eq!(written.geometry(), i.geometry());
        assert_eq!(written.feed_order(), FeedOrder::RowInterleaved);
        // `BUNIT` travels verbatim, and the edit reaches no document keyword.
        assert_eq!(written.keywords().len(), 1);
        assert_eq!(plan.document().keywords().len(), 1);
        let report = &plan.report().images()[0];
        assert_eq!(report.supplied_format(), SampleFormat::I16);
        assert_eq!(report.written_format(), SampleFormat::F64);
        assert_eq!(report.written_format(), written.sample_format());
        // A converted image is never sample-lossless.
        assert!(!plan.samples_lossless());
        let error = plan.require_lossless().expect_err("converted");
        assert_eq!(kind(&error), "Unsupported", "{target:?}");
    }
}

/// `with_bounds` states the converted image's range, and has no effect on the other two
/// answers. The range finding appears when the two ranges differ, and only then; going to FITS
/// the stated range is judged like any stated range, `NotWritten`.
#[test]
fn with_bounds_states_the_converted_range() {
    assert_eq!(
        format!("{:?}", Conversion::unchanged().with_bounds(range(0.0, 1.0))),
        format!("{:?}", Conversion::unchanged())
    );
    assert_eq!(
        format!(
            "{:?}",
            Conversion::decline("r").with_bounds(range(0.0, 1.0))
        ),
        format!("{:?}", Conversion::decline("r"))
    );
    let mut i = image(SampleFormat::U16);
    i.bounds = Some(range(0.0, 1.0));
    let stating = |lo: f64, hi: f64| {
        SampleConverter::new("stating", move |_, _| {
            Conversion::map(|v: u16| f32::from(v) / 65535.0).with_bounds(range(lo, hi))
        })
    };
    for target in targets() {
        let same = WriteOptions::new(target)
            .with_sample_converter(stating(0.0, 1.0))
            .plan(&Document::from(i.clone()));
        assert_eq!(
            by_converters(&same),
            ["0 Converted Replaced samples by stating"]
        );
        let other = WriteOptions::new(target)
            .with_sample_converter(stating(0.0, 2.0))
            .plan(&Document::from(i.clone()));
        assert_eq!(
            by_converters(&other),
            [
                "0 Converted Replaced samples by stating",
                "0 Converted Replaced attribute bounds by stating",
            ]
        );
        let bounds = other.document().images()[0].bounds.expect("stated");
        assert_eq!((bounds.lo(), bounds.hi()), (0.0, 2.0));
        let not_written = other.report().findings().iter().any(|f| {
            f.effect() == Effect::NotWritten && f.subject() == Subject::Attribute("bounds")
        });
        assert_eq!(not_written, target == Format::Fits, "{target:?}");
    }
}

/// A converted image whose byte count at the width of `O` is past `u64` is refused,
/// `TargetFormat`, on the samples: the size is recomputed at step 3b.
#[test]
fn a_converted_size_past_64_bits_is_refused() {
    let huge = ImageSpec::new(u32::MAX, u32::MAX, 1, SampleFormat::U8).expect("fits at U8");
    let plan = WriteOptions::new(target())
        .with_sample_converter(SampleConverter::physical_f32())
        .plan(&Document::from(huge));
    let first = &plan.report().findings()[0];
    assert_eq!(
        (first.effect(), first.cause(), first.subject()),
        (Effect::Refused, Some(Cause::TargetFormat), Subject::Samples),
        "{}",
        plan.report()
    );
    assert_eq!(first.converter(), None);
    assert_eq!(class(plan), "Unsupported");
}

/// Every step after 3b judges the converted image by the rules it applies to any image: a
/// signed result going to XISF is refused by the sample encoding, and an unsigned result going
/// to FITS is stored under its Table 11 pair.
#[test]
fn later_steps_judge_the_converted_image_as_any_image() {
    let to_i16 = SampleConverter::new("signed", |_, _| Conversion::map(|v: u8| i16::from(v)));
    let to_u16 = SampleConverter::new("unsigned", |_, _| Conversion::map(|v: u8| u16::from(v)));
    if cfg!(feature = "xisf") {
        let plan = WriteOptions::new(Format::Xisf)
            .with_sample_converter(to_i16)
            .plan(&Document::from(image(SampleFormat::U8)));
        let lines: Vec<String> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| f.subject() == Subject::Samples)
            .map(line)
            .collect();
        assert_eq!(
            lines,
            [
                "0 Converted Replaced samples by signed",
                "0 Refused TargetFormat samples by -",
            ]
        );
    }
    if cfg!(feature = "fits") {
        let plan = WriteOptions::new(Format::Fits)
            .with_sample_converter(to_u16)
            .plan(&Document::from(image(SampleFormat::U8)));
        let report = &plan.report().images()[0];
        assert_eq!(report.written_format(), SampleFormat::U16);
        assert_eq!(report.stored_format(), SampleFormat::I16);
        assert!(report.unsigned_offset());
    }
}

/// The settings are judged ahead of the converters: an ill-formed setting refuses the plan
/// first, ahead of a converter's decline.
#[cfg(feature = "xisf")]
#[test]
fn the_settings_are_judged_before_the_converters() {
    let plan = WriteOptions::new(Format::Xisf)
        .with_creator_application("")
        .with_sample_converter(SampleConverter::new("no", |_, _| Conversion::decline("no")))
        .plan(&Document::from(image(SampleFormat::U16)));
    let refused: Vec<String> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| f.effect() == Effect::Refused)
        .map(line)
        .collect();
    assert_eq!(
        refused,
        [
            "- Refused Invalid setting creator_application by -",
            "0 Refused Declined samples by no",
        ]
    );
    assert_eq!(class(plan), "InvalidRequest");
}

// ------------------------------------------------------------------ where_refused

/// `where_refused` asks only the images step 5.1 refuses with `TargetFormat`; every other is
/// `unchanged` without calling `prepare`, the caller's contradiction included, which stays an
/// `InvalidRequest`. The copies the target holds as stated are reported exact.
#[cfg(feature = "xisf")]
#[test]
fn where_refused_asks_only_what_the_target_cannot_hold() {
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let counting = SampleConverter::new("counting", move |image, _| {
        seen.lock().unwrap().push(image.sample_format());
        Conversion::map(|v: i16| f32::from(v)).with_bounds(range(-32768.0, 32767.0))
    })
    .where_refused();
    let options = WriteOptions::new(Format::Xisf)
        .with_sample_converter(SampleConverter::physical_f32().where_refused());
    let native = image(SampleFormat::U16);
    let signed = image(SampleFormat::I16);
    let contradiction = image(SampleFormat::U16)
        .with_fits_scaling(2.0, 0.0)
        .expect("a pair");

    let exact = options.plan(&Document::from(native.clone()));
    assert!(by_converters(&exact).is_empty());
    assert!(exact.samples_lossless() && exact.is_lossless());

    let mut batch = Document::from(native.clone());
    batch.push(signed.clone());
    let plan = options.plan(&batch);
    assert_eq!(
        by_converters(&plan),
        [
            "1 Converted Replaced samples by physical-f32",
            "1 Converted Replaced attribute bounds by physical-f32",
        ]
    );
    assert!(!plan.is_refused(), "{}", plan.report());
    assert!(!plan.samples_lossless());

    let mut mixed = Document::from(contradiction);
    mixed.push(signed);
    mixed.push(native);
    let plan = options.plan(&mixed);
    let lines = by_converters(&plan);
    assert!(lines.iter().all(|l| l.starts_with("1 ")), "{lines:?}");
    assert_eq!(class(plan), "InvalidRequest");
    let plan = WriteOptions::new(Format::Xisf)
        .with_sample_converter(counting)
        .plan(&mixed);
    assert_eq!(*asked.lock().unwrap(), [SampleFormat::I16]);
    let first = plan
        .report()
        .findings()
        .iter()
        .find(|f| f.effect() == Effect::Refused)
        .expect("the contradiction");
    assert_eq!(
        (first.image(), first.cause()),
        (Some(0), Some(Cause::Invalid))
    );
}

// ------------------------------------------------------------------ the keyword edit

/// The four names step 3b edits, for the findings of the rules after it.
fn edited(name: &str) -> bool {
    matches!(name.trim(), "BITPIX" | "BSCALE" | "BZERO" | "BLANK")
}

/// No rule after step 3b reports a copy of the four names as a loss.
#[track_caller]
fn no_loss_on_the_edited_names(plan: &WritePlan) {
    for f in plan.report().findings() {
        if let Subject::Keyword(k) = f.subject() {
            assert!(
                !(edited(k.name()) && matches!(f.effect(), Effect::NotWritten | Effect::Altered)),
                "{}",
                line(f)
            );
        }
    }
}

fn keywords(plan: &WritePlan) -> Vec<String> {
    plan.document().images()[0]
        .keywords()
        .iter()
        .map(|k| format!("{}={}/{}", k.name(), k.value(), k.comment().unwrap_or("")))
        .collect()
}

/// FITS: every `BLANK` is removed; of `BITPIX`, `BSCALE` and `BZERO`, a copy that agrees is
/// kept, the first copy of a name none agrees with is replaced in place by the writer's value
/// when the writer formats the card, and every other disagreeing copy is removed. A copy stale
/// before the conversion is judged against the converted image too.
#[cfg(feature = "fits")]
#[test]
fn the_fits_keyword_edit() {
    let card = |name: &str, value: &str, comment: &str| {
        Keyword::literal(name, value).with_comment(comment)
    };
    let mut i = image(SampleFormat::U16);
    *i.keywords_mut() = vec![
        card("BITPIX", "16", "bits"),
        card("BZERO", "32768", "offset"),
        card("BSCALE", "1", "unit"),
        card("BLANK", "0", "null"),
        card("BITPIX", "8", "stale"),
        Keyword::string("BUNIT", "ADU"),
        card("DATAMIN", "0", ""),
    ];
    let mut document = Document::from(i);
    document.keywords_mut().push(card("BLANK", "1", ""));
    let options = WriteOptions::new(Format::Fits)
        .with_sample_converter(SampleConverter::new("float", |_, _| {
            Conversion::map(|v: u16| f32::from(v))
        }));
    let plan = options.plan(&document);
    assert_eq!(
        by_converters(&plan),
        [
            "0 Converted Replaced samples by float",
            "0 Converted Replaced keyword BITPIX=16 by float",
            "0 Converted Removed keyword BZERO=32768 by float",
            "0 Converted Removed keyword BLANK=0 by float",
            "0 Converted Removed keyword BITPIX=8 by float",
        ]
    );
    assert_eq!(
        keywords(&plan),
        [
            "BITPIX=-32/bits",
            "BSCALE=1/unit",
            "BUNIT=ADU/",
            "DATAMIN=0/",
        ]
    );
    assert_eq!(plan.document().keywords().len(), 1, "no document keyword");
    no_loss_on_the_edited_names(&plan);
    assert!(plan.metadata_lossless(), "{}", plan.report());

    // A converted pair other than (1, 0): the writer formats both scaling cards, so the first
    // disagreeing copy of each is replaced, unless some copy agrees.
    let mut i = image(SampleFormat::U8);
    *i.keywords_mut() = vec![
        card("BZERO", "0", "a"),
        card("BZERO", "32768", "b"),
        card("BSCALE", "2", "c"),
        card("BSCALE", "3", "d"),
    ];
    let plan = WriteOptions::new(Format::Fits)
        .with_sample_converter(SampleConverter::new("widen", |_, _| {
            Conversion::map(|v: u8| u16::from(v))
        }))
        .plan(&Document::from(i));
    assert_eq!(
        by_converters(&plan),
        [
            "0 Converted Replaced samples by widen",
            "0 Converted Removed keyword BZERO=0 by widen",
            "0 Converted Replaced keyword BSCALE=2 by widen",
            "0 Converted Removed keyword BSCALE=3 by widen",
        ]
    );
    let kept = keywords(&plan);
    assert_eq!(kept[0], "BZERO=32768/b");
    let bscale = &plan.document().images()[0].keywords()[1];
    assert_eq!((bscale.name(), bscale.comment()), ("BSCALE", Some("c")));
    assert_eq!(bscale.value().trim().parse::<f64>(), Ok(1.0));
    no_loss_on_the_edited_names(&plan);
    assert!(plan.metadata_lossless(), "{}", plan.report());
}

/// XISF: every copy of `BSCALE`, `BZERO` and `BLANK` is removed, never `NotWritten` or
/// `Altered`; `BITPIX` is text there and is carried.
#[cfg(feature = "xisf")]
#[test]
fn the_xisf_keyword_edit() {
    let mut i = image(SampleFormat::I16)
        .with_fits_scaling(1.0, 32768.0)
        .expect("a pair");
    *i.keywords_mut() = vec![
        Keyword::literal("BITPIX", "16"),
        Keyword::literal("BSCALE", "1"),
        Keyword::literal("BZERO", "32768"),
        Keyword::literal("BLANK", "-32768"),
        Keyword::string("BUNIT", "ADU"),
    ];
    let plan = WriteOptions::new(Format::Xisf)
        .with_sample_converter(SampleConverter::physical_f32())
        .plan(&Document::from(i));
    assert_eq!(
        by_converters(&plan),
        [
            "0 Converted Replaced samples by physical-f32",
            "0 Converted Replaced attribute bounds by physical-f32",
            "0 Converted Removed keyword BSCALE=1 by physical-f32",
            "0 Converted Removed keyword BZERO=32768 by physical-f32",
            "0 Converted Removed keyword BLANK=-32768 by physical-f32",
        ]
    );
    assert_eq!(keywords(&plan), ["BITPIX=16/", "BUNIT=ADU/"]);
    no_loss_on_the_edited_names(&plan);
    assert!(!plan.is_refused(), "{}", plan.report());
}

// ------------------------------------------------------------------ built-in converters

#[test]
fn the_built_ins_are_reported_under_their_names() {
    for (converter, name) in [
        (SampleConverter::normalize(), "normalize"),
        (SampleConverter::physical_f32(), "physical-f32"),
        (SampleConverter::physical_f64(), "physical-f64"),
    ] {
        assert_eq!(
            format!("{converter:?}"),
            format!("SampleConverter({name:?})")
        );
        let plan = WriteOptions::new(target())
            .with_sample_converter(converter)
            .plan(&Document::from(image(SampleFormat::U8)));
        let first = &plan.report().findings()[0];
        assert_eq!(first.converter(), Some(name));
        assert_eq!(first.effect(), Effect::Converted);
    }
}

const FORMATS: [SampleFormat; 9] = [
    SampleFormat::U8,
    SampleFormat::U16,
    SampleFormat::U32,
    SampleFormat::U64,
    SampleFormat::I16,
    SampleFormat::I32,
    SampleFormat::I64,
    SampleFormat::F32,
    SampleFormat::F64,
];

/// The Table 11 `BZERO` of a width, for the three widths it governs.
fn table_11(format: SampleFormat) -> Option<f64> {
    match format {
        SampleFormat::U16 | SampleFormat::I16 => Some(32_768.0),
        SampleFormat::U32 | SampleFormat::I32 => Some(2_147_483_648.0),
        SampleFormat::U64 | SampleFormat::I64 => Some(9_223_372_036_854_775_808.0),
        _ => None,
    }
}

/// Every kind of pair a description can state, `None` for none.
fn pairs(format: SampleFormat) -> Vec<Option<(f64, f64)>> {
    let mut out = vec![None, Some((1.0, 0.0)), Some((2.0, 0.0)), Some((0.0, 5.0))];
    if let Some(bzero) = table_11(format) {
        out.push(Some((1.0, bzero)));
        out.push(Some((2.0, bzero)));
    }
    out
}

fn described(format: SampleFormat, pair: Option<(f64, f64)>) -> ImageSpec {
    let i = image(format);
    match pair {
        Some((bscale, bzero)) => i.with_fits_scaling(bscale, bzero).expect("a pair"),
        None => i,
    }
}

fn unsigned_type(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::U16 | SampleFormat::U32 | SampleFormat::U64
    )
}

/// Not (1, 0) and not none.
fn stated(pair: Option<(f64, f64)>) -> bool {
    pair.is_some_and(|p| p != (1.0, 0.0))
}

/// The image denotes unsigned integers: `U8` to `U64` with no pair or (1, 0), or a signed type
/// under exactly its Table 11 pair. Its width, then.
fn denotes_unsigned(format: SampleFormat, pair: Option<(f64, f64)>) -> Option<u32> {
    let bits = 8 * format.bytes();
    match format {
        SampleFormat::U8 | SampleFormat::U16 | SampleFormat::U32 | SampleFormat::U64 => {
            (!stated(pair)).then_some(bits)
        }
        SampleFormat::I16 | SampleFormat::I32 | SampleFormat::I64 => {
            (pair == Some((1.0, table_11(format)?))).then_some(bits)
        }
        _ => None,
    }
}

/// What a converter's findings on the samples say: `None` for no finding.
fn samples_answer(plan: &WritePlan) -> Option<(Effect, Option<Cause>)> {
    plan.report()
        .findings()
        .iter()
        .find(|f| f.subject() == Subject::Samples && f.converter().is_some())
        .map(|f| (f.effect(), f.cause()))
}

/// `normalize()`, per format and pair, written out here from the table: it leaves the caller's
/// contradiction to step 5.1, declines an image with no range in force, and otherwise writes
/// `F32` with no scaling, `bounds` 0:1 to XISF and none to FITS.
#[test]
fn normalize_applies_to_every_image_with_a_range_in_force() {
    let converted = Some((Effect::Converted, None));
    let declined = Some((Effect::Refused, Some(Cause::Declined)));
    for target in targets() {
        for format in FORMATS {
            for pair in pairs(format) {
                for bounds in [None, Some(range(-1.0, 7.0))] {
                    let mut i = described(format, pair);
                    i.bounds = bounds;
                    let plan = WriteOptions::new(target)
                        .with_sample_converter(SampleConverter::normalize())
                        .plan(&Document::from(i));
                    let case = format!("{target:?} {format:?} {pair:?} {bounds:?}");
                    let want = if unsigned_type(format) && stated(pair) {
                        None
                    } else if bounds.is_some() || denotes_unsigned(format, pair).is_some() {
                        converted
                    } else {
                        declined
                    };
                    assert_eq!(samples_answer(&plan), want, "{case}");
                    if want != converted {
                        continue;
                    }
                    let written = &plan.document().images()[0];
                    assert_eq!(written.sample_format(), SampleFormat::F32, "{case}");
                    assert_eq!(written.scaling(), None, "{case}");
                    let range = written.bounds.map(|r| (r.lo(), r.hi()));
                    let want = (target == Format::Xisf).then_some((0.0, 1.0));
                    assert_eq!(range, want, "{case}");
                }
            }
        }
    }
}

/// `physical_f32()` and `physical_f64()`, per format and pair: they leave alone the caller's
/// contradiction and an image already of the named type with no pair, decline nothing, and
/// write the named type with no scaling. With no range stated, an integer image going to XISF
/// states the physical values of its type's least and greatest values when they form a range,
/// and any other image states none.
#[test]
fn the_physical_value_converters_apply_to_every_other_image() {
    let min_max = |format: SampleFormat| -> Option<(f64, f64)> {
        Some(match format {
            SampleFormat::U8 => (0.0, 255.0),
            SampleFormat::U16 => (0.0, 65535.0),
            SampleFormat::U32 => (0.0, 4_294_967_295.0),
            SampleFormat::U64 => (0.0, u64::MAX as f64),
            SampleFormat::I16 => (-32768.0, 32767.0),
            SampleFormat::I32 => (-2_147_483_648.0, 2_147_483_647.0),
            SampleFormat::I64 => (i64::MIN as f64, i64::MAX as f64),
            _ => return None,
        })
    };
    for target in targets() {
        for (converter, named) in [
            (SampleConverter::physical_f32(), SampleFormat::F32),
            (SampleConverter::physical_f64(), SampleFormat::F64),
        ] {
            for format in FORMATS {
                for pair in pairs(format) {
                    for bounds in [None, Some(range(-1.0, 7.0))] {
                        let mut i = described(format, pair);
                        i.bounds = bounds;
                        let plan = WriteOptions::new(target)
                            .with_sample_converter(converter.clone())
                            .plan(&Document::from(i));
                        let case = format!("{target:?} {named:?} {format:?} {pair:?} {bounds:?}");
                        let alone = unsigned_type(format) && stated(pair)
                            || format == named && !stated(pair);
                        let answer = samples_answer(&plan);
                        if alone {
                            assert_eq!(answer, None, "{case}");
                            continue;
                        }
                        assert_eq!(answer, Some((Effect::Converted, None)), "{case}");
                        let written = &plan.document().images()[0];
                        assert_eq!(written.sample_format(), named, "{case}");
                        assert_eq!(written.scaling(), None, "{case}");
                        let (bscale, bzero) = pair.unwrap_or((1.0, 0.0));
                        let derived = min_max(format)
                            .filter(|_| target == Format::Xisf)
                            .map(|(lo, hi)| (bscale * lo + bzero, bscale * hi + bzero))
                            .filter(|&(lo, hi)| SampleRange::new(lo, hi).is_some());
                        let want = bounds.map(|r| (r.lo(), r.hi())).or(derived);
                        let got = written.bounds.map(|r| (r.lo(), r.hi()));
                        assert_eq!(got, want, "{case}");
                    }
                }
            }
        }
    }
}

/// A signed `I16` FITS image, no Table 11 pair, through `physical_f32().where_refused()` plans
/// for XISF under `Strict`, with `bounds` of -32768 and 32767. A stated range is written in
/// place of the derived one.
#[cfg(feature = "xisf")]
#[test]
fn a_signed_image_widened_for_xisf_states_the_range_of_its_type() {
    let options = WriteOptions::new(Format::Xisf)
        .with_sample_converter(SampleConverter::physical_f32().where_refused());
    let plan = options.plan(&Document::from(image(SampleFormat::I16)));
    assert!(!plan.is_refused(), "{}", plan.report());
    let bounds = plan.document().images()[0].bounds.expect("derived");
    assert_eq!((bounds.lo(), bounds.hi()), (-32768.0, 32767.0));
    // A scaled integer image too: the range its integers spanned, from the type and the pair.
    let scaled = image(SampleFormat::U8)
        .with_fits_scaling(2.0, -1.0)
        .expect("a pair");
    let plan = options.plan(&Document::from(scaled));
    assert!(!plan.is_refused(), "{}", plan.report());
    let bounds = plan.document().images()[0].bounds.expect("derived");
    assert_eq!((bounds.lo(), bounds.hi()), (-1.0, 509.0));
    // A scaled float source states no range of its own: it needs `bounds`, or `Lenient`.
    let float = image(SampleFormat::F32)
        .with_fits_scaling(2.0, 0.0)
        .expect("a pair");
    assert!(options.plan(&Document::from(float.clone())).is_refused());
    let lenient = options
        .clone()
        .with_conformance(astroframe::Conformance::Lenient);
    assert!(!lenient.plan(&Document::from(float.clone())).is_refused());
    let mut bounded = float;
    bounded.bounds = Some(range(0.0, 2.0));
    assert!(!options.plan(&Document::from(bounded)).is_refused());
    for converter in [
        SampleConverter::physical_f32(),
        SampleConverter::physical_f64(),
    ] {
        let mut i = image(SampleFormat::I16);
        i.bounds = Some(range(-100.0, 100.0));
        let plan = WriteOptions::new(Format::Xisf)
            .with_sample_converter(converter)
            .plan(&Document::from(i));
        let bounds = plan.document().images()[0].bounds.expect("stated");
        assert_eq!((bounds.lo(), bounds.hi()), (-100.0, 100.0));
        assert!(!plan.is_refused(), "{}", plan.report());
    }
}

/// Under `BSCALE = 0` the physical-value converters convert, as the reader reports one value
/// for every sample, and state no range: to XISF under `Strict` the plan is refused for want of
/// one.
#[cfg(feature = "xisf")]
#[test]
fn under_bscale_zero_no_range_is_stated() {
    for converter in [
        SampleConverter::physical_f32(),
        SampleConverter::physical_f64(),
    ] {
        let i = image(SampleFormat::I16)
            .with_fits_scaling(0.0, 5.0)
            .expect("a pair");
        let plan = WriteOptions::new(Format::Xisf)
            .with_sample_converter(converter)
            .plan(&Document::from(i));
        assert_eq!(samples_answer(&plan), Some((Effect::Converted, None)));
        assert_eq!(plan.document().images()[0].bounds.map(|r| r.lo()), None);
        let refused: Vec<String> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| f.effect() == Effect::Refused)
            .map(line)
            .collect();
        assert_eq!(refused, ["0 Refused Conformance attribute bounds by -"]);
    }
}

/// The detail of a physical-value conversion says whether it is exact, from the types and the
/// pair; exact or not, the image is reported converted and not lossless.
#[test]
fn a_physical_value_conversion_says_whether_it_is_exact() {
    use SampleFormat::{F32, F64, I16, I32, I64, U8, U16, U32, U64};
    let detail = |converter: SampleConverter, image: ImageSpec| {
        let plan = WriteOptions::new(target())
            .with_sample_converter(converter)
            .plan(&Document::from(image));
        assert!(!plan.samples_lossless());
        plan.report().findings()[0].detail().to_owned()
    };
    let exact = |d: &str| d.contains("exactly");
    for (format, f64_exact, f32_exact) in [
        (U8, true, true),
        (U16, true, true),
        (I16, true, true),
        (U32, true, false),
        (I32, true, false),
        (U64, false, false),
        (I64, false, false),
    ] {
        let d64 = detail(SampleConverter::physical_f64(), image(format));
        let d32 = detail(SampleConverter::physical_f32(), image(format));
        assert_eq!(exact(&d64), f64_exact, "{format:?}: {d64}");
        assert_eq!(exact(&d32), f32_exact, "{format:?}: {d32}");
    }
    assert!(exact(&detail(SampleConverter::physical_f64(), image(F32))));
    assert!(!exact(&detail(SampleConverter::physical_f32(), image(F64))));
    // A signed type under its Table 11 pair follows from the types; any other pair does not.
    let t11 = image(I16).with_fits_scaling(1.0, 32768.0).expect("a pair");
    assert!(exact(&detail(SampleConverter::physical_f32(), t11)));
    let other = image(I16).with_fits_scaling(2.0, 1.0).expect("a pair");
    assert!(!exact(&detail(SampleConverter::physical_f64(), other)));
}

/// No built-in converter turns samples into integers: every one writes a float.
#[test]
fn no_built_in_quantizes() {
    for converter in [
        SampleConverter::normalize(),
        SampleConverter::physical_f32(),
        SampleConverter::physical_f64(),
    ] {
        for format in FORMATS {
            let mut i = image(format);
            i.bounds = Some(range(0.0, 1.0));
            let plan = WriteOptions::new(target())
                .with_sample_converter(converter.clone())
                .plan(&Document::from(i));
            let written = plan.document().images()[0].sample_format();
            assert!(
                matches!(written, SampleFormat::F32 | SampleFormat::F64),
                "{converter:?} {format:?}"
            );
        }
    }
}

/// `normalize` declines exactly when the source declared a range the reader could not use and
/// none has been stated since; a range stated since lifts it.
#[cfg(all(feature = "read", feature = "xisf"))]
#[test]
fn normalize_declines_an_unusable_source_range() {
    use astroframe::{Bounds, Reader};
    let unit = common::xisf::Unit::new()
        .attached(
            r#"<Image geometry="1:1:1" sampleFormat="UInt16" bounds="5:5" {loc}/>"#,
            vec![0; 2],
        )
        .build();
    let mut reader = Reader::seekable(std::io::Cursor::new(unit)).expect("a source");
    assert!(reader.next_image().expect("advances"));
    let header = reader.current_header().expect("a header");
    assert!(matches!(header.bounds(), Bounds::Unavailable(_)));
    let described = ImageSpec::from_header(&header).expect("describable");
    let options = WriteOptions::new(target()).with_sample_converter(SampleConverter::normalize());
    let plan = options.plan(&Document::from(described.clone()));
    assert_eq!(
        samples_answer(&plan),
        Some((Effect::Refused, Some(Cause::Declined)))
    );
    let mut stated = described;
    stated.bounds = Some(range(0.0, 4095.0));
    let plan = options.plan(&Document::from(stated));
    assert_eq!(samples_answer(&plan), Some((Effect::Converted, None)));
}

// ------------------------------------------------------------------ residency

/// A conversion adds the conversion scratch once per writer, takes `S` at the converted width,
/// and costs what the `Runs` column says under either supply.
#[cfg(feature = "xisf")]
#[test]
fn a_conversion_adds_its_scratch_once_and_takes_the_runs_column() {
    use astroframe::{Codec, Compression, Residency, SinkKind, Subblocks, Supply};
    const K: u64 = 256 << 10;
    let bytes = |r: Residency| r.bytes();
    let document = |n: usize| {
        let mut d = Document::new();
        for _ in 0..n {
            d.push(ImageSpec::new(64, 64, 1, SampleFormat::U8).expect("sizes"));
        }
        d
    };
    let widen = SampleConverter::new("widen", |_, _| {
        Conversion::map(|v: u8| f32::from(v)).with_bounds(range(0.0, 255.0))
    });
    let plain = WriteOptions::new(Format::Xisf);
    for n in [1, 3] {
        let converted = plain
            .clone()
            .with_sample_converter(widen.clone())
            .plan(&document(n));
        let as_f32 = plain.plan(&{
            let mut d = Document::new();
            for _ in 0..n {
                let mut i = ImageSpec::new(64, 64, 1, SampleFormat::F32).expect("sizes");
                i.bounds = Some(range(0.0, 255.0));
                d.push(i);
            }
            d
        });
        for sink in [SinkKind::Seekable, SinkKind::Sequential] {
            for supply in [Supply::Whole, Supply::Runs] {
                // The written document's own plan: the same header, no conversion.
                let base = as_f32.residency(sink, supply);
                let got = converted.residency(sink, supply);
                assert_eq!(bytes(got), bytes(base) + K, "{n} {sink:?} {supply:?}");
            }
        }
        // `S` is the converted image's: a held unit holds the blocks at the written width.
        let held = |plan: &WritePlan| plan.residency(SinkKind::Sequential, Supply::Runs);
        let checksummed = plain.clone().with_checksum(astroframe::Checksum::Sha256);
        let converted_held = held(
            &checksummed
                .clone()
                .with_sample_converter(widen.clone())
                .plan(&document(n)),
        );
        let f32_held = held(&checksummed.plan(&as_f32.document().clone()));
        assert_eq!(bytes(converted_held), bytes(f32_held) + K, "{n}");
    }
    // Shuffled into fixed subblocks the `Whole` column streams and the `Runs` column holds the
    // image; a converted image costs the `Runs` column under either supply.
    let shuffled = plain.clone().with_compression(
        Compression::new(Codec::Lz4)
            .with_shuffle(true)
            .with_subblocks(Subblocks::Bytes(1024)),
    );
    let native = shuffled.plan(&document(1));
    assert!(matches!(
        native.residency(SinkKind::Seekable, Supply::Whole),
        Residency::Streaming { .. }
    ));
    let converted = shuffled.with_sample_converter(widen).plan(&document(1));
    let whole = converted.residency(SinkKind::Seekable, Supply::Whole);
    let runs = converted.residency(SinkKind::Seekable, Supply::Runs);
    assert!(matches!(whole, Residency::Image { .. }), "{whole:?}");
    assert_eq!(whole, runs);
}

/// A sample conversion counts against the samples half alone; the metadata half is the rules'.
#[test]
fn a_sample_conversion_counts_against_the_samples_half() {
    let mut i = image(SampleFormat::U16);
    i.bounds = Some(range(0.0, 65535.0));
    let options = WriteOptions::new(target())
        .with_sample_converter(SampleConverter::physical_f64())
        .with_conformance(astroframe::Conformance::Lenient);
    let plan = options.plan(&Document::from(i));
    let lost_bounds = plan
        .report()
        .findings()
        .iter()
        .any(|f| f.effect() == Effect::NotWritten);
    assert!(!plan.samples_lossless());
    assert_eq!(plan.metadata_lossless(), !lost_bounds, "{}", plan.report());
    assert!(!plan.is_lossless() && !plan.is_verbatim());
}

/// A converter adds at most two findings per item it touched: a rewrite is a removal and an
/// addition, a list one reordering, an image's samples and range one each.
#[test]
fn a_converter_adds_at_most_two_findings_per_item() {
    let mut i = image(SampleFormat::U16);
    *i.keywords_mut() = vec![
        Keyword::literal("A", "1"),
        Keyword::literal("B", "1"),
        Keyword::literal("BLANK", "0"),
    ];
    i.bounds = Some(range(0.0, 1.0));
    let options = WriteOptions::new(target())
        .with_metadata_converter("rewrite", |d, _| {
            let list = d.images_mut()[0].keywords_mut();
            list.swap(0, 1);
            list[0] = Keyword::literal("B", "2");
            d.images_mut()[0].offset = Some(1.0);
        })
        .with_sample_converter(SampleConverter::physical_f32());
    let plan = options.plan(&Document::from(i));
    let mut per_item = std::collections::HashMap::new();
    for f in plan
        .report()
        .findings()
        .iter()
        .filter(|f| f.converter().is_some())
    {
        let item = match f.subject() {
            Subject::Keyword(k) => format!("keyword {}", k.name()),
            _ => subject(f),
        };
        *per_item
            .entry((f.image(), item, f.converter().map(str::to_owned)))
            .or_insert(0) += 1;
    }
    assert!(per_item.values().all(|&n| n <= 2), "{per_item:?}");
    assert!(per_item.values().any(|&n| n == 2), "{per_item:?}");
}

/// The images accepted on both targets, the images that denote unsigned integers and the images
/// `normalize` takes without a stated range are one set.
#[cfg(all(feature = "fits", feature = "xisf"))]
#[test]
fn three_descriptions_of_one_set_of_images_agree() {
    for format in FORMATS {
        for pair in pairs(format) {
            let i = described(format, pair);
            let accepted = [Format::Fits, Format::Xisf].into_iter().all(|t| {
                !WriteOptions::new(t)
                    .plan(&Document::from(i.clone()))
                    .is_refused()
            });
            let normalized = WriteOptions::new(Format::Xisf)
                .with_sample_converter(SampleConverter::normalize())
                .plan(&Document::from(i.clone()));
            let takes = samples_answer(&normalized) == Some((Effect::Converted, None));
            let case = format!("{format:?} {pair:?}");
            assert_eq!(accepted, denotes_unsigned(format, pair).is_some(), "{case}");
            assert_eq!(takes, accepted, "{case}");
        }
    }
}

/// The supplied and written formats differ only when a conversion applies, which the
/// `Converted` finding on the samples says: `normalize` over an `F32` image converts and keeps
/// `F32`. The written and stored formats differ exactly under the flip.
#[test]
fn the_formats_of_a_report_differ_only_for_their_reasons() {
    let same_type = SampleConverter::new("same-type", |image, _| match image.sample_format() {
        SampleFormat::F32 => Conversion::map(|v: f32| v * 2.0),
        _ => Conversion::unchanged(),
    });
    let converters = [
        None,
        Some(SampleConverter::normalize()),
        Some(SampleConverter::physical_f32()),
        Some(SampleConverter::physical_f64().where_refused()),
        Some(same_type),
    ];
    let mut kept_by_a_conversion = false;
    for target in targets() {
        for converter in &converters {
            for format in FORMATS {
                for pair in pairs(format) {
                    let mut i = described(format, pair);
                    i.bounds = Some(range(0.0, 1.0));
                    let mut options = WriteOptions::new(target);
                    if let Some(c) = converter {
                        options = options.with_sample_converter(c.clone());
                    }
                    let plan = options.plan(&Document::from(i));
                    let case = format!("{target:?} {converter:?} {format:?} {pair:?}");
                    let report = &plan.report().images()[0];
                    let converted = samples_answer(&plan) == Some((Effect::Converted, None));
                    if report.written_format() != report.supplied_format() {
                        assert!(converted, "{case}");
                    }
                    if converter.is_none() {
                        assert_eq!(report.written_format(), report.supplied_format(), "{case}");
                    }
                    kept_by_a_conversion |=
                        converted && report.written_format() == report.supplied_format();
                    assert_eq!(
                        report.written_format() != report.stored_format(),
                        report.unsigned_offset(),
                        "{case}"
                    );
                }
            }
        }
    }
    assert!(kept_by_a_conversion, "a conversion that keeps its type");
}

// ------------------------------------------------------------------ the converter clauses

/// Attachment order is run order: a converter that adds a keyword and one that renames it give
/// two different documents, one per order.
#[test]
fn attachment_order_is_run_order() {
    let add = |d: &mut Document, _: &ConvertContext| {
        d.images_mut()[0]
            .keywords_mut()
            .push(Keyword::literal("TEMP", "-10"));
    };
    let rename = |d: &mut Document, _: &ConvertContext| {
        for k in d.images_mut()[0].keywords_mut() {
            if k.name() == "TEMP" {
                *k = Keyword::literal("CCD-TEMP", k.value());
            }
        }
    };
    let document = Document::from(image(SampleFormat::U16));
    let names = |options: WriteOptions| -> Vec<String> {
        options.plan(&document).document().images()[0]
            .keywords()
            .iter()
            .map(|k| format!("{}={}", k.name(), k.value()))
            .collect()
    };
    let first = names(
        WriteOptions::new(target())
            .with_metadata_converter("add", add)
            .with_metadata_converter("rename", rename),
    );
    let second = names(
        WriteOptions::new(target())
            .with_metadata_converter("rename", rename)
            .with_metadata_converter("add", add),
    );
    assert_eq!(first, ["CCD-TEMP=-10"]);
    assert_eq!(second, ["TEMP=-10"]);
}

/// Every change is reported, by comparison: one converter that removes, adds and rewrites a
/// keyword and a property, reorders a list, replaces a block's bytes and changes each of the
/// eleven attributes yields exactly the `Converted` findings the comparison derives, each with
/// its change and the converter's name.
#[test]
fn every_change_a_converter_makes_is_one_converted_finding() {
    let block = |bytes: Vec<u8>| {
        BlockBytes::new(
            bytes,
            BlockDimensions::Vector { length: 4 },
            ByteOrder::Little,
        )
    };
    let k = |name: &str, value: &str| Keyword::literal(name, value);
    let p = |id: &str, value: &str| Property::new(id, PropertyType::String, value);
    let mut i = image(SampleFormat::U16);
    *i.keywords_mut() = vec![k("GONE", "1"), k("EDIT", "1"), k("A", "1"), k("B", "1")];
    *i.properties_mut() = vec![
        p("P:gone", "x"),
        p("P:edit", "x"),
        Property::block("P:blob", PropertyType::UI8Vector, block(vec![1, 2, 3, 4])),
    ];
    let options = WriteOptions::new(target()).with_metadata_converter("all", move |d, _| {
        let i = &mut d.images_mut()[0];
        *i.keywords_mut() = vec![k("EDIT", "2"), k("B", "1"), k("A", "1"), k("NEW", "1")];
        *i.properties_mut() = vec![
            p("P:edit", "y"),
            Property::block("P:blob", PropertyType::UI8Vector, block(vec![4, 3, 2, 1])),
            p("P:new", "z"),
        ];
        i.bounds = Some(range(0.0, 2.0));
        i.color_space = Some(ColorSpace::Gray);
        i.pixel_storage = Some(PixelStorage::Planar);
        i.offset = Some(1.0);
        i.orientation = Some(Orientation::Flip);
        i.image_type = Some(ImageType::Dark);
        i.id = Some(Arc::from("frame"));
        i.uuid = Some(Arc::from("123e4567-e89b-42d3-a456-426614174000"));
        i.cfa = Some(Cfa::new("RGGB", 2, 2));
        i.resolution = Some(Resolution::new(2.0, 2.0, ResolutionUnit::Centimetre));
        i.display_function = Some(DisplayFunction::default());
    });
    let plan = options.plan(&Document::from(i));
    let attributes = [
        "bounds",
        "color_space",
        "pixel_storage",
        "offset",
        "orientation",
        "image_type",
        "id",
        "uuid",
        "cfa",
        "resolution",
        "display_function",
    ];
    let mut want: Vec<String> = attributes
        .iter()
        .map(|n| format!("0 Converted Replaced attribute {n} by all"))
        .collect();
    want.extend(
        [
            "0 Converted Removed keyword GONE=1 by all",
            "0 Converted Removed keyword EDIT=1 by all",
            "0 Converted Added keyword EDIT=2 by all",
            "0 Converted Added keyword NEW=1 by all",
            "0 Converted Reordered keywords by all",
            "0 Converted Removed property P:gone by all",
            "0 Converted Removed property P:edit by all",
            "0 Converted Removed property P:blob by all",
            "0 Converted Added property P:edit by all",
            "0 Converted Added property P:blob by all",
            "0 Converted Added property P:new by all",
        ]
        .map(str::to_owned),
    );
    let mut got = by_converters(&plan);
    got.sort();
    want.sort();
    assert_eq!(got, want, "{}", plan.report());
}

/// A converter that changes nothing, though it reaches every list mutably and writes every
/// attribute and block back as it found it, yields no `Converted` finding.
#[test]
fn a_converter_that_changes_nothing_yields_no_finding() {
    let block = BlockBytes::new(
        vec![1, 2, 3, 4],
        BlockDimensions::Vector { length: 4 },
        ByteOrder::Little,
    );
    let mut i = image(SampleFormat::U16);
    i.keywords_mut().push(Keyword::literal("A", "1"));
    i.properties_mut()
        .push(Property::block("P:blob", PropertyType::UI8Vector, block));
    i.bounds = Some(range(0.0, 1.0));
    i.offset = Some(0.5);
    i.resolution = Some(Resolution::new(2.0, 2.0, ResolutionUnit::Centimetre));
    let mut document = Document::from(i);
    document.keywords_mut().push(Keyword::literal("D", "1"));
    let options = WriteOptions::new(target()).with_metadata_converter("touch", |d, _| {
        let list = d.keywords_mut();
        let k = list.pop().expect("one");
        list.push(k);
        d.properties_mut().clear();
        let i = &mut d.images_mut()[0];
        let same = i.clone();
        *i.keywords_mut() = same.keywords().to_vec();
        // Equal bytes in another allocation: compared by contents.
        for p in i.properties_mut() {
            let bytes = p.value().as_bytes().expect("bytes");
            let copy = BlockBytes::new(
                bytes.as_slice().to_vec(),
                bytes.dimensions(),
                bytes.byte_order(),
            );
            *p = p.clone().with_bytes(copy);
        }
        i.bounds = same.bounds;
        i.offset = same.offset;
        i.resolution = same.resolution;
        i.color_space = same.color_space;
    });
    let plan = options.plan(&document);
    assert!(by_converters(&plan).is_empty(), "{}", plan.report());
    assert!(
        !plan
            .report()
            .findings()
            .iter()
            .any(|f| f.effect() == Effect::Converted)
    );
}

/// Converter output is caller input: a keyword with a non-ASCII value added by a converter on a
/// FITS target is `Converted`, `Added`, and is then judged with exactly the findings the same
/// keyword supplied by the caller gets.
#[cfg(feature = "fits")]
#[test]
fn converter_output_is_judged_as_caller_input() {
    let cafe = || Keyword::string("OBJECT", "caf\u{e9}");
    let added = WriteOptions::new(Format::Fits)
        .with_metadata_converter("add", move |d, _| {
            d.images_mut()[0].keywords_mut().push(cafe());
        })
        .plan(&Document::from(image(SampleFormat::U16)));
    let mut supplied = image(SampleFormat::U16);
    supplied.keywords_mut().push(cafe());
    let direct = WriteOptions::new(Format::Fits).plan(&Document::from(supplied));
    assert_eq!(
        by_converters(&added),
        ["0 Converted Added keyword OBJECT=café by add"]
    );
    let judged = |plan: &WritePlan| -> Vec<String> {
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.effect() != Effect::Converted)
            .map(|f| format!("{} {}", line(f), f.detail()))
            .collect()
    };
    assert!(!judged(&direct).is_empty(), "{}", direct.report());
    assert_eq!(judged(&added), judged(&direct));
}

/// A panic in a metadata converter propagates out of `plan`, and the caller's document and the
/// options are unchanged and usable: the same options plan again, and options without the
/// panicking converter plan the same document.
#[test]
fn a_panic_leaves_the_document_and_the_options_unchanged() {
    let mut i = image(SampleFormat::U16);
    i.keywords_mut().push(Keyword::literal("A", "1"));
    let document = Document::from(i);
    let before = format!("{document:?}");
    let options = WriteOptions::new(target()).with_metadata_converter("panics", |d, _| {
        d.images_mut()[0].keywords_mut().clear();
        panic!("a converter's bug");
    });
    let options_before = format!("{options:?}");
    assert!(catch_unwind(AssertUnwindSafe(|| options.plan(&document))).is_err());
    assert_eq!(format!("{document:?}"), before);
    assert_eq!(format!("{options:?}"), options_before);
    assert!(catch_unwind(AssertUnwindSafe(|| options.plan(&document))).is_err());
    let plan = WriteOptions::new(target()).plan(&document);
    assert!(plan.is_verbatim(), "{}", plan.report());
}

/// `where_refused` asks only the images step 5.1 refuses with `TargetFormat`: a counter in
/// `prepare` counts those and no other, and no finding on another image names the converter.
#[cfg(feature = "xisf")]
#[test]
fn where_refused_prepares_only_the_refused_images() {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let counting = SampleConverter::new("counting", move |_, _| {
        counted.fetch_add(1, Ordering::Relaxed);
        Conversion::map(|v: i16| f32::from(v)).with_bounds(range(-32768.0, 32767.0))
    })
    .where_refused();
    let mut mixed = Document::from(image(SampleFormat::U16));
    mixed.push(image(SampleFormat::I16));
    mixed.push(image(SampleFormat::F32));
    mixed.images_mut()[2].bounds = Some(range(0.0, 1.0));
    mixed.push(image(SampleFormat::I16));
    let plan = WriteOptions::new(Format::Xisf)
        .with_sample_converter(counting)
        .plan(&mixed);
    assert_eq!(asked.load(Ordering::Relaxed), 2);
    for f in plan.report().findings() {
        if f.converter() == Some("counting") {
            assert!(matches!(f.image(), Some(1 | 3)), "{}", line(f));
        }
    }
    assert!(!plan.is_refused(), "{}", plan.report());
}

/// `U16` samples beside the scaling (2, 0) are the caller's contradiction: no built-in sample
/// converter, plain or under `where_refused`, takes them, and the plan is `Refused`, `Invalid`,
/// class `InvalidRequest`.
#[test]
fn no_built_in_takes_an_unsigned_type_beside_a_scaling() {
    let contradiction = image(SampleFormat::U16)
        .with_fits_scaling(2.0, 0.0)
        .expect("a pair");
    let converters = [
        SampleConverter::physical_f32().where_refused(),
        SampleConverter::normalize(),
        SampleConverter::physical_f32(),
        SampleConverter::physical_f64(),
    ];
    for target in targets() {
        for converter in &converters {
            let plan = WriteOptions::new(target)
                .with_sample_converter(converter.clone())
                .plan(&Document::from(contradiction.clone()));
            let refused: Vec<String> = plan
                .report()
                .findings()
                .iter()
                .filter(|f| f.effect() == Effect::Refused)
                .map(line)
                .collect();
            let case = format!("{target:?} {converter:?}");
            assert_eq!(refused, ["0 Refused Invalid samples by -"], "{case}");
            assert!(by_converters(&plan).is_empty(), "{case}");
            assert_eq!(class(plan), "InvalidRequest", "{case}");
        }
    }
}

/// The keyword edit, one row of its table per case: what the plan's document holds of the copy,
/// the `Converted` finding it carries if any, and the rules after step 3b reporting no copy as a
/// loss. The edit findings directly follow the image's samples and range findings.
#[test]
fn each_conversion_keyword_case() {
    let card = |name: &str, value: &str| Keyword::literal(name, value).with_comment("kept");
    let widen = || SampleConverter::new("widen", |_, _| Conversion::map(|v: u8| u16::from(v)));
    // A range stated where XISF needs one to write the float image under `Strict`, and none
    // where FITS would leave it out.
    let float = || {
        SampleConverter::new("float", |_, context| {
            let map = Conversion::map(|v: u16| f32::from(v));
            match context.target() {
                Format::Xisf => map.with_bounds(range(0.0, 65535.0)),
                _ => map,
            }
        })
    };
    // (row, target, supplied format, copy, converter, finding on the copy, the copy after)
    type Case = (
        &'static str,
        Format,
        SampleFormat,
        Keyword,
        fn() -> SampleConverter,
        Option<&'static str>,
        Option<&'static str>,
    );
    let mut cases: Vec<Case> = Vec::new();
    for target in targets() {
        // B-2792: a `BLANK` copy beside an integer-to-integer conversion, removed.
        cases.push((
            "BLANK, integer to integer",
            target,
            SampleFormat::U8,
            card("BLANK", "0"),
            widen,
            Some("Removed keyword BLANK=0"),
            None,
        ));
        // B-2796: `BZERO = 32768` beside a conversion to float output, removed.
        cases.push((
            "BZERO = 32768, to float",
            target,
            SampleFormat::U16,
            card("BZERO", "32768"),
            float,
            Some("Removed keyword BZERO=32768"),
            None,
        ));
    }
    if cfg!(feature = "xisf") {
        // B-2793: `BITPIX` going to XISF is text, carried with no finding.
        cases.push((
            "BITPIX to XISF",
            Format::Xisf,
            SampleFormat::U16,
            card("BITPIX", "16"),
            float,
            None,
            Some("BITPIX=16/kept"),
        ));
        // B-2798 on XISF: a `BLANK` stale before the conversion.
        cases.push((
            "stale BLANK to XISF",
            Format::Xisf,
            SampleFormat::U8,
            card("BLANK", "7"),
            widen,
            Some("Removed keyword BLANK=7"),
            None,
        ));
    }
    if cfg!(feature = "fits") {
        // B-2794: an agreeing `BSCALE = 1`, kept with no finding.
        cases.push((
            "agreeing BSCALE to FITS",
            Format::Fits,
            SampleFormat::U16,
            card("BSCALE", "1"),
            float,
            None,
            Some("BSCALE=1/kept"),
        ));
        // B-2795: a disagreeing `BITPIX`, replaced in place, its comment kept.
        cases.push((
            "disagreeing BITPIX to FITS",
            Format::Fits,
            SampleFormat::U16,
            card("BITPIX", "16"),
            float,
            Some("Replaced keyword BITPIX=16"),
            Some("BITPIX=-32/kept"),
        ));
        // B-2797: `BZERO = 0` beside `U16` output, replaced with the Table 11 value.
        cases.push((
            "BZERO = 0 beside U16 to FITS",
            Format::Fits,
            SampleFormat::U8,
            card("BZERO", "0"),
            widen,
            Some("Replaced keyword BZERO=0"),
            Some("BZERO=32768/kept"),
        ));
        // B-2798 on FITS: a `BITPIX` stale before the conversion is judged against the
        // converted image, and is the first copy none agrees with.
        cases.push((
            "stale BITPIX to FITS",
            Format::Fits,
            SampleFormat::U16,
            card("BITPIX", "8"),
            float,
            Some("Replaced keyword BITPIX=8"),
            Some("BITPIX=-32/kept"),
        ));
    }
    for (row, target, format, copy, converter, finding, after) in cases {
        let converter = converter();
        // Every case widens `U8` or floats `U16`.
        let name = if format == SampleFormat::U8 {
            "widen"
        } else {
            "float"
        };
        let mut i = image(format);
        i.keywords_mut().push(copy.clone());
        i.keywords_mut().push(Keyword::string("BUNIT", "ADU"));
        let plan = WriteOptions::new(target)
            .with_sample_converter(converter)
            .plan(&Document::from(i));
        let case = format!("{row} ({target:?}): {}", plan.report());
        let lines = by_converters(&plan);
        let mut want = vec![format!("0 Converted Replaced samples by {name}")];
        if lines.get(1).is_some_and(|l| l.contains("attribute bounds")) {
            want.push(format!("0 Converted Replaced attribute bounds by {name}"));
        }
        if let Some(finding) = finding {
            want.push(format!("0 Converted {finding} by {name}"));
        }
        assert_eq!(lines, want, "{case}");
        // The edit's findings directly follow the samples and range findings.
        let at: Vec<usize> = plan
            .report()
            .findings()
            .iter()
            .enumerate()
            .filter(|(_, f)| f.effect() == Effect::Converted)
            .map(|(n, _)| n)
            .collect();
        assert!(at.windows(2).all(|w| w[1] == w[0] + 1), "{case}");
        let kept = keywords(&plan);
        let held: Vec<&String> = kept.iter().filter(|k| !k.starts_with("BUNIT")).collect();
        match after {
            None => assert!(held.is_empty(), "{case}"),
            Some(after) => {
                if after.contains("BZERO=32768") {
                    // The Table 11 value, however the writer spells it.
                    let k = &plan.document().images()[0].keywords()[0];
                    assert_eq!(k.name(), "BZERO", "{case}");
                    assert_eq!(k.value().trim().parse::<f64>(), Ok(32768.0), "{case}");
                    assert_eq!(k.comment(), Some("kept"), "{case}");
                } else {
                    assert_eq!(held, [after], "{case}");
                }
            }
        }
        no_loss_on_the_edited_names(&plan);
        assert!(plan.metadata_lossless(), "{case}");
    }
}
