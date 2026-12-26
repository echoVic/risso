//! The self-tests of `server_test_client.rs`. Only
//! `tests/session_server_contract.rs` declares this file, so a test binary that
//! includes the client (`tests/e2e`) does not compile and run them too.

use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::server_test_client::{
    CaptureBuffer, EventInbox, ReaderKind, ReaderReceiveError, RecentTranscript, ServerTestClient,
    read_stdout,
};

struct WouldBlockReader;

impl Read for WouldBlockReader {
    fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::WouldBlock))
    }
}

fn scripted_client(script: &str) -> ServerTestClient {
    let mut command = Command::new("sh");
    command
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    ServerTestClient::spawn(command, None).expect("spawn scripted server")
}

#[test]
fn missing_event_deadline_reports_recent_protocol_and_noise() {
    let mut client = scripted_client(
        "printf 'startup noise\\n{\"id\":\"turn\",\"event\":\"turn_started\"}\\n'; sleep 5",
    );
    // The lines are what the deadline has to report: have them before the
    // 500 ms start (a shell under a loaded parallel run had printed nothing
    // by then).
    client.expect_event("turn", "turn_started");
    client.set_event_timeout(Duration::from_millis(500));

    let started = Instant::now();
    let error = client
        .wait_for_event("turn", "permission_request")
        .expect_err("missing event must fail");

    assert!(started.elapsed() < Duration::from_secs(1), "{error}");
    let message = error.to_string();
    assert!(message.contains("timed out after"), "{message}");
    assert!(message.contains("startup noise"), "{message}");
    assert!(message.contains("turn_started"), "{message}");
}

#[test]
fn completed_turn_fails_impossible_permission_expectation_before_deadline() {
    let mut client = scripted_client(
        "printf '{\"id\":\"turn\",\"event\":\"tool_completed\",\"tool\":\"bash\",\"status\":\"failed\",\"error\":\"proxy start: Operation not permitted\"}\\n{\"id\":\"turn\",\"event\":\"turn_completed\",\"status\":\"success\"}\\n'; sleep 5",
    );
    client.set_event_timeout(Duration::from_secs(2));

    let started = Instant::now();
    let error = client
        .wait_for_event("turn", "permission_request")
        .expect_err("completed turn must make permission request impossible");

    assert!(started.elapsed() < Duration::from_millis(500), "{error}");
    let message = error.to_string();
    assert!(message.contains("completed the turn"), "{message}");
    assert!(message.contains("Operation not permitted"), "{message}");
}

#[test]
fn failed_sibling_tool_does_not_preclude_later_permission_request() {
    let mut client = scripted_client(
        "printf '{\"id\":\"turn\",\"event\":\"tool_completed\",\"tool\":\"first\",\"status\":\"failed\"}\\n{\"id\":\"turn\",\"event\":\"permission_request\",\"requestId\":\"permission-2\"}\\n'",
    );

    let permission = client.expect_event("turn", "permission_request");

    assert_eq!(permission["requestId"], "permission-2");
}

#[test]
fn cancellation_error_can_precede_cancelled_turn_completion() {
    let mut client = scripted_client(
        "printf '{\"id\":\"turn\",\"event\":\"error\",\"message\":\"turn cancelled\"}\\n{\"id\":\"turn\",\"event\":\"turn_completed\",\"status\":\"cancelled\"}\\n'",
    );

    let completed = client.expect_event("turn", "turn_completed");

    assert_eq!(completed["status"], "cancelled");
}

#[test]
fn matching_error_makes_nonterminal_expectation_impossible() {
    let mut client = scripted_client(
        "printf '{\"id\":\"read\",\"event\":\"error\",\"message\":\"unknown thread\"}\\n'; sleep 5",
    );

    let error = client
        .wait_for_event("read", "thread_read")
        .expect_err("matching error must fail immediately");

    assert!(error.to_string().contains("unknown thread"), "{error}");
}

#[test]
fn request_error_before_turn_start_fails_fast() {
    let mut client = scripted_client(
        "printf '{\"id\":\"turn\",\"event\":\"error\",\"message\":\"unknown thread\"}\\n'; sleep 5",
    );
    client.set_event_timeout(Duration::from_secs(2));

    let started = Instant::now();
    let error = client
        .wait_for_event("turn", "turn_started")
        .expect_err("request error must preclude turn start");

    assert!(started.elapsed() < Duration::from_millis(500), "{error}");
    assert!(error.to_string().contains("unknown thread"), "{error}");
}

