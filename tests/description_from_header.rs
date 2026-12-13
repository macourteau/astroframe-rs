//! The header constructors: `ImageSpec::from_header`, `Document::from_header` and
//! `Document::push_header`, fed by the real reader over hand-built fixtures.
//!
//! The structural half of criterion 44, *A document round-trips its structure*, is here:
//! `push_header` adopts a data-less FITS primary's cards as document keywords, leaves an
//! array-holding primary's cards out (every HDU of a multi-image file pushed in order, and an
//! extension pushed alone), pins what describes an array with a stray `NAXIS3 = 0` and with a
//! random-groups primary, keeps one image's `bounds` from leaking to the next, and refuses a
//! second source's document scope with `InvalidRequest`. The plan's `Note` for a left-out list
//! is graded with the plan.

#![cfg(all(
    feature = "read",
    feature = "write",
    any(feature = "fits", feature = "xisf")
))]

mod common;

use astroframe::{Document, Error, Header, ImageSpec, Reader, Seekable};
use common::kind;
use std::io::Cursor;

/// Every header a source reports, in order.
fn headers(bytes: Vec<u8>) -> Vec<Header> {
    let mut reader = reader(bytes);
    let mut out = Vec::new();
    while reader.next_image().expect("the walk advances") {
        out.push(reader.current_header().expect("the advanced position"));
    }
    out
}

fn reader(bytes: Vec<u8>) -> Reader<Seekable<Cursor<Vec<u8>>>> {
    Reader::seekable(Cursor::new(bytes)).expect("the source constructs")
}

/// The error a declined position raises from its own pixel calls.
fn decline_error(header: &Header) -> Error {
    Error::from(header.decline_reason().expect("a declined position"))
}

#[cfg(feature = "fits")]
mod fits {
    use super::*;
    use astroframe::{FeedOrder, KeywordOrigin, PixelStorage, SampleFormat, Scaling};
    use common::{Hdu, file};

    /// The keyword tuples of a list, origin left out: what document-scope equality compares.
    fn tuples(
        keywords: impl IntoIterator<Item = impl std::borrow::Borrow<astroframe::Keyword>>,
    ) -> Vec<(String, String, Option<String>)> {
        keywords
            .into_iter()
            .map(|k| {
                let k = k.borrow();
                (
                    k.name().to_owned(),
                    k.value().to_owned(),
                    k.comment().map(str::to_owned),
                )
            })
            .collect()
    }

    /// The first header a source reports, without walking on: a declined primary ends the walk.
    fn first_header(bytes: Vec<u8>) -> Header {
        let mut reader = reader(bytes);
        assert!(reader.next_image().expect("the walk advances"));
        reader.current_header().expect("the advanced position")
    }

    fn extension(bitpix: i32, data: Vec<u8>) -> Hdu {
        Hdu::extension("IMAGE")
            .image_2d(bitpix, 2, 2)
            .card("PCOUNT", "0")
            .card("GCOUNT", "1")
            .card("EXPTIME", "30")
            .data(data)
    }

    /// A data-less primary with two cards of its own, over two extensions.
    fn dataless_over_two(observer: &str) -> Vec<u8> {
        file(&[
            Hdu::primary()
                .card("BITPIX", "8")
                .card("NAXIS", "0")
                .card("EXTEND", "T")
                .card("OBSERVER", &format!("'{observer}'"))
                .card("TELESCOP", "'T1'"),
            extension(8, vec![1; 4]),
            extension(8, vec![2; 4]),
        ])
    }

    /// An array-holding primary over one extension. `extra` is appended to the primary's cards.
    fn array_primary_over_one(primary: Hdu) -> Vec<u8> {
        file(&[primary, extension(8, vec![3; 4])])
    }

