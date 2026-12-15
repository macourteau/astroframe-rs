//! Criteria *Exhaustive 16-bit round trip* and *Same-format round trip is bit-identical for
//! every sample type*: a file written with no converter attached rereads, through this crate's
//! reader at `Limits::default()`, as the written sample type with every sample equal under the
//! comparison rules of `tests/common/roundtrip.rs`.
//!
//! Everything here is written to and reread from memory and touches no file, so the `targets`
//! lane runs this file by name on `i686` and `wasm32-wasip1`, where the float rows meet another
//! architecture's handling of NaN payloads and signs. Each file is also read by `fitsrs` and its
//! records by the Appendix A classifier.

#![cfg(all(feature = "read", feature = "write"))]

mod common;

#[cfg(feature = "fits")]
mod fits {
    use std::io::Cursor;
    use std::time::{Duration, UNIX_EPOCH};

    use astroframe::{Document, Format, ImageSpec, Reader, SampleFormat, Samples, WriteOptions};

    use super::common::appendix_a::assert_every_record_parses;
    use super::common::independent::{assert_fitsrs_reads, stored};
    use super::common::roundtrip::{Native, assert_same_samples, fits_pair, pair_bits};

    /// `samples` written as one image of `width × height`, under `pair` where one is stated,
    /// and reread: the reread samples and the pair the reader reports.
    fn round_trip(
        samples: &Samples,
        (width, height): (u32, u32),
        pair: Option<(f64, f64)>,
        what: &str,
    ) -> (Samples, Option<(u64, u64)>) {
        let mut spec = ImageSpec::new(width, height, 1, samples.format()).expect("sizes");
        if let Some((bscale, bzero)) = pair {
            spec = spec
                .with_fits_scaling(bscale, bzero)
                .expect("a finite pair");
        }
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let options = WriteOptions::new(Format::Fits).with_creation_time(time);
        let plan = options.plan(&Document::from(spec));
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        writer.write_image(samples.as_slice()).expect("writes");
        let bytes = writer.finish().expect("finishes").0;
        assert_every_record_parses(&bytes, what);
        assert_fitsrs_reads(&bytes, &[Some(stored(&Native::from(samples)))], what);
        let mut reader = Reader::sequential(Cursor::new(&bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"), "{what}");
        let header = reader.current_header().expect("a header");
        let back = reader.read_samples().expect("samples");
        assert!(
            !reader.next_image().expect("the end"),
            "{what}: a second image"
        );
        (back, fits_pair(header.scaling()))
    }

    /// A 256 × 256 image holding all 65 536 levels, as `U16` (the path with the flip: it
    /// rereads as `I16` under the Table 11 pair, each sample its sign bit flipped) and as `I16`
    /// (rereads as itself under (1, 0)). Zero mismatches.
    #[test]
    fn exhaustive_16_bit_round_trip() {
        let u16s = Samples::U16((0..=u16::MAX).collect());
        let (back, pair) = round_trip(&u16s, (256, 256), None, "U16");
        assert_same_samples(&back, Native::from(&u16s).flipped(), "U16 to FITS");
        assert_eq!(pair, pair_bits((1.0, 32768.0)), "U16 to FITS: the pair");
        // The integer each stored sample denotes under the pair is the one supplied.
        assert_same_samples(
            Native::from(&back).flipped(),
            &u16s,
            "U16 to FITS, flipped back",
        );

        let i16s = Samples::I16((i16::MIN..=i16::MAX).collect());
        let (back, pair) = round_trip(&i16s, (256, 256), None, "I16");
        assert_same_samples(&back, &i16s, "I16 to FITS");
        assert_eq!(pair, pair_bits((1.0, 0.0)), "I16 to FITS: the pair");
    }

    /// The inputs of each FITS type: the integers over their extremes and their neighbours,
    /// mid-range values whose bits alternate, and 257; the floats over both zeros, a subnormal, both infinities, a quiet NaN with a
    /// payload and a signalling NaN.
    fn inputs() -> Vec<Samples> {
        vec![
            Samples::U8(vec![0, 1, 90, 127, 128, 254, 255]),
            Samples::I16(vec![
                i16::MIN,
                i16::MIN + 1,
                -1,
                0,
                1,
                257,
                0x5A5A,
                i16::MAX - 1,
                i16::MAX,
            ]),
            Samples::I32(vec![
                i32::MIN,
                i32::MIN + 1,
                -1,
                0,
                1,
                257,
                0x5A5A_5A5A,
                i32::MAX - 1,
                i32::MAX,
            ]),
            Samples::I64(vec![
                i64::MIN,
                i64::MIN + 1,
                -1,
                0,
                1,
                257,
                0x5A5A_5A5A_5A5A_5A5A,
                i64::MAX - 1,
                i64::MAX,
            ]),
            Samples::F32(vec![
                0.0,
                -0.0,
                f32::from_bits(1),
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::from_bits(0x7FC0_1234),
                f32::from_bits(0x7F80_0001),
                0.1,
            ]),
            Samples::F64(vec![
                0.0,
                -0.0,
                f64::from_bits(1),
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::from_bits(0x7FF8_0000_0000_1234),
                f64::from_bits(0x7FF0_0000_0000_0001),
                0.1,
            ]),
        ]
    }

    /// The Table 11 pair of a type's width; that of 16 bits for `U8` and the floats.
    fn table_11(format: SampleFormat) -> (f64, f64) {
        match format {
            SampleFormat::I32 => (1.0, 2_147_483_648.0),
            SampleFormat::I64 => (1.0, 9_223_372_036_854_775_808.0),
            _ => (1.0, 32_768.0),
        }
    }

    /// The six FITS types, each written unscaled, under the Table 11 pair of its width and
    /// under (0.5, -3), reread as the written type with every sample's bits, the pair the
    /// reader reports the one stated (and (1, 0) where none was), and nothing applied to a
    /// sample.
    #[test]
    fn same_format_round_trip_is_bit_identical_for_every_sample_type() {
        for samples in inputs() {
            let format = samples.format();
            let count = samples.len() as u32;
            for pair in [None, Some(table_11(format)), Some((0.5, -3.0))] {
                let what = format!("{format:?} under {pair:?}");
                let (back, reported) = round_trip(&samples, (count, 1), pair, &what);
                assert_same_samples(&back, &samples, &what);
                assert_eq!(reported, pair_bits(pair.unwrap_or((1.0, 0.0))), "{what}");
            }
        }
    }

    /// The three unsigned formats, over the values either side of the flip: each rereads as
    /// the stored signed type under the Table 11 pair the writer states, every sample its sign
    /// bit flipped, so the integer it denotes is the one supplied.
    #[test]
    fn unsigned_samples_reread_under_their_table_11_pair() {
        let cases = [
            (
                Samples::U16(vec![0, 1, 257, 32767, 32768, 32769, u16::MAX - 1, u16::MAX]),
                (1.0, 32_768.0),
            ),
            (
                Samples::U32(vec![0, 1, 257, (1 << 31) - 1, 1 << 31, u32::MAX]),
                (1.0, 2_147_483_648.0),
            ),
            (
                Samples::U64(vec![0, 1, 257, (1 << 63) - 1, 1 << 63, u64::MAX]),
                (1.0, 9_223_372_036_854_775_808.0),
            ),
        ];
        for (samples, pair) in cases {
            let what = format!("{:?}", samples.format());
            let (back, reported) = round_trip(&samples, (samples.len() as u32, 1), None, &what);
            assert_same_samples(&back, Native::from(&samples).flipped(), &what);
            assert_eq!(reported, pair_bits(pair), "{what}");
        }
    }
}

#[cfg(feature = "xisf")]
mod xisf {
    use std::io::Cursor;
    use std::time::{Duration, UNIX_EPOCH};

    use astroframe::{
        Document, Format, ImageSpec, Reader, SampleFormat, SampleRange, Samples, WriteOptions,
    };

    use super::common::roundtrip::{Native, assert_same_samples};

    /// `samples` written as one XISF image of `width × height`, from a description `adjust`
    /// completes, and reread: the reread samples and whether the reader reports a scaling.
    fn round_trip(
        samples: &Samples,
        (width, height): (u32, u32),
        adjust: impl FnOnce(ImageSpec) -> ImageSpec,
        what: &str,
    ) -> (Samples, bool) {
        let mut spec = ImageSpec::new(width, height, 1, samples.format()).expect("sizes");
        if matches!(samples.format(), SampleFormat::F32 | SampleFormat::F64) {
            spec.bounds = SampleRange::new(0.0, 1.0);
        }
        let spec = adjust(spec);
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let options = WriteOptions::new(Format::Xisf).with_creation_time(time);
        let plan = options.plan(&Document::from(spec));
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        writer.write_image(samples.as_slice()).expect("writes");
        let bytes = writer.finish().expect("finishes").0;
        let mut reader = Reader::sequential(Cursor::new(&bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"), "{what}");
        let header = reader.current_header().expect("a header");
        let back = reader.read_samples().expect("samples");
        assert!(
            !reader.next_image().expect("the end"),
            "{what}: a second image"
        );
        (back, header.scaling().is_some())
    }

    /// A 256 × 256 image holding all 65 536 levels, as `U16` to XISF: no flip, every level
    /// rereads as itself. And as `I16` under the Table 11 pair, the path of a FITS frame going
    /// to XISF: stored as `UInt16` with the sign bit flipped, so each rereads as the unsigned
    /// integer it denotes, with no scaling. Zero mismatches.
    #[test]
    fn exhaustive_16_bit_round_trip() {
        let u16s = Samples::U16((0..=u16::MAX).collect());
        let (back, scaled) = round_trip(&u16s, (256, 256), |s| s, "U16");
        assert_same_samples(&back, &u16s, "U16 to XISF");
        assert!(!scaled, "U16 to XISF: no scaling");

        let i16s = Samples::I16((i16::MIN..=i16::MAX).collect());
        let pair = |s: ImageSpec| s.with_fits_scaling(1.0, 32768.0).expect("a finite pair");
        let (back, scaled) = round_trip(&i16s, (256, 256), pair, "I16 under (1, 32768)");
        assert_same_samples(&back, Native::from(&i16s).flipped(), "I16 to XISF");
        assert!(!scaled, "I16 to XISF: no scaling");
    }

    /// The six XISF formats, over the integer extremes and their neighbours, mid-range values
    /// and 257, and the floats over both zeros, a subnormal, the infinities, a quiet NaN with a
    /// payload and a signalling NaN: each rereads as the written format, bit for bit.
    #[test]
    fn same_format_round_trip_is_bit_identical_for_every_sample_type() {
        let inputs = [
            Samples::U8(vec![0, 1, 90, 127, 128, 254, 255]),
            Samples::U16(vec![
                0,
                1,
                257,
                0x5A5A,
                32767,
                32768,
                u16::MAX - 1,
                u16::MAX,
            ]),
            Samples::U32(vec![
                0,
                1,
                257,
                0x5A5A_5A5A,
                1 << 31,
                u32::MAX - 1,
                u32::MAX,
            ]),
            Samples::U64(vec![
                0,
                1,
                257,
                0x5A5A_5A5A_5A5A_5A5A,
                1 << 63,
                u64::MAX - 1,
                u64::MAX,
            ]),
            Samples::F32(vec![
                0.0,
                -0.0,
                f32::from_bits(1),
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::from_bits(0x7FC0_1234),
                f32::from_bits(0x7F80_0001),
                0.1,
            ]),
            Samples::F64(vec![
                0.0,
                -0.0,
                f64::from_bits(1),
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::from_bits(0x7FF8_0000_0000_1234),
                f64::from_bits(0x7FF0_0000_0000_0001),
                0.1,
            ]),
        ];
        for samples in inputs {
            let what = format!("{:?}", samples.format());
            let count = samples.len() as u32;
            let (back, scaled) = round_trip(&samples, (count, 1), |s| s, &what);
            assert_same_samples(&back, &samples, &what);
            assert!(!scaled, "{what}: no scaling");
        }
    }

    /// The three wider signed formats under their Table 11 pair: stored unsigned, the sign bit
    /// of each sample flipped, rereading as the unsigned type with no scaling.
    #[test]
    fn signed_samples_under_their_table_11_pair_reread_unsigned() {
        let cases = [
            (
                Samples::I32(vec![i32::MIN, -1, 0, 1, i32::MAX]),
                2_147_483_648.0,
            ),
            (
                Samples::I64(vec![i64::MIN, -1, 0, 1, i64::MAX]),
                9_223_372_036_854_775_808.0,
            ),
        ];
        for (samples, bzero) in cases {
            let what = format!("{:?}", samples.format());
            let pair = |s: ImageSpec| s.with_fits_scaling(1.0, bzero).expect("a finite pair");
            let (back, scaled) = round_trip(&samples, (5, 1), pair, &what);
            assert_same_samples(&back, Native::from(&samples).flipped(), &what);
            assert!(!scaled, "{what}: no scaling");
        }
    }
}
