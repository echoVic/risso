mod cli;

fn main() {
    stall2_probe::mark("cli", format_args!("main.enter"));
    #[cfg(windows)]
    orca_runtime::command::clear_current_process_std_handle_inheritance();

    // Dropped by hand: `process::exit` runs no destructors, and the console
    // outlives this process.
    let console = orca_runtime::command::Utf8ConsoleOutput::enter();
    let code = cli::run();
    drop(console);
    std::process::exit(code);
}

#[path = "../tests/support/stall2_probe.rs"]
mod stall2_probe;
