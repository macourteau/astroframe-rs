//! Criterion *Every written header parses under an independent XML parser*: `roxmltree`, a
//! dev-dependency that shares no code with the writer's emitter or the reader's `quick-xml`,
//! parses the header of an XISF unit the writer wrote, and every attribute and text value it
//! reports, after the attribute-value normalization of XML 1.0 §3.3.3, is the planned
//! document's.
//!
//! It grades well-formedness and the text a strict parser sees, not XISF: what the writer
//! leaves out is the plan's to report, so each element the header holds is matched in order
//! against the items of its scope that could have produced it. This file calls no reader of
//! this crate, so a suite built without `read` runs it.

#![allow(dead_code)] // each integration test binary uses a different subset

use astroframe::{
    ColorSpace, Document, ImageSpec, Keyword, PixelStorage, Property, PropertyType, PropertyValue,
    ValueKind,
};
use roxmltree::Node;

/// The XISF namespace (§9.5).
const NAMESPACE: &str = "http://www.pixinsight.com/xisf";

/// The header of the XISF unit `bytes`, parsed by `roxmltree`: well formed, its root `xisf` in
/// the XISF namespace, one `Metadata` its first element, then one `Image` per image of
/// `planned`, each attribute and text value equal to what `planned` states. The parsed
/// document is returned for a caller that grades more.
#[track_caller]
pub fn assert_xisf_header_parses(bytes: &[u8], planned: &Document, what: &str) {
    let length = u32::from_le_bytes(bytes[8..12].try_into().expect("a length")) as usize;
    let text = std::str::from_utf8(&bytes[16..16 + length])
        .unwrap_or_else(|e| panic!("{what}: the header is not UTF-8: {e}"));
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        ..roxmltree::ParsingOptions::default()
    };
    let tree = roxmltree::Document::parse_with_options(text, options)
        .unwrap_or_else(|e| panic!("{what}: roxmltree refuses the header: {e}\n{text}"));
    let root = tree.root_element();
    assert_eq!(root.tag_name().name(), "xisf", "{what}");
    assert_eq!(root.tag_name().namespace(), Some(NAMESPACE), "{what}");
    assert_eq!(root.attribute("version"), Some("1.0"), "{what}");
    // Nothing but elements and the white space §9.5 names insignificant: no comment, no
    // processing instruction, no text, at any depth outside a `String` property.
    for node in tree.descendants() {
        assert!(
            !node.is_comment() && !node.is_pi(),
            "{what}: a {:?} in the header",
            node.node_type()
        );
    }
    let children: Vec<Node<'_, '_>> = root.children().filter(Node::is_element).collect();
    assert!(!children.is_empty(), "{what}: an empty root");
    assert_eq!(children[0].tag_name().name(), "Metadata", "{what}");
    for node in root.children().filter(Node::is_text) {
        assert_eq!(
            node.text(),
            Some("\n"),
            "{what}: text between root children"
        );
    }
    let metadata = children[0];
    let images = &children[1..];
    assert_eq!(images.len(), planned.images().len(), "{what}: the images");
    // `Metadata`: the generated `XISF:` properties first, then the document's.
    let stated: Vec<&Property> = planned.properties().iter().collect();
    properties(metadata, &stated, true, what);
    for (i, (element, spec)) in images.iter().zip(planned.images()).enumerate() {
        let what = format!("{what}, image {i}");
        assert_eq!(element.tag_name().name(), "Image", "{what}");
        image(*element, spec, planned.keywords(), &what);
    }
}

/// `true` where `got` is the text of `want`: the same text, or for a comment the writer was
/// told to leave out, empty.
fn same(got: Option<&str>, want: &str) -> bool {
    got == Some(want)
}

