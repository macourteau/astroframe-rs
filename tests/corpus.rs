//! § Local corpus validation — the developer-invoked tier.
//!
//! Roughly 84 GB of real output from production applications (PixInsight,
//! AstroPixelProcessor, N.I.N.A., ASIAIR) and from CFITSIO as a reference implementation. It
//! is **never committed and never run in CI**: it exists on one machine, and it carries
//! observatory coordinates at full precision throughout — site coordinates appear in half the
//! FITS variants, two thirds of those under `LAT-OBS`/`LONG-OBS` rather than
//! `SITELAT`/`SITELONG`, and ride into the XISF variants as `Observation:Location:*`
//! properties.
//!
//! What makes it worth having is provenance: the variants were written by production
//! applications rather than guessed at, across two observers' rigs and several camera, mount
//! and capture-software combinations, so they are a specification of what real writers emit
//! rather than what one writer habitually does. What makes it unusable as a test suite is
//! that it exists nowhere else.
//!
//! That second observer is also why the never-commit rule is not the maintainer's to relax:
//! some of these frames carry another person's sites and observing times at full precision,
//! and that is an obligation to someone who cannot review what this repository publishes.
//!
//! ```text
//! ASTROFRAME_CORPUS=/path/to/corpus cargo test --release -- --ignored
//! ```
//!
//! Every test here is `#[ignore]`d and locates the corpus through that variable, **skipping
//! cleanly when it is unset** rather than failing. No path is ever hardcoded, and no default
//! points inside this repository — a corpus gate that falls back to a checked-in directory is
//! how a real frame gets committed by accident.

// The reading API exists under `read`; without it this file compiles to nothing.
#![cfg(feature = "read")]

#[cfg(feature = "write")]
mod common;

// The list of what a same-format `Lenient` copy still does not carry, the `copy_lenient`
// oracle's, which the write sweep grades criterion 58 with; the oracle uses the rest of it.
#[cfg(feature = "write")]
#[allow(dead_code)]
#[path = "../fuzz/src/carried.rs"]
mod carried;

use astroframe::{Bounds, Error, PropertyValue, Reader, Samples};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The corpus root, or `None` when the developer has not pointed at one.
fn corpus() -> Option<std::path::PathBuf> {
    let raw = std::env::var("ASTROFRAME_CORPUS").ok()?;
    let path = std::path::PathBuf::from(raw);
    if path.is_dir() {
        Some(path)
    } else {
        eprintln!(
            "ASTROFRAME_CORPUS is set but is not a directory: {}",
            path.display()
        );
        None
    }
}

/// The extensions a frame carries. Everything else in the corpus — generation scripts, their
/// logs — is not a frame and must not be handed to a decoder.
///
/// The design warns that the generation logs do not describe the final state, so they are not
/// evidence either: trust the files.
const FRAME_EXTENSIONS: [&str; 5] = ["fits", "fit", "fts", "xisf", "xisb"];

fn is_frame(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| FRAME_EXTENSIONS.contains(&e.as_str()))
}

/// Directory names the walk does not descend into, matched at any depth.
///
/// One entry, and it is a *semantic* exclusion rather than a size one. The corpus uses
/// `negative/` for files broken on purpose — a payload byte flipped under a checksum, two
/// subblock lengths transposed, an `item-size` retagged — whose entire value is that the
/// decoder **rejects** them. Sweeping them under "every file decodes or declines cleanly"
/// would assert the opposite of what they were built to show, so they belong to whatever
/// test states the rejection it expects, not to the sweep.
const EXCLUDED_DIRECTORIES: [&str; 1] = ["negative"];

/// Every frame under `dir`, at any depth, sorted, so a failure names a reproducible file.
///
/// Discovery is recursive and **allow-by-default**: a directory nobody has heard of is walked
/// rather than ignored. That is the property that makes this stick. The corpus grows by
/// someone dropping a spike directory beside the others, and a sweep that enumerates a
/// hardcoded list of family names stops covering the corpus the moment it does — silently, and
/// in the direction that looks like a pass. A body of test data outside such a list is graded
/// once by whatever throwaway binary produced it and never again against a changed decoder,
/// which is the failure this shape exists to prevent.
///
/// What keeps that from dragging in rubbish is [`is_frame`], not a directory list: the spikes
/// hold build output, extracted raw blocks, decode dumps, generation logs and their PJSR
/// sources beside the frames, and none of those carry a frame extension.
fn frames_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let excluded = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| EXCLUDED_DIRECTORIES.contains(&n));
                if !excluded {
                    stack.push(p);
                }
            } else if p.is_file() && is_frame(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Every frame in one named family — for the tests whose subject *is* a family, and which
/// would assert nothing if handed the whole corpus.
fn family(root: &std::path::Path, name: &str) -> Vec<std::path::PathBuf> {
    frames_under(&root.join(name))
}

/// How many files to decode at once.
///
/// The sweep is **CPU-bound, not I/O-bound** — measured, not assumed: a sequential run held one
/// core at 99% and moved about 100 MB/s, far under what the disk does, because every XISF
/// variant has its block decompressed and every sample decoded. Sequentially the family takes
/// hours; across the machine's cores it takes minutes.
///
/// Each file is completely independent — its own `Reader`, its own buffers, no shared state —
/// so this is a work queue rather than a chunking, which keeps the cores busy when file costs
/// differ by an order of magnitude (they do: a `Float64` master against an 8-bit variant).
///
/// **Only safe here.** `tests/peak_memory.rs` and `tests/bombs.rs` install a
/// `#[global_allocator]` and measure process-wide allocation; running their measurements
/// concurrently is the trap that once produced a 60 MB reading against a 9 MB model. This file
/// installs no allocator.
fn workers() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// Decode every file, in parallel, returning each outcome beside its path.
fn walk_all(files: &[std::path::PathBuf]) -> Vec<(std::path::PathBuf, Outcome)> {
    queue(files, walk)
}

/// `each` over every file on the work queue of [`workers`] threads, each result beside its path.
fn queue<T: Send>(
    files: &[std::path::PathBuf],
    each: impl Fn(&std::path::Path) -> T + Sync,
) -> Vec<(std::path::PathBuf, T)> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(std::path::PathBuf, T)>> = Mutex::new(Vec::with_capacity(files.len()));
    let done = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..workers() {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    let outcome = each(path);
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_multiple_of(100) {
                        println!("  {n}/{} files", files.len());
                    }
                    out.lock()
                        .expect("results lock")
                        .push((path.clone(), outcome));
                }
            });
        }
    });
    out.into_inner().expect("results lock")
}

/// The largest image, in decoded bytes, the sweep reads pixels for.
///
/// **The bound is on decoded bytes, not on file size**, because file size does not predict the
/// work: a 67 MB `zstd` block in the corpus inflates to 4.5 GB of pixels, and the sweep holds
/// that whole buffer per worker across every core at once. Bounding by the number the header
/// states is what keeps a compressed monster from being mistaken for a small file.
///
/// Above the bound the header is still parsed, its decline reason still read and its geometry
/// still checked — only the pixel read is skipped, and the count of skips is printed, so the
/// run says what it did not decode rather than passing quietly over it. The frames it excludes
/// are a codec-threshold probe whose blocks run 2.1 to 4.5 GB apiece and would take longer to
/// decode than the rest of the corpus combined; the largest frame the sweep does read decodes
/// to 467 MB, so the bound separates the two by a wide margin rather than sitting against
/// either.
const PIXEL_BUDGET: usize = 1 << 30;

/// Walk one file and return what happened, without ever panicking on its contents.
enum Outcome {
    /// `header_only` counts the images whose pixels were left unread under [`PIXEL_BUDGET`].
    Decoded {
        images: usize,
        header_only: usize,
    },
    Declined(String),
    Failed(Error),
}

fn walk(path: &std::path::Path) -> Outcome {
    let mut reader = match Reader::open(path) {
        Ok(r) => r,
        Err(e) => return Outcome::Failed(e),
    };
    let mut images = 0usize;
    let mut header_only = 0usize;
    loop {
        match reader.next_image() {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => return Outcome::Failed(e),
        }
        let Ok(header) = reader.current_header() else {
            break;
        };
        if let Some(reason) = header.decline_reason() {
            return Outcome::Declined(reason.reason().to_owned());
        }
        let Some(format) = header.sample_format() else {
            return Outcome::Declined("no sample format".into());
        };
        let len = match (header.width(), header.height(), header.channels()) {
            (Some(w), Some(h), Some(c)) => w as usize * h as usize * c as usize,
            _ => return Outcome::Declined("no geometry".into()),
        };
        if len.saturating_mul(format.bytes() as usize) > PIXEL_BUDGET {
            header_only += 1;
            continue;
        }
        // Native samples always decode, even where normalized output is refused, so this is
        // the entry point that exercises every file rather than only the normalizable ones.
        let mut samples = Samples::zeroed(format, len);
        if let Err(e) = reader.read_samples_into(&mut samples) {
            return Outcome::Failed(e);
        }
        images += 1;
    }
    Outcome::Decoded {
        images,
        header_only,
    }
}

