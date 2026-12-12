//! The cross-revision half of "decoded output does not move": one line per image position in
//! the corpus, holding a digest of its decoded samples, written to a file two revisions can
//! be compared through.
//!
//! The suite shows that a revision decodes the fixtures to the bits it asserts. It cannot show
//! that a revision decodes a real file to the bits the **previous** revision did, because the
//! previous revision is not in the build. This test writes what a revision decodes; `diff`
//! over two such files is the comparison, and an empty diff is the statement a changelog
//! entry makes.
//!
//! ```sh
//! ASTROFRAME_CORPUS=/path/to/corpus ASTROFRAME_DIGESTS=/path/to/this-revision.txt \
//!   cargo test --release --locked --test corpus_digests -- --ignored --nocapture
//! ```
//!
//! Run it at both revisions and compare the two files. It uses nothing but the reading API,
//! so the same source compiles against either one; a revision that predates the `read`
//! feature needs the `cfg` line below removed, since it has no such feature to satisfy.
//!
//! A line is `path`, the reading of equal-length subblocks, the position, and what happened
//! there. An XISF file is walked once under each reading, because the reading changes which
//! route a block takes and so which code decodes it. Error and decline **classes** are
//! written and their messages are not: a message is text the crate may reword, and a reworded
//! message is not a moved bit.
//!
//! Like `tests/corpus.rs`, this skips when `ASTROFRAME_CORPUS` is unset and no CI lane may
//! set it. It also skips when `ASTROFRAME_DIGESTS` is unset, and says so: the corpus tier's
//! own command, `cargo test --release -- --ignored`, runs every ignored test with the corpus
//! variable alone, and this one has nothing to assert without a file to write. The digest
//! file names corpus paths, so it stays on the machine that holds the corpus.

// The reading API exists under `read`; without it this file compiles to nothing.
#![cfg(feature = "read")]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use astroframe::{DecodeOptions, EqualLengthSubblocks, Error, Reader, Samples, Source};

/// The same extensions and the same exclusion `tests/corpus.rs` sweeps with, for the same
/// reasons: everything else beside the frames is not a frame, and `negative/` holds files
/// built to be rejected.
const FRAME_EXTENSIONS: [&str; 5] = ["fits", "fit", "fts", "xisf", "xisb"];
const EXCLUDED_DIRECTORIES: [&str; 1] = ["negative"];

/// The largest image, in decoded bytes, whose pixels are read: the bound `tests/corpus.rs`
/// uses, so the two walk the same positions. A position over it is written as such.
const PIXEL_BUDGET: usize = 1 << 30;

fn frames_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if p.is_dir() {
                if !EXCLUDED_DIRECTORIES.contains(&name) {
                    stack.push(p);
                }
            } else if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .is_some_and(|e| FRAME_EXTENSIONS.contains(&e.as_str()))
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// FNV-1a, 64-bit. Written out because the digest must be the same function at both
/// revisions and on both toolchains, which `std`'s hasher does not promise.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// The digest of a native buffer: every sample's bytes, little-endian, in buffer order. A
/// float goes in by its bit pattern, so a sign of zero or a NaN payload that moved shows.
fn native_digest(samples: &Samples) -> u64 {
    let mut h = Fnv::new();
    macro_rules! each {
        ($v:expr) => {
            for x in $v {
                h.write(&x.to_le_bytes());
            }
        };
    }
    match samples {
        Samples::U8(v) => h.write(v),
        Samples::U16(v) => each!(v),
        Samples::U32(v) => each!(v),
        Samples::U64(v) => each!(v),
        Samples::I16(v) => each!(v),
        Samples::I32(v) => each!(v),
        Samples::I64(v) => each!(v),
        Samples::F32(v) => each!(v),
        Samples::F64(v) => each!(v),
    }
    h.0
}

fn normalized_digest(pixels: &[f32]) -> u64 {
    let mut h = Fnv::new();
    for x in pixels {
        h.write(&x.to_bits().to_le_bytes());
    }
    h.0
}

fn class(e: &Error) -> &'static str {
    match e {
        Error::Io(_) => "Io",
        Error::Malformed(_) => "Malformed",
        Error::Unsupported(_) => "Unsupported",
        Error::ChecksumMismatch(_) => "ChecksumMismatch",
        Error::LimitExceeded(_) => "LimitExceeded",
        Error::InvalidRequest(_) => "InvalidRequest",
        _ => "another class",
    }
}

/// Every position of one source, one line each, and one closing line saying how the walk
/// ended. A failure ends the walk: the line records its class and nothing after it is asked.
fn walk<S: Source>(reader: astroframe::Result<Reader<S>>, prefix: &str, out: &mut String) {
    let mut reader = match reader {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(out, "{prefix}\topen\terror={}", class(&e));
            return;
        }
    };
    let mut position = 0usize;
    loop {
        match reader.next_image() {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                let _ = writeln!(out, "{prefix}\t{position}\tadvance error={}", class(&e));
                return;
            }
        }
        let line = describe(&mut reader);
        let _ = writeln!(out, "{prefix}\t{position}\t{line}");
        position += 1;
    }
    let _ = writeln!(out, "{prefix}\tend\tpositions={position}");
}

