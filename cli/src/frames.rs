//! The FRAME arguments that every subcommand takes.

use std::path::PathBuf;

/// The files the FRAME arguments name, with wildcards expanded on Windows, or what is wrong with
/// the command line. Elsewhere the shell has expanded them, and a name may hold a `*`.
pub fn resolve(frames: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    if frames.iter().any(|f| f.as_os_str() == "-") {
        return Err("standard input is not accepted: name a file".to_owned());
    }
    #[cfg(windows)]
    let frames = expand(frames)?;
    if let Some(frame) = frames.iter().find(|f| !f.is_file()) {
        return Err(format!("{}: not a file", frame.display()));
    }
    Ok(frames)
}

/// Each argument that holds a `*` or a `?`, replaced by the paths it matches in alphabetical
/// order, whatever their case. One that matches nothing stays as it is, as in a Unix shell.
///
/// Neither character can be in a Windows file name, so quoting an argument does not turn this
/// off: a pattern under a directory with a space in its name has to be quoted. Brackets can be in
/// a name, so they stand for themselves.
#[cfg(any(windows, test))]
fn expand(frames: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    let options = glob::MatchOptions {
        case_sensitive: false,
        ..Default::default()
    };
    let mut expanded = Vec::new();
    for frame in frames {
        let Some(text) = frame.to_str().filter(|t| t.contains(['*', '?'])) else {
            expanded.push(frame);
            continue;
        };
        let mut pattern = String::new();
        for c in text.chars() {
            match c {
                '[' | ']' => pattern.extend(['[', c, ']']),
                _ => pattern.push(c),
            }
        }
        let paths = glob::glob_with(&pattern, options).map_err(|e| format!("{text}: {e}"))?;
        let before = expanded.len();
        for path in paths {
            expanded.push(path.map_err(|e| format!("{text}: {e}"))?);
        }
        if expanded.len() == before {
            expanded.push(frame);
        }
    }
    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory holding empty files of these names.
    fn dir(name: &str, files: &[&str]) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("astroframe-cli-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        for file in files {
            std::fs::write(dir.join(file), b"").expect("writes");
        }
        dir
    }

    #[test]
    fn a_pattern_becomes_its_matches_and_everything_else_stays() {
        let dir = dir(
            "expand",
            &["b.fits", "a.FITS", "c1.fit", "a[1].xisf", "a1.xisf"],
        );
        let expanded = |names: &[&str]| -> Vec<String> {
            expand(names.iter().map(|n| dir.join(n)).collect())
                .expect("expands")
                .iter()
                .map(|p| p.strip_prefix(&dir).expect("inside").display().to_string())
                .collect()
        };
        assert_eq!(expanded(&["*.fits"]), ["a.FITS", "b.fits"]);
        assert_eq!(
            expanded(&["c?.fit", "*.fits"]),
            ["c1.fit", "a.FITS", "b.fits"]
        );
        assert_eq!(expanded(&["*.fts"]), ["*.fts"], "no match");
        assert_eq!(expanded(&["a[1].xisf"]), ["a[1].xisf"], "no wildcard");
        assert_eq!(
            expanded(&["a[1].x*"]),
            ["a[1].xisf"],
            "brackets are literal"
        );
        std::fs::remove_dir_all(&dir).expect("removes");
    }

    #[test]
    fn every_frame_is_a_file() {
        let dir = dir("resolve", &["a.fits"]);
        let frame = dir.join("a.fits");
        assert_eq!(resolve(vec![frame.clone()]), Ok(vec![frame.clone()]));
        assert!(
            resolve(vec![frame.clone(), dir.join("b.fits")]).is_err_and(|e| e.contains("b.fits"))
        );
        assert!(resolve(vec![frame, dir.clone()]).is_err_and(|e| e.ends_with("not a file")));
        std::fs::remove_dir_all(&dir).expect("removes");
    }
}