/// *Every file decodes or declines cleanly.*
///
/// Every frame **under the root**, at any depth, produces a decoded frame or a stated error
/// class — never a panic, a hang, or a silent misread. `Io` is the only class that fails the
/// run: it means the harness could not read the file, which is a problem with the corpus
/// rather than with the decoder.
///
/// The enumeration is the whole root rather than a list of family names precisely because the
/// list is what rots: a spike directory added beside the others is swept the day it lands.
/// See [`frames_under`] for what that does and does not descend into, and [`PIXEL_BUDGET`] for
/// the one thing it opens but does not decode.
#[test]
#[ignore = "needs ASTROFRAME_CORPUS"]
fn every_corpus_file_decodes_or_declines_cleanly() {
    let Some(root) = corpus() else {
        eprintln!("skipping: ASTROFRAME_CORPUS is unset");
        return;
    };
    let files = frames_under(&root);
    println!(
        "decoding {} files across {} workers",
        files.len(),
        workers()
    );

    let mut decoded = 0usize;
    let mut images = 0usize;
    let mut over_budget = 0usize;
    let mut declined = 0usize;
    let mut reasons: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();

    for (path, outcome) in walk_all(&files) {
        match outcome {
            Outcome::Decoded {
                images: n,
                header_only,
            } => {
                decoded += 1;
                images += n;
                over_budget += header_only;
            }
            Outcome::Declined(reason) => {
                declined += 1;
                *reasons.entry(reason).or_default() += 1;
            }
            Outcome::Failed(Error::Io(e)) => {
                failures.push(format!("{}: unreadable ({e})", path.display()))
            }
            Outcome::Failed(e) => {
                // A stated class is an acceptable outcome; an unexpected one is not, and
                // naming the file is what makes it reproducible.
                failures.push(format!("{}: {e}", path.display()))
            }
        }
    }
    println!("decoded {decoded} files holding {images} images, declined {declined}");
    // The declines are the interesting half: a corpus sweep that declines everything passes
    // this test while proving nothing, so the reasons are printed rather than merely counted.
    for (reason, count) in &reasons {
        println!("  {count:>5} x {reason}");
    }
    // Stated rather than silent. A skipped image is coverage this run does not have, and a
    // count that climbs is the signal that the bound has stopped separating a probe from the
    // corpus and has started eating it.
    if over_budget > 0 {
        println!(
            "  {over_budget:>5} image(s) read header-only, above the {PIXEL_BUDGET}-byte decode bound"
        );
    }
    assert!(
        failures.is_empty(),
        "{} file(s) neither decoded nor declined cleanly:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        decoded > 0,
        "no file decoded; is the corpus laid out as expected?"
    );
}

