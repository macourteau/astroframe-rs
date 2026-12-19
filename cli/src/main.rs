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
    match asked.print().map_err(streams::Unwritable::from) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_argument_definitions_are_consistent() {
        Cli::command().debug_assert();
    }
}
