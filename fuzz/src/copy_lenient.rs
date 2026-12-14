//! The oracle of `copy_lenient`: criterion 58, *A same-format copy drops nothing but the listed
//! exceptions*, for a FITS or an XISF input.
//!
//! Every position the reader accepts is described with `Document::push_header` and copied to
//! its own format under `Conformance::Lenient`, with no converter, the fuzz `Limits` as
//! `WriteOptions::limits`, and every other setting drawn from the bytes before the last, read
//! from the end, so nothing is taken off the format signature. The plan must not be refused,
//! every `NotWritten` or `Altered` finding must be one of the "still not carried" cases with the
//! effect and cause the case gives, and the copy must reread as the document: every sample and
//! the scaling pair by bits, every keyword the writer does not own and no finding names, as the
//! same tuple in the same order, and on an XISF copy every property no finding names, at its
//! scope and in order, and every image attribute.
//!
//! Every block-valued property is fetched by the reader that described it before the plan is
//! made, the source's and the copy's alike, and compares by its bytes, dimensions and byte
//! order. A block the reader does not hand over stays a description, which the plan reports
//! `NotWritten`, `ValueUnavailable`, a listed case.
//!
//! Allocation is bounded for each half: the read half, the walk and the fetches, by the
//! property-block bound plus the destination each read of samples sizes from its geometry; the
//! write half by `WRITE_MULTIPLE` against the plan's predicted output.
//!
//! The copy rereads under the fuzz `Limits` unless the plan carries a `ReaderLimits` finding,
//! which says the output is past them, and then under limits that admit it.
//!
//! It names only the crate's public API and the `crate::input`, `crate::write` and
//! `crate::alloc` modules each including crate provides, so `tests/fuzz_replay.rs` includes
//! this file by path and replays the committed corpus through it on stable.

use std::io::Cursor;

use astroframe::{
    Cause, DecodeOptions, Document, Effect, Finding, FitsLayout, Format, Header, ImageSpec,
    Keyword, Limits, Property, PropertyValue, Reader, Samples, Scaling, Seekable, Subject,
    ValueKind,
};

use crate::alloc;
use crate::input::{Input, accumulate_implied, copy_options, property_blocks_bound, write_bound};
use crate::write::{measured_write, predicted_output};

/// What [`check`] did with an input.
#[derive(Debug, PartialEq, Eq)]
pub enum Copied {
    /// No position the reader accepts: nothing to copy.
    Nothing,
    /// The plan is refused, as it must be, because this many image attributes hold a character
    /// outside XML's `Char`, which the reader accepted from a header that is not well-formed.
    Refused(usize),
    /// The copy of this many positions, and of this many fetched property blocks, was written
    /// and reread as the document.
    Positions {
        positions: usize,
        blocks: usize,
        left_out: usize,
    },
}

/// Whether `text` holds a character outside the XML 1.0 `Char` production (§2.2): no XML
/// document holds one, not even as a character reference.
fn outside_char(text: &str) -> bool {
    !text.chars().all(|c| {
        matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}')
            || c >= '\u{10000}'
    })
}

/// The texts of the image attribute `name` that an XISF header spells as written.
fn attribute_texts(spec: &ImageSpec, name: &str) -> Vec<String> {
    match name {
        "orientation" => spec
            .orientation
            .iter()
            .map(|o| o.as_str().to_owned())
            .collect(),
        "image_type" => spec
            .image_type
            .iter()
            .map(|t| t.as_str().to_owned())
            .collect(),
        "id" => spec.id.iter().map(|t| t.to_string()).collect(),
        "uuid" => spec.uuid.iter().map(|t| t.to_string()).collect(),
        "cfa" => spec
            .cfa
            .iter()
            .flat_map(|c| [Some(c.pattern()), c.name()])
            .flatten()
            .map(str::to_owned)
            .collect(),
        "resolution" => spec
            .resolution
            .iter()
            .map(|r| r.unit().as_str().to_owned())
            .collect(),
        _ => Vec::new(),
    }
}

/// The cards the writer renders from the image: a caller's copy states a fact, and the copy's
/// card is the writer's.
fn structural(name: &str) -> bool {
    matches!(
        name,
        "SIMPLE"
            | "XTENSION"
            | "BITPIX"
            | "NAXIS"
            | "PCOUNT"
            | "GCOUNT"
            | "EXTEND"
            | "BSCALE"
            | "BZERO"
    ) || axis(name)
}