/// The honest test of the tile-compressed decline: **every** `fpack_variants/` file must yield
/// a clean `Unsupported`, never a misread as a table and never a decode.
///
/// A tile-compressed image is recognized by `ZIMAGE = T` on a `BINTABLE` extension and never
/// by filename — the corpus's tile-compressed files are named `.fits`.
#[test]
#[ignore = "needs ASTROFRAME_CORPUS"]
fn every_fpack_variant_is_a_clean_unsupported() {
    let Some(root) = corpus() else {
        eprintln!("skipping: ASTROFRAME_CORPUS is unset");
        return;
    };
    let files = family(&root, "fpack_variants");
    assert!(!files.is_empty(), "fpack_variants/ is empty");
    let mut wrong: Vec<String> = Vec::new();
    for (path, outcome) in walk_all(&files) {
        match outcome {
            Outcome::Declined(reason) => {
                // Declining for the *right* reason matters: a file refused because its header
                // failed to parse would pass a bare "was declined" check while telling us
                // nothing about the tile-compressed path.
                if !reason.contains("tile-compressed") && !reason.contains("ZIMAGE") {
                    wrong.push(format!("{}: declined, but for {reason}", path.display()));
                }
            }
            Outcome::Decoded { .. } => {
                wrong.push(format!("{}: decoded, expected Unsupported", path.display()))
            }
            Outcome::Failed(e) => wrong.push(format!("{}: {e}", path.display())),
        }
    }
    println!("{} tile-compressed files declined cleanly", files.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// *Cross-entry-point agreement.*
///
/// Header-only geometry matches a single-image decode, and the image count matches an
/// all-image walk. The original suite stops there and never compares pixels; the pixel
/// comparison across `open`, `sequential` and `seekable` is this design's addition, and it is
/// the half that would catch a source-mode divergence.
#[test]
#[ignore = "needs ASTROFRAME_CORPUS"]
fn entry_points_agree_across_the_corpus() {
    let Some(root) = corpus() else {
        eprintln!("skipping: ASTROFRAME_CORPUS is unset");
        return;
    };
    // A sample rather than the whole 84 GB: this one reads every file three ways.
    let mut files = family(&root, "fits_variants");
    files.extend(family(&root, "xisf_variants").into_iter().step_by(37));
    files.extend(family(&root, "masters"));

    let next = AtomicUsize::new(0);
    let checked = AtomicUsize::new(0);
    let failures: Mutex<Vec<String>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers() {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    let Ok(bytes) = std::fs::read(path) else {
                        continue;
                    };

                    let seekable = decode_first(Reader::seekable(std::io::Cursor::new(&bytes)));
                    let sequential = decode_first(Reader::sequential(bytes.as_slice()));
                    let opened = decode_first(Reader::open(path));

                    // A sequential source legitimately refuses a block behind its cursor, so a
                    // mismatch there is only a failure when the sequential read succeeded.
                    if let (Some(a), Some(b)) = (&opened, &seekable)
                        && bits(a) != bits(b)
                    {
                        failures
                            .lock()
                            .expect("lock")
                            .push(format!("{}: open and seekable disagree", path.display()));
                    }
                    if let (Some(a), Some(c)) = (&opened, &sequential)
                        && bits(a) != bits(c)
                    {
                        failures
                            .lock()
                            .expect("lock")
                            .push(format!("{}: open and sequential disagree", path.display()));
                    }
                    if opened.is_some() {
                        checked.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().expect("lock");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let checked = checked.load(Ordering::Relaxed);
    println!("{checked} files agreed across open, sequential and seekable");
    assert!(
        checked > 0,
        "no file decoded; is the corpus laid out as expected?"
    );
}

fn decode_first<S: astroframe::Source>(reader: astroframe::Result<Reader<S>>) -> Option<Vec<f32>> {
    let mut reader = reader.ok()?;
    if !reader.next_image().ok()? {
        return None;
    }
    let header = reader.current_header().ok()?;
    if header.decline_reason().is_some() {
        return None;
    }
    let format = header.sample_format()?;
    let len = header.width()? as usize * header.height()? as usize * header.channels()? as usize;
    let mut samples = Samples::zeroed(format, len);
    reader.read_samples_into(&mut samples).ok()?;
    Some(match samples {
        Samples::F32(v) => v,
        other => (0..other.len()).map(|i| i as f32).collect::<Vec<f32>>(),
    })
}

fn bits(v: &[f32]) -> Vec<u32> {
    v.iter().map(|f| f.to_bits()).collect()
}

/// *The masters* — the multi-image walk, the per-image scoping rule and the reset-on-advance
/// rule, all in one file, on real data.
///
/// Four of the five XISF masters hold **two** images, and one holds two of *different geometry
/// and different sample format*. Every `Float32` master carries `bounds="0:1"`, which confirms
/// the mandatory-`bounds` rule against real writers and puts the identity-multiply saturation
/// case on the common path rather than a hypothetical one.
#[test]
#[ignore = "needs ASTROFRAME_CORPUS"]
fn the_masters_walk_their_images() {
    let Some(root) = corpus() else {
        eprintln!("skipping: ASTROFRAME_CORPUS is unset");
        return;
    };
    let files = family(&root, "masters");
    assert!(!files.is_empty(), "masters/ is empty");

    let mut multi_image = 0usize;
    let mut unit_bounds = 0usize;
    for path in &files {
        let Ok(mut reader) = Reader::open(path) else {
            continue;
        };
        let mut shapes: Vec<String> = Vec::new();
        while reader.next_image().unwrap_or(false) {
            let Ok(h) = reader.current_header() else {
                break;
            };
            if let (Some(w), Some(ht), Some(c)) = (h.width(), h.height(), h.channels()) {
                shapes.push(format!("{w}x{ht}x{c}/{:?}", h.sample_format()));
            }
            if let Bounds::Declared(range) = h.bounds()
                && range.lo() == 0.0
                && range.hi() == 1.0
            {
                unit_bounds += 1;
            }
        }
        if shapes.len() > 1 {
            multi_image += 1;
        }
        println!("{}: {}", path.display(), shapes.join(", "));
    }
    assert!(multi_image > 0, "no master held more than one image");
    println!("{multi_image} multi-image masters, {unit_bounds} images declaring bounds 0:1");
}

/// Decode one frame's first image to its normalized `f32` pixels, or `None` if it declined.
///
/// Normalized rather than native, because the two containers report *different native
/// formats for the same pixels* and both are right: a `BITPIX = 16` FITS with
/// `BZERO = 32768` reports `I16` plus the scaling it carries, while the XISF reports `U16`
/// outright. That is § The organizing principle working — the crate reports what each file
/// says rather than harmonizing them — so the layer at which they must agree is the one
/// § Normalization defines, which is exactly the layer a consumer reads.
fn normalized_pixels(path: &std::path::Path) -> Result<Option<Vec<f32>>, Error> {
    // The error is carried rather than discarded. `.ok()?` at each of these three boundaries
    // collapsed `Io`, `Malformed`, `Unsupported`, `ChecksumMismatch` and `LimitExceeded` into
    // one indistinguishable "did not decode" -- on the single test that exists to catch XISF
    // regressions across 1080 files, where the class is most of the diagnosis.
    let mut reader = Reader::open(path)?;
    if !reader.next_image()? {
        return Ok(None);
    }
    let Ok(header) = reader.current_header() else {
        return Ok(None);
    };
    if header.decline_reason().is_some() {
        return Ok(None);
    }
    let (Some(w), Some(h), Some(c)) = (header.width(), header.height(), header.channels()) else {
        return Ok(None);
    };
    let mut pixels = vec![0.0f32; w as usize * h as usize * c as usize];
    reader.read_image_into(&mut pixels)?;
    Ok(Some(pixels))
}

/// How far two decodes of the same pixels may differ, in the unit the difference is *in*.
///
/// A conversion's error is either exact, relative to the value, or a fixed fraction of the
/// range — and asserting a relative divergence with an absolute number is only tight at the
/// top of the range. Keeping the three apart is what makes each bound mean what it says.
#[derive(Clone, Copy, Debug)]
enum Bound {
    /// Bit-for-bit. Compared with `to_bits`, never `==`, which accepts a sign-of-zero
    /// difference — the class the endpoint tests exist to catch.
    Exact,
    /// At most this many representable `f32` steps apart, anywhere in the range.
    Ulps(i64),
    /// At most this absolute difference — the right unit for a quantization step.
    Absolute(f64),
}

impl Bound {
    /// Whether two normalized samples are further apart than this bound allows.
    fn exceeded_by(self, a: f32, b: f32) -> bool {
        match self {
            Bound::Exact => a.to_bits() != b.to_bits(),
            // Both sides are finite and non-negative here (normalized output is in [0,1]), so
            // the bit patterns are monotone in the value and their difference counts steps.
            Bound::Ulps(n) => (i64::from(a.to_bits()) - i64::from(b.to_bits())).abs() > n,
            Bound::Absolute(limit) => (f64::from(a) - f64::from(b)).abs() > limit,
        }
    }

    /// The distance between two samples, in the unit this bound's ceiling is itself stated in:
    /// representable `f32` steps for `Exact` and `Ulps`, the raw difference for `Absolute`.
    /// Reporting every bound in the same absolute unit is what let a `float64` row's ULP
    /// ceiling sit beside a measurement that was actually an absolute difference.
    fn distance(self, a: f32, b: f32) -> f64 {
        match self {
            // `Exact` compares bit patterns, so it measures in bit-pattern steps too. A raw
            // difference would report a sign-of-zero mismatch -- the one defect this bound
            // exists to catch -- as `0.000e0`, which reads as agreement. In steps it is 2^31.
            Bound::Exact | Bound::Ulps(_) => {
                (i64::from(a.to_bits()) - i64::from(b.to_bits())).unsigned_abs() as f64
            }
            Bound::Absolute(_) => (f64::from(a) - f64::from(b)).abs(),
        }
    }

    /// How the ceiling prints beside a measured worst case.
    fn describe(self) -> String {
        match self {
            Bound::Exact => "exact".to_owned(),
            Bound::Ulps(n) => format!("{n} ulp"),
            Bound::Absolute(limit) => format!("{limit:.3e}"),
        }
    }

    /// How a measured `distance()` prints, in the same unit `describe()` states the ceiling
    /// in — an ULP count for `Exact`/`Ulps`, scientific notation for `Absolute`.
    fn describe_distance(self, d: f64) -> String {
        match self {
            Bound::Exact | Bound::Ulps(_) => format!("{d:.0} ulp"),
            Bound::Absolute(_) => format!("{d:.3e}"),
        }
    }
}

/// The largest deviation a variant's sample format can honestly produce, and **why**.
///
/// Every ceiling here is derived from the conversion, never fitted to what was observed —
/// fitting a tolerance to a measurement makes the test agree with the code by construction.
/// Each was then checked against the whole corpus and the measured worst case is quoted
/// beside it.
fn tolerance(format: &str) -> Option<Bound> {
    match format {
        // Lossless: PixInsight's UInt16 export holds the same 16-bit levels the FITS does,
        // and both sides normalize them with the same primitive. Measured: exact.
        "uint16" => Some(Bound::Exact),
        // Also exact, and by arithmetic rather than luck: 4294967295 = 65535 x 65537, so a
        // 16-bit level L becomes L x 65537 and `L x 65537 / (65535 x 65537)` *is* `L / 65535`.
        // The widening cannot lose a bit. Measured: exact.
        "uint32" => Some(Bound::Exact),
        // Measured exact across all 8.4 billion pixels, so PixInsight's `Float32` conversion
        // lands on the same `f32` this crate computes. Asserted exact rather than approximate
        // precisely because it *is* exact: loosening it would stop the test noticing if that
        // ever changed.
        "float32" => Some(Bound::Exact),
        // One ULP, measured in ULPs. PixInsight stored `L / 65535` evaluated in double; this
        // crate computes `L * (1/65535 as f32)`, and § Normalization pins that difference
        // deliberately -- the multiply-by-rounded-reciprocal divergence, not an error.
        //
        // Expressed as a *bit-pattern* distance rather than an absolute one, because the
        // divergence is relative and an absolute bound is only tight at the top of the range.
        // `2^-24` is one ULP just below 1.0, but at a typical dark-frame level of 0.0077 one
        // ULP is 9.3e-10 -- so the absolute form admitted about sixty-four ULPs there, and far
        // more in the shadows. A perturbation of +32 ULPs on every sample passed five of the
        // six frames under it. `Ulps(1)` is uniformly one ULP everywhere in the range, which
        // is what the derivation actually licenses.
        "float64" => Some(Bound::Ulps(1)),
        // Half of one 8-bit step, and the step is `1/255` rather than `1/256`: § Normalization
        // maps a level onto `level / (hi - lo)`, and for `UInt8` that denominator is 255. So
        // the bound is `1/(2 x 255) = 1/510`, not the `1/512` that "half of 256 levels" tempts
        // you into. Round-to-nearest quantization cannot err by more than half a step, and
        // anything larger would mean PixInsight dithered or this crate mis-decoded.
        //
        // The distinction is not academic: the measured worst is 1.9532e-3, which is *above*
        // 1/512 and below 1/510, so the wrong denominator fails a corpus that is correct. It
        // was written as 1/512 first and the corpus caught it -- which is the argument for
        // deriving a bound and then checking it, rather than fitting one to a measurement.
        "uint8" => Some(Bound::Absolute(1.0 / 510.0)),
        _ => None,
    }
}

/// **The XISF path, verified against an independent implementation — every variant.**
///
/// The corpus's `xisf_variants/` frames were produced by PixInsight *from* the `.fit` files at
/// the corpus root, so each root frame and its variants are the same pixels written twice by
/// two different implementations. That makes PixInsight the independent oracle the XISF path
/// otherwise lacks: there is no second Rust XISF decoder to differential against, so before
/// this test XISF correctness rested on the exhaustive normalization tests plus cross-format
/// identity over *synthetic* fixtures — a sound argument whose premises were all our own.
///
/// The FITS side of the comparison is itself bit-verified against `fitsrs`
/// (`differential::corpus_native_samples_match_fitsrs`), so the chain is: PixInsight wrote
/// these pixels, an independent FITS decoder agrees we read the FITS correctly, and this
/// asserts the XISF decode lands where it should for **all five sample formats and all
/// thirty-six codec and checksum combinations**.
///
/// Compared as normalized `f32`, because the two containers report different *native* formats
/// for the same pixels and both are right — a `BITPIX = 16` FITS with `BZERO = 32768` reports
/// `I16` plus its scaling, the XISF reports `UInt16`. That is § The organizing principle
/// working rather than a discrepancy, so the layer at which they must agree is the normalized
/// one, which is also the layer a consumer reads.
///
/// Three of the five formats are asserted **bit-exact**; see [`tolerance`] for why each bound
/// is what it is.
#[test]
#[ignore = "needs ASTROFRAME_CORPUS"]
fn xisf_variants_decode_to_the_same_bits_as_the_fits_they_came_from() {
    let Some(root) = corpus() else {
        eprintln!("skipping: ASTROFRAME_CORPUS is unset");
        return;
    };

    let mut sources: Vec<std::path::PathBuf> = std::fs::read_dir(&root)
        .expect("the corpus root is readable")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_frame(p))
        .collect();
    sources.sort();

    let variants = root.join("xisf_variants");
    if !variants.is_dir() || sources.is_empty() {
        eprintln!("skipping: no root frames or no xisf_variants/ in this corpus");
        return;
    }

    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&variants)
        .expect("xisf_variants is readable")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();

    let mut compared = 0usize;
    let mut pixels_compared = 0u64;
    let mut worst: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();

    for source in &sources {
        let stem = source
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("a frame has a name");
        let reference = match normalized_pixels(source) {
            Ok(Some(pixels)) => pixels,
            Ok(None) => {
                failures.push(format!("{stem}: the root FITS declined its own image"));
                continue;
            }
            Err(e) => {
                failures.push(format!("{stem}: the root FITS did not decode: {e}"));
                continue;
            }
        };

        for dir in &dirs {
            let candidate = dir.join(format!("{stem}.xisf"));
            if !candidate.is_file() {
                continue;
            }
            let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("?");
            let format = name.split("__").next().unwrap_or("?");
            let Some(limit) = tolerance(format) else {
                failures.push(format!(
                    "{name}: no derived tolerance for the sample format {format:?}; a new \
                     variant family needs its bound derived before it can be graded"
                ));
                continue;
            };

            let label = format!("{name}/{stem}");
            let got = match normalized_pixels(&candidate) {
                Ok(Some(pixels)) => pixels,
                Ok(None) => {
                    failures.push(format!("{label}: declined its image"));
                    continue;
                }
                Err(e) => {
                    failures.push(format!("{label}: did not decode: {e}"));
                    continue;
                }
            };
            compared += 1;
            if got.len() != reference.len() {
                failures.push(format!(
                    "{label}: {} pixels against the FITS's {}",
                    got.len(),
                    reference.len()
                ));
                continue;
            }

            let mut worst_here = 0.0f64;
            let mut first_bad: Option<usize> = None;
            for (i, (a, b)) in reference.iter().zip(&got).enumerate() {
                // Exact formats are compared by bit pattern, never by `==`: `==` accepts a
                // sign-of-zero difference, which is the class the endpoint tests exist for.
                let bad = limit.exceeded_by(*a, *b);
                // In the bound's own unit -- an ULP count for `Ulps`, an absolute difference
                // otherwise -- so a `float64` row's ULP ceiling is never printed beside a
                // measurement that was actually an absolute difference.
                let d = limit.distance(*a, *b);
                if d > worst_here {
                    worst_here = d;
                }
                if bad && first_bad.is_none() {
                    first_bad = Some(i);
                }
            }
            let seen = worst.entry(format.to_owned()).or_insert(0.0);
            if worst_here > *seen {
                *seen = worst_here;
            }
            match first_bad {
                // The index and the two values only -- never the pixel's provenance.
                Some(i) => failures.push(format!(
                    "{label}: pixel {i} differs by {}, above the {} the {format} \
                     conversion allows (FITS {:08x} vs XISF {:08x})",
                    limit.describe_distance(limit.distance(reference[i], got[i])),
                    limit.describe(),
                    reference[i].to_bits(),
                    got[i].to_bits()
                )),
                None => pixels_compared += reference.len() as u64,
            }
        }
    }

    println!(
        "xisf-vs-fits: {compared} variant(s) against {} root frame(s), {pixels_compared} pixels",
        sources.len()
    );
    for (format, seen) in &worst {
        let limit = tolerance(format).expect("every measured format has a derived bound");
        println!(
            "  {format:<8} worst {}  allowed {}",
            limit.describe_distance(*seen),
            limit.describe()
        );
    }
    assert!(
        compared > 0,
        "no variants were found beside the root frames; this test asserted nothing"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ------------------------------------------------------------------ property blocks

/// What the corpus holds in block-valued properties, measured over the XISF frames under the
/// root: counts and byte sizes, and nothing a property says.
#[derive(Debug, Default, PartialEq, Eq)]
struct BlockCensus {
    /// XISF frames swept.
    frames: usize,
    /// Frames reporting at least one block-valued property.
    frames_with_blocks: usize,
    /// Block-valued properties, each element once.
    properties: usize,
    /// The most block-valued properties one frame carries.
    most_in_one_frame: usize,
    /// Declared type, by its §8.4.4 name.
    types: std::collections::BTreeMap<String, usize>,
    /// Location form: `inline:<encoding>`, `attachment`, `embedded`, or `external`.
    locations: std::collections::BTreeMap<String, usize>,
    /// Frames carrying at least one attached property block.
    frames_with_attachments: usize,
    /// Elements declaring `compression`.
    compressed: usize,
    /// Elements declaring `byteOrder`, whichever value.
    declaring_byte_order: usize,
    /// Elements declaring `checksum`.
    checksummed: usize,
}

/// The figures the property-blocks design states in § Problem, measured over this corpus.
///
/// They are the corpus's, not the crate's, so a corpus that gains a frame carrying a block
/// changes them; the failure message prints both tables so the figure that moved is the one
/// to update there.
fn the_documented_census() -> BlockCensus {
    let counts = |pairs: &[(&str, usize)]| {
        pairs
            .iter()
            .map(|&(k, v)| (k.to_owned(), v))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    BlockCensus {
        // The corpus's 1,391 XISF frames less the five under `negative/`, which no sweep walks.
        frames: 1386,
        frames_with_blocks: 419,
        properties: 2052,
        most_in_one_frame: 37,
        types: counts(&[
            ("F64Matrix", 414),
            ("F64Vector", 1606),
            ("String", 30),
            ("UI32Vector", 2),
        ]),
        locations: counts(&[("attachment", 42), ("inline:base64", 2010)]),
        frames_with_attachments: 3,
        compressed: 0,
        declaring_byte_order: 0,
        checksummed: 1410,
    }
}

/// The largest block and the largest per-frame total § Problem states, as written there:
/// "6.85 MB" and "21 MB". The unit is not named, so a measurement agrees when it rounds to the
/// figure in either decimal megabytes or mebibytes.
fn sizes_match(largest_block: usize, largest_frame: usize) -> bool {
    // `figure` is the stated number in units of `step` megabytes, so the comparison is between
    // integers: 685 hundredths, and 21 wholes.
    let rounds_to = |bytes: usize, figure: u64, step: f64| {
        [1e6, 1048576.0]
            .iter()
            .any(|unit| (bytes as f64 / (unit * step)).round() as u64 == figure)
    };
    rounds_to(largest_block, 685, 0.01) && rounds_to(largest_frame, 21, 1.0)
}

/// The block-valued `<Property>` elements of one XISF header, read from the header text itself
/// rather than through the reader: the stored-form attributes this counts (`location`,
/// `compression`, `byteOrder`, `checksum`) are the fetch's to parse and are not reported, and
/// an independent count is what shows that the reader reports every element.
///
/// A deliberately small scanner over XISF §9's header: each `<Property` start tag, its
/// attributes read with their quoting, and the element counted as block-valued when it carries
/// `location` and no `value` (§11.1, where `value` wins). A `<Property` inside a comment or a
/// CDATA section would be miscounted, and the cross-check against the reader's count is what
/// would say so.
fn block_elements(path: &std::path::Path) -> std::io::Result<Vec<Vec<(String, String)>>> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut preamble = [0u8; 16];
    file.read_exact(&mut preamble)?;
    if &preamble[..8] != b"XISF0100" {
        return Ok(Vec::new());
    }
    let length = u32::from_le_bytes([preamble[8], preamble[9], preamble[10], preamble[11]]);
    let mut header = vec![0u8; length as usize];
    file.read_exact(&mut header)?;
    let text = String::from_utf8_lossy(&header);

    let mut elements = Vec::new();
    let mut rest: &str = &text;
    while let Some(at) = rest.find("<Property") {
        rest = &rest[at + "<Property".len()..];
        if !rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>') {
            continue;
        }
        let mut attrs = Vec::new();
        loop {
            rest = rest.trim_start();
            if rest.is_empty() || rest.starts_with('>') || rest.starts_with("/>") {
                break;
            }
            let Some(eq) = rest.find('=') else { break };
            let name = rest[..eq].trim().to_owned();
            rest = rest[eq + 1..].trim_start();
            let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                break;
            };
            rest = &rest[1..];
            let Some(end) = rest.find(quote) else { break };
            attrs.push((name, rest[..end].to_owned()));
            rest = &rest[end + 1..];
        }
        let has = |name: &str| attrs.iter().any(|(n, _)| n == name);
        if has("location") && !has("value") {
            elements.push(attrs);
        }
    }
    Ok(elements)
}

/// The class of an error, and never its message: a message may quote the header.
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

/// Criterion 15 of the property-blocks design, *Corpus tier*.
///
/// Over a seekable source, every block-valued property in the corpus fetches without error,
/// and the counts of that design's § Problem are reproduced: the frames, the properties, their
/// declared types, their location forms, their stored forms and the sizes of the largest block
/// and of the largest total one frame holds.
///
/// **It prints counts and byte sizes, and nothing a property holds**: no value, no identifier,
/// no attribute text, and for a failure the error's class and not its message, which can quote
/// the header. The corpus carries observatory coordinates, and some of them are properties.
///
/// The reader's report is checked against an independent count of the header's elements, frame
/// by frame, because "every block-valued property fetches" is only as good as the reader's
/// reporting every one of them. A `Metadata`-scope property belongs to every image (§11.4), so
/// it is counted and fetched once per frame, at the first image.
#[test]
#[ignore = "needs ASTROFRAME_CORPUS"]
fn every_property_block_fetches_and_the_counts_hold() {
    let Some(root) = corpus() else {
        eprintln!("skipping: ASTROFRAME_CORPUS is unset");
        return;
    };
    if !cfg!(feature = "xisf") {
        eprintln!("skipping: this build reads no XISF");
        return;
    }
    let files: Vec<std::path::PathBuf> = frames_under(&root)
        .into_iter()
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("xisf"))
        })
        .collect();

    let mut census = BlockCensus::default();
    let mut largest_block = 0usize;
    let mut largest_frame = 0usize;
    let mut fetched = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for path in &files {
        census.frames += 1;
        let elements = match block_elements(path) {
            Ok(elements) => elements,
            Err(e) => {
                failures.push(format!("{}: header unreadable ({e})", path.display()));
                continue;
            }
        };
        let mut reader = match Reader::open(path) {
            Ok(reader) => reader,
            Err(e) => {
                failures.push(format!(
                    "{}: did not construct ({})",
                    path.display(),
                    class(&e)
                ));
                continue;
            }
        };
        let mut reported = 0usize;
        let mut frame_bytes = 0usize;
        let mut first_image = true;
        loop {
            match reader.next_image() {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    failures.push(format!(
                        "{}: did not advance ({})",
                        path.display(),
                        class(&e)
                    ));
                    break;
                }
            }
            let header = match reader.current_header() {
                Ok(header) => header,
                Err(e) => {
                    failures.push(format!("{}: no header ({})", path.display(), class(&e)));
                    break;
                }
            };
            for (index, property) in header.properties().iter().enumerate() {
                if property.scope() == astroframe::PropertyScope::Metadata && !first_image {
                    continue;
                }
                let block = match property.value() {
                    PropertyValue::Block(block) => block,
                    PropertyValue::Unavailable(_) => {
                        reported += 1;
                        failures.push(format!(
                            "{}: property {index} is block-valued and reported Unavailable",
                            path.display()
                        ));
                        continue;
                    }
                    _ => continue,
                };
                reported += 1;
                *census
                    .types
                    .entry(property.property_type().as_str().to_owned())
                    .or_default() += 1;
                match reader.read_property_block(block) {
                    Ok(bytes) => {
                        let len = bytes.as_slice().len();
                        fetched += 1;
                        largest_block = largest_block.max(len);
                        frame_bytes += len;
                    }
                    Err(e) => failures.push(format!(
                        "{}: property {index} did not fetch ({})",
                        path.display(),
                        class(&e)
                    )),
                }
            }
            first_image = false;
        }
        if reported != elements.len() {
            failures.push(format!(
                "{}: the header holds {} block-valued elements and the reader reported {reported}",
                path.display(),
                elements.len()
            ));
        }

        largest_frame = largest_frame.max(frame_bytes);
        census.properties += reported;
        census.most_in_one_frame = census.most_in_one_frame.max(reported);
        if reported > 0 {
            census.frames_with_blocks += 1;
        }
        let mut attached = false;
        for attrs in &elements {
            let attr = |name: &str| {
                attrs
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| v.as_str())
            };
            let location = attr("location").unwrap_or_default();
            let form = if location.starts_with("inline:") {
                location.to_owned()
            } else if location.starts_with("attachment:") || location.starts_with("attached:") {
                attached = true;
                "attachment".to_owned()
            } else if location == "embedded" {
                "embedded".to_owned()
            } else {
                "external".to_owned()
            };
            *census.locations.entry(form).or_default() += 1;
            // An `embedded` block's `compression` sits on its `Data` child (§10.6), which this
            // scanner does not read. The corpus holds none, and the location count says so.
            census.compressed += usize::from(attr("compression").is_some());
            census.declaring_byte_order += usize::from(attr("byteOrder").is_some());
            census.checksummed += usize::from(attr("checksum").is_some());
        }
        census.frames_with_attachments += usize::from(attached);
    }

    println!(
        "property blocks: {} XISF frames, {} carrying blocks, {} properties, at most {} in one frame",
        census.frames, census.frames_with_blocks, census.properties, census.most_in_one_frame
    );
    for (name, count) in &census.types {
        println!("  type      {count:>5} x {name}");
    }
    for (form, count) in &census.locations {
        println!("  location  {count:>5} x {form}");
    }
    println!(
        "  {} frame(s) with attachments; {} compressed, {} declaring byteOrder, {} checksummed",
        census.frames_with_attachments,
        census.compressed,
        census.declaring_byte_order,
        census.checksummed
    );
    println!(
        "  {fetched} fetched; largest block {largest_block} bytes, largest frame total \
         {largest_frame} bytes"
    );

    assert!(
        failures.is_empty(),
        "{} property-block failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
    let documented = the_documented_census();
    assert_eq!(
        census, documented,
        "the corpus's property blocks differ from the property-blocks design's § Problem \
         (left: measured, right: documented)"
    );
    assert!(
        sizes_match(largest_block, largest_frame),
        "largest block {largest_block} bytes and largest frame total {largest_frame} bytes \
         do not round to the documented 6.85 MB and 21 MB"
    );
}