#[test]
fn typed_event_drain_fails_fast_on_matching_error() {
    let mut client = scripted_client(
        "printf '{\"id\":\"read\",\"event\":\"error\",\"message\":\"unknown thread\"}\\n'; sleep 5",
    );

    let error = client
        .try_drain_events_until_protocol_event("read", "thread_read", false)
        .expect_err("typed drain must preserve matching-error semantics");

    assert!(error.to_string().contains("unknown thread"), "{error}");
}

#[test]
fn nonfatal_turn_error_does_not_preclude_turn_completion() {
    let mut client = scripted_client(
        "printf '{\"id\":\"turn\",\"event\":\"error\",\"message\":\"session_start hook failed: boom\"}\\n{\"id\":\"turn\",\"event\":\"turn_completed\",\"status\":\"success\"}\\n'",
    );

    let completed = client.expect_event("turn", "turn_completed");

    assert_eq!(completed["status"], "success");
}

#[test]
fn deferred_turn_warning_does_not_preclude_completion() {
    let mut client = scripted_client(
        "printf '{\"id\":\"turn\",\"event\":\"error\",\"message\":\"plan warning\"}\\n{\"id\":\"other\",\"event\":\"done\"}\\n{\"id\":\"turn\",\"event\":\"turn_completed\",\"status\":\"success\"}\\n'",
    );

    assert_eq!(client.expect_event("other", "done")["id"], "other");
    assert_eq!(
        client.expect_event("turn", "turn_completed")["status"],
        "success"
    );
}

#[test]
fn turn_completion_does_not_preclude_late_item_cleanup() {
    let mut client = scripted_client(
        "printf '{\"id\":\"turn\",\"event\":\"turn_completed\",\"status\":\"cancelled\"}\\n{\"id\":\"turn\",\"event\":\"item_completed\",\"item\":{\"id\":\"reasoning-1\"}}\\n'",
    );

    let item = client.expect_event("turn", "item_completed");

    assert_eq!(item["item"]["id"], "reasoning-1");
}

#[test]
fn terminal_predicate_mismatch_fails_before_deadline() {
    let mut client = scripted_client(
        "printf '{\"id\":\"turn\",\"event\":\"turn_completed\",\"status\":\"failed\"}\\n'; sleep 5",
    );
    client.set_event_timeout(Duration::from_secs(10));

    let started = Instant::now();
    let error = client
        .wait_for_event_matching("turn", "turn_completed", |event| {
            event["status"] == "success"
        })
        .expect_err("terminal predicate mismatch must be impossible");

    // Long before the script ends its output, 5 s after it starts, and the
    // deadline: a shell slow to start on a loaded Windows runner is not
    // the wait this is about.
    assert!(started.elapsed() < Duration::from_secs(4), "{error}");
    assert!(error.to_string().contains("did not satisfy"), "{error}");
}

#[test]
fn exit_timeout_reports_recent_protocol_transcript() {
    let mut client = scripted_client(
        "trap '' TERM; printf '{\"id\":\"turn\",\"event\":\"turn_started\"}\\n'; while :; do sleep 1; done",
    );
    // The line is what the timeout has to report, and once it is out the
    // shell ignores TERM: a shell that had not got that far in 50 ms (as
    // under a loaded parallel run) died of the TERM with nothing to report.
    client.expect_event("turn", "turn_started");

    let error = client
        .wait_with_output_timeout(Duration::from_millis(50))
        .expect_err("stubborn server must time out");

    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(error.to_string().contains("turn_started"), "{error}");
}

#[test]
fn sticky_reader_failure_precludes_an_already_queued_match() {
    let mut client = scripted_client("sleep 5");
    client.inbox.push_line(
        b"{\"id\":\"turn\",\"event\":\"turn_completed\",\"status\":\"success\"}\n".to_vec(),
    );
    client.inbox.fail("synthetic reader overflow");

    let error = client
        .wait_for_event("turn", "turn_completed")
        .expect_err("reader failure must remain sticky");

    assert!(error.to_string().contains("synthetic reader overflow"));
}

#[test]
fn reader_failure_wakes_an_active_event_wait() {
    let mut client = scripted_client("sleep 5");
    client.set_event_timeout(Duration::from_secs(2));
    let inbox = Arc::clone(&client.inbox);
    let notifier = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        inbox.fail("synthetic stderr overflow");
    });

    let started = Instant::now();
    let error = client
        .wait_for_event("turn", "turn_completed")
        .expect_err("reader failure must wake the waiter");
    notifier.join().expect("failure notifier");

    assert!(started.elapsed() < Duration::from_millis(500), "{error}");
    assert!(error.to_string().contains("synthetic stderr overflow"));
}

