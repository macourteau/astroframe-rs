//! The `astroframe` command: FITS and XISF frames from the command line.
//!
//! Each subcommand is a module with its arguments and a `run`. What they share is here and in
//! [`frames`], [`streams`] and [`text`].

// They panic on a closed pipe; `streams` does not.
#![deny(clippy::print_stdout, clippy::print_stderr)]

mod convert;
mod frames;
#[cfg(test)]
mod generated;
mod info;
mod streams;
mod text;

use astroframe::{Document, Format, ImageSpec, Reader, SampleFormat, SampleSlice, WriteOptions};
use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};
use std::process::ExitCode;

/// Work with FITS and XISF astronomical image frames
#[derive(Parser)]
#[command(name = "astroframe", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Convert(convert::Args),
    Info(info::Args),
}

/// How a run over frames ended. A wrong command line is clap's error, with status 2.
enum Outcome {
    /// Every input was dealt with.
    Done,
    /// At least one input was skipped or declined.
    Skipped,
    /// The operating system failed, and the run stopped.
    Stopped,
}

impl Outcome {
    /// The outcome of a run so far and of what came next.
    fn then(self, next: Outcome) -> Outcome {
        match (self, next) {
            (Outcome::Stopped, _) | (_, Outcome::Stopped) => Outcome::Stopped,
            (Outcome::Skipped, _) | (_, Outcome::Skipped) => Outcome::Skipped,
            _ => Outcome::Done,
        }
    }
}

impl From<Outcome> for ExitCode {
    fn from(outcome: Outcome) -> ExitCode {
        ExitCode::from(match outcome {
            Outcome::Done => 0,
            Outcome::Skipped => 1,
            Outcome::Stopped => 3,
        })
    }
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) if error.use_stderr() => error.exit(),
        Err(asked) => return answer(&asked).into(),
    };
    let (name, ran) = match cli.command {
        Command::Convert(args) => ("convert", convert::run(args)),
        Command::Info(args) => ("info", info::run(args)),
    };
    ran.map_or_else(|message| wrong(name, message), ExitCode::from)
}

/// Print the help or the version that was asked for.
fn answer(asked: &clap::Error) -> Outcome {
    let printed = if asked.kind() == ErrorKind::DisplayVersion {
        streams::out(format_args!(
            "astroframe {} (library {})",
            env!("CARGO_PKG_VERSION"),
            library_version().as_deref().unwrap_or("unknown")
        ))
    } else {
        asked.print().map_err(Into::into)
    };
    match printed {
        Ok(()) => Outcome::Done,
        Err(error) => {
            streams::err(format_args!("{error}"));
            Outcome::Stopped
        }
    }
}

/// Report a wrong command line that the argument definitions let through, as clap does.
fn wrong(subcommand: &str, message: String) -> ! {
    let mut command = Cli::command();
    // Gives the subcommand its full name, for the usage line.
    command.build();
    command
        .find_subcommand_mut(subcommand)
        .expect("a subcommand that ran")
        .error(ErrorKind::ValueValidation, message)
        .exit()
}

/// The version of the library this command is linked with. The library has no item that says it,
/// but writes it in every XISF file, so one is written to memory and read back.
fn library_version() -> Option<String> {
    let document = Document::from(ImageSpec::new(1, 1, 1, SampleFormat::U8).ok()?);
    let plan = WriteOptions::new(Format::Xisf).plan(&document);
    let mut writer = plan.sequential(Vec::new()).ok()?;
    writer.write_image(SampleSlice::U8(&[0])).ok()?;
    let (file, _) = writer.finish().ok()?;
    let mut reader = Reader::sequential(file.as_slice()).ok()?;
    reader.next_image().ok()?;
    let header = reader.current_header().ok()?;
    let module = header
        .properties()
        .iter()
        .find(|p| p.id() == "XISF:CreatorModule")?;
    let version = module.value().as_str()?.strip_prefix("astroframe ")?;
    Some(version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_argument_definitions_are_consistent() {
        Cli::command().debug_assert();
    }
}
