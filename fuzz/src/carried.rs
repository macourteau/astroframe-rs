//! The "still not carried" list of § Conformance → Same-format copies under `Lenient`, as
//! predicates on a plan's findings: which loss and which refusal a same-format `Lenient` copy
//! may have. Criterion 58, *A same-format copy drops nothing but the listed exceptions*, is
//! graded by two runs that share them: the `copy_lenient` oracle over arbitrary files, and the
//! write sweep of `tests/corpus.rs` over the corpus.
//!
//! It names only the crate's public API, so `tests/fuzz_replay.rs` and `tests/corpus.rs`
//! include this file by path.

use astroframe::{
    Cause, Effect, Finding, Format, ImageSpec, Keyword, Property, Subject, ValueKind, WritePlan,
};

/// Whether `text` holds a character outside the XML 1.0 `Char` production (§2.2): no XML
/// document holds one, not even as a character reference.
pub fn outside_char(text: &str) -> bool {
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
pub fn structural(name: &str) -> bool {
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

/// The two cards written under no setting, for which the reader declines an image position:
/// `GROUPS = T`, wherever it stands, and a first `BLANK` that is neither a string nor an integer.
/// An accepted position's own first `BLANK` is not that, so a copy meets one only among the
/// document keywords, the cards of a primary without data.
fn never_written(finding: &Finding, keyword: &Keyword) -> bool {
    let value = keyword.value().trim();
    keyword.value_kind() != ValueKind::CharacterString
        && match keyword.name() {
            "GROUPS" => value == "T",
            "BLANK" => finding.image().is_none() && value.parse::<i64>().is_err(),
            _ => false,
        }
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
        // record holds as UTF-8; an orphaned `CONTINUE` the record order would continue; a card
        // written under no setting.
        (Effect::NotWritten, Some(Cause::TargetFormat)) => {
            mandatory(name)
                || text(keyword.comment())
                || (name == "CONTINUE" && keyword.value_kind() == ValueKind::Commentary)
                || never_written(finding, keyword)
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
/// carried" list: a string ending in a blank the source kept through a chain, a commentary name
/// whose value is white space other than the space, a property value or a declared integer range
/// the reader could not hand over, and an item holding a character outside `Char`.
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
            match k.value_kind() {
                // The reader trims every ASCII whitespace character, not the space alone.
                ValueKind::CharacterString => {
                    k.value().ends_with(|c: char| c.is_ascii_whitespace())
                }
                // White space other than the space, trimmed to nothing: the empty value a copy
                // states makes the keyword commentary.
                ValueKind::Other => {
                    matches!(k.name(), "" | "COMMENT" | "HISTORY") && k.value().is_empty()
                }
                _ => false,
            }
        }
        (Subject::Property(_), Effect::NotWritten, Some(Cause::ValueUnavailable)) => true,
        (Subject::Attribute("bounds"), Effect::NotWritten, Some(Cause::ValueUnavailable)) => true,
        _ => false,
    }
}

/// What of `p` holds a character outside `Char`: `Some(true)` for the comment alone, which is
/// left out by itself, `Some(false)` for the identifier, type name, value or format, which leave
/// out the property.
pub fn outside_char_property(p: &Property) -> Option<bool> {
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

/// Whether a `NotWritten` or `Altered` finding of a `Lenient` copy to `format` from a source of
/// that format is a row of the "still not carried" list: on a FITS copy every such loss is a
/// keyword's.
pub fn loss_listed(format: Format, finding: &Finding) -> bool {
    match (format, finding.subject()) {
        (Format::Xisf, _) => listed_xisf(finding),
        (_, Subject::Keyword(keyword)) => listed(finding, keyword),
        _ => false,
    }
}

/// Whether a `Refused` finding of a `Lenient` copy to XISF from an XISF source is the one
/// refusal such a copy meets: an image attribute holding a character outside `Char`, which the
/// reader accepted from a header that is not well-formed, refused `TargetFormat`.
pub fn refusal_listed(plan: &WritePlan, finding: &Finding) -> bool {
    match (finding.subject(), finding.image(), finding.cause()) {
        (Subject::Attribute(name), Some(i), Some(Cause::TargetFormat)) => {
            attribute_texts(&plan.document().images()[i], name)
                .iter()
                .any(|t| outside_char(t))
        }
        _ => false,
    }
}
