//! What the suites share: a scratch directory, a run of the real binary, and frames built byte by
//! byte.

#![allow(dead_code)] // each test binary uses a different subset

// The library's fixtures. Its `common` gates the XISF builder on the library's `read` feature, so
// here that file is a module of its own, beside what it takes from `super`.
#[allow(unexpected_cfgs)]
#[path = "../../../tests/common/mod.rs"]
pub mod common;
#[allow(unexpected_cfgs)]
#[path = "../../../tests/common/xisf.rs"]
pub mod xisf;
use common::{Hdu, file};
#[allow(unused_imports)] // for `xisf`
use common::{Streams, assert_same_bits, digest, kind};

use std::io::{PipeWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use xisf::{PropertyBlock, Unit, le_u16};

/// A directory for one test, removed when dropped.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new(name: &str) -> Dir {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{}_{name}", env!("CARGO_CRATE_NAME")));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        Dir(path)
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// A file of these bytes in the directory.
    pub fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.join(name);
        std::fs::write(&path, bytes).expect("writes");
        path
    }

    /// The names in the directory, hidden ones included, sorted.
    pub fn names(&self) -> Vec<String> {
        names(&self.0)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("a directory")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// One run of the command.
pub struct Ran {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

impl std::fmt::Display for Ran {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "exit {:?}\nstdout:\n{}\nstderr:\n{}",
            self.code, self.out, self.err
        )
    }
}

impl From<Output> for Ran {
    fn from(run: Output) -> Ran {
        Ran {
            code: run.status.code(),
            out: String::from_utf8_lossy(&run.stdout).into_owned(),
            err: String::from_utf8_lossy(&run.stderr).into_owned(),
        }
    }
}

pub fn astroframe() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_astroframe"));
    command.stdin(Stdio::null());
    command
}

/// The end of a pipe that nobody reads, as `| true` leaves it.
///
/// Dropping the other end is not enough on macOS, which cannot open a pipe that a new process does
/// not inherit: one that another test starts in between holds that end until it exits. So this
/// waits until a write fails.
fn unread() -> PipeWriter {
    let (reader, mut writer) = std::io::pipe().expect("a pipe");
    drop(reader);
    while writer.write(b" ").is_ok() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    writer
}

/// A run whose standard output nobody reads.
pub fn with_closed_stdout(mut command: Command) -> Ran {
    command.stdout(unread()).output().expect("runs").into()
}

/// A run whose standard error nobody reads.
pub fn with_closed_stderr(mut command: Command) -> Ran {
    command.stderr(unread()).output().expect("runs").into()
}

pub fn ramp() -> Vec<u16> {
    (0..12).map(|i| i * 1000).collect()
}

/// A 4 by 3 `U16` FITS frame under the unsigned convention.
pub fn fits_u16() -> Vec<u8> {
    let stored: Vec<i16> = ramp().iter().map(|v| (v ^ 0x8000) as i16).collect();
    file(&[Hdu::primary()
        .image_2d(16, 4, 3)
        .unsigned_convention(16)
        .data_i16(&stored)])
}

/// A `U16` primary and a float extension.
pub fn fits_two_images() -> Vec<u8> {
    let stored: Vec<i16> = ramp().iter().map(|v| (v ^ 0x8000) as i16).collect();
    file(&[
        Hdu::primary()
            .image_2d(16, 4, 3)
            .unsigned_convention(16)
            .card("EXTEND", "T")
            .data_i16(&stored),
        Hdu::extension("IMAGE")
            .image_2d(-32, 4, 3)
            .card("PCOUNT", "0")
            .card("GCOUNT", "1")
            .data_f32(&[0.25; 12]),
    ])
}

/// A 4 by 3 `U16` XISF frame with the children given.
pub fn xisf_u16(children: &str, blocks: &[PropertyBlock]) -> Vec<u8> {
    Unit::new()
        .image_with_children(
            r#"geometry="4:3:1" sampleFormat="UInt16""#,
            children,
            le_u16(&ramp()),
            blocks,
        )
        .build()
}

pub const OBJECT: &str =
    r#"<Property id="Observation:Object:Name" type="String" value="a nebula"/>"#;

/// A path as the command prints it. On Windows a canonical path starts with `\\?\`, which is
/// left out.
pub fn shown(path: &Path) -> String {
    let text = path.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(ordinary) => ordinary.to_owned(),
        None => text,
    }
}
