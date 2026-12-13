//! Sinks for the writer's tests: one that records every call made on it, one that fails after
//! accepting a number of bytes, and one whose `write` accepts nothing.

#![allow(dead_code)] // each integration test binary uses a different subset

use std::cell::RefCell;
use std::io::{self, Seek, SeekFrom, Write};
use std::rc::Rc;

/// One call a [`Recording`] sink saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    Write(usize),
    Flush,
    Seek(SeekFrom),
}

/// What a [`Recording`] sink holds and has seen, shared with the test that made it.
#[derive(Debug, Default)]
pub struct Log {
    pub bytes: Vec<u8>,
    pub position: usize,
    pub calls: Vec<Call>,
}

/// A `Write + Seek` sink over a byte vector that records every call made on it, in order, in a
/// [`Log`] the test keeps a handle to while a writer owns the sink. `stream_position` is
/// `Seek`'s provided method, so it is recorded as the seek it makes.
#[derive(Debug, Clone)]
pub struct Recording(pub Rc<RefCell<Log>>);

impl Recording {
    pub fn new() -> (Recording, Rc<RefCell<Log>>) {
        Recording::holding(Vec::new(), 0)
    }

    /// A sink already holding `bytes`, positioned at `position`.
    pub fn holding(bytes: Vec<u8>, position: usize) -> (Recording, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log {
            bytes,
            position,
            calls: Vec::new(),
        }));
        (Recording(Rc::clone(&log)), log)
    }
}

impl Write for Recording {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut log = self.0.borrow_mut();
        log.calls.push(Call::Write(buf.len()));
        let end = log.position + buf.len();
        if log.bytes.len() < end {
            log.bytes.resize(end, 0);
        }
        let at = log.position;
        log.bytes[at..end].copy_from_slice(buf);
        log.position = end;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().calls.push(Call::Flush);
        Ok(())
    }
}

impl Seek for Recording {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let mut log = self.0.borrow_mut();
        log.calls.push(Call::Seek(to));
        let position = match to {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(n) => log.position as i64 + n,
            SeekFrom::End(n) => log.bytes.len() as i64 + n,
        };
        log.position = usize::try_from(position).map_err(io::Error::other)?;
        Ok(log.position as u64)
    }
}

/// A sink that accepts `left` bytes and then fails every `write`, and every seek but the one
/// `stream_position` makes.
#[derive(Debug)]
pub struct Failing {
    pub bytes: Vec<u8>,
    pub left: usize,
}

impl Failing {
    pub fn after(left: usize) -> Failing {
        Failing {
            bytes: Vec::new(),
            left,
        }
    }

    fn broken() -> io::Error {
        io::Error::new(io::ErrorKind::BrokenPipe, "the test sink is full")
    }
}

impl Write for Failing {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(Failing::broken());
        }
        let n = buf.len().min(self.left);
        self.left -= n;
        self.bytes.extend_from_slice(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for Failing {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match (to, self.left) {
            (SeekFrom::Current(0), _) => Ok(self.bytes.len() as u64),
            (_, 0) => Err(Failing::broken()),
            _ => Ok(self.bytes.len() as u64),
        }
    }
}

/// A sink whose `write` reports that it accepted nothing.
#[derive(Debug, Default)]
pub struct Stalled;

impl Write for Stalled {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Ok(0)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A seekable sink over a byte vector that accepts `left` bytes and then fails every `write`.
/// Unlike [`Failing`] it seeks for real, and every seek succeeds, so a write it accepts after a
/// seek lands where the seek put it.
#[derive(Debug)]
pub struct FailingCursor {
    pub cursor: io::Cursor<Vec<u8>>,
    pub left: usize,
}

impl FailingCursor {
    pub fn after(left: usize) -> FailingCursor {
        FailingCursor {
            cursor: io::Cursor::new(Vec::new()),
            left,
        }
    }
}

impl Write for FailingCursor {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(Failing::broken());
        }
        let n = buf.len().min(self.left);
        self.left -= n;
        self.cursor.write(&buf[..n])
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for FailingCursor {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.cursor.seek(to)
    }
}

/// A sink that accepts every seek and then writes at its end, as a file opened in append mode
/// does.
#[derive(Debug, Default)]
pub struct Appending {
    pub bytes: Vec<u8>,
    pub position: u64,
}

impl Write for Appending {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        self.position = self.bytes.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for Appending {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(n) => self.position as i64 + n,
            SeekFrom::End(n) => self.bytes.len() as i64 + n,
        };
        self.position = u64::try_from(position).map_err(io::Error::other)?;
        Ok(self.position)
    }
}
