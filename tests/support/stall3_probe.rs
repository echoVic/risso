// Temporary phase probe for the queued-turn stall investigation.
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub(super) const TRACE_ENV: &str = "RISSO_STALL3_TRACE";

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

pub(super) fn unix_micros() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros()
}

pub(super) fn write_mark(trace: &File, source: &str, event: std::fmt::Arguments<'_>) {
    write_mark_at(trace, unix_micros(), source, event);
}

pub(super) fn write_mark_at(
    mut trace: &File,
    timestamp: u128,
    source: &str,
    event: std::fmt::Arguments<'_>,
) {
    // Build one record before appending so marks from different processes and
    // threads do not interleave within a line.
    let line = format!("{timestamp} pid={} {source} {event}\n", std::process::id());
    let _ = trace.write_all(line.as_bytes());
}

#[allow(dead_code)]
pub(super) struct Span<'a> {
    trace: &'a File,
    source: &'static str,
    phase: &'static str,
    started: Instant,
    stats: Option<ThreadStats>,
}

#[allow(dead_code)]
impl Span<'static> {
    pub(super) fn begin(source: &'static str, phase: &'static str) -> Option<Self> {
        enabled_trace().map(|trace| Self::start(trace, source, phase))
    }
}

#[allow(dead_code)]
impl<'a> Span<'a> {
    pub(super) fn start(trace: &'a File, source: &'static str, phase: &'static str) -> Self {
        let stats = ThreadStats::read();
        let tid = stats.as_ref().map_or(0, |stats| stats.tid);
        write_mark(trace, source, format_args!("{phase}.begin tid={tid}"));
        Self {
            trace,
            source,
            phase,
            started: Instant::now(),
            stats,
        }
    }

    pub(super) fn note(&self, event: &str) {
        let tid = self.stats.as_ref().map_or(0, |stats| stats.tid);
        let phase = self.phase;
        write_mark(
            self.trace,
            self.source,
            format_args!("{phase}.{event} tid={tid}"),
        );
    }
}

impl Drop for Span<'_> {
    fn drop(&mut self) {
        let wall_us = self.started.elapsed().as_micros();
        let phase = self.phase;
        if let (Some(before), Some(after)) = (&self.stats, ThreadStats::read())
            && before.tid == after.tid
        {
            write_mark(
                self.trace,
                self.source,
                format_args!(
                    "{phase}.end tid={} wall_us={wall_us} cpu_us={} ready_us={} slices={}",
                    after.tid,
                    after.cpu_ns.saturating_sub(before.cpu_ns) / 1_000,
                    after.ready_ns.saturating_sub(before.ready_ns) / 1_000,
                    after.slices.saturating_sub(before.slices),
                ),
            );
        } else {
            write_mark(
                self.trace,
                self.source,
                format_args!("{phase}.end wall_us={wall_us} schedstat=unavailable"),
            );
        }
    }
}

struct ThreadStats {
    tid: u32,
    cpu_ns: u64,
    ready_ns: u64,
    slices: u64,
}

impl ThreadStats {
    fn read() -> Option<Self> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        thread_local! {
            static TID: Option<u32> = std::fs::read_link("/proc/thread-self").ok()
                .and_then(|path| path.file_name()?.to_str()?.parse().ok());
        }
        let tid = TID.with(|tid| *tid)?;
        let schedstat = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
        let mut fields = schedstat.split_whitespace();
        Some(Self {
            tid,
            cpu_ns: fields.next()?.parse().ok()?,
            ready_ns: fields.next()?.parse().ok()?,
            slices: fields.next()?.parse().ok()?,
        })
    }
}

#[allow(dead_code)]
pub(super) fn label(prompt: &str) -> &'static str {
    match prompt.trim() {
        "pty resume seed" => "seed",
        "mock_stream_release_marker release" => "held-prompt",
        "mock_stream_delay_ms 3000" => "slow-prompt",
        "A held" => "held-A",
        "B typed" => "typed-B",
        "mock_history_echo" => "history-echo",
        source if source.starts_with("[user]\n") => "memory-source",
        _ => "other",
    }
}
