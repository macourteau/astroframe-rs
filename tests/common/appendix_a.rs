//! Criterion *Every FITS record parses under Appendix A*: a classifier of 80-byte header
//! records written from the syntax of FITS Standard 4.0, Appendix A, alone.
//!
//! It shares no code with the writer or with the reader's card lexer, and calls neither: the
//! reader cannot stand in for it, since it folds `HIERARCH` records into keywords the grammar
//! reads as commentary. Every record of a `Strict` header must be one of the three forms below,
//! with every byte an `ascii_text_char` (0x20 to 0x7E):
//!
//! ```text
//! FITS_value_keyword_record := keyword_field value_indicator [space...] [value] [space...] [comment]
//! FITS_commentary_keyword_record :=
//!     'COMMENT' space [ascii_text_char...] | 'HISTORY' space [ascii_text_char...]
//!   | space{8} [ascii_text_char...]
//!   | keyword_field (any ascii_text_char but '=') [ascii_text_char...]
//!   | keyword_field '=' (any ascii_text_char but space) [ascii_text_char...]
//! END: 'END' followed by spaces to byte 80
//! keyword_field := [keyword_char...] [space...], eight characters; keyword_char := 'A'-'Z' | '0'-'9' | '_' | '-'
//! value := character_string_value | logical_value | integer_value | floating_value
//!        | complex_integer_value | complex_floating_value
//! ```

#![allow(dead_code)] // each integration test binary uses a different subset

/// A value as the grammar classifies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// The string between the quotes, each doubled quote taken as one.
    String(String),
    Logical(bool),
    /// An `integer_value`, as its text.
    Integer(String),
    /// A `floating_value`, as its text.
    Floating(String),
    Complex,
}

/// One record as the grammar classifies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    Value {
        name: String,
        value: Option<Value>,
        comment: Option<String>,
    },
    Commentary {
        name: String,
        text: String,
    },
    End,
}

fn is_keyword_char(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
}

/// `keyword_field`: keyword characters, then spaces, eight in all. The name, or `None`.
fn keyword_field(field: &[u8]) -> Option<String> {
    let name_len = field.iter().position(|&b| b == b' ').unwrap_or(field.len());
    let (name, blanks) = field.split_at(name_len);
    if name.iter().all(|&b| is_keyword_char(b)) && blanks.iter().all(|&b| b == b' ') {
        Some(String::from_utf8(name.to_vec()).expect("ASCII"))
    } else {
        None
    }
}

fn digits(text: &[u8], at: &mut usize) -> usize {
    let start = *at;
    while text.get(*at).is_some_and(u8::is_ascii_digit) {
        *at += 1;
    }
    *at - start
}

/// `integer_value := [sign] digit [digit...]`.
fn is_integer(text: &[u8]) -> bool {
    let mut at = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    digits(text, &mut at) > 0 && at == text.len()
}

