//! `astroframe info`, run as a user runs it: the real binary over frames built byte by byte in
//! this file, graded by its exit status and its two streams.

mod support;

use common::{Hdu, file};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::path::Path;
use support::*;
use xisf::{PropertyBlock, Stored, Unit, le_f32, le_u8, le_u16};

/// `astroframe info` with these arguments, not yet run.
fn asking(args: &[&dyn AsRef<OsStr>]) -> std::process::Command {
    let mut command = astroframe();
    command.arg("info").args(args);
    command
}

fn info(args: &[&dyn AsRef<OsStr>]) -> Ran {
    asking(args).output().expect("runs").into()
}

/// The document a run with `--json` prints, which is all of its standard output.
#[track_caller]
fn document(ran: &Ran) -> Value {
    serde_json::from_str(&ran.out).unwrap_or_else(|e| panic!("{e}: {ran}"))
}

/// Every image of the one frame given, as JSON.
#[track_caller]
fn images(frame: &Path, flags: &[&dyn AsRef<OsStr>]) -> Value {
    let mut args: Vec<&dyn AsRef<OsStr>> = vec![&frame, &"--json"];
    args.extend(flags);
    let mut document = document(&info(&args));
    document["inputs"][0]["images"].take()
}

// ---------------------------------------------------------------- frames

/// A primary with keywords of every kind, and an extension that also reports them.
fn fits_keywords() -> Vec<u8> {
    file(&[
        Hdu::primary()
            .image_2d(16, 4, 3)
            .unsigned_convention(16)
            .card("EXTEND", "T")
            .card_with_comment("OBJECT", "'a nebula'", "what it is")
            .card("BIG", "9007199254740993")
            .commentary("HISTORY", "stacked twice")
            .data_i16(&[0; 12]),
        Hdu::extension("IMAGE")
            .image_2d(-32, 2, 1)
            .card("PCOUNT", "0")
            .card("GCOUNT", "1")
            .data_f32(&[0.25; 2]),
    ])
}

