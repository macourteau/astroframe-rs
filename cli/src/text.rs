//! Text that came from a frame, or names one, made fit to print.

use std::fmt::{Display, Formatter, Result, Write};
use std::path::Path;

/// `path` as a user writes it, with its control characters escaped: whoever made a file chose its
/// name too.
pub fn path(path: &Path) -> Escaped<String> {
    let text = path.display().to_string();
    #[cfg(windows)]
    let text = ordinary(&text).into_owned();
    Escaped(text)
}

/// The ordinary form of the verbatim path that canonicalizing gives on Windows. A path with no
/// ordinary form stays as it is.
#[cfg(any(windows, test))]
fn ordinary(path: &str) -> std::borrow::Cow<'_, str> {
    match path.strip_prefix(r"\\?\") {
        Some(rest) if rest.starts_with(r"UNC\") => format!(r"\\{}", &rest[4..]).into(),
        Some(rest) if rest.as_bytes().get(1..3) == Some(br":\") => rest.into(),
        _ => path.into(),
    }
}

/// `T`'s text with its control characters escaped, so that no file can drive the terminal, or
/// start a line of its own in a report.
pub struct Escaped<T>(pub T);

impl<T: Display> Display for Escaped<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        write!(Escaper(f), "{}", self.0)
    }
}

struct Escaper<'a, 'b>(&'a mut Formatter<'b>);

impl Write for Escaper<'_, '_> {
    fn write_str(&mut self, text: &str) -> Result {
        for c in text.chars() {
            if c.is_control() {
                write!(self.0, "{}", c.escape_default())?;
            } else {
                self.0.write_char(c)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verbatim_path_is_shown_in_its_ordinary_form() {
        // The drive is put in, because CI refuses a Windows path in the source.
        let drive = |path: &str| path.replace("DRIVE", "C:");
        assert_eq!(
            ordinary(&drive(r"\\?\DRIVE\a\b.fits")),
            drive(r"DRIVE\a\b.fits")
        );
        assert_eq!(
            ordinary(r"\\?\UNC\host\share\b.fits"),
            r"\\host\share\b.fits"
        );
        for same in [
            r"DRIVE\a",
            r"\\host\share",
            r"\\?\Volume{0}\a",
            r"\\?\DRIVE",
            r"a\b",
            "/a/é",
        ] {
            let same = drive(same);
            assert_eq!(ordinary(&same), same);
        }
        assert_eq!(path(Path::new("a\u{1b}b")).to_string(), r"a\u{1b}b");
    }

    #[test]
    fn control_characters_are_escaped_and_nothing_else_is() {
        let hostile = "a\u{1b}[2J\r\n\tb\u{7f}\u{9b}31m";
        assert_eq!(
            Escaped(hostile).to_string(),
            r"a\u{1b}[2J\r\n\tb\u{7f}\u{9b}31m"
        );
        let plain = r#"a\b "é" 漢字 'x'"#;
        assert_eq!(Escaped(plain).to_string(), plain);
    }
}
