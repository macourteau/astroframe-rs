//! FITS, in the directions this build compiles.
//!
//! Structure, card layout, the data-unit size formula and the value grammar are in FITS
//! Standard 4.0. What lives here is what the standard leaves open.

#[cfg(feature = "read")]
pub(crate) mod cards;
#[cfg(feature = "read")]
pub(crate) mod decoder;
#[cfg(feature = "write")]
pub(crate) mod encode;
#[cfg(feature = "read")]
pub(crate) mod hdu;

#[cfg(feature = "read")]
pub(crate) use decoder::Decoder;