    #[test]
    fn a_one_hdu_file_gives_one_image_and_no_document_scope() {
        let bytes = file(&[Hdu::primary()
            .image_2d(16, 2, 2)
            .card("EXPTIME", "300")
            .card("ROWORDER", "'BOTTOM-UP'")
            .data_i16(&[0, 1, 2, 3])]);
        let header = headers(bytes).remove(0);
        let document = Document::from_header(&header).expect("a decodable position");
        assert_eq!(document.images().len(), 1);
        assert!(document.keywords().is_empty());
        assert!(document.properties().is_empty());

        let image = &document.images()[0];
        assert_eq!(Some(image.geometry()), header.geometry());
        assert_eq!(Some(image.sample_format()), header.sample_format());
        assert_eq!(image.sample_format(), SampleFormat::I16);
        assert_eq!(image.scaling(), header.scaling());
        assert_eq!(
            image.scaling(),
            Some(Scaling::Fits {
                bscale: 1.0,
                bzero: 0.0
            })
        );
        assert_eq!(image.feed_order(), FeedOrder::Planar);
        // A signed FITS frame has no format default: no range is stated.
        assert!(image.bounds.is_none());
        // FITS reports planar storage and no XISF attribute; ROWORDER travels as a keyword.
        assert_eq!(image.pixel_storage, Some(PixelStorage::Planar));
        assert!(image.color_space.is_none() && image.offset.is_none());
        assert!(image.resolution.is_none() && image.display_function.is_none());
        assert_eq!(tuples(image.keywords()), tuples(header.keywords()));
        assert!(image.keywords().iter().any(|k| k.name() == "ROWORDER"));
        // The header's own allocation, not a copy.
        assert_eq!(
            image.keywords().as_ptr(),
            header.keywords().get(0).expect("cards") as *const _
        );
    }

    #[test]
    fn a_dataless_primarys_cards_are_the_document_keywords() {
        let headers = headers(dataless_over_two("A"));
        assert_eq!(headers.len(), 2, "the data-less primary is stepped over");
        let mut document = Document::new();
        for header in &headers {
            document.push_header(header).expect("one source's scope");
        }
        assert_eq!(document.images().len(), 2);
        let names: Vec<_> = document.keywords().iter().map(|k| k.name()).collect();
        assert_eq!(
            names,
            [
                "SIMPLE", "BITPIX", "NAXIS", "EXTEND", "OBSERVER", "TELESCOP"
            ]
        );
        assert!(
            document
                .keywords()
                .iter()
                .all(|k| k.origin() == KeywordOrigin::PrimaryHeader)
        );
        // The document list is the header's allocation: the first card is the same object.
        let first_inherited = headers[0]
            .keywords()
            .iter()
            .find(|k| k.origin() == KeywordOrigin::PrimaryHeader)
            .expect("an inherited card");
        assert_eq!(document.keywords().as_ptr(), first_inherited as *const _);

        // Image scope is each extension's own cards, and no primary card.
        for (image, header) in document.images().iter().zip(&headers) {
            assert!(
                image
                    .keywords()
                    .iter()
                    .all(|k| k.origin() == KeywordOrigin::Image)
            );
            let own: Vec<_> = header
                .keywords()
                .iter()
                .filter(|k| k.origin() == KeywordOrigin::Image)
                .collect();
            assert_eq!(tuples(image.keywords()), tuples(own));
            assert_eq!(image.keywords()[0].name(), "XTENSION");
        }
    }

    /// `ImageSpec::from_header` takes image scope alone: an extension's own cards and none of
    /// the primary's.
    #[test]
    fn an_image_spec_from_an_extension_holds_its_own_cards_only() {
        let header = headers(dataless_over_two("A")).remove(1);
        let spec = ImageSpec::from_header(&header).expect("decodable");
        assert!(
            spec.keywords()
                .iter()
                .all(|k| k.origin() == KeywordOrigin::Image)
        );
        assert!(!spec.keywords().iter().any(|k| k.name() == "OBSERVER"));
        assert!(header.keywords().iter().any(|k| k.name() == "OBSERVER"));
    }

