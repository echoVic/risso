#![deny(deprecated)]

pub mod brand;
pub mod error;
pub mod fs;
pub mod host;
pub mod process;
pub mod shell;
pub mod terminal;

#[path = "../../../tests/support/stall2_probe.rs"]
mod stall2_probe;

pub use error::PlatformError;