/// `NAXISn` with a positive counter, no leading zero.
fn axis(name: &str) -> bool {
    name.strip_prefix("NAXIS").is_some_and(|n| {
        (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()) && !n.starts_with('0')
    })
}

/// The mandatory cards, whose value the writer places in fixed format.
fn mandatory(name: &str) -> bool {
    matches!(
        name,
        "SIMPLE" | "XTENSION" | "BITPIX" | "NAXIS" | "PCOUNT" | "GCOUNT"
    ) || axis(name)
}

/// The names whose card is the writer's: the structural cards, `INHERIT`, which it places, and
/// the sums. A reread of one is compared as the fact, not as the caller's tuple.
fn owned(keyword: &Keyword) -> bool {
    let name = keyword.name();
    structural(name) || matches!(name, "INHERIT" | "CHECKSUM" | "DATASUM")
}

/// Whether a `NotWritten` or `Altered` finding on `keyword` is a row of the "still not carried"
/// list, with that row's effect and cause.
fn listed(finding: &Finding, keyword: &Keyword) -> bool {
    let name = keyword.name();
    let text = |s: Option<&str>| s.is_some_and(|s| s.contains('\u{FFFD}'));
    match (finding.effect(), finding.cause()) {
        // The sums as the source stated them, a structural card that disagrees, and `INHERIT`
        // where it gates nothing or a card of the first image would reach through it.
        (Effect::NotWritten | Effect::Altered, Some(Cause::WriterOwned)) => {
            structural(name) || matches!(name, "INHERIT" | "CHECKSUM" | "DATASUM")
        }
        // The comment of a mandatory card past fixed format; a comment holding U+FFFD that no
        // record holds as UTF-8; an orphaned `CONTINUE` the record order would continue.
        (Effect::NotWritten, Some(Cause::TargetFormat)) => {
            mandatory(name)
                || text(keyword.comment())
                || (name == "CONTINUE" && keyword.value_kind() == ValueKind::Commentary)
        }
        // Commentary holding U+FFFD that is split; a string ending in a blank the source kept
        // through a chain.
        (Effect::Altered, Some(Cause::TargetFormat)) => {
            (keyword.value_kind() == ValueKind::Commentary && text(keyword.comment()))
                || (keyword.value_kind() == ValueKind::CharacterString
                    && keyword.value().ends_with(' '))
        }
        _ => false,
    }
}

/// Whether a `NotWritten` or `Altered` finding on an XISF copy is a row of the "still not
/// carried" list: a string ending in a blank the source kept through a chain, a property value
/// or a declared integer range the reader could not hand over, and an item holding a character
/// outside `Char`.
fn listed_xisf(finding: &Finding) -> bool {
    if (finding.effect(), finding.cause()) == (Effect::NotWritten, Some(Cause::TargetFormat)) {
        match finding.subject() {
            Subject::Keyword(k) => {
                return outside_char(k.name())
                    || outside_char(k.value())
                    || k.comment().is_some_and(outside_char);
            }
            Subject::Property(p) => return outside_char_property(p).is_some(),
            _ => {}
        }
    }
    match (finding.subject(), finding.effect(), finding.cause()) {
        (Subject::Keyword(k), Effect::Altered, Some(Cause::TargetFormat)) => {
            k.value_kind() == ValueKind::CharacterString && k.value().ends_with(' ')
        }
        (Subject::Property(_), Effect::NotWritten, Some(Cause::ValueUnavailable)) => true,
        (Subject::Attribute("bounds"), Effect::NotWritten, Some(Cause::ValueUnavailable)) => true,
        _ => false,
    }
}

/// What of `p` holds a character outside `Char`: `Some(true)` for the comment alone, which is
/// left out by itself, `Some(false)` for the identifier, type name, value or format, which leave
/// out the property.
fn outside_char_property(p: &Property) -> Option<bool> {
    let whole = outside_char(p.id())
        || outside_char(p.property_type().as_str())
        || p.value().as_str().is_some_and(outside_char)
        || p.format().is_some_and(outside_char);
    if whole {
        Some(false)
    } else {
        p.comment().is_some_and(outside_char).then_some(true)
    }
}

