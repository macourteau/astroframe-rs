//! Metadata converters: the named closures a caller attaches with
//! [`WriteOptions::with_metadata_converter`](super::WriteOptions::with_metadata_converter), the
//! [`ConvertContext`] they are handed, and the comparison that finds what one changed.
//!
//! A converter does not report what it did: the plan takes a snapshot of the document before each
//! one runs (a clone, one reference count per list) and compares the two afterwards. A
//! comparison cannot be bypassed, where a reporting API is complete only if every mutation goes
//! through it. What the differences mean, and whether a converter broke its contract, is the
//! plan's to decide; this module only finds them.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::Change;
use super::plan::{Item, display_bits};
use crate::header::{Format, Geometry};
use crate::metadata::{BlockBytes, Keyword, Property, PropertyValue, Resolution, ValueKind};
use crate::normalize::{SampleRange, Scaling};
use crate::spec::{Document, ImageSpec};

/// What a converter is told about the write it runs for.
///
/// The target alone is all a converter needs to decide whether it applies, so one list of
/// converters serves both targets. Telling converters more means adding an accessor, which the
/// private fields leave room for.
#[derive(Debug)]
#[non_exhaustive]
pub struct ConvertContext {
    target: Format,
}

impl ConvertContext {
    pub(super) fn new(target: Format) -> ConvertContext {
        ConvertContext { target }
    }

    /// The format being written.
    pub fn target(&self) -> Format {
        self.target
    }
}

/// The closure a metadata converter is.
pub(super) type Convert = dyn Fn(&mut Document, &ConvertContext) + Send + Sync;

/// One attached metadata converter: its name, which labels every change it makes, and its
/// closure, shared with every clone of the options.
#[derive(Clone)]
pub(super) struct MetadataConverter {
    pub(super) name: Arc<str>,
    pub(super) convert: Arc<Convert>,
}

/// How a converter changed what the caller is about to supply samples for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShapeFault {
    /// The document holds another number of images.
    Count { before: usize, after: usize },
    /// The image at this index states another value of a private fact.
    Fact { image: usize, fact: &'static str },
}

/// The first way `after` no longer describes the samples `before` did: another image count, or,
/// per index, another geometry, sample format, FITS scaling or feed order. `None` when the four
/// facts of every image are the same.
///
/// The check is per index and on those facts alone, so two images of equal shape swapped pass it
/// and show as the changes that turn one image's metadata into the other's.
pub(super) fn shape_fault(before: &Document, after: &Document) -> Option<ShapeFault> {
    let (b, a) = (before.images(), after.images());
    if b.len() != a.len() {
        return Some(ShapeFault::Count {
            before: b.len(),
            after: a.len(),
        });
    }
    b.iter().zip(a).enumerate().find_map(|(image, (b, a))| {
        let fact = if !same_geometry(b.geometry(), a.geometry()) {
            "geometry"
        } else if b.sample_format() != a.sample_format() {
            "sample format"
        } else if !same_scaling(b.scaling(), a.scaling()) {
            "FITS scaling"
        } else if b.feed_order() != a.feed_order() {
            "feed order"
        } else {
            return None;
        };
        Some(ShapeFault::Fact { image, fact })
    })
}

fn same_geometry(a: Geometry, b: Geometry) -> bool {
    (a.width, a.height, a.channels) == (b.width, b.height, b.channels)
}

/// Two stated pairs, by bit pattern: `-0.0` is a statement `0.0` is not.
fn same_scaling(a: Option<Scaling>, b: Option<Scaling>) -> bool {
    let bits = |s: Option<Scaling>| {
        s.map(|Scaling::Fits { bscale, bzero }| (bscale.to_bits(), bzero.to_bits()))
    };
    bits(a) == bits(b)
}