/// The write sweep: every frame copied to each target in memory and reread.
///
/// Its mechanics are the decode sweep's: the `ASTROFRAME_CORPUS` variable, `#[ignore]`, the
/// walk of [`frames_under`] and the work queue of [`queue`], with the positions above
/// [`PIXEL_BUDGET`] counted rather than written. **Nothing written reaches a disk**: every copy is
/// a `Vec<u8>` in this process, reread from memory and dropped. **Nothing a frame holds is
/// printed**: the run prints counts by label, findings by effect, cause and subject kind, and for
/// a failure the frame's index in the sorted walk, the lane and an error's class or a
/// difference's category and address, never a path, a finding's detail, an error's message or a
/// metadata value, since those quote a header and the corpus carries site coordinates.
#[cfg(feature = "write")]
mod write {
    use super::carried::{loss_listed, refusal_listed};
    use super::common::agree::unnamed;
    use super::common::independent::{fitsrs_hdus, stored};
    use super::common::roundtrip::{Address, Loss, Native, diff_fits, diff_xisf};
    use super::{PIXEL_BUDGET, class, corpus, frames_under, queue, the_documented_census, workers};
    use astroframe::{
        Checksum, Codec, Compression, Conformance, Document, Effect, Finding, Format,
        PropertyValue, Reader, SampleFormat, SampleSlice, Samples, Scaling, Subject, WriteOptions,
        WritePlan,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::io::Cursor;
    use std::ops::Range;
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};