/// Whether the comment of `k` alone is left out: a valued keyword whose comment holds a
/// character outside `Char` and whose name and value do not.
fn comment_alone(k: &Keyword) -> bool {
    k.value_kind() != ValueKind::Commentary
        && !outside_char(k.name())
        && !outside_char(k.value())
        && k.comment().is_some_and(outside_char)
}

/// A property as the reread compares it: identifier, type, text value, format and comment.
fn property(
    p: &Property,
) -> (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let value = match p.value() {
        PropertyValue::Text(text) => Some(format!("text {text}")),
        PropertyValue::Bytes(b) => Some(format!(
            "bytes {:?} {:?} {:02x?}",
            b.dimensions(),
            b.byte_order(),
            b.as_slice()
        )),
        _ => None,
    };
    (
        p.id().to_owned(),
        p.property_type().as_str().to_owned(),
        value,
        p.format().map(str::to_owned),
        p.comment().map(str::to_owned),
    )
}

/// The attributes of an image as the reread compares them, floats by bits; the range left
/// out when `bounds` is a listed loss.
fn attributes(spec: &ImageSpec, bounds: bool) -> String {
    let range = spec
        .bounds
        .filter(|_| bounds)
        .map(|r| (r.lo().to_bits(), r.hi().to_bits()));
    format!(
        "{range:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        spec.color_space,
        spec.pixel_storage,
        spec.offset.map(f64::to_bits),
        spec.orientation,
        spec.image_type,
        spec.id,
        spec.uuid,
        spec.cfa,
        spec.resolution.as_ref().map(|r| (
            r.horizontal().to_bits(),
            r.vertical().to_bits(),
            format!("{:?}", r.unit())
        )),
        spec.display_function.map(|d| {
            [
                d.midtones(),
                d.shadows(),
                d.highlights(),
                d.low_range(),
                d.high_range(),
            ]
            .map(|c| [c.red_gray, c.green, c.blue, c.lightness].map(f64::to_bits))
        }),
    )
}

/// A keyword as the reread compares it.
fn tuple(k: &Keyword) -> (String, String, ValueKind, Option<String>) {
    (
        k.name().to_owned(),
        k.value().to_owned(),
        k.value_kind(),
        k.comment().map(str::to_owned),
    )
}

/// Every sample's bit pattern, so that a sign of zero or a NaN payload is a difference.
fn bits(samples: &Samples) -> (u8, Vec<u64>) {
    match samples {
        Samples::U8(v) => (0, v.iter().map(|&s| u64::from(s)).collect()),
        Samples::U16(v) => (1, v.iter().map(|&s| u64::from(s)).collect()),
        Samples::U32(v) => (2, v.iter().map(|&s| u64::from(s)).collect()),
        Samples::U64(v) => (3, v.clone()),
        Samples::I16(v) => (4, v.iter().map(|&s| s as u64).collect()),
        Samples::I32(v) => (5, v.iter().map(|&s| s as u64).collect()),
        Samples::I64(v) => (6, v.iter().map(|&s| s as u64).collect()),
        Samples::F32(v) => (7, v.iter().map(|s| u64::from(s.to_bits())).collect()),
        Samples::F64(v) => (8, v.iter().map(|s| s.to_bits()).collect()),
    }
}

/// The scaling pair by bits, `None` for a header that states none.
fn pair(header: &Header) -> Option<(u64, u64)> {
    match header.scaling() {
        Some(Scaling::Fits { bscale, bzero }) => Some((bscale.to_bits(), bzero.to_bits())),
        _ => None,
    }
}

/// The reader [`accepted`] walks, kept to fetch the blocks its headers describe.
type Walked<'a> = Option<Reader<Seekable<Cursor<&'a [u8]>>>>;

