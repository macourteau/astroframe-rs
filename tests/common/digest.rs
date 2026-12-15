//! An independent digest of a stored XISF block: the hash crates called directly, with nothing
//! of `src/xisf/` involved, so a written `checksum` attribute is graded against a value this
//! file computes. It needs no reader, so the lanes without `read` grade a writer's digests too.

/// Lowercase Base16, which is the only spelling §10.5 admits for a digest.
fn hex(input: &[u8]) -> String {
    use std::fmt::Write as _;
    input.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A `checksum` attribute value over the **stored** bytes — compressed ones when the block is
/// compressed (§10.6.2).
pub fn checksum_attr(algorithm: &str, stored: &[u8]) -> String {
    use sha1::Digest as _;
    let digest = match algorithm {
        "sha-1" | "sha1" => sha1::Sha1::digest(stored).to_vec(),
        "sha-256" | "sha256" => sha2::Sha256::digest(stored).to_vec(),
        "sha-512" | "sha512" => sha2::Sha512::digest(stored).to_vec(),
        "sha3-256" => sha3::Sha3_256::digest(stored).to_vec(),
        "sha3-512" => sha3::Sha3_512::digest(stored).to_vec(),
        other => panic!("unknown checksum algorithm {other}"),
    };
    format!(r#"checksum="{algorithm}:{}""#, hex(&digest))
}
