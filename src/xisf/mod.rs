//! XISF, in the directions this build compiles.
//!
//! Element layout, attribute lists, the scalar grammar of §8.3 and the block location syntax
//! of §10.3 are in the XISF 1.0 specification. What lives here is what it leaves open, what
//! this crate pins because a wrong guess is silent, and where it knowingly diverges.

#[cfg(feature = "read")]
pub(crate) mod attributes;
#[cfg(feature = "read")]
pub(crate) mod block;
#[cfg(feature = "read")]
pub(crate) mod cache;
#[cfg(feature = "read")]
pub(crate) mod codec;
#[cfg(feature = "write")]
pub(crate) mod compress;
#[cfg(feature = "read")]
pub(crate) mod decoder;
#[cfg(feature = "write")]
pub(crate) mod encode;
#[cfg(feature = "read")]
pub(crate) mod fetch;
#[cfg(feature = "read")]
pub(crate) mod image;
#[cfg(feature = "read")]
pub(crate) mod keywords;
// The §8.3 grammars serve either direction, so they carry no gate of their own.
pub(crate) mod scalars;
// Each direction calls the half of the lookups it needs, so with one direction off the other
// half is unused.
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
pub(crate) mod wire;
#[cfg(feature = "read")]
pub(crate) mod xml;

#[cfg(feature = "read")]
pub(crate) use decoder::Decoder;