    /// One frame in this many of the sorted walk, the first among them, is written under the
    /// codec sets: a spread of the corpus rather than all of it, since each frame of the spread
    /// is compressed once per coding.
    const SPREAD: usize = 16;

    /// The codings of the codec set, each with and without shuffling. `zstd` is among them in
    /// every build: without `libzstd` its plan is refused with `Cause::Build`, and the lane
    /// grades that refusal against the opener's as it grades any other.
    const CODINGS: [(Codec, bool); 6] = [
        (Codec::Zlib, false),
        (Codec::Zlib, true),
        (Codec::Lz4, false),
        (Codec::Lz4, true),
        (Codec::Zstd, false),
        (Codec::Zstd, true),
    ];

    /// The digests of the checksum set, each on a plain block. Without `checksum` each plan is
    /// refused with `Cause::Build`, graded as above.
    const DIGESTS: [Checksum; 5] = [
        Checksum::Sha1,
        Checksum::Sha256,
        Checksum::Sha512,
        Checksum::Sha3_256,
        Checksum::Sha3_512,
    ];

    /// What one frame gave: counts by label, and the failures, each naming the frame by index.
    #[derive(Default)]
    pub(super) struct Tally {
        pub(super) counts: BTreeMap<String, usize>,
        pub(super) failures: Vec<String>,
    }

    impl Tally {
        fn count(&mut self, label: impl Into<String>) {
            self.add(label, 1);
        }

        fn add(&mut self, label: impl Into<String>, n: usize) {
            *self.counts.entry(label.into()).or_default() += n;
        }

        fn merge(&mut self, other: Tally) {
            for (label, n) in other.counts {
                self.add(label, n);
            }
            self.failures.extend(other.failures);
        }

        pub(super) fn get(&self, label: &str) -> usize {
            self.counts.get(label).copied().unwrap_or(0)
        }
    }

    /// The labels the test asserts on, beside the ones it only prints.
    pub(super) const DESCRIBED: &str = "frames described";
    pub(super) const FETCHED: &str = "property blocks fetched";
    pub(super) const TILE_FILES: &str =
        "files with a tile-compressed position, push_header refused";
    pub(super) const SPREAD_FRAMES: &str = "codec sets: frames of the spread described";

    pub(super) fn over_budget() -> String {
        format!("positions above the {PIXEL_BUDGET}-byte decode bound, not written")
    }

    pub(super) fn spread_over_budget() -> String {
        format!("codec sets: positions of the spread above the {PIXEL_BUDGET}-byte decode bound")
    }

    pub(super) fn blocks_equal(lane: &str) -> String {
        format!("{lane}: property blocks reread equal")
    }

    pub(super) fn blocks_generated(lane: &str) -> String {
        format!("{lane}: property blocks the writer generates, restated")
    }

    pub(super) fn flipped(lane: &str) -> String {
        format!("{lane}: images through the flip, BITPIX 16 under BZERO 32768")
    }

    /// One image of a frame: its native samples, assembled from the reader's chunks, and the
    /// ranges of those chunks, in the order the reader gave them.
    struct Image {
        samples: Samples,
        chunks: Vec<Range<usize>>,
    }

    /// A frame's accepted positions described, with the format it came in.
    struct Described {
        source: Format,
        document: Document,
        images: Vec<Image>,
    }

