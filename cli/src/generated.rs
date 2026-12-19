//! The man pages in `man/` and the shell completions in `completions/`, which are generated from the
//! argument definitions and committed.
//!
//! They are files of the package, so that whoever builds the command from it, for a machine of
//! another kind included, installs them as they are. After a change to the definitions, write them
//! with
//!
//! ```sh
//! ASTROFRAME_GENERATE=1 cargo test --locked generated
//! ```
//!
//! Neither holds the version of the command, so raising it changes none of them.

use crate::Cli;
use clap::{Command, CommandFactory};
use clap_complete::Shell;
use clap_mangen::Man;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;

type Files = BTreeMap<String, Vec<u8>>;

/// A page for the command and one for each subcommand, by file name.
fn man_pages() -> Files {
    let mut command = Cli::command().disable_help_subcommand(true);
    // Gives each subcommand its full name.
    command.build();
    let mut pages = Files::new();
    for command in command.get_subcommands().chain([&command]) {
        let mut page = Vec::new();
        render(command, &mut page).expect("writes to memory");
        pages.insert(Man::new(command.clone()).get_filename(), page);
    }
    pages
}

/// `Man::render` with four differences: no version; a title line whose empty date is quoted, since
/// the next argument is otherwise read as the date; the usage line of `--help`, which says what
/// repeats; and the lines of the text after the options, which would run together under the title
/// `EXTRA`, kept as they are under their own.
fn render(command: &Command, page: &mut Vec<u8>) -> io::Result<()> {
    let usage = command.clone().render_usage().to_string();
    let usage = usage.strip_prefix("Usage: ").expect("a usage line");
    let man = Man::new(command.clone().override_usage(usage.to_owned()));
    let name = man.get_filename();
    let name = name.trim_end_matches(".1");
    writeln!(page, ".TH \"{name}\" 1 \"\" astroframe")?;
    man.render_name_section(page)?;
    man.render_synopsis_section(page)?;
    man.render_description_section(page)?;
    man.render_options_section(page)?;
    if command.has_subcommands() {
        man.render_subcommands_section(page)?;
    }
    if let Some(after) = command.get_after_help() {
        let after = after.to_string();
        let (title, lines) = after.split_once(":\n").expect("a title and its lines");
        writeln!(page, ".SH \"{}\"\n.nf\n{lines}\n.fi", title.to_uppercase())?;
    }
    Ok(())
}

/// A completion script for each shell, by the file name the shell looks for.
fn completions() -> Files {
    [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell]
        .map(|shell| {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "astroframe", &mut script);
            let name = match shell {
                Shell::Bash => "astroframe.bash",
                Shell::Zsh => "_astroframe",
                Shell::Fish => "astroframe.fish",
                _ => "_astroframe.ps1",
            };
            (name.to_owned(), script)
        })
        .into()
}

/// The files in a directory, by name.
fn committed(directory: &Path) -> Files {
    let entries = std::fs::read_dir(directory).expect("a directory of generated files");
    entries
        .map(|entry| {
            let entry = entry.expect("an entry");
            let name = entry.file_name().into_string().expect("a UTF-8 name");
            (name, std::fs::read(entry.path()).expect("reads"))
        })
        .collect()
}

#[test]
fn the_generated_files_match_the_argument_definitions() {
    for (name, files) in [("man", man_pages()), ("completions", completions())] {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
        if std::env::var_os("ASTROFRAME_GENERATE").is_some() {
            let _ = std::fs::remove_dir_all(&directory);
            std::fs::create_dir(&directory).expect("creates");
            for (file, content) in &files {
                std::fs::write(directory.join(file), content).expect("writes");
            }
        }
        // Not `assert_eq!`, which would print every byte.
        assert!(
            committed(&directory) == files,
            "{name}/ is out of date: ASTROFRAME_GENERATE=1 cargo test --locked generated"
        );
    }
}

#[test]
fn every_subcommand_has_a_page_with_its_exit_statuses() {
    let pages = man_pages();
    assert_eq!(
        pages.keys().collect::<Vec<_>>(),
        ["astroframe-convert.1", "astroframe-info.1", "astroframe.1"]
    );
    for subcommand in ["convert", "info"] {
        let page = String::from_utf8_lossy(&pages[&format!("astroframe-{subcommand}.1")]);
        assert!(
            page.contains("\n.SH \"EXIT STATUS\"\n.nf\n  0  every"),
            "{page}"
        );
    }
}