#[test]
fn stdout_reader_stop_is_a_clean_terminal() {
    let inbox = Arc::new(EventInbox::default());
    let transcript = Arc::new(Mutex::new(RecentTranscript::default()));
    let capture = Arc::new(Mutex::new(CaptureBuffer::default()));
    let stop = Arc::new(AtomicBool::new(true));
    let (done_tx, done_rx) = mpsc::channel();

    read_stdout(
        WouldBlockReader,
        Arc::clone(&inbox),
        transcript,
        capture,
        stop,
        done_tx,
    );

    assert_eq!(
        done_rx.recv_timeout(Duration::from_millis(50)),
        Ok(ReaderKind::Stdout)
    );
    assert!(inbox.failure_message().is_none());
    assert!(matches!(
        inbox.recv_timeout(Duration::ZERO),
        Err(ReaderReceiveError::Eof)
    ));
}

#[test]
fn unmatched_events_remain_available_for_later_expectations() {
    let mut client = scripted_client(
        "printf '{\"id\":\"second\",\"event\":\"done\"}\\n{\"id\":\"first\",\"event\":\"done\"}\\n'",
    );

    assert_eq!(client.expect_event("first", "done")["id"], "first");
    assert_eq!(client.expect_event("second", "done")["id"], "second");
}

#[test]
fn shutdown_is_idempotent_after_graceful_stdin_close() {
    let mut client = scripted_client("cat >/dev/null");

    let first = client.shutdown().expect("first shutdown");
    let second = client.shutdown().expect("second shutdown");

    assert!(first.success(), "{first}");
    assert_eq!(second, first);
}

#[test]
#[cfg(unix)]
fn drop_forcibly_reaps_an_uncooperative_process_group() {
    let mut client = scripted_client(
        "trap '' TERM; (trap '' TERM; while :; do sleep 1; done) & child=$!; printf '{\"id\":\"ready\",\"event\":\"ready\",\"childPid\":%s}\\n' \"$child\"; while :; do sleep 1; done",
    );
    let parent_pid = client.id();
    let ready = client.expect_event("ready", "ready");
    let child_pid = ready["childPid"].as_u64().expect("child pid") as u32;

    let started = Instant::now();
    drop(client);

    assert!(started.elapsed() < Duration::from_secs(3));
    assert_process_gone(parent_pid);
    assert_process_gone(child_pid);
}

#[test]
#[cfg(unix)]
fn drop_reaps_descendant_after_leader_exits_with_inherited_pipes() {
    let mut client = scripted_client(
        "(trap '' TERM; while :; do sleep 1; done) & child=$!; printf '{\"id\":\"ready\",\"event\":\"ready\",\"childPid\":%s}\\n' \"$child\"",
    );
    let parent_pid = client.id();
    let ready = client.expect_event("ready", "ready");
    let child_pid = ready["childPid"].as_u64().expect("child pid") as u32;
    assert!(
        client
            .wait_for_leader_exit(Duration::from_secs(1))
            .expect("observe leader exit without reaping")
    );

    drop(client);

    assert_process_gone(parent_pid);
    assert_process_gone(child_pid);
}

#[test]
#[cfg(unix)]
fn explicit_shutdown_succeeds_after_stopping_inherited_pipe_reader() {
    let mut client = scripted_client(
        "(trap '' TERM; while :; do sleep 1; done) & child=$!; printf '{\"id\":\"ready\",\"event\":\"ready\",\"childPid\":%s}\\n' \"$child\"",
    );
    let ready = client.expect_event("ready", "ready");
    let child_pid = ready["childPid"].as_u64().expect("child pid") as u32;
    assert!(
        client
            .wait_for_leader_exit(Duration::from_secs(1))
            .expect("observe leader exit without reaping")
    );

    let status = client
        .shutdown()
        .expect("bounded reader stop is normal cleanup");

    assert!(status.success(), "{status}");
    assert_process_gone(child_pid);
}

#[test]
#[cfg(unix)]
fn drop_reaps_descendant_after_leader_exits_without_open_pipes() {
    let mut client = scripted_client(
        "(trap '' TERM; exec >/dev/null 2>&1; while :; do sleep 1; done) & child=$!; printf '{\"id\":\"ready\",\"event\":\"ready\",\"childPid\":%s}\\n' \"$child\"",
    );
    let parent_pid = client.id();
    let ready = client.expect_event("ready", "ready");
    let child_pid = ready["childPid"].as_u64().expect("child pid") as u32;
    assert!(
        client
            .wait_for_leader_exit(Duration::from_secs(1))
            .expect("observe leader exit without reaping")
    );

    drop(client);

    assert_process_gone(parent_pid);
    assert_process_gone(child_pid);
}

#[cfg(unix)]
fn assert_process_gone(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while process_exists(pid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!process_exists(pid), "process {pid} survived cleanup");
}

#[cfg(unix)]
fn process_exists(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}
