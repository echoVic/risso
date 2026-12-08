mod cli;

fn main() {
    #[cfg(windows)]
    if let Err(error) = orca_platform::process::clear_current_process_std_handle_inheritance() {
        eprintln!("risso: failed to isolate standard handles: {error}");
        std::process::exit(1);
    }

    // Dropped by hand: `process::exit` runs no destructors, and the console
    // outlives this process.
    let console = orca_runtime::command::Utf8ConsoleOutput::enter();
    let code = cli::run();
    drop(console);
    std::process::exit(code);
}
