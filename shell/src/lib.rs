//! The parts that touch Windows. A file whose ending is changed by hand becomes what its new ending says.

pub mod decide;
#[allow(unsafe_code)]
pub mod dialog;
#[allow(unsafe_code)]
pub mod edge;
pub mod keeper;
pub mod places;
pub mod slips;
pub mod startup;
pub mod store;
#[allow(unsafe_code)]
mod windows;
