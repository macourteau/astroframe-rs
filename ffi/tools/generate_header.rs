//! Writes `include/astroframe.h`, and keeps `include/abi-history.txt` in step with it.
//!
//! The history has one line per set of declarations there has been: the `AF_ABI_VERSION` they
//! were given and a fingerprint of them. Declarations that changed without a higher version are
//! refused unless `--compatible` states that no compiled caller can notice, and the line that
//! adds is the record of that statement. `--check` writes nothing and fails when either file is
//! out of date.

use std::path::Path;
use std::process::ExitCode;

use astroframe_ffi::types::AF_ABI_VERSION;

fn main() -> ExitCode {
    let has = |flag: &str| std::env::args().any(|a| a == flag);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut config =
        cbindgen::Config::from_file(root.join("cbindgen.toml")).expect("cbindgen.toml");
    let rules = std::fs::read_to_string(root.join("RULES.md")).expect("RULES.md");
    let rules: Vec<_> = rules
        .lines()
        .map(|l| format!("// {l}").trim_end().to_owned())
        .collect();
    config.header = Some(rules.join("\n"));
    let bindings = cbindgen::Builder::new()
        .with_config(config)
        .with_src(root.join("src/lib.rs"))
        .generate()
        .expect("generate the header");
    let mut header = Vec::new();
    bindings.write(&mut header);
    let header = String::from_utf8(header).expect("a UTF-8 header");

    let header_path = root.join("include/astroframe.h");
    let history_path = root.join("include/abi-history.txt");
    // A checkout may have translated the line ends.
    let read = |path| {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .replace("\r\n", "\n")
    };
    let mut history = read(&history_path);
    let line = format!("{AF_ABI_VERSION} {:016x}", fingerprint(&header));
    let last = history.lines().last().unwrap_or_default().to_owned();

    if has("--check") {
        if read(&header_path) == header && last == line {
            return ExitCode::SUCCESS;
        }
        eprintln!("the header or its history is out of date: run the generate_header example");
        return ExitCode::FAILURE;
    }
    if last != line {
        // A missing history stops here too: starting over would reuse version numbers.
        let last_version = last.split(' ').next().and_then(|v| v.parse::<u32>().ok());
        let last_version = last_version.expect("include/abi-history.txt ends with a version");
        let compatible = AF_ABI_VERSION == last_version && has("--compatible");
        if AF_ABI_VERSION <= last_version && !compatible {
            eprintln!(
                "the declarations changed: raise AF_ABI_VERSION above {last_version}, or keep it \
                 and pass --compatible if a caller compiled against the old header cannot notice"
            );
            return ExitCode::FAILURE;
        }
        history.push_str(&line);
        history.push('\n');
        std::fs::write(&history_path, history).expect("write the history");
    }
    std::fs::write(&header_path, header).expect("write the header");
    ExitCode::SUCCESS
}

/// FNV-1a over the header's words, so that `//` comments and indentation do not count. Written out
/// because the value is committed, and `std`'s hasher may change between Rust releases.
fn fingerprint(header: &str) -> u64 {
    header
        .lines()
        .map(|line| line.split("//").next().unwrap_or_default())
        .flat_map(str::split_whitespace)
        .flat_map(|token| token.bytes().chain(*b" "))
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}