/// Every difference between `before` and `after`, which [`shape_fault`] found to have the same
/// images: the document's keywords, then its properties, then per image its keywords, its
/// properties and its eleven fields in declaration order. Each is the image it is on (`None`
/// for the document), the item and the change.
///
/// A list still on the snapshot's allocation is not read. Any other list is compared as a
/// multiset of tuples: each surplus occurrence of a tuple, taken to be its last ones, is one
/// `Removed` (in the list before) or `Added` (in the list after) holding the item, and the list
/// is `Reordered` once when the tuples that remain are not in the same order. An in-place
/// rewrite is therefore a removal and an addition.
pub(super) fn changes(before: &Document, after: &Document) -> Vec<(Option<usize>, Item, Change)> {
    let mut out = Vec::new();
    let keywords = |image, lists, out: &mut Vec<_>| {
        let hold = |k: &Keyword| Item::Keyword(k.clone());
        list(image, lists, keyword_tuple, hold, Item::Keywords, out);
    };
    let properties = |image, lists, out: &mut Vec<_>| {
        let hold = |p: &Property| Item::Property(p.clone());
        list(image, lists, PropertyTuple, hold, Item::Properties, out);
    };
    if !after.shares_keywords(before) {
        keywords(None, (before.keywords(), after.keywords()), &mut out);
    }
    if !after.shares_properties(before) {
        properties(None, (before.properties(), after.properties()), &mut out);
    }
    for (i, (b, a)) in before.images().iter().zip(after.images()).enumerate() {
        if !a.shares_keywords(b) {
            keywords(Some(i), (b.keywords(), a.keywords()), &mut out);
        }
        if !a.shares_properties(b) {
            properties(Some(i), (b.properties(), a.properties()), &mut out);
        }
        for name in attributes(b, a) {
            out.push((Some(i), Item::Attribute(name), Change::Replaced));
        }
    }
    out
}

/// The eleven public fields of [`ImageSpec`] that differ, by field name in declaration order.
/// Floating-point values compare by bit pattern.
fn attributes(b: &ImageSpec, a: &ImageSpec) -> Vec<&'static str> {
    let range = |r: Option<SampleRange>| r.map(|r| (r.lo().to_bits(), r.hi().to_bits()));
    let resolution = |r: &Option<Resolution>| {
        r.as_ref().map(|r| {
            (
                r.horizontal().to_bits(),
                r.vertical().to_bits(),
                r.unit().clone(),
            )
        })
    };
    let differs = [
        ("bounds", range(b.bounds) != range(a.bounds)),
        ("color_space", b.color_space != a.color_space),
        ("pixel_storage", b.pixel_storage != a.pixel_storage),
        (
            "offset",
            b.offset.map(f64::to_bits) != a.offset.map(f64::to_bits),
        ),
        ("orientation", b.orientation != a.orientation),
        ("image_type", b.image_type != a.image_type),
        ("id", b.id != a.id),
        ("uuid", b.uuid != a.uuid),
        ("cfa", b.cfa != a.cfa),
        (
            "resolution",
            resolution(&b.resolution) != resolution(&a.resolution),
        ),
        (
            "display_function",
            b.display_function.as_ref().map(display_bits)
                != a.display_function.as_ref().map(display_bits),
        ),
    ];
    differs
        .into_iter()
        .filter_map(|(name, differs)| differs.then_some(name))
        .collect()
}

/// A property as the tuple `(id, type, value, format, comment)` a reader reports, hashed and
/// compared without reading a block's bytes unless two blocks are not one allocation.
struct PropertyTuple<'a>(&'a Property);

impl Hash for PropertyTuple<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let p = self.0;
        (p.id(), p.property_type(), p.format(), p.comment()).hash(state);
        // A block's contents are never hashed: equal hashes are settled by `same_value`, which
        // compares by pointer first.
        match p.value() {
            PropertyValue::Text(text) => (0u8, &**text).hash(state),
            PropertyValue::Bytes(bytes) => (
                1u8,
                bytes.dimensions(),
                bytes.byte_order(),
                bytes.as_slice().len(),
            )
                .hash(state),
            PropertyValue::Block(_) => 2u8.hash(state),
            PropertyValue::Unavailable(why) => (3u8, why).hash(state),
        }
    }
}