/// What one position decodes to: its granularity, its native samples, and its normalized
/// output or the class with which normalized output is refused.
fn describe<S: Source>(reader: &mut Reader<S>) -> String {
    let header = match reader.current_header() {
        Ok(h) => h,
        Err(e) => return format!("header error={}", class(&e)),
    };
    let granularity = header.granularity();
    if let Some(reason) = header.decline_reason() {
        return format!(
            "declined class={:?} granularity={granularity:?}",
            reason.class()
        );
    }
    let (Some(format), Some(w), Some(h), Some(c)) = (
        header.sample_format(),
        header.width(),
        header.height(),
        header.channels(),
    ) else {
        return format!("no geometry granularity={granularity:?}");
    };
    let shape = format!("{w}x{h}x{c} format={format:?} granularity={granularity:?}");
    let len = w as usize * h as usize * c as usize;
    if len.saturating_mul(format.bytes() as usize) > PIXEL_BUDGET {
        return format!("{shape} over the pixel budget");
    }

    let mut samples = Samples::zeroed(format, len);
    let native = match reader.read_samples_into(&mut samples) {
        Ok(()) => format!("{:016x}", native_digest(&samples)),
        Err(e) => return format!("{shape} native error={}", class(&e)),
    };
    drop(samples);
    let mut pixels = vec![0.0f32; len];
    let normalized = match reader.read_image_into(&mut pixels) {
        Ok(()) => format!("{:016x}", normalized_digest(&pixels)),
        Err(e) => format!("error={}", class(&e)),
    };
    format!("{shape} native={native} normalized={normalized}")
}

fn lines_for(root: &Path, path: &Path) -> String {
    let shown = path
        .strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string();
    let mut out = String::new();
    walk(Reader::open(path), &format!("{shown}\tdefault"), &mut out);
    // The reading is about XISF subblocks and reaches nothing in a FITS file.
    let is_xisf = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("xisf"));
    if is_xisf {
        let options =
            DecodeOptions::new().with_equal_length_subblocks(EqualLengthSubblocks::TryDecompress);
        walk(
            options.open(path),
            &format!("{shown}\ttry-decompress"),
            &mut out,
        );
    }
    out
}

/// Writes the digest file. It asserts one thing, that the harness could read every file:
/// an `Io` class means the run did not see the corpus it claims to describe.
#[test]
#[ignore = "needs ASTROFRAME_CORPUS and ASTROFRAME_DIGESTS"]
fn write_the_corpus_digests() {
    let Some(root) = std::env::var_os("ASTROFRAME_CORPUS").map(PathBuf::from) else {
        println!("ASTROFRAME_CORPUS is unset: skipped, nothing was digested");
        return;
    };
    assert!(
        root.is_dir(),
        "ASTROFRAME_CORPUS is not a directory: {}",
        root.display()
    );
    // Asked before anything is decoded: a corpus with nowhere to write would be decoded whole
    // and kept nowhere. The skip is printed because it reports `ok` like a run that wrote.
    let Some(target) = std::env::var_os("ASTROFRAME_DIGESTS").map(PathBuf::from) else {
        println!("ASTROFRAME_DIGESTS is unset: skipped, no digest file was written");
        return;
    };
    // Created before the walk, so a target that cannot be written fails in a moment and not
    // after the corpus has been decoded.
    let mut file = std::fs::File::create(&target)
        .unwrap_or_else(|e| panic!("cannot write the digests to {}: {e}", target.display()));

    let files = frames_under(&root);
    assert!(!files.is_empty(), "no frame under {}", root.display());

    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let blocks: Mutex<Vec<String>> = Mutex::new(Vec::with_capacity(files.len()));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    let block = lines_for(&root, path);
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_multiple_of(100) {
                        println!("  {n}/{} files", files.len());
                    }
                    blocks.lock().expect("results lock").push(block);
                }
            });
        }
    });

    // Sorted, so the file does not depend on which worker finished first.
    let mut lines: Vec<String> = blocks
        .into_inner()
        .expect("results lock")
        .iter()
        .flat_map(|block| block.lines().map(str::to_owned))
        .collect();
    lines.sort();
    let unreadable = lines.iter().filter(|l| l.ends_with("error=Io")).count();
    let mut text = lines.join("\n");
    text.push('\n');
    std::io::Write::write_all(&mut file, text.as_bytes())
        .unwrap_or_else(|e| panic!("cannot write the digests to {}: {e}", target.display()));
    println!(
        "{} files, {} lines, written to {}",
        files.len(),
        lines.len(),
        target.display()
    );
    assert_eq!(unreadable, 0, "{unreadable} lines report an I/O failure");
}
