//! The oracle of `copy_lenient`: criterion 58, *A same-format copy drops nothing but the listed
//! exceptions*, for a FITS input.
//!
//! Every position the reader accepts is described with `Document::push_header` and copied to
//! FITS under `Conformance::Lenient`, with no converter and the default write limits, which
//! admit any image the fuzz reader's limits let through. The plan must not be refused, every
//! `NotWritten` or `Altered` finding must be one of the "still not carried" cases with the
//! effect and cause the case gives, and the copy must reread as the document: every sample and
//! the scaling pair by bits, and every keyword the writer does not own and no finding names,
//! as the same tuple in the same order.
//!
//! It names only the crate's public API, so `tests/copy_lenient_replay.rs` includes this file
//! by path and replays the committed corpus through it on stable.

use std::io::Cursor;
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Cause, Conformance, DecodeOptions, Document, Effect, Finding, Format, Header, Keyword, Samples,
    Scaling, Subject, ValueKind, WriteOptions,
};

/// What [`check`] did with an input.
#[derive(Debug, PartialEq, Eq)]
pub enum Copied {
    /// No FITS position the reader accepts: nothing to copy.
    Nothing,
    /// The copy was written and reread as the document.
    Positions(usize),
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

/// Every position of `data` the reader accepts, as `options` reads it: its header and samples.
/// A position it declines, or whose samples it refuses, is not accepted; an error walking the
/// file ends the walk.
fn accepted(data: &[u8], options: DecodeOptions) -> Vec<(Header, Samples)> {
    let Ok(mut reader) = options.seekable(Cursor::new(data)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    while matches!(reader.next_image(), Ok(true)) {
        let Ok(header) = reader.current_header() else {
            break;
        };
        if header.format() != Format::Fits {
            return Vec::new();
        }
        if header.decline_reason().is_some() {
            continue;
        }
        if let Ok(samples) = reader.read_samples() {
            out.push((header, samples));
        }
    }
    out
}

/// The oracle. Panics, naming the broken clause, when the copy of `data` breaks criterion 58.
pub fn check(data: &[u8], options: &DecodeOptions) -> Copied {
    let positions = accepted(data, *options);
    if positions.is_empty() {
        return Copied::Nothing;
    }
    let mut document = Document::new();
    for (i, (header, _)) in positions.iter().enumerate() {
        if let Err(error) = document.push_header(header) {
            panic!("position {i} the reader accepts does not describe: {error}");
        }
    }
    let write = WriteOptions::new(Format::Fits)
        .with_conformance(Conformance::Lenient)
        .with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let plan = write.plan(&document);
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
    for finding in plan.report().findings() {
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

    let reread = accepted(&bytes, *options);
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
    let scopes = std::iter::once(None).chain((0..planned.images().len()).map(Some));
    for image in scopes {
        let kept: Vec<_> = scope(image)
            .iter()
            .enumerate()
            .filter(|(at, k)| !owned(k) && !lost.contains(&(image, *at)))
            .map(|(_, k)| tuple(k))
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
    Copied::Positions(positions.len())
}