impl PartialEq for PropertyTuple<'_> {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (self.0, other.0);
        (a.id(), a.property_type(), a.format(), a.comment())
            == (b.id(), b.property_type(), b.format(), b.comment())
            && same_value(a.value(), b.value())
    }
}

impl Eq for PropertyTuple<'_> {}

/// Two values are equal as the reader would report them. Two `Bytes` values are equal when their
/// dimensions, byte order and contents are; shared storage is compared by pointer first, so an
/// untouched block costs nothing.
fn same_value(a: &PropertyValue, b: &PropertyValue) -> bool {
    match (a, b) {
        (PropertyValue::Bytes(a), PropertyValue::Bytes(b)) => same_bytes(a, b, |a, b| {
            (a.dimensions(), a.byte_order(), a.as_slice())
                == (b.dimensions(), b.byte_order(), b.as_slice())
        }),
        (a, b) => a == b,
    }
}

/// Two blocks are one allocation, or `read` compares them: `read` is the only place a block's
/// contents are reached, and it is not called for shared storage.
fn same_bytes(
    a: &BlockBytes,
    b: &BlockBytes,
    read: impl FnOnce(&BlockBytes, &BlockBytes) -> bool,
) -> bool {
    Arc::ptr_eq(&a.shared, &b.shared) || read(a, b)
}

/// A keyword as the tuple `(name, value text, value kind, comment)`. The origin tag is the
/// reader's and placement is by list, so it is not part of the tuple.
fn keyword_tuple(k: &Keyword) -> (&str, &str, ValueKind, Option<&str>) {
    (k.name(), k.value(), k.value_kind(), k.comment())
}

/// One list compared as a multiset of tuples, its findings appended to `out`: the removed
/// occurrences in the order of the list before, the added ones in the order of the list after,
/// then at most one `Reordered` on the whole list.
fn list<'a, T, K: Hash + Eq>(
    image: Option<usize>,
    (before, after): (&'a [T], &'a [T]),
    key: impl Fn(&'a T) -> K,
    hold: impl Fn(&T) -> Item,
    whole: Item,
    out: &mut Vec<(Option<usize>, Item, Change)>,
) {
    let count = |items: &'a [T]| {
        let mut counts: HashMap<K, usize> = HashMap::with_capacity(items.len());
        for item in items {
            *counts.entry(key(item)).or_default() += 1;
        }
        counts
    };
    let (in_before, in_after) = (count(before), count(after));
    // Of each tuple, the occurrences past its count on the other side, its last ones, are the
    // surplus. What is left of the two lists is the same multiset.
    let surplus = |items: &'a [T], other: &HashMap<K, usize>| -> Vec<bool> {
        let mut seen: HashMap<K, usize> = HashMap::with_capacity(items.len());
        items
            .iter()
            .map(|item| {
                let k = key(item);
                let limit = other.get(&k).copied().unwrap_or(0);
                let n = seen.entry(k).or_default();
                *n += 1;
                *n > limit
            })
            .collect()
    };
    let removed = surplus(before, &in_after);
    let added = surplus(after, &in_before);
    fn pick<'a, T>(items: &'a [T], marks: &[bool], marked: bool) -> impl Iterator<Item = &'a T> {
        items
            .iter()
            .zip(marks)
            .filter(move |(_, m)| **m == marked)
            .map(|(item, _)| item)
    }
    for item in pick(before, &removed, true) {
        out.push((image, hold(item), Change::Removed));
    }
    for item in pick(after, &added, true) {
        out.push((image, hold(item), Change::Added));
    }
    let in_order = pick(before, &removed, false)
        .zip(pick(after, &added, false))
        .all(|(b, a)| key(b) == key(a));
    if !in_order {
        out.push((image, whole, Change::Reordered));
    }
}

