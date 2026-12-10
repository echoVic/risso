// Temporary phase probe for the queued-turn stall investigation.
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) const TRACE_ENV: &str = "RISSO_STALL2_TRACE";

pub(super) fn enabled_trace() -> Option<&'static File> {
    static TRACE: OnceLock<Option<File>> = OnceLock::new();
    TRACE
        .get_or_init(|| {
            let path = std::env::var_os(TRACE_ENV)?;
            OpenOptions::new().append(true).open(path).ok()
        })
        .as_ref()
}

#[allow(dead_code)]
pub(super) fn mark(source: &str, event: std::fmt::Arguments<'_>) {
    if let Some(trace) = enabled_trace() {
        write_mark(trace, source, event);
    }
}

pub(super) fn write_mark(mut trace: &File, source: &str, event: std::fmt::Arguments<'_>) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    // Build one record before appending so marks from different processes and
    // threads do not interleave within a line.
    let line = format!("{timestamp} pid={} {source} {event}\n", std::process::id());
    let _ = trace.write_all(line.as_bytes());
}

#[allow(dead_code)]
pub(super) fn label(prompt: &str) -> &'static str {
    match prompt.trim() {
        "pty resume seed" => "seed",
        "mock_stream_delay_ms 3000" => "slow-prompt",
        "A held" => "held-A",
        "B typed" => "typed-B",
        "mock_history_echo" => "history-echo",
        source if source.starts_with("[user]\n") => "memory-source",
        _ => "other",
    }
}