/// Every position of `data` the reader accepts, as `options` reads it: its header and samples,
/// and the reader. A position it declines, or whose samples it refuses, is not accepted; an
/// error walking the file ends the walk. `implied` gathers the destination each read of samples
/// sizes from its geometry.
fn accepted<'a>(
    data: &'a [u8],
    options: DecodeOptions,
    implied: &mut usize,
) -> (Vec<(Header, Samples)>, Walked<'a>) {
    let Ok(mut reader) = options.seekable(Cursor::new(data)) else {
        return (Vec::new(), None);
    };
    let mut out: Vec<(Header, Samples)> = Vec::new();
    while matches!(reader.next_image(), Ok(true)) {
        let Ok(header) = reader.current_header() else {
            break;
        };
        if out
            .first()
            .is_some_and(|(h, _)| h.format() != header.format())
        {
            return (Vec::new(), None);
        }
        if header.decline_reason().is_some() {
            continue;
        }
        if let (Some(w), Some(h), Some(c), Some(f)) = (
            header.width(),
            header.height(),
            header.channels(),
            header.sample_format(),
        ) {
            *implied = accumulate_implied(*implied, w, h, c, f.bytes());
        }
        if let Ok(samples) = reader.read_samples() {
            out.push((header, samples));
        }
    }
    (out, Some(reader))
}

/// Every block-valued property of `document` replaced by the bytes `reader` fetches for it, at
/// each scope; one the reader does not hand over keeps its description.
fn fetched(reader: &mut Walked<'_>, document: &mut Document) {
    let Some(reader) = reader else {
        return;
    };
    let mut fetch = |list: &mut [Property]| {
        for p in list {
            if let Some(Ok(bytes)) = p.value().as_block().map(|b| reader.read_property_block(b)) {
                *p = p.clone().with_bytes(bytes);
            }
        }
    };
    fetch(document.properties_mut());
    for spec in document.images_mut() {
        fetch(spec.properties_mut());
    }
}

/// Limits that admit any output the copy can write: every cap at its largest.
fn unlimited() -> Limits {
    let mut l = Limits::default();
    l.xml_header_bytes = u64::MAX;
    l.xml_depth = u32::MAX;
    l.xml_elements = u64::MAX;
    l.subblock_count = u32::MAX;
    l.attributes_per_element = u32::MAX;
    l.attribute_value_bytes = u64::MAX;
    l.keyword_value_bytes = u64::MAX;
    l.stored_block_multiple = u64::MAX;
    l.stored_block_floor_bytes = u64::MAX;
    l.zstd_window_bytes = u64::MAX;
    l.property_block_bytes = u64::MAX;
    l.property_blocks_total_bytes = u64::MAX;
    l.fits_header_bytes = u64::MAX;
    l.fits_header_cards = u32::MAX;
    l.hdus_per_advance = u32::MAX;
    l.total_samples = u64::MAX;
    l.decoded_output_bytes = u64::MAX;
    l.materialized_bytes = u64::MAX;
    l.skipped_block_bytes = u64::MAX;
    l.images_per_source = u32::MAX;
    l
}