/// One `Image`: its attributes, its keywords (its own, then the document's), its properties,
/// and its `ColorFilterArray`.
fn image(element: Node<'_, '_>, spec: &ImageSpec, shared: &[Keyword], what: &str) {
    let geometry = format!("{}:{}:{}", spec.width(), spec.height(), spec.channels());
    assert_eq!(element.attribute("geometry"), Some(&*geometry), "{what}");
    let floats = |name: &str| -> Option<Vec<u64>> {
        element.attribute(name).map(|text| {
            text.split(':')
                .map(|t| parse_float(t).unwrap_or_else(|| panic!("{what}: {name}={text:?}")))
                .map(bits)
                .collect()
        })
    };
    if let Some(got) = floats("bounds") {
        let range = spec
            .bounds
            .unwrap_or_else(|| panic!("{what}: unstated bounds"));
        assert_eq!(got, [bits(range.lo()), bits(range.hi())], "{what}");
    }
    if let Some(got) = floats("offset") {
        assert_eq!(Some(got[0]), spec.offset.map(bits), "{what}: offset");
    }
    let text = |name: &str, want: Option<&str>| {
        if let Some(got) = element.attribute(name) {
            assert_eq!(Some(got), want, "{what}: {name}");
        }
    };
    text("id", spec.id.as_deref());
    text("uuid", spec.uuid.as_deref());
    text("imageType", spec.image_type.as_ref().map(|t| t.as_str()));
    text("orientation", spec.orientation.as_ref().map(|o| o.as_str()));
    if let Some(space) = element.attribute("colorSpace") {
        assert_eq!(
            Some(space),
            spec.color_space.as_ref().map(ColorSpace::as_str),
            "{what}"
        );
    }
    if let Some(storage) = element.attribute("pixelStorage") {
        assert_eq!(
            Some(storage),
            spec.pixel_storage.as_ref().map(PixelStorage::as_str),
            "{what}"
        );
    }
    let keywords: Vec<&Keyword> = spec.keywords().iter().chain(shared).collect();
    let mut next = 0;
    for node in element.children().filter(|n| n.has_tag_name("FITSKeyword")) {
        let (name, value, comment) = (
            node.attribute("name"),
            node.attribute("value"),
            node.attribute("comment"),
        );
        assert!(
            name.is_some() && value.is_some() && comment.is_some(),
            "{what}"
        );
        let found = keywords[next..].iter().position(|k| {
            same(name, k.name())
                && same(value, &keyword_value(k))
                && (comment == Some("") || comment == k.comment())
        });
        let Some(at) = found else {
            panic!(
                "{what}: FITSKeyword {name:?} {value:?} {comment:?} is no stated keyword, in order"
            );
        };
        next += at + 1;
    }
    let stated: Vec<&Property> = spec.properties().iter().collect();
    properties(element, &stated, false, what);
    if let Some(node) = element
        .children()
        .find(|n| n.has_tag_name("ColorFilterArray"))
    {
        let cfa = spec
            .cfa
            .as_ref()
            .unwrap_or_else(|| panic!("{what}: an unstated CFA"));
        assert_eq!(node.attribute("pattern"), Some(cfa.pattern()), "{what}");
        assert_eq!(
            node.attribute("width"),
            Some(&*cfa.width().to_string()),
            "{what}"
        );
        assert_eq!(
            node.attribute("height"),
            Some(&*cfa.height().to_string()),
            "{what}"
        );
        assert_eq!(node.attribute("name"), cfa.name(), "{what}");
    }
}

/// The `Property` children of `parent`, each one of `stated` in order; under `Metadata` the
/// writer's own `XISF:` properties may stand ahead of them.
fn properties(parent: Node<'_, '_>, stated: &[&Property], metadata: bool, what: &str) {
    let mut next = 0;
    for node in parent.children().filter(|n| n.has_tag_name("Property")) {
        let id = node
            .attribute("id")
            .unwrap_or_else(|| panic!("{what}: no id"));
        let ty = node
            .attribute("type")
            .unwrap_or_else(|| panic!("{what}: no type"));
        let string = ty == "String";
        let text: String = node.children().filter_map(|c| c.text()).collect();
        if string {
            assert!(
                node.attribute("value").is_none(),
                "{what}: a String with a value"
            );
        }
        let value = if string {
            Some(text.as_str())
        } else {
            node.attribute("value")
        };
        let found = stated[next..].iter().position(|p| {
            p.id() == id
                && PropertyType::classify(p.property_type().as_str()).as_str() == ty
                && match p.value() {
                    PropertyValue::Text(t) => value == Some(&**t),
                    _ => true,
                }
                && node.attribute("format") == p.format()
                && node
                    .attribute("comment")
                    .is_none_or(|c| Some(c) == p.comment())
        });
        match found {
            Some(at) => next += at + 1,
            None if metadata && id.starts_with("XISF:") => {}
            None => {
                panic!("{what}: Property {id:?} {ty:?} {value:?} is no stated property, in order")
            }
        }
    }
}

/// The `value` a `FITSKeyword` states for `keyword`: a character string in FITS form, between
/// quotes with each quote doubled; commentary empty; any other value as stated.
pub fn keyword_value(keyword: &Keyword) -> String {
    match keyword.value_kind() {
        ValueKind::CharacterString => format!("'{}'", keyword.value().replace('\'', "''")),
        ValueKind::Commentary => String::new(),
        _ => keyword.value().to_owned(),
    }
}

/// A float's bits, a NaN's by its sign alone: the writer spells a NaN `NaN` or `-nan`, which
/// state no payload.
fn bits(x: f64) -> u64 {
    if x.is_nan() {
        f64::NAN.to_bits() | (u64::from(x.is_sign_negative()) << 63)
    } else {
        x.to_bits()
    }
}

/// A float as XISF §8.3 spells it, the four non-finite spellings included.
fn parse_float(text: &str) -> Option<f64> {
    match text {
        "+Inf" | "Inf" => Some(f64::INFINITY),
        "-Inf" => Some(f64::NEG_INFINITY),
        "NaN" => Some(f64::NAN),
        "-nan" => Some(-f64::NAN),
        _ => text.parse().ok(),
    }
}
