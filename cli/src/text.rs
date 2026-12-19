//! Text that came from a frame, made safe to print.

use std::fmt::{Display, Formatter, Result, Write};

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
    fn control_characters_are_escaped_and_nothing_else_is() {
        let hostile = "a\u{1b}[2J\r\n\tb\u{7f}\u{9b}31m";
        assert_eq!(
            Escaped(hostile).to_string(),
            r"a\u{1b}[2J\r\n\tb\u{7f}\u{9b}31m"
        );
        let plain = r#"C:\frames "é" 漢字 'x'"#;
        assert_eq!(Escaped(plain).to_string(), plain);
    }
}