/// A colour image and a mosaic, with a property of every kind of value.
fn xisf_everything() -> Vec<u8> {
    let vector = PropertyBlock::new(
        r#"id="P:Vector" type="F32Vector" length="2" byteOrder="big""#,
        &[0; 8],
        Stored::InlineBase64,
    );
    let matrix = PropertyBlock::new(
        r#"id="P:Matrix" type="UI8Matrix" rows="1" columns="3""#,
        &[1, 2, 3],
        Stored::Attachment,
    );
    let text = PropertyBlock::new(
        r#"id="P:Long" type="String""#,
        b"block text",
        Stored::InlineHex,
    );
    Unit::new()
        .xml(r#"<Metadata><Property id="XISF:CreatorApplication" type="String" value="a fixture"/></Metadata>"#)
        .xml(r#"<FITSKeyword uid="shared" name="GAIN" value="100" comment=""/>"#)
        .image_with_children(
            r#"geometry="2:1:3" sampleFormat="Float32" bounds="-0.5:1.5" colorSpace="RGB""#,
            r#"<Reference ref="shared"/>
               <Property id="P:Big" type="UInt64" value="18446744073709551615" format="%d" comment="a count"/>
               <Property id="P:Inf" type="Float64" value="inf"/>
               <Property id="P:Out" type="UI8Vector" length="1" location="path(/elsewhere)"/>
               <Property id="P:Bad" type="UI8Vector" location="inline:base64">AA==</Property>"#,
            le_f32(&[0.5; 6]),
            &[vector, matrix, text],
        )
        .attached(
            r#"<Image geometry="2:2:1" sampleFormat="UInt8" pixelStorage="Normal" {loc}><ColorFilterArray pattern="RGGB" width="2" height="2"/></Image>"#,
            le_u8(&[1, 2, 3, 4]),
        )
        .build()
}

/// An XISF image of these attributes and children.
fn xisf_image(attrs: &str, children: &str) -> Vec<u8> {
    let template = format!("<Image {attrs} {{loc}}>{children}</Image>");
    Unit::new().attached(&template, le_u16(&[0; 12])).build()
}

const PLAIN: &str = r#"geometry="4:3:1" sampleFormat="UInt16""#;

// ---------------------------------------------------------------- the command line

/// `--help` names every option; a wrong command line exits 2 and prints nothing to standard
/// output, with `--json` too.
#[test]
fn a_wrong_command_line_exits_2() {
    let dir = Dir::new("usage");
    let frame = dir.put("a.fits", &fits_u16());
    let help = info(&[&"--help"]);
    assert_eq!(help.code, Some(0), "{help}");
    for text in [
        "<FRAME>...",
        "--metadata",
        "--json",
        "-h, --help",
        "Exit status:",
    ] {
        assert!(help.out.contains(text), "{text}: {help}");
    }
    let wrong: [&[&dyn AsRef<OsStr>]; 6] = [
        &[],
        &[&"--json"],
        &[&frame, &"--to", &"fits"],
        &[&frame, &"--json", &"-"],
        &[&frame, &"--json", &"--", &"-"],
        &[&frame, &"--json", &dir.join("missing.fits")],
    ];
    for args in wrong {
        let ran = info(args);
        assert_eq!(ran.code, Some(2), "{ran}");
        assert!(ran.out.is_empty() && !ran.err.is_empty(), "{ran}");
    }
    let twice = info(&[&frame, &"--json", &"--json", &"--metadata", &"--metadata"]);
    assert_eq!(twice.code, Some(0), "{twice}");
}

// ---------------------------------------------------------------- what is said

/// The text, whole: every fact of every image, and no keyword, property or value.
#[test]
fn the_text_gives_the_structure_of_every_image() {
    let dir = Dir::new("text");
    let a = dir.put("a.fits", &fits_keywords());
    let b = dir.put("b.xisf", &xisf_everything());
    let c = dir.put("c.fits", &file(&[common::empty_primary()]));
    let ran = info(&[&a, &b, &c]);
    assert_eq!(ran.code, Some(0), "{ran}");
    assert!(ran.err.is_empty(), "{ran}");
    let want = format!(
        "\
{}: FITS, 2 images
  image 0
    geometry    4 x 3, 1 channel
    samples     int16
    range       0 to 65535 (the format's default)
    storage     planar
    keywords    11
    properties  0
  image 1
    geometry    2 x 1, 1 channel
    samples     float32
    range       unknown (the format defines none for these samples)
    storage     planar
    keywords    18
    properties  0
{}: XISF, 2 images
  image 0
    geometry    2 x 1, 3 channels
    samples     float32
    range       -0.5 to 1.5 (stated by the file)
    colour      rgb
    storage     planar
    keywords    1
    properties  8
  image 1
    geometry    2 x 2, 1 channel
    samples     uint8
    range       0 to 255 (the format's default)
    colour      gray
    mosaic      RGGB (2 x 2)
    storage     normal
    keywords    0
    properties  1
{}: FITS, no image
",
        shown(&a),
        shown(&b),
        shown(&c)
    );
    assert_eq!(ran.out, want);
}

/// `--metadata` adds a line per keyword and property under the count of each.
#[test]
fn the_text_lists_the_metadata_when_asked() {
    let dir = Dir::new("text_metadata");
    let a = dir.put("a.fits", &fits_keywords());
    let b = dir.put("b.xisf", &xisf_everything());
    let plain = info(&[&a, &b]);
    let ran = info(&[&a, &b, &"--metadata"]);
    assert_eq!(ran.code, Some(0), "{ran}");
    let (listed, rest): (Vec<&str>, Vec<&str>) =
        ran.out.lines().partition(|l| l.starts_with("      "));
    assert_eq!(rest, plain.out.lines().collect::<Vec<_>>(), "nothing else");
    assert_eq!(listed.len(), 11 + 18 + 1 + 8 + 1, "{ran}");
    let matrix = listed
        .iter()
        .find(|l| l.contains("P:Matrix"))
        .expect("listed");
    let (description, position) = matrix.split_once(", at byte ").expect("a position");
    assert_eq!(
        description.trim(),
        "P:Matrix (UI8Matrix) = data block, 1 x 3 items, little-endian"
    );
    position.parse::<u64>().expect("a number");
    for line in [
        "SIMPLE = T",
        "OBJECT = 'a nebula' / what it is",
        "HISTORY stacked twice",
        "XTENSION = 'IMAGE'",
        "OBJECT = 'a nebula' / what it is [primary header]",
        "GAIN = 100 [reference]",
        "XISF:CreatorApplication (String) = a fixture [metadata]",
        "P:Big (UInt64) = 18446744073709551615 / a count [format %d]",
        "P:Inf (Float64) = inf",
        "P:Out (UI8Vector) = data block outside the file, not read",
        "P:Bad (UI8Vector) = data block whose description is invalid, not read",
        "P:Vector (F32Vector) = data block, 2 items, big-endian, in the header",
        "P:Long (String) = data block, little-endian, in the header",
    ] {
        assert!(listed.iter().any(|l| l.trim() == line), "{line}: {ran}");
    }
}

/// The JSON, whole, without `--metadata`: the same facts as the text, with every field there and
/// `null` where there is nothing to say.
#[test]
fn the_json_gives_the_structure_of_every_image() {
    let dir = Dir::new("json");
    let a = dir.put("a.fits", &fits_keywords());
    let b = dir.put("b.xisf", &xisf_everything());
    let c = dir.put("c.fits", &file(&[common::empty_primary()]));
    let ran = info(&[&a, &b, &c, &"--json"]);
    assert_eq!(ran.code, Some(0), "{ran}");
    assert!(ran.err.is_empty(), "{ran}");
    let path = |p: &Path| p.to_str().expect("UTF-8").to_owned();
    let want = json!({
        "format_version": 1,
        "inputs": [
            {
                "path": path(&a),
                "format": "fits",
                "error": null,
                "images": [
                    {
                        "geometry": {"width": 4, "height": 3, "channels": 1},
                        "sample_type": "int16",
                        "range": {"low": "0", "high": "65535", "source": "format_default"},
                        "color_space": null,
                        "cfa": null,
                        "pixel_storage": "planar",
                        "keyword_count": 11,
                        "property_count": 0,
                        "declined": null,
                        "keywords": null,
                        "properties": null,
                    },
                    {
                        "geometry": {"width": 2, "height": 1, "channels": 1},
                        "sample_type": "float32",
                        "range": {"low": null, "high": null, "source": "undefined"},
                        "color_space": null,
                        "cfa": null,
                        "pixel_storage": "planar",
                        "keyword_count": 18,
                        "property_count": 0,
                        "declined": null,
                        "keywords": null,
                        "properties": null,
                    },
                ],
            },
            {
                "path": path(&b),
                "format": "xisf",
                "error": null,
                "images": [
                    {
                        "geometry": {"width": 2, "height": 1, "channels": 3},
                        "sample_type": "float32",
                        "range": {"low": "-0.5", "high": "1.5", "source": "declared"},
                        "color_space": "rgb",
                        "cfa": null,
                        "pixel_storage": "planar",
                        "keyword_count": 1,
                        "property_count": 8,
                        "declined": null,
                        "keywords": null,
                        "properties": null,
                    },
                    {
                        "geometry": {"width": 2, "height": 2, "channels": 1},
                        "sample_type": "uint8",
                        "range": {"low": "0", "high": "255", "source": "format_default"},
                        "color_space": "gray",
                        "cfa": {"width": 2, "height": 2, "pattern": "RGGB"},
                        "pixel_storage": "normal",
                        "keyword_count": 0,
                        "property_count": 1,
                        "declined": null,
                        "keywords": null,
                        "properties": null,
                    },
                ],
            },
            {"path": path(&c), "format": "fits", "error": null, "images": []},
        ],
    });
    assert_eq!(document(&ran), want, "{ran}");
}

/// The keywords and properties in the JSON, whole. Every value is a string, as the file has it.
#[test]
fn the_json_lists_the_metadata_when_asked() {
    let dir = Dir::new("json_metadata");
    let a = images(&dir.put("a.fits", &fits_keywords()), &[&"--metadata"]);
    let keyword = |name: &str, value: &str, comment: Value, kind: &str, origin: &str| json!({"name": name, "value": value, "comment": comment, "kind": kind, "origin": origin});
    let first = a[0]["keywords"].as_array().expect("a list");
    assert_eq!(first.len(), 11);
    let what = json!("what it is");
    assert_eq!(
        first[7..],
        [
            keyword("EXTEND", "T", Value::Null, "literal", "image"),
            keyword("OBJECT", "a nebula", what.clone(), "string", "image"),
            keyword("BIG", "9007199254740993", Value::Null, "literal", "image"),
            keyword("HISTORY", "", json!("stacked twice"), "commentary", "image"),
        ]
    );
    assert_eq!(a[0]["properties"], json!([]));
    assert_eq!(
        a[1]["keywords"][15],
        keyword("OBJECT", "a nebula", what, "string", "primary_header")
    );

    let mut b = images(&dir.put("b.xisf", &xisf_everything()), &[&"--metadata"]);
    assert_eq!(
        b[0]["keywords"],
        json!([keyword("GAIN", "100", json!(""), "literal", "reference")])
    );
    // Where an attachment starts is the fixture's business, and a number in a string.
    let position = b[0]["properties"][6]["block"]["position"].take();
    position
        .as_str()
        .and_then(|p| p.parse::<u64>().ok())
        .expect("a number in a string");
    let property = |id: &str, r#type: &str, more: Value| {
        let mut all = json!({
            "id": id, "type": r#type, "value": null, "block": null, "unavailable": null,
            "format": null, "comment": null, "scope": "image",
        });
        for (key, value) in more.as_object().expect("fields") {
            all[key] = value.clone();
        }
        all
    };
    let block = |length: Value, rows: Value, columns: Value, byte_order: &str| {
        json!({"block": {
            "length": length, "rows": rows, "columns": columns,
            "byte_order": byte_order, "position": null,
        }})
    };
    let none = Value::Null;
    assert_eq!(
        b[0]["properties"],
        json!([
            property(
                "XISF:CreatorApplication",
                "String",
                json!({"value": "a fixture", "scope": "metadata"})
            ),
            property(
                "P:Big",
                "UInt64",
                json!({"value": "18446744073709551615", "format": "%d", "comment": "a count"})
            ),
            property("P:Inf", "Float64", json!({"value": "inf"})),
            property("P:Out", "UI8Vector", json!({"unavailable": "external"})),
            property("P:Bad", "UI8Vector", json!({"unavailable": "invalid"})),
            property(
                "P:Vector",
                "F32Vector",
                block(json!("2"), none.clone(), none.clone(), "big")
            ),
            property(
                "P:Matrix",
                "UI8Matrix",
                block(none.clone(), json!("1"), json!("3"), "little")
            ),
            property(
                "P:Long",
                "String",
                block(none.clone(), none.clone(), none, "little")
            ),
        ])
    );
}

/// The fields come in the order the README gives them, `format_version` first.
#[test]
fn the_json_keeps_the_documented_order() {
    let dir = Dir::new("order");
    let frame = dir.put("b.xisf", &xisf_everything());
    let ran = info(&[&frame, &"--json", &"--metadata"]);
    let mut from = 0;
    for field in [
        "format_version",
        "inputs",
        "path",
        "format",
        "error",
        "images",
        "geometry",
        "sample_type",
        "range",
        "color_space",
        "cfa",
        "pixel_storage",
        "keyword_count",
        "property_count",
        "declined",
        "keywords",
        "properties",
    ] {
        let at = ran.out[from..].find(&format!("\"{field}\":"));
        from += at.unwrap_or_else(|| panic!("{field}: {ran}"));
    }
    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md"))
        .expect("the README");
    fn fields(value: &Value, readme: &str) {
        match value {
            Value::Object(map) => {
                for (name, value) in map {
                    assert!(
                        readme.contains(&format!("`{name}`")),
                        "{name} is documented"
                    );
                    fields(value, readme);
                }
            }
            Value::Array(list) => list.iter().for_each(|v| fields(v, readme)),
            _ => {}
        }
    }
    fields(&document(&ran), &readme);
}

/// Every sample type, and the two ways for a range to be missing.
#[test]
fn every_sample_type_has_a_name() {
    let dir = Dir::new("types");
    for (bitpix, name) in [
        (8, "uint8"),
        (16, "int16"),
        (32, "int32"),
        (64, "int64"),
        (-32, "float32"),
        (-64, "float64"),
    ] {
        let hdu = Hdu::primary().image_2d(bitpix, 1, 1).data(vec![0; 8]);
        let frame = dir.put("a.fits", &file(&[hdu]));
        assert_eq!(images(&frame, &[])[0]["sample_type"], name);
    }
    for (format, name) in [
        ("UInt8", "uint8"),
        ("UInt16", "uint16"),
        ("UInt32", "uint32"),
        ("UInt64", "uint64"),
        ("Float32", "float32"),
        ("Float64", "float64"),
    ] {
        let attrs = format!(r#"geometry="1:1:1" sampleFormat="{format}""#);
        let frame = dir.put("a.xisf", &xisf_image(&attrs, ""));
        let image = &images(&frame, &[])[0];
        assert_eq!(image["sample_type"], name);
        if format.starts_with("Float") {
            assert_eq!(
                image["range"],
                json!({"low": null, "high": null, "source": "invalid"})
            );
            let ran = info(&[&frame]);
            assert!(
                ran.out
                    .contains("range       unknown (the file states none that can be used)"),
                "{ran}"
            );
        }
    }
}

// ---------------------------------------------------------------- what is not said

/// No text from a frame appears without `--metadata`, in either form and on either stream, by any
/// route: a keyword, a property, an attribute the header reports, or a message that quotes what it
/// objects to. With `--metadata` the same text appears, which shows that each frame can leak it.
#[test]
fn a_value_appears_only_when_asked_for() {
    const SECRET: &str = "45.12 SECRET";
    let dir = Dir::new("values");
    let with = |card: Hdu| file(&[card.data_i16(&[0; 12])]);
    let fits = || Hdu::primary().image_2d(16, 4, 3);
    let mut cards = fits().header_without_end();
    cards.truncate(cards.len() / 80 * 80);
    let property = |value: &str| format!(r#"<Property id="P:A" type="String" value="{value}"/>"#);
    let root = |attrs: &str| {
        Unit::new()
            .root_attrs(attrs)
            .image_u16(1, 1, 1, &[0])
            .build()
    };
    let mut frames = vec![
        (
            "keyword.fits",
            with(fits().card("SITELAT", &format!("'{SECRET}'"))),
        ),
        (
            "comment.fits",
            with(fits().card_with_comment("A", "1", SECRET)),
        ),
        ("history.fits", with(fits().commentary("HISTORY", SECRET))),
        (
            "bscale.fits",
            with(fits().card("BSCALE", &format!("'{SECRET}'"))),
        ),
        ("bzero.fits", with(fits().card("BZERO", SECRET))),
        ("blank.fits", with(fits().card("BLANK", SECRET))),
        (
            "roworder.fits",
            with(fits().card("ROWORDER", &format!("'{SECRET}'"))),
        ),
        ("property.xisf", xisf_image(PLAIN, &property(SECRET))),
        (
            "entity.xisf",
            xisf_image(PLAIN, &property(&format!("&{SECRET};"))),
        ),
        (
            "end_tag.xisf",
            xisf_image(PLAIN, &format!("<A></{SECRET}>")),
        ),
        (
            "version.xisf",
            root(&format!(
                r#" xmlns="http://www.pixinsight.com/xisf" version="{SECRET}""#
            )),
        ),
        (
            "namespace.xisf",
            root(&format!(r#" xmlns="{SECRET}" version="1.0""#)),
        ),
        (
            "cfa.xisf",
            xisf_image(
                PLAIN,
                &format!(r#"<ColorFilterArray pattern="{SECRET}" width="2" height="2"/>"#),
            ),
        ),
        (
            "resolution.xisf",
            xisf_image(
                PLAIN,
                &format!(r#"<Resolution horizontal="{SECRET}" vertical="1"/>"#),
            ),
        ),
        (
            "display.xisf",
            xisf_image(
                PLAIN,
                &format!(r#"<DisplayFunction m="{SECRET}" s="0" h="1" l="0" r="1"/>"#),
            ),
        ),
        (
            "location.xisf",
            Unit::new()
                .xml(&format!(r#"<Image {PLAIN} location="path({SECRET})"/>"#))
                .build(),
        ),
        (
            // Quotes of every kind in the text do not end what is left out.
            "quotes.xisf",
            xisf_image(
                &format!(r#"{PLAIN} colorSpace='`" \" \\" {SECRET} "`" {SECRET}'"#),
                "",
            ),
        ),
        (
            "entity_quotes.xisf",
            xisf_image(PLAIN, &property(&format!("&a`b' {SECRET};"))),
        ),
    ];
    for (name, attrs) in [
        ("geometry.xisf", r#"geometry="{}" sampleFormat="UInt16""#),
        ("format.xisf", r#"geometry="4:3:1" sampleFormat="{}""#),
    ] {
        frames.push((name, xisf_image(&attrs.replace("{}", SECRET), "")));
    }
    for (name, attribute) in [
        ("color.xisf", "colorSpace"),
        ("storage.xisf", "pixelStorage"),
        ("order.xisf", "byteOrder"),
        ("offset.xisf", "offset"),
        ("compression.xisf", "compression"),
        ("checksum.xisf", "checksum"),
        ("subblocks.xisf", "subblocks"),
    ] {
        frames.push((
            name,
            xisf_image(&format!(r#"{PLAIN} {attribute}="{SECRET}""#), ""),
        ));
    }
    // A header out of step, so that what stands where a name belongs is part of a value.
    let mut card = [b' '; 80];
    card[..8].copy_from_slice(b"=45.12 S");
    card[8..12].copy_from_slice(b"= '\xe9");
    cards.extend(card);
    let mut end = [b' '; 80];
    end[..3].copy_from_slice(b"END");
    cards.extend(end);
    cards.resize(2880 * 2, b' ');
    frames.push(("card.fits", cards));

    for (name, bytes) in &frames {
        let frame = dir.put(name, bytes);
        let mut shown_when_asked = false;
        for form in [&[][..], &["--json"]] {
            let args: Vec<&dyn AsRef<OsStr>> = std::iter::once(&frame as &dyn AsRef<OsStr>)
                .chain(form.iter().map(|f| f as &dyn AsRef<OsStr>))
                .collect();
            let ran = info(&args);
            let said = format!("{}{}", ran.out, ran.err).replace(&dir.0.display().to_string(), "");
            assert!(
                !said.contains("SECRET") && !said.contains("45.12"),
                "{name}: {ran}"
            );
            assert!(matches!(ran.code, Some(0 | 1)), "{name}: {ran}");
            let mut args = args;
            args.push(&"--metadata");
            let ran = info(&args);
            shown_when_asked |= ran.out.contains("45.12") || ran.err.contains("45.12");
        }
        assert!(shown_when_asked, "{name}: the frame holds no secret");
    }
}

/// The number of an impossible character reference is the frame's text too. The XML parser names
/// it in hexadecimal and in no quotes.
#[test]
fn the_number_of_a_character_reference_appears_only_when_asked_for() {
    let dir = Dir::new("reference");
    let property = r#"<Property id="P:A" type="String" value="&#45120000;"/>"#;
    let text = r#"<Property id="P:A" type="String">&#45120000;</Property>"#;
    for (name, inner) in [("attribute.xisf", property), ("text.xisf", text)] {
        let frame = dir.put(name, &xisf_image(PLAIN, inner));
        let shows = |ran: &Ran| {
            let said = format!("{}{}", ran.out, ran.err).to_uppercase();
            said.contains("45120000") || said.contains("2B07A00")
        };
        for json in [false, true] {
            let mut args: Vec<&dyn AsRef<OsStr>> = vec![&frame];
            if json {
                args.push(&"--json");
            }
            let ran = info(&args);
            assert!(!shows(&ran), "{name}: {ran}");
            args.push(&"--metadata");
            let ran = info(&args);
            assert!(shows(&ran), "{name}: the reason names no number: {ran}");
        }
    }
}

/// Control characters in a frame's text are escaped in both forms. JSON itself leaves the ones at
/// U+007F to U+009F alone, and parses them back from the escape.
#[test]
fn a_frame_cannot_send_control_characters_to_the_terminal() {
    let dir = Dir::new("control");
    let hostile = "a\u{9b}31m\u{7f}é\nb";
    let frame = dir.put(
        "p.xisf",
        &xisf_image(
            PLAIN,
            "<Property id=\"P\u{9b}A\" type=\"String\">a\u{9b}31m\u{7f}é\nb</Property>\
             <FITSKeyword name=\"K\" value=\"'\u{9b}'\" comment=\"\u{85}\"/>",
        ),
    );
    let declined = dir.put(
        "s.xisf",
        &xisf_image("geometry=\"4:3:1\" sampleFormat=\"\u{9b}\"", ""),
    );
    for form in [&"--metadata", &"--json"] {
        let ran = info(&[&frame, &declined, &"--metadata", form]);
        let printed = format!("{}{}", ran.out, ran.err);
        assert!(
            !printed.contains(|c: char| c.is_control() && c != '\n'),
            "{printed:?}"
        );
    }
    let text = info(&[&frame, &"--metadata"]);
    assert!(
        text.out
            .contains(r"P\u{9b}A (String) = a\u{9b}31m\u{7f}é\nb"),
        "{text}"
    );
    assert!(text.out.contains(r"K = '\u{9b}' / \u{85}"), "{text}");
    let image = &images(&frame, &[&"--metadata"])[0];
    assert_eq!(image["properties"][0]["value"], hostile);
    assert_eq!(image["properties"][0]["id"], "P\u{9b}A");
}

// ---------------------------------------------------------------- what is declined

/// A declined image is reported with its reason, in its place, and the walk goes on to the next.
#[test]
fn a_declined_image_is_reported_and_the_walk_goes_on() {
    let dir = Dir::new("declined");
    let lab = r#"<Image geometry="4:3:3" sampleFormat="UInt16" colorSpace="CIELab" {loc}/>"#;
    let wrong = r#"<Image geometry="4:3:1" sampleFormat="UInt12" {loc}/>"#;
    let frame = dir.put(
        "a.xisf",
        &Unit::new()
            .attached(lab, le_u16(&[0; 36]))
            .attached(wrong, le_u16(&[0; 12]))
            .image_u16(4, 3, 1, &[0; 12])
            .build(),
    );
    let after = dir.put("b.fits", &fits_u16());
    let ran = info(&[&frame, &after]);
    assert_eq!(ran.code, Some(1), "{ran}");
    assert!(ran.err.is_empty(), "the image says it: {ran}");
    let lines: Vec<&str> = ran.out.lines().collect();
    assert!(
        lines[2].starts_with("    declined    unsupported: "),
        "{ran}"
    );
    assert_eq!(lines[3], "    geometry    4 x 3, 3 channels", "{ran}");
    assert!(
        ran.out
            .contains("    declined    malformed: sampleFormat \"…\": "),
        "{ran}"
    );
    assert!(
        ran.out
            .contains("\n  image 2\n    geometry    4 x 3, 1 channel\n"),
        "{ran}"
    );
    assert!(ran.out.contains("b.fits: FITS, 1 image\n"), "{ran}");

    let ran = info(&[&frame, &after, &"--json"]);
    assert_eq!(ran.code, Some(1), "{ran}");
    let document = document(&ran);
    let images = &document["inputs"][0]["images"];
    assert_eq!(images[0]["declined"]["class"], "unsupported");
    assert_eq!(images[0]["range"], Value::Null, "nothing is in force");
    assert_eq!(images[0]["sample_type"], "uint16");
    assert_eq!(images[1]["declined"]["class"], "malformed");
    let reason = images[1]["declined"]["reason"].as_str().expect("a reason");
    assert!(reason.starts_with("sampleFormat \"…\": "), "{reason}");
    assert_eq!(images[1]["sample_type"], Value::Null);
    assert_eq!(images[2]["declined"], Value::Null);
    assert_eq!(document["inputs"][0]["error"], Value::Null);
    assert_eq!(document["inputs"][1]["images"][0]["sample_type"], "int16");
}

/// An input that is no frame is declined, and so is the rest of one whose walk cannot go on; the
/// images before that are still reported, and so are the other inputs.
#[test]
fn a_declined_input_is_reported_and_the_run_goes_on() {
    let dir = Dir::new("inputs");
    let noise = dir.put("noise.fits", &[0x55; 2880]);
    let mut cut = fits_two_images();
    cut.truncate(2880 * 2 + 100);
    let cut = dir.put("cut.fits", &cut);
    let good = dir.put("good.fits", &fits_u16());

    let ran = info(&[&noise, &cut, &good]);
    assert_eq!(ran.code, Some(1), "{ran}");
    let errors: Vec<&str> = ran.err.lines().collect();
    assert_eq!(errors.len(), 2, "{ran}");
    assert!(
        errors[0].contains("noise.fits: declined: malformed: "),
        "{ran}"
    );
    assert!(
        errors[1].contains("cut.fits: declined after image 0: malformed: "),
        "{ran}"
    );
    assert!(!ran.out.contains("noise.fits"), "{ran}");
    assert!(ran.out.contains("cut.fits: FITS, 1 image\n"), "{ran}");
    assert!(ran.out.contains("good.fits: FITS, 1 image\n"), "{ran}");

    let json = info(&[&noise, &cut, &good, &"--json"]);
    assert_eq!(json.code, Some(1), "{json}");
    assert_eq!(json.err, ran.err, "the same on standard error");
    let inputs = &document(&json)["inputs"];
    assert_eq!(inputs[0]["format"], Value::Null);
    assert_eq!(inputs[0]["images"], json!([]));
    assert_eq!(inputs[0]["error"]["class"], "malformed");
    assert_eq!(inputs[1]["format"], "fits");
    assert_eq!(inputs[1]["images"].as_array().map(Vec::len), Some(1));
    assert_eq!(inputs[1]["error"]["class"], "malformed");
    assert_eq!(inputs[2]["error"], Value::Null);
}

/// The operating system failing stops the run with 3. The JSON still has an entry per input.
#[cfg(unix)]
#[test]
fn an_operating_system_failure_stops_the_run() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("io");
    let noise = dir.put("noise.fits", &[0x55; 2880]);
    let locked = dir.put("locked.fits", &fits_u16());
    let after = dir.put("after.fits", &fits_u16());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    if std::fs::read(&locked).is_ok() {
        eprintln!("skipping: this process can read any file");
        return;
    }
    let ran = info(&[&noise, &locked, &after]);
    assert_eq!(ran.code, Some(3), "{ran}");
    assert!(ran.err.contains("locked.fits: stopping the run: "), "{ran}");
    assert!(
        ran.out.is_empty() && !ran.err.contains("after.fits"),
        "{ran}"
    );

    let json = info(&[&noise, &locked, &after, &"--json"]);
    assert_eq!(json.code, Some(3), "{json}");
    assert_eq!(json.err, ran.err);
    let inputs = &document(&json)["inputs"];
    let classes: Vec<&Value> = (0..3).map(|i| &inputs[i]["error"]["class"]).collect();
    assert_eq!(classes, ["malformed", "io", "not_read"]);
    assert_eq!(inputs[2]["images"], json!([]));
}

// ---------------------------------------------------------------- how it runs

/// No pixel is decoded: a frame whose pixels cannot be is described like any other.
#[test]
fn pixels_are_never_decoded() {
    let dir = Dir::new("pixels");
    let template = format!(r#"<Image {PLAIN} compression="zlib:24" {{loc}}/>"#);
    let frame = dir.put(
        "a.xisf",
        &Unit::new().attached(&template, vec![0xff; 20]).build(),
    );
    let mut reader = astroframe::Reader::open(&frame).expect("opens");
    assert!(reader.next_image().expect("walks"));
    reader.read_samples().expect_err("the pixels are noise");
    let ran = info(&[&frame]);
    assert_eq!(ran.code, Some(0), "{ran}");
    assert!(ran.out.contains("geometry    4 x 3, 1 channel"), "{ran}");
}

/// A standard output that cannot be written stops the run with 3, in both forms, and a standard
/// error that cannot be written changes nothing.
#[test]
fn a_closed_stream_is_not_a_panic() {
    let dir = Dir::new("closed");
    let frame = dir.put("a.fits", &fits_u16());
    let noise = dir.put("noise.fits", &[0x55; 2880]);
    for form in [&"--metadata", &"--json"] {
        let ran = with_closed_stdout(asking(&[&frame, &noise, form]));
        assert_eq!(ran.code, Some(3), "{ran}");
        assert!(
            ran.err.starts_with("stopping the run: standard output: "),
            "{ran}"
        );
        assert_eq!(
            ran.err.lines().count(),
            1,
            "nothing after it is read: {ran}"
        );
        let ran = with_closed_stderr(asking(&[&noise, &frame, form]));
        assert_eq!(ran.code, Some(1), "{ran}");
        assert!(ran.out.contains("a.fits"), "{ran}");
    }
}