/// `floating_value := decimal_number [exponent]`, at least one of the integer and the
/// fraction part present.
fn is_floating(text: &[u8]) -> bool {
    let mut at = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    let mut count = digits(text, &mut at);
    if text.get(at) == Some(&b'.') {
        at += 1;
        count += digits(text, &mut at);
    }
    if count == 0 {
        return false;
    }
    if matches!(text.get(at), Some(b'E' | b'D')) {
        at += 1;
        if matches!(text.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        if digits(text, &mut at) == 0 {
            return false;
        }
    }
    at == text.len()
}

/// A complex value: `(` parts `,` parts `)`, spaces allowed around each part, both parts
/// integers or both floating.
fn is_complex(text: &[u8]) -> bool {
    let Some(inner) = text.strip_prefix(b"(").and_then(|t| t.strip_suffix(b")")) else {
        return false;
    };
    let mut parts = inner.split(|&b| b == b',');
    let (Some(re), Some(im), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let trim = |p: &[u8]| -> Vec<u8> {
        let p: &[u8] = p.trim_ascii_start();
        let end = p.len() - p.iter().rev().take_while(|&&b| b == b' ').count();
        p[..end].to_vec()
    };
    let (re, im) = (trim(re), trim(im));
    // Only spaces may surround a part: `trim_ascii_start` above took spaces alone, since the
    // record holds no other blank.
    (is_integer(&re) && is_integer(&im)) || (is_floating(&re) && is_floating(&im))
}

/// The value field of a value record, bytes 11 to 80: `[space...] [value] [space...]
/// [comment]`.
fn value_field(field: &[u8]) -> Result<(Option<Value>, Option<String>), String> {
    let mut at = field.iter().take_while(|&&b| b == b' ').count();
    let value = match field.get(at) {
        None | Some(b'/') => None,
        Some(b'\'') => {
            at += 1;
            let mut text = Vec::new();
            loop {
                match field.get(at) {
                    None => return Err("a string with no end quote".into()),
                    Some(b'\'') if field.get(at + 1) == Some(&b'\'') => {
                        text.push(b'\'');
                        at += 2;
                    }
                    Some(b'\'') => {
                        at += 1;
                        break;
                    }
                    Some(&b) => {
                        text.push(b);
                        at += 1;
                    }
                }
            }
            Some(Value::String(String::from_utf8(text).expect("ASCII")))
        }
        Some(b'(') => {
            let close = field[at..]
                .iter()
                .position(|&b| b == b')')
                .ok_or("a complex value with no closing parenthesis")?;
            let text = &field[at..at + close + 1];
            if !is_complex(text) {
                return Err(format!(
                    "not a complex value: {}",
                    String::from_utf8_lossy(text)
                ));
            }
            at += close + 1;
            Some(Value::Complex)
        }
        Some(_) => {
            let end = field[at..]
                .iter()
                .position(|&b| b == b' ' || b == b'/')
                .map_or(field.len(), |n| at + n);
            let token = &field[at..end];
            at = end;
            let text = String::from_utf8(token.to_vec()).expect("ASCII");
            Some(match token {
                b"T" => Value::Logical(true),
                b"F" => Value::Logical(false),
                _ if is_integer(token) => Value::Integer(text),
                _ if is_floating(token) => Value::Floating(text),
                _ => return Err(format!("not a value: {text}")),
            })
        }
    };
    at += field[at..].iter().take_while(|&&b| b == b' ').count();
    let comment = match field.get(at) {
        None => None,
        Some(b'/') => Some(String::from_utf8(field[at + 1..].to_vec()).expect("ASCII")),
        Some(_) => {
            let rest = String::from_utf8_lossy(&field[at..]);
            return Err(format!(
                "text after the value that is not a comment: {rest}"
            ));
        }
    };
    Ok((value, comment))
}

/// Classifies one 80-byte record, or says why the grammar does not read it.
pub fn classify(record: &[u8]) -> Result<Record, String> {
    if record.len() != 80 {
        return Err(format!("a record of {} bytes", record.len()));
    }
    if let Some(at) = record.iter().position(|b| !(0x20..=0x7E).contains(b)) {
        return Err(format!("byte {} is {:#04x}", at + 1, record[at]));
    }
    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).expect("ASCII");
    if &record[..8] == b"END     " && record[8..].iter().all(|&b| b == b' ') {
        return Ok(Record::End);
    }
    if record.starts_with(b"COMMENT ") || record.starts_with(b"HISTORY ") {
        return Ok(Record::Commentary {
            name: text(&record[..7]),
            text: text(&record[8..]),
        });
    }
    if &record[..8] == b"        " {
        return Ok(Record::Commentary {
            name: String::new(),
            text: text(&record[8..]),
        });
    }
    let name = keyword_field(&record[..8])
        .ok_or_else(|| format!("not a keyword field: {:?}", text(&record[..8])))?;
    if &record[8..10] == b"= " {
        let (value, comment) =
            value_field(&record[10..]).map_err(|e| format!("{}: {e}", text(record).trim_end()))?;
        return Ok(Record::Value {
            name,
            value,
            comment,
        });
    }
    // A commentary record under any other name: byte 9 is not `=`, or it is and byte 10 is
    // not a space.
    Ok(Record::Commentary {
        name,
        text: text(&record[8..]),
    })
}

/// Every record of every header of a FITS file, walked HDU by HDU from what the grammar
/// classifies alone: the records to `END`, the header to its block boundary, then a data unit
/// of `|BITPIX| / 8` times the product of the `NAXISn`. Panics, naming the record, on the
/// first record the grammar does not read, and on a file that is not whole blocks.
#[track_caller]
pub fn assert_every_record_parses(bytes: &[u8], what: &str) -> Vec<Vec<Record>> {
    const BLOCK: usize = 2880;
    assert_eq!(bytes.len() % BLOCK, 0, "{what}: not whole blocks");
    let mut headers = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let mut records = Vec::new();
        loop {
            assert!(at + 80 <= bytes.len(), "{what}: a header with no END");
            let record = classify(&bytes[at..at + 80]).unwrap_or_else(|e| {
                panic!(
                    "{what}: HDU {}, record {}: {e}",
                    headers.len(),
                    records.len()
                )
            });
            at += 80;
            let end = record == Record::End;
            records.push(record);
            if end {
                break;
            }
        }
        at = at.div_ceil(BLOCK) * BLOCK;
        let integer = |key: &str| -> Option<u64> {
            records.iter().find_map(|r| match r {
                Record::Value {
                    name,
                    value: Some(Value::Integer(v)),
                    ..
                } if name == key => Some(v.trim_start_matches(['+', '-']).parse().ok()?),
                _ => None,
            })
        };
        let bitpix = integer("BITPIX").unwrap_or_else(|| panic!("{what}: no integer BITPIX"));
        let naxis = integer("NAXIS").unwrap_or_else(|| panic!("{what}: no integer NAXIS"));
        let mut length = if naxis == 0 { 0 } else { bitpix / 8 };
        for n in 1..=naxis {
            length *= integer(&format!("NAXIS{n}"))
                .unwrap_or_else(|| panic!("{what}: no integer NAXIS{n}"));
        }
        at += (length as usize).div_ceil(BLOCK) * BLOCK;
        headers.push(records);
    }
    headers
}

/// [`assert_every_record_parses`] for a file a write finished with `report`, when that file
/// is FITS from its first byte and the report says it conforms: what `Strict` writes, and
/// what `Lenient` writes with no `NonConforming` finding. A file behind bytes the sink
/// already held, and an XISF file, are not FITS from byte 0, and are left alone.
#[cfg(feature = "write")]
#[track_caller]
pub fn assert_conforming_fits_parses(bytes: &[u8], report: &astroframe::WriteReport, what: &str) {
    if bytes.starts_with(b"SIMPLE  =") && report.is_conforming() {
        assert_every_record_parses(bytes, what);
    }
}
