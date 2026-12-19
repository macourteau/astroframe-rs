//! The C ABI over `astroframe`. `include/astroframe.h` is generated from this source, and opens
//! with the rules below, which are also the safety contract of every function here.
//!
#![doc = include_str!("../RULES.md")]
#![allow(non_camel_case_types)]
// The contract is one for the crate, stated above, rather than a section on each function.
#![allow(clippy::missing_safety_doc)]

pub mod document;
pub mod read;
pub mod types;
pub mod write;