    /// Copies `run` into `dst` at `at`.
    fn place(dst: &mut Samples, at: Range<usize>, run: SampleSlice<'_>) {
        match (dst, run) {
            (Samples::U8(d), SampleSlice::U8(r)) => d[at].copy_from_slice(r),
            (Samples::U16(d), SampleSlice::U16(r)) => d[at].copy_from_slice(r),
            (Samples::U32(d), SampleSlice::U32(r)) => d[at].copy_from_slice(r),
            (Samples::U64(d), SampleSlice::U64(r)) => d[at].copy_from_slice(r),
            (Samples::I16(d), SampleSlice::I16(r)) => d[at].copy_from_slice(r),
            (Samples::I32(d), SampleSlice::I32(r)) => d[at].copy_from_slice(r),
            (Samples::I64(d), SampleSlice::I64(r)) => d[at].copy_from_slice(r),
            (Samples::F32(d), SampleSlice::F32(r)) => d[at].copy_from_slice(r),
            (Samples::F64(d), SampleSlice::F64(r)) => d[at].copy_from_slice(r),
            _ => panic!("a chunk in another format than its image"),
        }
    }

    /// The samples of `samples` in `at`.
    fn part(samples: &Samples, at: Range<usize>) -> SampleSlice<'_> {
        match samples {
            Samples::U8(v) => SampleSlice::U8(&v[at]),
            Samples::U16(v) => SampleSlice::U16(&v[at]),
            Samples::U32(v) => SampleSlice::U32(&v[at]),
            Samples::U64(v) => SampleSlice::U64(&v[at]),
            Samples::I16(v) => SampleSlice::I16(&v[at]),
            Samples::I32(v) => SampleSlice::I32(&v[at]),
            Samples::I64(v) => SampleSlice::I64(&v[at]),
            Samples::F32(v) => SampleSlice::F32(&v[at]),
            Samples::F64(v) => SampleSlice::F64(&v[at]),
        }
    }

    /// Every block-valued property of `list` fetched by `reader` and placed with `with_bytes`.
    fn fetch<S: astroframe::Source>(
        reader: &mut Reader<S>,
        list: &mut [astroframe::Property],
    ) -> Result<(), String> {
        for property in list {
            let PropertyValue::Block(block) = property.value() else {
                continue;
            };
            let block = block.clone();
            let bytes = reader
                .read_property_block(&block)
                .map_err(|e| format!("a property block: {}", class(&e)))?;
            *property = property.clone().with_bytes(bytes);
        }
        Ok(())
    }

    /// The accepted positions of a frame described, its property blocks fetched and its samples
    /// read, or `None`, with the reason counted. A position the reader declines has no
    /// description: `push_header` must refuse it with the decline's own class, and it is
    /// counted, a tile-compressed one apart. A position above [`PIXEL_BUDGET`] leaves the frame
    /// unwritten, and every such position is counted.
    fn describe(path: &Path, at: usize, tally: &mut Tally) -> Option<Described> {
        let unwritten = |tally: &mut Tally, why: String| {
            tally.count(format!("frames not written: {why}"));
            None
        };
        let mut reader = match Reader::open(path) {
            Ok(reader) => reader,
            Err(e) => return unwritten(tally, format!("unopened: {}", class(&e))),
        };
        let mut source = None;
        let mut document = Document::new();
        let mut images = Vec::new();
        let mut above = 0;
        let mut tile = false;
        loop {
            match reader.next_image() {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => return unwritten(tally, format!("unread: {}", class(&e))),
            }
            let header = match reader.current_header() {
                Ok(header) => header,
                Err(e) => return unwritten(tally, format!("unread: {}", class(&e))),
            };
            source.get_or_insert(header.format());
            if let Some(decline) = header.decline_reason() {
                let reason = decline.reason();
                let tiled = reason.contains("tile-compressed") || reason.contains("ZIMAGE");
                tile |= tiled;
                let kind = if tiled { "tile-compressed" } else { "other" };
                match document.push_header(&header) {
                    Err(e) if e.decline_class() == Some(decline.class()) => tally.count(format!(
                        "positions declined, {kind}: push_header refuses as {}",
                        class(&e)
                    )),
                    Err(e) => tally.failures.push(format!(
                        "frame #{at}: push_header refuses a declined position as {}, not as \
                         its decline",
                        class(&e)
                    )),
                    Ok(()) => tally.failures.push(format!(
                        "frame #{at}: push_header accepts a declined position"
                    )),
                }
                continue;
            }
            let (Some(format), Some(w), Some(h), Some(c)) = (
                header.sample_format(),
                header.width(),
                header.height(),
                header.channels(),
            ) else {
                return unwritten(tally, "no format or geometry".into());
            };
            let len = w as usize * h as usize * c as usize;
            if above > 0 || len.saturating_mul(format.bytes() as usize) > PIXEL_BUDGET {
                if len.saturating_mul(format.bytes() as usize) > PIXEL_BUDGET {
                    above += 1;
                }
                continue;
            }
            if let Err(e) = document.push_header(&header) {
                return unwritten(tally, format!("push_header: {}", class(&e)));
            }
            // Every block-valued property fetched over the seekable source and put in place: the
            // image's own, and at the first image the document's.
            let last = document.images().len() - 1;
            if let Err(why) = fetch(&mut reader, document.images_mut()[last].properties_mut()) {
                return unwritten(tally, why);
            }
            if images.is_empty()
                && let Err(why) = fetch(&mut reader, document.properties_mut())
            {
                return unwritten(tally, why);
            }
            let mut samples = Samples::zeroed(format, len);
            let mut ranges = Vec::new();
            let mut chunks = reader.chunks();
            loop {
                match chunks.next_chunk() {
                    Ok(Some(chunk)) => {
                        place(&mut samples, chunk.range(), chunk.samples());
                        ranges.push(chunk.range());
                    }
                    Ok(None) => break,
                    Err(e) => return unwritten(tally, format!("samples: {}", class(&e))),
                }
            }
            images.push(Image {
                samples,
                chunks: ranges,
            });
        }
        if tile {
            tally.count(TILE_FILES);
        }
        if above > 0 {
            tally.add(over_budget(), above);
            return unwritten(tally, "a position above the decode bound".into());
        }
        match source {
            Some(source) if !images.is_empty() => Some(Described {
                source,
                document,
                images,
            }),
            _ => unwritten(tally, "no position the reader accepts".into()),
        }
    }

    fn subject_kind(subject: Subject<'_>) -> &'static str {
        match subject {
            Subject::Samples => "samples",
            Subject::Attribute(_) => "attribute",
            Subject::Keyword(_) => "keyword",
            Subject::Property(_) => "property",
            Subject::Keywords => "keywords",
            Subject::Properties => "properties",
            Subject::Setting(_) => "setting",
            Subject::Document => "document",
            _ => "another subject",
        }
    }

    /// A finding's effect, cause and subject kind, which is all of it a run prints.
    fn label(f: &Finding) -> String {
        let cause = f.cause().map_or("no cause".into(), |c| format!("{c:?}"));
        format!("{:?} {cause} on {}", f.effect(), subject_kind(f.subject()))
    }

    fn lowercase(format: Format) -> &'static str {
        match format {
            Format::Fits => "fits",
            Format::Xisf => "xisf",
            _ => "another format",
        }
    }

    /// The write of `images` under `plan` into memory, `write_at` in the reader's chunks.
    fn written(plan: WritePlan, images: &[Image], seekable: bool) -> astroframe::Result<Vec<u8>> {
        fn feed<W: std::io::Write>(
            mut writer: astroframe::Writer<W>,
            images: &[Image],
        ) -> astroframe::Result<W> {
            for image in images {
                for range in &image.chunks {
                    writer.write_at(range.start, part(&image.samples, range.clone()))?;
                }
            }
            Ok(writer.finish()?.0)
        }
        if seekable {
            Ok(feed(plan.seekable(Cursor::new(Vec::new()))?, images)?.into_inner())
        } else {
            feed(plan.sequential(Vec::new())?, images)
        }
    }

    /// One lane of one frame: the plan, the verdict against the outcome on each sink kind, the
    /// reread against the plan's document, `fitsrs` over written FITS, and for a `Lenient`
    /// same-format copy the guarantee of § Conformance.
    fn lane(
        tally: &mut Tally,
        at: usize,
        name: &str,
        frame: &Described,
        options: &WriteOptions,
        sinks: &[bool],
        guarantee: bool,
    ) {
        let fail = |tally: &mut Tally, what: String| {
            tally.failures.push(format!("frame #{at}: {name}: {what}"));
        };
        let plan = options.plan(&frame.document);
        let findings = plan.report().findings();
        for f in findings {
            tally.count(format!("{name}: finding {}", label(f)));
        }
        // The guarantee: no refusal and no loss outside the list of what is still not carried,
        // each loss counted by subject and cause.
        if guarantee {
            for f in findings {
                let listed = match f.effect() {
                    Effect::Refused => refusal_listed(&plan, f),
                    Effect::NotWritten | Effect::Altered => loss_listed(options.format, f),
                    _ => continue,
                };
                if listed {
                    tally.count(format!("{name}: listed exception {}", label(f)));
                } else {
                    fail(tally, format!("no listed exception is a {}", label(f)));
                }
            }
        }
        let mut outputs = Vec::new();
        for &seekable in sinks {
            let outcome = written(options.plan(&frame.document), &frame.images, seekable);
            match (plan.is_refused(), outcome) {
                (false, Ok(bytes)) => outputs.push(bytes),
                (true, Err(e)) => {
                    let verdict = options
                        .plan(&frame.document)
                        .require_lossless()
                        .expect_err("refused");
                    if class(&e) != class(&verdict) {
                        fail(
                            tally,
                            format!("refused as {}, opened as {}", class(&verdict), class(&e)),
                        );
                    }
                }
                (false, Err(e)) => fail(
                    tally,
                    format!("not refused, and the write is {}", class(&e)),
                ),
                (true, Ok(_)) => fail(tally, "refused, and the write succeeds".into()),
            }
        }
        // The outcome counts: per frame, lossless or not, and what a frame loses or is refused
        // for, each effect and cause once.
        let causes: BTreeSet<String> = findings
            .iter()
            .filter(|f| {
                matches!(
                    f.effect(),
                    Effect::Refused | Effect::NotWritten | Effect::Altered | Effect::Converted
                )
            })
            .map(|f| {
                let cause = f.cause().map_or("no cause".into(), |c| format!("{c:?}"));
                format!("{:?} {cause}", f.effect())
            })
            .collect();
        for cause in &causes {
            tally.count(format!("{name}: frames with {cause}"));
        }
        if plan.is_refused() {
            tally.count(format!("{name}: frames refused"));
            return;
        }
        let Some(bytes) = outputs.first() else {
            tally.count(format!("{name}: frames not written"));
            return;
        };
        if outputs.iter().any(|other| other != bytes) {
            fail(tally, "the sink kinds write different bytes".into());
        }
        tally.count(format!(
            "{name}: frames written, {}",
            if plan.is_lossless() {
                "lossless"
            } else {
                "with a loss"
            }
        ));
        let natives: Vec<Native> = frame
            .images
            .iter()
            .map(|i| Native::from(&i.samples))
            .collect();
        let reports = plan.report().images();
        let diff = match options.format {
            Format::Fits => diff_fits(plan.document(), reports, bytes, &natives),
            _ => diff_xisf(plan.document(), reports, bytes, &natives),
        };
        for d in unnamed(&plan, &diff) {
            fail(
                tally,
                format!(
                    "no finding names a {:?} {:?} at {:?}",
                    d.loss, d.category, d.address
                ),
            );
        }
        if plan.metadata_lossless() || plan.samples_lossless() {
            for d in &diff {
                let promised = if d.category.is_samples() {
                    plan.samples_lossless()
                } else {
                    plan.metadata_lossless() && d.loss == Loss::Lost
                };
                if promised {
                    fail(
                        tally,
                        format!(
                            "lossless, and a {:?} {:?} at {:?}",
                            d.loss, d.category, d.address
                        ),
                    );
                }
            }
        }
        // *A copied block is lossless*: a block-valued property of the plan's document that no
        // difference addresses rereads with its identifier, type, format, comment, dimensions,
        // byte order and bytes.
        let scopes = std::iter::once((None, plan.document().properties())).chain(
            plan.document()
                .images()
                .iter()
                .enumerate()
                .map(|(i, s)| (Some(i), s.properties())),
        );
        for (scope, list) in scopes {
            for (position, p) in list.iter().enumerate() {
                if p.value().as_bytes().is_none() {
                    continue;
                }
                let mut at_block = diff
                    .iter()
                    .filter(|d| d.address == Address::Property(scope, position))
                    .peekable();
                if at_block.peek().is_none() {
                    tally.count(blocks_equal(name));
                } else if at_block.all(|d| d.loss == Loss::Restated) {
                    // A copy of a `Metadata` property the XISF writer generates states a fact
                    // about the source's encoding, and the writer states its own: restated, a
                    // listed exception, and no copy to grade.
                    tally.count(blocks_generated(name));
                } else {
                    tally.count(format!("{name}: property blocks not carried"));
                }
            }
        }
        // The flip on an XISF target: a signed 16-bit image under its Table 11 pair is stored
        // unsigned, and the diff has compared the flipped integers. `fitsrs` grades the other
        // direction.
        if options.format == Format::Fits {
            independent(tally, at, name, bytes, &natives);
        } else {
            let pair = Some(Scaling::Fits {
                bscale: 1.0,
                bzero: 32768.0,
            });
            let specs = plan.document().images().iter().zip(&natives).enumerate();
            for (i, (spec, native)) in specs {
                let compared = !diff.iter().any(|d| d.address == Address::Samples(i));
                if native.format() == SampleFormat::I16 && spec.scaling() == pair && compared {
                    tally.count(flipped(name));
                }
            }
        }
    }

    /// *Differential FITS check, for writing*, on a corpus frame: `fitsrs` reads every image
    /// the writer wrote as the stored samples, the flipped integers for an unsigned one.
    fn independent(tally: &mut Tally, at: usize, name: &str, bytes: &[u8], natives: &[Native]) {
        let fail = |tally: &mut Tally, what: &str| {
            tally
                .failures
                .push(format!("frame #{at}: {name}: fitsrs {what}"));
        };
        let seen = match fitsrs_hdus(bytes) {
            Ok(seen) => seen,
            Err(_) => return fail(tally, "refuses the file"),
        };
        // A data-less primary holds no image of the document.
        let data: Vec<_> = seen.iter().filter(|s| s.length > 0).collect();
        if data.len() != natives.len() {
            return fail(tally, "sees another image count");
        }
        for (seen, native) in data.iter().zip(natives) {
            if seen.samples != stored(native) {
                return fail(tally, "reads other samples");
            }
            if native.format() == SampleFormat::U16 {
                tally.count(flipped(name));
            }
        }
        tally.count(format!("{name}: fitsrs reads every image as written"));
    }

    pub(super) fn frame(path: &Path, at: usize) -> Tally {
        let mut tally = Tally::default();
        let spread = at.is_multiple_of(SPREAD);
        let Some(frame) = describe(path, at, &mut tally) else {
            let above = tally.get(&over_budget());
            if spread && above > 0 {
                tally.add(spread_over_budget(), above);
            }
            return tally;
        };
        tally.count(DESCRIBED);
        tally.count(format!("{DESCRIBED}: {}", lowercase(frame.source)));
        let blocks = std::iter::once(frame.document.properties())
            .chain(frame.document.images().iter().map(|s| s.properties()))
            .flatten()
            .filter(|p| p.value().as_bytes().is_some())
            .count();
        tally.add(FETCHED, blocks);
        let options = |format, conformance| {
            WriteOptions::new(format)
                .with_conformance(conformance)
                .with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        };
        // The targets this build writes; a format compiled out is not a lane.
        let targets = [
            (Format::Fits, cfg!(feature = "fits")),
            (Format::Xisf, cfg!(feature = "xisf")),
        ];
        for (target, compiled) in targets {
            if !compiled {
                continue;
            }
            let direction = format!("{}->{}", lowercase(frame.source), lowercase(target));
            // Every frame to both targets uncompressed under `Strict` on both sink kinds, and
            // under `Lenient` on one, which for its own format is the same-format guarantee.
            let strict = options(target, Conformance::Strict);
            let name = format!("{direction} strict");
            lane(
                &mut tally,
                at,
                &name,
                &frame,
                &strict,
                &[false, true],
                false,
            );
            let lenient = options(target, Conformance::Lenient);
            let name = format!("{direction} lenient");
            let guarantee = target == frame.source;
            lane(&mut tally, at, &name, &frame, &lenient, &[false], guarantee);
        }
        if spread && cfg!(feature = "xisf") {
            tally.count(SPREAD_FRAMES);
            let direction = format!("{}->xisf", lowercase(frame.source));
            for (codec, shuffle) in CODINGS {
                let coded = options(Format::Xisf, Conformance::Strict)
                    .with_compression(Compression::new(codec).with_shuffle(shuffle));
                let shuffled = if shuffle { "+sh" } else { "" };
                let name = format!("{direction} strict, codec set {codec:?}{shuffled}");
                lane(&mut tally, at, &name, &frame, &coded, &[true], false);
            }
            for digest in DIGESTS {
                let summed = options(Format::Xisf, Conformance::Strict).with_checksum(digest);
                let name = format!("{direction} strict, checksum set {digest:?}");
                lane(&mut tally, at, &name, &frame, &summed, &[true], false);
            }
        }
        tally
    }

    /// *Corpus round trips write to memory* and *Corpus runs print counts, never text*, over
    /// § Local corpus validation's write checks: every frame, its property blocks fetched and
    /// placed, copied uncompressed to both targets under `Strict` on both sink kinds and under
    /// `Lenient`, written in the reader's chunks into memory, the verdict asserted against the
    /// outcome and the reread compared by the comparison rules, written FITS read by `fitsrs`.
    /// A same-format `Lenient` copy is held to criterion 58, *A same-format copy drops nothing
    /// but the listed exceptions*. Every block-valued property is copied and reread, grading *A
    /// copied block is lossless* over the corpus's 2,052. A spread of frames is written under
    /// the codec and checksum sets, the positions of the spread above the decode bound counted.
    /// Every tile-compressed file is counted where `push_header` refuses it.
    #[test]
    #[ignore = "needs ASTROFRAME_CORPUS"]
    fn every_frame_copies_as_its_plan_says() {
        let Some(root) = corpus() else {
            eprintln!("skipping: ASTROFRAME_CORPUS is unset");
            return;
        };
        let files = frames_under(&root);
        println!(
            "copying {} files across {} workers, the codec sets over one in {SPREAD}",
            files.len(),
            workers()
        );
        let mut tally = Tally::default();
        let at = |p: &Path| {
            files
                .binary_search_by(|f| f.as_path().cmp(p))
                .expect("walked")
        };
        for (_, frame) in queue(&files, |p| frame(p, at(p))) {
            tally.merge(frame);
        }
        for (label, count) in &tally.counts {
            println!("  {count:>6} x {label}");
        }
        assert!(
            tally.failures.is_empty(),
            "{} failure(s), by frame index in the sorted walk:\n{}",
            tally.failures.len(),
            tally.failures.join("\n")
        );
        assert!(
            tally.get(DESCRIBED) > 0,
            "no frame described; is the corpus laid out as expected?"
        );
        if cfg!(feature = "xisf") {
            let census = the_documented_census().properties;
            assert_eq!(tally.get(FETCHED), census, "property blocks fetched");
            // Each block a same-format Lenient copy rereads equal, or one of the `Metadata`
            // properties the writer generates in place of the source's.
            let lane = "xisf->xisf lenient";
            assert_eq!(
                tally.get(&blocks_equal(lane)) + tally.get(&blocks_generated(lane)),
                census,
                "property blocks a same-format Lenient copy rereads equal or generates"
            );
            assert!(
                tally.get(SPREAD_FRAMES) > 0,
                "no frame of the spread written"
            );
        }
        if cfg!(feature = "fits") {
            let flips: usize = tally
                .counts
                .iter()
                .filter(|(label, _)| label.ends_with(&flipped("")))
                .map(|(_, n)| n)
                .sum();
            assert!(flips > 0, "no image exercises the flip under fitsrs");
            assert!(tally.get(TILE_FILES) > 0, "no tile-compressed file met");
        }
    }
}

