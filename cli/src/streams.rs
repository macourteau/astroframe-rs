//! The two standard streams. Every write goes through here, because `println!` and `eprintln!`
//! panic when nobody reads the other end of a pipe.

use std::fmt::{Arguments, Display, Formatter};
use std::io::{self, BufWriter, StdoutLock, Write};

/// Standard output cannot be written, so the run stops: nobody would see the rest of it.
#[derive(Debug)]
pub struct Unwritable(io::Error);

impl From<io::Error> for Unwritable {
    fn from(error: io::Error) -> Unwritable {
        Unwritable(error)
    }
}

impl Display for Unwritable {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "standard output: {}", self.0)
    }
}

/// Print a line to standard output.
pub fn out(line: Arguments<'_>) -> Result<(), Unwritable> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{line}")?;
    Ok(stdout.flush()?)
}

/// Standard output, for a report of many writes. Flush it wherever a failure should stop the run.
pub fn buffered() -> BufWriter<StdoutLock<'static>> {
    BufWriter::new(io::stdout().lock())
}

/// Print a line to standard error. There is nowhere left to say that it failed, and the exit
/// status still says how the run ended.
pub fn err(line: Arguments<'_>) {
    let _ = writeln!(io::stderr(), "{line}");
}