    /// The equality of document scope is by tuple when the allocations differ: the same file
    /// read twice is the same source, and a scope built by hand from the same tuples, under
    /// another origin tag, is the same scope.
    #[test]
    fn document_scope_is_compared_by_tuple_with_origin_ignored() {
        let bytes = dataless_over_two("A");
        let first = headers(bytes.clone());
        let second = headers(bytes);
        let mut document = Document::from_header(&first[0]).expect("decodable");
        document
            .push_header(&second[1])
            .expect("the same scope, another allocation");
        assert_eq!(document.images().len(), 2);

        let mut by_hand = Document::new();
        by_hand.push(ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes"));
        let rebuilt: Vec<_> = first[0]
            .keywords()
            .iter()
            .filter(|k| k.origin() == KeywordOrigin::PrimaryHeader)
            .map(|k| match k.value_kind() {
                astroframe::ValueKind::CharacterString => {
                    astroframe::Keyword::string(k.name(), k.value())
                }
                _ => astroframe::Keyword::literal(k.name(), k.value()),
            })
            .collect();
        by_hand.keywords_mut().extend(rebuilt);
        by_hand
            .push_header(&first[1])
            .expect("equal tuples, origin ignored");
    }

    #[test]
    fn a_second_sources_document_scope_is_an_invalid_request_and_changes_nothing() {
        let mut document = Document::new();
        for header in headers(dataless_over_two("A")) {
            document.push_header(&header).expect("one source");
        }
        let before = format!("{document:?}");
        let other = headers(dataless_over_two("B"));
        let error = document.push_header(&other[0]).expect_err("another scope");
        assert_eq!(kind(&error), "InvalidRequest", "{error}");
        assert!(error.to_string().contains("keywords"), "{error}");
        assert_eq!(format!("{document:?}"), before, "the document is unchanged");
        assert_eq!(document.images().len(), 2);

        // A hand-built image first makes the document non-empty, so a header with document
        // scope no longer sets it.
        let mut started = Document::from(ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes"));
        let error = started
            .push_header(&other[0])
            .expect_err("a scope the document lacks");
        assert_eq!(kind(&error), "InvalidRequest");
        assert_eq!(started.images().len(), 1);
    }

    /// A primary with `NAXIS = 2` and a stray `NAXIS3 = 0` holds an array: the card past
    /// `NAXIS` is not read. Every HDU pushed in order leaves its cards out of the document.
    #[test]
    fn an_array_primarys_cards_are_left_out_when_every_hdu_is_pushed() {
        let bytes = array_primary_over_one(
            Hdu::primary()
                .image_2d(8, 2, 2)
                .card("NAXIS3", "0")
                .card("BUNIT", "'ADU'")
                .data_u8(&[9; 4]),
        );
        let headers = headers(bytes);
        assert_eq!(headers.len(), 2);
        let document = {
            let mut document = Document::new();
            for header in &headers {
                document.push_header(header).expect("one source");
            }
            document
        };
        assert_eq!(document.images().len(), 2);
        assert!(document.keywords().is_empty(), "{:?}", document.keywords());
        // The primary's cards survive as the first image's own keywords.
        let names: Vec<_> = document.images()[0]
            .keywords()
            .iter()
            .map(|k| k.name())
            .collect();
        assert!(
            names.contains(&"BUNIT") && names.contains(&"NAXIS3"),
            "{names:?}"
        );
        // The extension's own cards only.
        assert!(
            !document.images()[1]
                .keywords()
                .iter()
                .any(|k| k.name() == "BUNIT")
        );
    }

    #[test]
    fn an_array_primarys_cards_are_left_out_when_an_extension_is_pushed_alone() {
        let bytes = array_primary_over_one(Hdu::primary().image_2d(8, 2, 2).data_u8(&[9; 4]));
        let extension = headers(bytes).remove(1);
        assert!(
            extension
                .keywords()
                .iter()
                .any(|k| k.origin() == KeywordOrigin::PrimaryHeader),
            "the reader reports the primary's cards behind the extension's"
        );
        let document = Document::from_header(&extension).expect("decodable");
        assert!(document.keywords().is_empty());
        assert_eq!(document.images().len(), 1);
    }

    /// A random-groups primary (`GROUPS = T`, `NAXIS1 = 0`) holds data, which §4.4.1.1 excepts
    /// from the zero-axis rule: its cards are left out too.
    #[test]
    fn a_random_groups_primarys_cards_are_left_out() {
        let bytes = file(&[
            Hdu::primary()
                .card("BITPIX", "8")
                .card("NAXIS", "2")
                .card("NAXIS1", "0")
                .card("NAXIS2", "2")
                .card("GROUPS", "T")
                .card("PCOUNT", "0")
                .card("GCOUNT", "1")
                .data_u8(&[5; 2]),
            extension(8, vec![3; 4]),
        ]);
        let headers = headers(bytes);
        let extension = headers.last().expect("the extension");
        assert_eq!(extension.format(), astroframe::Format::Fits);
        let document = Document::from_header(extension).expect("decodable");
        assert!(document.keywords().is_empty(), "{:?}", document.keywords());
    }

    /// The contrast: `NAXIS1 = 0` without `GROUPS` describes no array, so the cards are the
    /// document's.
    #[test]
    fn a_zero_axis_primary_without_groups_is_document_scope() {
        let bytes = file(&[
            Hdu::primary()
                .card("BITPIX", "8")
                .card("NAXIS", "2")
                .card("NAXIS1", "0")
                .card("NAXIS2", "2")
                .card("OBSERVER", "'A'"),
            extension(8, vec![3; 4]),
        ]);
        let extension = headers(bytes).pop().expect("the extension");
        let document = Document::from_header(&extension).expect("decodable");
        assert!(document.keywords().iter().any(|k| k.name() == "OBSERVER"));
    }

    /// An extension over a left-out primary is accepted while the document keywords are
    /// empty, after a header that set them it is not.
    #[test]
    fn a_left_out_list_is_accepted_only_beside_empty_document_keywords() {
        let array = headers(array_primary_over_one(
            Hdu::primary().image_2d(8, 2, 2).data_u8(&[9; 4]),
        ));
        let dataless = headers(dataless_over_two("A"));
        let mut document = Document::from_header(&dataless[0]).expect("decodable");
        let error = document
            .push_header(&array[1])
            .expect_err("keywords already set");
        assert_eq!(kind(&error), "InvalidRequest");
        assert_eq!(document.images().len(), 1);
    }

    /// Each header constructor relays a declined position's own class: `Malformed` for a
    /// `BITPIX` outside the standard set, `Unsupported` for a geometry this crate does not
    /// read. Neither class has a writer source of its own.
    #[test]
    fn a_declined_position_raises_its_own_class_and_changes_nothing() {
        let bitpix_12 = Hdu::primary().image_2d(12, 1, 1).data_u8(&[0; 2]);
        let naxis_4 = Hdu::primary()
            .card("BITPIX", "8")
            .card("NAXIS", "4")
            .card("NAXIS1", "1")
            .card("NAXIS2", "1")
            .card("NAXIS3", "1")
            .card("NAXIS4", "1")
            .data_u8(&[0]);
        for (hdu, class) in [(bitpix_12, "Malformed"), (naxis_4, "Unsupported")] {
            let header = first_header(file(&[hdu]));
            let want = decline_error(&header);
            assert_eq!(kind(&want), class);
            for got in [
                ImageSpec::from_header(&header).map(drop),
                Document::from_header(&header).map(drop),
            ] {
                let got = got.expect_err("declined");
                assert_eq!(kind(&got), class, "{got}");
                assert_eq!(got.decline_class(), want.decline_class());
            }
            let mut document =
                Document::from(ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes"));
            let got = document.push_header(&header).expect_err("declined");
            assert_eq!(kind(&got), class);
            assert_eq!(document.images().len(), 1);
        }
    }

    /// An unsigned frame keeps the reader's Table 11 view: `I16` beside `BZERO = 32768`.
    #[test]
    fn geometry_format_and_scaling_are_the_headers() {
        let bytes = file(&[common::unsigned_2x2x3()]);
        let header = headers(bytes).remove(0);
        let spec = ImageSpec::from_header(&header).expect("decodable");
        assert_eq!(Some(spec.geometry()), header.geometry());
        assert_eq!(spec.channels(), 3);
        assert_eq!(spec.sample_count(), 12);
        assert_eq!(Some(spec.sample_format()), header.sample_format());
        assert_eq!(spec.scaling(), header.scaling());
        // The unsigned convention has a format default; a format default states no range.
        assert!(matches!(
            header.bounds(),
            astroframe::Bounds::FormatDefault(_)
        ));
        assert!(spec.bounds.is_none());
        assert_eq!(spec.feed_order(), FeedOrder::Planar);
    }
}

#[cfg(feature = "xisf")]
mod xisf {
    use super::*;
    use astroframe::{
        Bounds, ColorSpace, FeedOrder, ImageType, Orientation, PixelStorage, PropertyScope,
        PropertyValue, SampleRange,
    };
    use common::xisf::{Unit, le_u16};

    fn image(attributes: &str, children: &str, channels: u32) -> String {
        format!(
            r#"<Image geometry="2:2:{channels}" sampleFormat="UInt16" {attributes} {{loc}}>{children}</Image>"#
        )
    }

    fn unit(images: &[(String, u32)], metadata: &str) -> Vec<u8> {
        let mut unit = Unit::new().xml(&format!("<Metadata>{metadata}</Metadata>"));
        for (template, channels) in images {
            unit = unit.attached(template, le_u16(&vec![7; 4 * *channels as usize]));
        }
        unit.build()
    }

    const META: &str = r#"<Property id="Observation:Site:Name" type="String" value="Here"/>"#;

    #[test]
    fn every_attribute_crosses_to_its_field() {
        let children = concat!(
            r#"<Property id="Instrument:Camera:Gain" type="Float32" value="1.5"/>"#,
            r#"<FITSKeyword name="EXPTIME" value="300" comment="s"/>"#,
            r#"<ColorFilterArray pattern="RGGB" width="2" height="2" name="Bayer"/>"#,
            r#"<Resolution horizontal="300" vertical="150" unit="cm"/>"#,
            r#"<DisplayFunction m="0.25:0.25:0.25:0.25" s="0.1:0.1:0.1:0.1" h="1:1:1:1" l="0:0:0:0" r="1:1:1:1"/>"#,
        );
        let attributes = concat!(
            r#"bounds="0:4095" colorSpace="RGB" pixelStorage="Planar" offset="100" "#,
            r#"orientation="90;flip" imageType="Light" id="frame1" uuid="0b2e4f6a-0000-4000-8000-000000000001""#,
        );
        let header = headers(unit(&[(image(attributes, children, 3), 3)], META)).remove(0);
        let spec = ImageSpec::from_header(&header).expect("decodable");
        assert_eq!(spec.bounds, SampleRange::new(0.0, 4095.0));
        assert_eq!(spec.color_space, Some(ColorSpace::Rgb));
        assert_eq!(spec.pixel_storage, Some(PixelStorage::Planar));
        assert_eq!(spec.offset, Some(100.0));
        assert_eq!(spec.orientation, Some(Orientation::Rotate90Flip));
        assert_eq!(spec.image_type, Some(ImageType::Light));
        assert_eq!(spec.id.as_deref(), Some("frame1"));
        assert_eq!(spec.uuid.as_deref(), header.image_uuid());
        assert_eq!(spec.cfa.as_ref(), header.cfa());
        assert_eq!(spec.resolution.as_ref(), header.resolution());
        assert_eq!(spec.display_function, header.display_function());
        assert_eq!(spec.scaling(), None);
        assert_eq!(spec.feed_order(), FeedOrder::Planar);

        // Image scope only: the image's own property and keyword, and no Metadata property.
        assert_eq!(spec.properties().len(), 1);
        assert_eq!(spec.properties()[0].id(), "Instrument:Camera:Gain");
        assert!(
            spec.properties()
                .iter()
                .all(|p| p.scope() == PropertyScope::Image)
        );
        assert_eq!(spec.keywords().len(), 1);
        assert!(header.property("Observation:Site:Name").is_some());
    }

    /// An absent attribute is reported as the specification's default, and the description
    /// states that default.
    #[test]
    fn an_absent_attribute_states_the_specifications_default() {
        let header = headers(unit(&[(image("", "", 1), 1)], "")).remove(0);
        let spec = ImageSpec::from_header(&header).expect("decodable");
        assert_eq!(spec.color_space, header.color_space());
        assert_eq!(spec.color_space, Some(ColorSpace::Gray));
        assert_eq!(spec.offset, Some(0.0));
        assert_eq!(spec.orientation, Some(Orientation::Identity));
        assert_eq!(spec.pixel_storage, Some(PixelStorage::Planar));
        assert_eq!(spec.resolution.as_ref(), header.resolution());
        assert!(spec.resolution.is_some() && spec.display_function.is_some());
        assert!(spec.cfa.is_none() && spec.id.is_none() && spec.uuid.is_none());
        assert!(matches!(header.bounds(), Bounds::FormatDefault(_)));
        assert!(spec.bounds.is_none(), "a format default states no range");
    }

    #[test]
    fn normal_storage_with_several_channels_is_fed_row_interleaved() {
        for (storage, channels, want) in [
            ("Normal", 3, FeedOrder::RowInterleaved),
            ("Normal", 1, FeedOrder::Planar),
            ("Planar", 3, FeedOrder::Planar),
        ] {
            let attributes = format!(r#"pixelStorage="{storage}""#);
            let header =
                headers(unit(&[(image(&attributes, "", channels), channels)], "")).remove(0);
            let spec = ImageSpec::from_header(&header).expect("decodable");
            assert_eq!(spec.feed_order(), want, "{storage} x {channels}");
        }
    }

    /// After `select_channel` the header states one channel and still the image's colour
    /// space; after `set_bounds` it states the override. The description is of what the
    /// reader will produce.
    #[test]
    fn a_configured_reader_is_described_as_configured() {
        let bytes = unit(&[(image(r#"colorSpace="RGB""#, "", 3), 3)], "");
        let mut reader = reader(bytes);
        assert!(reader.next_image().expect("advances"));
        reader.select_channel(1).expect("a channel");
        reader.set_bounds(10.0, 20.0).expect("a range");
        let header = reader.current_header().expect("advanced");
        let spec = ImageSpec::from_header(&header).expect("decodable");
        assert_eq!(spec.channels(), 1);
        assert_eq!(spec.sample_count(), 4);
        assert_eq!(spec.color_space, Some(ColorSpace::Rgb));
        assert!(matches!(header.bounds(), Bounds::CallerSupplied { .. }));
        assert_eq!(spec.bounds, SampleRange::new(10.0, 20.0));
    }

    /// A float image with no `bounds` (mandatory, §11.5.1) has no usable range: the
    /// description states none, and the reader's own class still governs its pixels.
    #[test]
    fn an_unusable_source_range_states_no_bounds() {
        let template = r#"<Image geometry="2:2:1" sampleFormat="Float32" {loc}/>"#;
        let bytes = Unit::new()
            .attached(template, common::xisf::le_f32(&[0.5; 4]))
            .build();
        let header = headers(bytes).remove(0);
        assert_eq!(
            header.bounds(),
            &Bounds::Unavailable(astroframe::BoundsUnavailable::InvalidDeclared)
        );
        let spec = ImageSpec::from_header(&header).expect("decodable natively");
        assert!(spec.bounds.is_none());
    }

    /// The header constructors fetch nothing: a block-valued property is carried as the
    /// reader's description of it.
    #[test]
    fn a_block_valued_property_is_carried_as_its_description() {
        let children = r#"<Property id="A:Vector" type="UI8Vector" length="2" location="inline:base64">AQI=</Property>"#;
        let header = headers(unit(&[(image("", children, 1), 1)], "")).remove(0);
        let spec = ImageSpec::from_header(&header).expect("decodable");
        assert!(matches!(
            spec.properties()[0].value(),
            PropertyValue::Block(_)
        ));
        assert_eq!(spec.properties()[0].value(), header.properties()[0].value());
    }

    #[test]
    fn metadata_properties_are_the_documents_once_and_bounds_do_not_leak() {
        let bytes = unit(
            &[
                (image(r#"bounds="0:100""#, "", 1), 1),
                (
                    image("", r#"<Property id="Own:Two" type="String" value="b"/>"#, 1),
                    1,
                ),
            ],
            META,
        );
        let headers = headers(bytes);
        let mut document = Document::new();
        for header in &headers {
            document.push_header(header).expect("one source");
        }
        assert_eq!(document.images().len(), 2);
        assert_eq!(document.properties().len(), 1);
        assert_eq!(document.properties()[0].id(), "Observation:Site:Name");
        assert_eq!(document.properties()[0].scope(), PropertyScope::Metadata);
        let metadata = headers[0]
            .properties()
            .iter()
            .find(|p| p.scope() == PropertyScope::Metadata)
            .expect("a Metadata property");
        assert_eq!(document.properties().as_ptr(), metadata as *const _);
        assert!(document.keywords().is_empty());

        assert_eq!(document.images()[0].bounds, SampleRange::new(0.0, 100.0));
        assert!(document.images()[1].bounds.is_none(), "no leak");
        assert!(document.images()[0].properties().is_empty());
        assert_eq!(document.images()[1].properties()[0].id(), "Own:Two");
        let own = headers[1]
            .properties()
            .iter()
            .find(|p| p.scope() == PropertyScope::Image)
            .expect("an image property");
        assert_eq!(document.images()[1].properties().as_ptr(), own as *const _);
    }

    /// The written half: the same document written to XISF rereads its `Metadata` property
    /// once, at `Metadata` scope and under no image's own properties, and the second image
    /// reports no range the first stated. `Lenient`, which writes a `Metadata` property outside
    /// the `XISF:` namespace.
    #[test]
    fn written_metadata_rereads_once_and_bounds_do_not_leak() {
        use astroframe::{Conformance, Format, Samples, WriteOptions};
        let bytes = unit(
            &[
                (image(r#"bounds="0:100""#, "", 1), 1),
                (
                    image("", r#"<Property id="Own:Two" type="String" value="b"/>"#, 1),
                    1,
                ),
            ],
            META,
        );
        let mut document = Document::new();
        for header in &headers(bytes) {
            document.push_header(header).expect("one source");
        }
        let plan = WriteOptions::new(Format::Xisf)
            .with_conformance(Conformance::Lenient)
            .with_creation_time(std::time::UNIX_EPOCH)
            .plan(&document);
        assert!(plan.is_lossless(), "{}", plan.report());
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for _ in 0..2 {
            writer
                .write_image(Samples::U16(vec![7; 4]).as_slice())
                .expect("writes");
        }
        let written = writer.finish().expect("finishes").0;
        let site = "Observation:Site:Name";
        let length = u32::from_le_bytes(written[8..12].try_into().expect("four bytes")) as usize;
        let xml = std::str::from_utf8(&written[16..16 + length]).expect("UTF-8");
        assert_eq!(xml.matches(site).count(), 1, "{xml}");

        let reread = headers(written);
        for (i, header) in reread.iter().enumerate() {
            let scopes: Vec<_> = header
                .properties()
                .iter()
                .filter(|p| p.id() == site)
                .map(|p| p.scope())
                .collect();
            assert_eq!(scopes, [PropertyScope::Metadata], "image {i}");
        }
        let mut again = Document::new();
        for header in &reread {
            again.push_header(header).expect("one source");
        }
        let at_metadata = again.properties().iter().filter(|p| p.id() == site).count();
        assert_eq!(at_metadata, 1);
        for image in again.images() {
            assert!(image.properties().iter().all(|p| p.id() != site));
        }
        assert_eq!(again.images()[1].properties()[0].id(), "Own:Two");
        assert_eq!(again.images()[0].bounds, SampleRange::new(0.0, 100.0));
        assert!(again.images()[1].bounds.is_none(), "no leak");
        assert!(matches!(reread[1].bounds(), Bounds::FormatDefault(_)));
    }

    #[test]
    fn another_sources_metadata_is_an_invalid_request_and_changes_nothing() {
        let first = headers(unit(&[(image("", "", 1), 1)], META)).remove(0);
        let other_meta = r#"<Property id="Observation:Site:Name" type="String" value="There"/>"#;
        let second = headers(unit(&[(image("", "", 1), 1)], other_meta)).remove(0);
        let mut document = Document::from_header(&first).expect("decodable");
        let before = format!("{document:?}");
        let error = document.push_header(&second).expect_err("another scope");
        assert_eq!(kind(&error), "InvalidRequest", "{error}");
        assert!(error.to_string().contains("properties"), "{error}");
        assert_eq!(format!("{document:?}"), before);

        // The same scope read again, in another allocation, is accepted.
        let again = headers(unit(&[(image("", "", 1), 1)], META)).remove(0);
        document.push_header(&again).expect("equal tuples");
        assert_eq!(document.images().len(), 2);
    }

    /// `Unsupported` for CIELab, and `LimitExceeded` for a subblock list past the reader's
    /// cap: the header constructors relay the class the position's pixel calls raise.
    #[test]
    fn a_declined_position_raises_its_own_class() {
        let cielab = r#"<Image geometry="2:2:3" sampleFormat="UInt16" colorSpace="CIELab" {loc}/>"#;
        let split = r#"<Image geometry="2:2:3" sampleFormat="UInt16" compression="zlib:24" subblocks="12,12:12,12" {loc}/>"#;
        let mut limits = astroframe::Limits::default();
        limits.subblock_count = 1;
        for (template, limits, class) in [
            (cielab, astroframe::Limits::default(), "Unsupported"),
            (split, limits, "LimitExceeded"),
        ] {
            let bytes = Unit::new().attached(template, le_u16(&[0; 12])).build();
            let mut reader = astroframe::DecodeOptions::new()
                .with_limits(limits)
                .seekable(Cursor::new(bytes))
                .expect("constructs");
            assert!(reader.next_image().expect("advances"));
            let header = reader.current_header().expect("advanced");
            let want = decline_error(&header);
            assert_eq!(kind(&want), class, "{want}");
            let got = ImageSpec::from_header(&header).expect_err("declined");
            assert_eq!(kind(&got), class, "{got}");
            let got = Document::from_header(&header).expect_err("declined");
            assert_eq!(got.decline_class(), want.decline_class());
            let mut document = Document::new();
            let got = document.push_header(&header).expect_err("declined");
            assert_eq!(kind(&got), class);
            assert!(document.images().is_empty());
        }
    }
}