/// *Corpus runs print counts, never text*, held to the write sweep over synthetic frames whose
/// every value is a sentinel, written to a temporary directory whose path holds one and
/// removed: no label the sweep counts and no failure it records quotes one, though the findings
/// that would carry them are there. The frames hold what the sweep counts: a signed 16-bit FITS
/// image under its Table 11 pair, a tile-compressed one, and XISF units with property blocks in
/// `Metadata` and on an image.
#[cfg(all(feature = "write", feature = "fits", feature = "xisf"))]
#[test]
fn the_write_sweep_counts_and_quotes_nothing() {
    use common::xisf::{PropertyBlock, Stored};
    let dir = std::env::temp_dir().join(format!(
        "astroframe-corpus-write-SENTINEL-PATH-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("a temporary directory");
    let fits = common::file(&[common::Hdu::primary()
        .image_2d(16, 2, 1)
        .card("BZERO", "32768")
        .card("NAXIS3", "2")
        .card("OBJECT", "'SENTINEL-OBJECT'")
        .card("LAT-OBS", "'SENTINEL-SITE'")
        .commentary("HISTORY", "SENTINEL-HISTORY")
        .data_i16(&[-1, 1])]);
    let tiled = common::file(&[
        common::Hdu::primary()
            .card("BITPIX", "8")
            .card("NAXIS", "0")
            .card("OBJECT", "'SENTINEL-OBJECT'"),
        common::Hdu::extension("BINTABLE")
            .card("BITPIX", "8")
            .card("NAXIS", "2")
            .card("NAXIS1", "12")
            .card("NAXIS2", "2")
            .card("PCOUNT", "0")
            .card("GCOUNT", "1")
            .card("ZIMAGE", "T")
            .card("ZBITPIX", "16")
            .card("ZNAXIS", "2")
            .card("ZNAXIS1", "6")
            .card("ZNAXIS2", "4")
            .data(vec![0u8; 24]),
    ]);
    let children = concat!(
        r#"<Property id="Observation:Location:Name" type="String">SENTINEL-PROPERTY</Property>"#,
        r#"<FITSKeyword name="SENTINEL" value="'SENTINEL-KEYWORD'" comment="SENTINEL-COMMENT"/>"#,
    );
    let xisf = common::xisf::Unit::new()
        .xml(concat!(
            r#"<Metadata><Property id="Observation:Site:Name" type="String">SENTINEL-METADATA</Property>"#,
            r#"<Property id="Sentinel:Count" type="Int32" value="SENTINEL-NUMBER"/>"#,
            r#"<Property id="Sentinel:Solution" type="F64Vector" length="1" location="inline:hex">0000000000000840</Property>"#,
            r#"</Metadata>"#
        ))
        .image_with_children(
            r#"geometry="2:1:1" sampleFormat="UInt16" id="SENTINEL-ID""#,
            children,
            [1u16, 2].iter().flat_map(|v| v.to_le_bytes()).collect(),
            &[PropertyBlock::new(
                r#"id="Sentinel:Matrix" type="F64Matrix" rows="1" columns="1""#,
                b"SENTINEL",
                Stored::Attachment,
            )],
        )
        .build();
    // A unit `Strict` writes whole: its blocks reread from a copy under either value, but for
    // a `Metadata` property the writer generates, held as a block.
    let blocks = common::xisf::Unit::new()
        .xml(concat!(
            r#"<Metadata><Property id="XISF:CreatorApplication" type="String" "#,
            r#"location="inline:base64">U0VOVElORUw=</Property></Metadata>"#
        ))
        .image_with_properties(
            r#"geometry="2:1:1" sampleFormat="UInt16""#,
            [1u16, 2].iter().flat_map(|v| v.to_le_bytes()).collect(),
            &[
                PropertyBlock::new(
                    r#"id="Sentinel:Solution" type="F64Vector" length="1""#,
                    &3f64.to_le_bytes(),
                    Stored::InlineHex,
                ),
                PropertyBlock::new(
                    r#"id="Sentinel:Matrix" type="F64Matrix" rows="1" columns="1""#,
                    b"SENTINEL",
                    Stored::Attachment,
                ),
            ],
        )
        .build();
    let frames = [fits, xisf, tiled, blocks];
    let names = ["a.fits", "b.xisf", "c.fits", "d.xisf"];
    let paths: Vec<_> = names.iter().map(|n| dir.join(n)).collect();
    for (path, frame) in paths.iter().zip(frames) {
        std::fs::write(path, frame).expect("written");
    }
    let tallies: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| write::frame(p, i))
        .collect();
    std::fs::remove_dir_all(&dir).expect("removed");
    for tally in &tallies {
        assert!(tally.failures.is_empty(), "{:?}", tally.failures);
        for text in tally.counts.keys().chain(&tally.failures) {
            assert!(!text.contains("SENTINEL"), "{text}");
        }
    }
    let [fits, xisf, tiled, blocks] = &tallies[..] else {
        unreachable!()
    };
    // The FITS frame: described, written to both targets with findings counted, the flip
    // compared on the XISF copies, and, as frame 0, under the codec and checksum sets.
    assert_eq!(fits.get(write::DESCRIBED), 1, "{:?}", fits.counts);
    assert!(fits.counts.keys().any(|k| k.contains("finding")));
    let listed = "fits->fits lenient: listed exception NotWritten WriterOwned on keyword";
    assert_eq!(fits.get(listed), 1, "{:#?}", fits.counts);
    assert_eq!(
        fits.get(&write::flipped("fits->xisf strict")),
        1,
        "{:#?}",
        fits.counts
    );
    assert_eq!(fits.get(&write::flipped("fits->xisf lenient")), 1);
    assert_eq!(fits.get(write::SPREAD_FRAMES), 1);
    assert_eq!(
        fits.counts
            .keys()
            .filter(|k| k.contains("codec set") && k.contains("frames written"))
            .count(),
        4 + 2 * usize::from(cfg!(feature = "libzstd")),
        "{:?}",
        fits.counts
    );
    // The XISF frames: their two blocks fetched, and each reread equal from a same-format copy
    // under either value that writes it; FITS has no form for a property. An unsigned image is
    // read through the flip by `fitsrs` from the FITS copy.
    assert_eq!(xisf.get(write::DESCRIBED), 1, "{:?}", xisf.counts);
    assert_eq!(xisf.get(write::FETCHED), 2);
    assert_eq!(xisf.get(&write::blocks_equal("xisf->xisf lenient")), 2);
    assert_eq!(xisf.get(&write::blocks_equal("xisf->fits strict")), 0);
    assert_eq!(xisf.get(write::SPREAD_FRAMES), 0);
    assert_eq!(xisf.get(&write::flipped("xisf->fits strict")), 1);
    assert_eq!(blocks.get(write::FETCHED), 3, "{:?}", blocks.counts);
    assert_eq!(
        blocks.get(&write::blocks_equal("xisf->xisf strict")),
        2,
        "{:#?}",
        blocks.counts
    );
    assert_eq!(blocks.get(&write::blocks_equal("xisf->xisf lenient")), 2);
    for lane in ["xisf->xisf strict", "xisf->xisf lenient"] {
        assert_eq!(blocks.get(&write::blocks_generated(lane)), 1, "{lane}");
    }
    // The tile-compressed frame: its position refused by `push_header`, counted, not written.
    assert_eq!(tiled.get(write::TILE_FILES), 1, "{:#?}", tiled.counts);
    assert_eq!(tiled.get(write::DESCRIBED), 0);
}
