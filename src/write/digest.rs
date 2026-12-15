//! The digests of an XISF block (§10.5, Table 9): one hasher per block, fed each
//! stored subblock as it is placed, so that a block is hashed once and never held to be.
//!
//! The one file that names a hash crate on the write side. A build without the `checksum`
//! feature has no hasher: its plans refuse a digest at step 2b, so none is ever asked for.

use super::Checksum;

/// A digest in progress over one block's stored bytes.
#[cfg(feature = "checksum")]
pub(crate) enum Hasher {
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
    Sha512(sha2::Sha512),
    Sha3_256(sha3::Sha3_256),
    Sha3_512(sha3::Sha3_512),
}

/// Without the `checksum` feature there is no hasher to build.
#[cfg(not(feature = "checksum"))]
pub(crate) enum Hasher {}

#[cfg(feature = "checksum")]
impl Hasher {
    /// A hasher of `algorithm`'s digest.
    pub(crate) fn new(algorithm: Checksum) -> Option<Hasher> {
        use sha1::Digest as _;
        Some(match algorithm {
            Checksum::Sha1 => Hasher::Sha1(sha1::Sha1::new()),
            Checksum::Sha256 => Hasher::Sha256(sha2::Sha256::new()),
            Checksum::Sha512 => Hasher::Sha512(sha2::Sha512::new()),
            Checksum::Sha3_256 => Hasher::Sha3_256(sha3::Sha3_256::new()),
            Checksum::Sha3_512 => Hasher::Sha3_512(sha3::Sha3_512::new()),
        })
    }

    /// The next bytes of the block.
    pub(crate) fn update(&mut self, bytes: &[u8]) {
        use sha1::Digest as _;
        match self {
            Hasher::Sha1(h) => h.update(bytes),
            Hasher::Sha256(h) => h.update(bytes),
            Hasher::Sha512(h) => h.update(bytes),
            Hasher::Sha3_256(h) => h.update(bytes),
            Hasher::Sha3_512(h) => h.update(bytes),
        }
    }

    /// The digest as lowercase Base16 (§10.5).
    pub(crate) fn finish(self) -> String {
        use sha1::Digest as _;
        match self {
            Hasher::Sha1(h) => hex(&h.finalize()),
            Hasher::Sha256(h) => hex(&h.finalize()),
            Hasher::Sha512(h) => hex(&h.finalize()),
            Hasher::Sha3_256(h) => hex(&h.finalize()),
            Hasher::Sha3_512(h) => hex(&h.finalize()),
        }
    }
}

#[cfg(not(feature = "checksum"))]
impl Hasher {
    /// No algorithm is built.
    pub(crate) fn new(_algorithm: Checksum) -> Option<Hasher> {
        None
    }

    pub(crate) fn update(&mut self, _bytes: &[u8]) {
        match *self {}
    }

    pub(crate) fn finish(self) -> String {
        match self {}
    }
}

#[cfg(feature = "checksum")]
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}