/// The shapes a metadata converter and its context must not have, graded from outside the
/// crate. Each block fails to compile for the one reason it names.
///
/// The closure is `Fn`: one that needs state captures an atomic or a lock.
///
/// ```compile_fail
/// let mut calls = 0;
/// let _ = astroframe::WriteOptions::new(astroframe::Format::Fits)
///     .with_metadata_converter("c", move |_, _| calls += 1);
/// ```
///
/// It is `Send + Sync + 'static`.
///
/// ```compile_fail
/// let shared = std::rc::Rc::new(());
/// let _ = astroframe::WriteOptions::new(astroframe::Format::Fits)
///     .with_metadata_converter("c", move |_, _| { let _ = &shared; });
/// ```
///
/// ```compile_fail
/// let name = String::from("borrowed");
/// let borrowed = &name;
/// let _ = astroframe::WriteOptions::new(astroframe::Format::Fits)
///     .with_metadata_converter("c", move |_, _| { let _ = borrowed.len(); });
/// ```
///
/// It has no failure channel, and it is handed the document and the context alone: no sample,
/// no sink, no reader.
///
/// ```compile_fail
/// let _ = astroframe::WriteOptions::new(astroframe::Format::Fits)
///     .with_metadata_converter("c", |_, _| -> astroframe::Result<()> { Ok(()) });
/// ```
///
/// ```compile_fail
/// let _ = astroframe::WriteOptions::new(astroframe::Format::Fits)
///     .with_metadata_converter("c", |_, _, _samples: astroframe::SampleSlice<'_>| {});
/// ```
///
/// The hook is `with_metadata_converter`; there is no `with_converter`.
///
/// ```compile_fail
/// let _ = astroframe::WriteOptions::new(astroframe::Format::Fits).with_converter("c", |_, _| {});
/// ```
///
/// `ConvertContext` has `target()` and nothing else, and no caller builds one.
///
/// ```compile_fail
/// fn f(context: &astroframe::ConvertContext) { let _ = context.conformance(); }
/// ```
///
/// ```compile_fail
/// fn f(context: &astroframe::ConvertContext) { let _ = context.target; }
/// ```
///
/// ```compile_fail
/// let _ = astroframe::ConvertContext { target: astroframe::Format::Fits };
/// ```
///
/// What a well-formed one looks like, beside them: a closure, handed the whole document, and a
/// context that prints.
///
/// ```
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicUsize, Ordering};
/// use astroframe::{ConvertContext, Document, Format, WriteOptions};
///
/// let calls = Arc::new(AtomicUsize::new(0));
/// let counted = Arc::clone(&calls);
/// let _ = WriteOptions::new(Format::Fits).with_metadata_converter(
///     "c",
///     move |_document: &mut Document, context: &ConvertContext| {
///         counted.fetch_add(1, Ordering::Relaxed);
///         let _: Format = context.target();
///         let _ = format!("{context:?}");
///     },
/// );
/// ```
#[cfg(doctest)]
struct ConvertShape;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{BlockDimensions, ByteOrder, PropertyType};

    fn block(bytes: Vec<u8>) -> BlockBytes {
        let length = bytes.len() as u64;
        BlockBytes::new(bytes, BlockDimensions::Vector { length }, ByteOrder::Little)
    }

    /// Shared storage is compared by pointer before contents: the reader of the contents is not
    /// called for a block and its clone, and is called for two allocations, which `same_value`
    /// then compares by dimensions, byte order and bytes.
    #[test]
    fn an_untouched_block_is_not_read() {
        let shared = block(vec![1, 2, 3]);
        let clone = shared.clone();
        assert!(same_bytes(&shared, &clone, |_, _| panic!(
            "read a shared block"
        )));
        let mut reads = 0;
        let other = block(vec![1, 2, 3]);
        assert!(!same_bytes(&shared, &other, |_, _| {
            reads += 1;
            false
        }));
        assert_eq!(reads, 1);
        let property = |bytes| Property::block("P:b", PropertyType::UI8Vector, block(bytes));
        assert!(same_value(
            property(vec![1, 2, 3]).value(),
            property(vec![1, 2, 3]).value()
        ));
        assert!(!same_value(
            property(vec![1, 2, 3]).value(),
            property(vec![1, 2, 4]).value()
        ));
    }
}
