//! The files under `tests/common/` the write oracles grade with, compiled here as they are in
//! the test crate: criterion 27's check, the comparison rules it diffs with, the Appendix A
//! classifier and the independent XML parse. They are gated on the library's features, which
//! this crate's own features forward.

#![allow(dead_code)] // each oracle uses a different subset

#[path = "../../tests/common/agree.rs"]
pub mod agree;
#[path = "../../tests/common/appendix_a.rs"]
pub mod appendix_a;
#[path = "../../tests/common/roundtrip.rs"]
pub mod roundtrip;
#[path = "../../tests/common/xml.rs"]
pub mod xml;