/// The oracle. Panics, naming the broken clause, when the copy of `data` breaks criterion 58.
pub fn check(data: &[u8], options: &DecodeOptions) -> Copied {
    alloc::reset();
    let mut implied = 0;
    let (positions, mut source) = accepted(data, *options, &mut implied);
    if positions.is_empty() {
        return Copied::Nothing;
    }
    let mut document = Document::new();
    for (i, (header, _)) in positions.iter().enumerate() {
        if let Err(error) = document.push_header(header) {
            panic!("position {i} the reader accepts does not describe: {error}");
        }
    }
    fetched(&mut source, &mut document);
    drop(source);
    let read = alloc::total();
    let read_bound = property_blocks_bound(data.len()).saturating_add(implied);
    assert!(
        read <= read_bound,
        "copy_lenient: the read half allocated {read} bytes from a {}-byte input, above the \
         {read_bound} byte bound. Presume this is a bug in the allocation, not a bad bound: name \
         the buffer that allocated and show why it is legitimate before touching ALLOC_MULTIPLE.",
        data.len()
    );
    let blocks = std::iter::once(document.properties())
        .chain(document.images().iter().map(|s| s.properties()))
        .flatten()
        .filter(|p| p.value().as_bytes().is_some())
        .count();
    let format = positions[0].0.format();
    let tail: Vec<u8> = data[..data.len().saturating_sub(1)]
        .iter()
        .rev()
        .copied()
        .collect();
    let write = copy_options(&mut Input::new(&tail), format);
    let supplied: Vec<Samples> = positions.iter().map(|(_, s)| s.clone()).collect();
    let (plan, _, total) = measured_write(&write, &document, &supplied, "copy_lenient");
    drop(supplied);
    if !plan.is_refused() {
        let predicted = predicted_output(&plan);
        assert!(
            total <= write_bound(predicted),
            "copy_lenient: the write allocated {total} bytes for a predicted output of \
             {predicted}, above the {} byte bound. Presume this is a bug in the writer's \
             allocation: name the buffer and show why it is legitimate before touching \
             WRITE_MULTIPLE.",
            write_bound(predicted)
        );
    }
    if plan.is_refused() && format == Format::Xisf {
        // The one refusal a Lenient same-format copy meets: an image attribute holding a
        // character outside `Char`, each refusal `TargetFormat` on such an attribute.
        let mut refused = 0;
        for f in plan.report().findings() {
            if f.effect() != Effect::Refused {
                continue;
            }
            let holds = match (f.subject(), f.image(), f.cause()) {
                (Subject::Attribute(name), Some(i), Some(Cause::TargetFormat)) => {
                    attribute_texts(&plan.document().images()[i], name)
                        .iter()
                        .any(|t| outside_char(t))
                }
                _ => false,
            };
            assert!(holds, "a Lenient copy is refused: {f:?}\n{}", plan.report());
            refused += 1;
        }
        return Copied::Refused(refused);
    }
    assert!(
        !plan.is_refused(),
        "a Lenient copy is refused:\n{}",
        plan.report()
    );
    let planned = plan.document().clone();
    let scope = |image: Option<usize>| match image {
        None => planned.keywords(),
        Some(i) => planned.images()[i].keywords(),
    };
    let mut lost: Vec<(Option<usize>, usize)> = Vec::new();
    // XISF: the positions of properties no finding lets reread as stated, and the images whose
    // declared range is a listed loss.
    let mut lost_properties: Vec<(Option<usize>, usize)> = Vec::new();
    let mut lost_bounds: Vec<usize> = Vec::new();
    // XISF: the positions of keywords and properties whose comment alone is left out, for
    // holding a character outside `Char`.
    let mut bare_keywords: Vec<(Option<usize>, usize)> = Vec::new();
    let mut bare_properties: Vec<(Option<usize>, usize)> = Vec::new();
    for finding in plan.report().findings() {
        if format == Format::Xisf {
            let generated = finding.effect() == Effect::Note
                && finding.cause() == Some(Cause::WriterOwned)
                && matches!(finding.subject(), Subject::Property(_));
            let lost_here = matches!(finding.effect(), Effect::NotWritten | Effect::Altered);
            if lost_here {
                assert!(
                    listed_xisf(finding),
                    "a Lenient XISF copy loses an item no listed case names: {finding:?}"
                );
            }
            let bare = lost_here && finding.cause() == Some(Cause::TargetFormat);
            match (finding.subject(), finding.position()) {
                (Subject::Keyword(k), Some(p)) if bare && comment_alone(k) => {
                    bare_keywords.push((finding.image(), p));
                }
                (Subject::Property(q), Some(p))
                    if bare && outside_char_property(q) == Some(true) =>
                {
                    bare_properties.push((finding.image(), p));
                }
                (Subject::Keyword(_), Some(p)) if lost_here => lost.push((finding.image(), p)),
                (Subject::Property(_), Some(p)) if lost_here || generated => {
                    lost_properties.push((finding.image(), p));
                }
                (Subject::Attribute("bounds"), _) if lost_here => {
                    lost_bounds.extend(finding.image());
                }
                _ => {}
            }
            continue;
        }
        if !matches!(finding.effect(), Effect::NotWritten | Effect::Altered) {
            continue;
        }
        let keyword = match finding.subject() {
            Subject::Keyword(k) => k,
            _ => panic!("a Lenient copy loses an item that is no keyword: {finding:?}"),
        };
        assert!(
            listed(finding, keyword),
            "a Lenient copy loses a keyword no listed case names: {finding:?}"
        );
        if let Some(position) = finding.position() {
            lost.push((finding.image(), position));
        }
    }

    let past_limits = plan
        .report()
        .findings()
        .iter()
        .any(|f| f.cause() == Some(Cause::ReaderLimits));
    let mut writer = match plan.sequential(Vec::new()) {
        Ok(writer) => writer,
        Err(error) => panic!("a plan not refused does not open: {error}"),
    };
    for (i, (_, samples)) in positions.iter().enumerate() {
        if let Err(error) = writer.write_image(samples.as_slice()) {
            panic!("image {i} is refused: {error}");
        }
    }
    let bytes = match writer.finish() {
        Ok((bytes, _)) => bytes,
        Err(error) => panic!("finish fails: {error}"),
    };

    // Past the fuzz limits, by the plan's own note, the copy rereads under limits that admit it.
    let reread_options = if past_limits {
        DecodeOptions::from(unlimited()).with_equal_length_subblocks(options.equal_length_subblocks)
    } else {
        *options
    };
    let (reread, mut copy) = accepted(&bytes, reread_options, &mut 0);
    assert_eq!(reread.len(), positions.len(), "the copy's positions");
    let mut again = Document::new();
    for (i, ((h0, s0), (h1, s1))) in positions.iter().zip(&reread).enumerate() {
        assert!(
            bits(s1) == bits(s0),
            "position {i}: the samples reread otherwise"
        );
        assert_eq!(pair(h1), pair(h0), "position {i}: the scaling pair");
        if let Err(error) = again.push_header(h1) {
            panic!("the copy's position {i} does not describe: {error}");
        }
    }
    fetched(&mut copy, &mut again);
    // FITS: the writer owns the structural cards, and under `FitsLayout::PrimaryImage` the
    // document keywords are written in the primary header after the first image's own, which a
    // reread reports as that image's. XISF: no card is the writer's, and the document keywords
    // reread under every image, after its own.
    let owned = |k: &Keyword| format == Format::Fits && owned(k);
    let in_primary = format == Format::Fits && write.fits_layout == FitsLayout::PrimaryImage;
    let scopes = std::iter::once(None).chain((0..planned.images().len()).map(Some));
    for image in scopes {
        let shared = match (format, image) {
            (Format::Xisf, None) => continue,
            (Format::Xisf, Some(_)) => planned.keywords(),
            (_, None) if in_primary => continue,
            (_, Some(0)) if in_primary => planned.keywords(),
            _ => &[],
        };
        let as_kept = |scope: Option<usize>, at: usize, k: &Keyword| {
            let mut t = tuple(k);
            // A `FITSKeyword` always states its comment, so one left out rereads empty.
            if bare_keywords.contains(&(scope, at)) {
                t.3 = Some(String::new());
            }
            t
        };
        let kept: Vec<_> = scope(image)
            .iter()
            .enumerate()
            .filter(|(at, k)| !owned(k) && !lost.contains(&(image, *at)))
            .map(|(at, k)| as_kept(image, at, k))
            .chain(
                shared
                    .iter()
                    .enumerate()
                    .filter(|(at, k)| !owned(k) && !lost.contains(&(None, *at)))
                    .map(|(at, k)| as_kept(None, at, k)),
            )
            .collect();
        let got = match image {
            None => again.keywords(),
            Some(i) => again.images()[i].keywords(),
        };
        let got: Vec<_> = got.iter().filter(|k| !owned(k)).map(tuple).collect();
        let mut at = 0;
        for want in &kept {
            match got[at..].iter().position(|g| g == want) {
                Some(k) => at += k + 1,
                None => panic!("scope {image:?}: {want:?} does not reread as stated"),
            }
        }
    }
    if format == Format::Xisf {
        let scopes = std::iter::once(None).chain((0..planned.images().len()).map(Some));
        for image in scopes {
            let (want, got) = match image {
                None => (planned.properties(), again.properties()),
                Some(i) => (
                    planned.images()[i].properties(),
                    again.images()[i].properties(),
                ),
            };
            let got: Vec<_> = got.iter().map(property).collect();
            let mut at = 0;
            for (position, p) in want.iter().enumerate() {
                if lost_properties.contains(&(image, position)) {
                    continue;
                }
                let mut want = property(p);
                if bare_properties.contains(&(image, position)) {
                    want.4 = None;
                }
                match got[at..].iter().position(|g| *g == want) {
                    Some(k) => at += k + 1,
                    None => panic!("scope {image:?}: {want:?} does not reread as stated"),
                }
            }
        }
        for (i, (p, q)) in planned.images().iter().zip(again.images()).enumerate() {
            let bounds = !lost_bounds.contains(&i);
            assert_eq!(
                attributes(q, bounds),
                attributes(p, bounds),
                "image {i}: the attributes reread otherwise"
            );
        }
    }
    Copied::Positions {
        positions: positions.len(),
        blocks,
        left_out: lost.len() + lost_properties.len(),
    }
}
