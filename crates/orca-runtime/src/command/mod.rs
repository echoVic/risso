pub mod computer_use_driver;
pub mod config;
pub mod exec;
pub mod launch;
pub mod mcp;
pub mod migrate;
pub mod rewind;
pub mod trust;

#[cfg(windows)]
pub use orca_platform::process::clear_current_process_std_handle_inheritance;

/// Held by the binary for as long as it runs, so that the commands it starts
/// write text Orca can read.
pub use orca_platform::terminal::Utf8ConsoleOutput;
