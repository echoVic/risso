#![allow(dead_code)]
//! A scripted DeepSeek server on `127.0.0.1` for the `e2e` and `interface`
//! tests.
//!
//! A test gives it the replies to play, in order: SSE streams in DeepSeek's
//! wire format, statuses, redirects and dropped or held connections. Each
//! connection has its own thread, so a paused stream or a stalled body never
//! holds up the next request. It records every request. `finish()` or dropping
//! the model fails the test when a reply was never played, a computed reply
//! panicked, a request found no reply or a connection ended mid-request.

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The head of a stream reply. The body is chunked, one SSE frame per chunk,
/// so a connection that closes before the final empty chunk breaks it, as a
/// dropped connection breaks a DeepSeek stream.
const STREAM_HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
/// The final empty chunk, which ends a chunked body.
const FINAL_CHUNK: &[u8] = b"0\r\n\r\n";
/// The `id` of every chunk, as DeepSeek gives each response one.
const CHUNK_ID: &str = "scripted-model";
/// How long `stop` waits for the connection threads once it has released
/// them. A thread still running then is left behind and reported: on Windows
/// a blocked read or write ends only when its client sends, reads or closes.
const RELEASE_LIMIT: Duration = Duration::from_secs(5);

pub struct ScriptedModel {
    address: SocketAddr,
    shared: Arc<Shared>,
    /// `None` once the model has stopped.
    accept_thread: Option<JoinHandle<()>>,
    /// Harness threads that panicked; a failure of its own.
    panicked_threads: usize,
    /// Whether `finish()` already checked the script against the requests.
    checked: bool,
}

impl ScriptedModel {
    /// Serves on a free port of 127.0.0.1; `replies` answer the requests in
    /// the order they arrive.
    pub fn start(replies: impl IntoIterator<Item = Reply>) -> ScriptedModel {
        Self::listen(replies, None)
    }

    /// Records any number of requests and answers each with HTTP 503.
    /// Used for search services when a test supplies no script for them.
    pub fn unavailable() -> ScriptedModel {
        Self::listen([], Some(503))
    }

    fn listen(
        replies: impl IntoIterator<Item = Reply>,
        fallback_status: Option<u16>,
    ) -> ScriptedModel {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("scripted model: bind 127.0.0.1");
        let address = listener
            .local_addr()
            .expect("scripted model: read the bound address");
        let shared = Arc::new(Shared {
            fallback_status,
            state: Mutex::new(State {
                replies: (1..).zip(replies).collect(),
                ..State::default()
            }),
            changed: Condvar::new(),
        });
        let accept_thread = thread::Builder::new()
            .name("scripted-model-accept".to_owned())
            .spawn({
                let shared = Arc::clone(&shared);
                move || accept_connections(&listener, &shared)
            })
            .expect("scripted model: start the accept thread");
        ScriptedModel {
            address,
            shared,
            accept_thread: Some(accept_thread),
            panicked_threads: 0,
            checked: false,
        }
    }

    /// `http://127.0.0.1:<port>`
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The requests received so far, in arrival order.
    pub fn requests(&self) -> Vec<Request> {
        self.shared.state().requests.clone()
    }

    /// Stops the server and returns every request it received. Panics on an
    /// unplayed reply, an unanswered request, an incomplete request or a
    /// panic while computing a reply.
    pub fn finish(mut self) -> Vec<Request> {
        self.stop();
        self.checked = true;
        if let Some(mismatch) = self.mismatch() {
            panic!("{mismatch}");
        }
        self.requests()
    }

    /// Stops accepting, releases the connections still open and waits for
    /// their threads, at most `RELEASE_LIMIT`. Does nothing the second time.
    fn stop(&mut self) {
        let Some(accept_thread) = self.accept_thread.take() else {
            return;
        };
        {
            let mut state = self.shared.state();
            state.stopping = true;
            // On Unix this also ends reads and writes blocked on these
            // sockets; on Windows it only tells the clients to close.
            for connection in state.open.values() {
                let _ = connection.shutdown(Shutdown::Both);
            }
        }
        // Ends stalls and pauses on every platform.
        self.shared.changed.notify_all();
        // `accept` blocks until a connection arrives; this one wakes it to
        // see the flag.
        let _ = TcpStream::connect(self.address);
        if accept_thread.join().is_err() {
            self.panicked_threads += 1;
        }
        let (mut state, _) = self
            .shared
            .changed
            .wait_timeout_while(self.shared.state(), RELEASE_LIMIT, |state| {
                !state.open.is_empty()
            })
            .unwrap_or_else(PoisonError::into_inner);
        let mut left_behind: Vec<usize> = state.open.keys().copied().collect();
        left_behind.sort_unstable();
        for number in &left_behind {
            state.problems.push(format!(
                "connection #{number} was still open {RELEASE_LIMIT:?} after the model stopped: \
                 its client kept it without finishing its request or reading the reply"
            ));
        }
        let connections = std::mem::take(&mut state.connections);
        drop(state);
        for (number, thread) in connections {
            // Joining a thread left behind would block on its client.
            if !left_behind.contains(&number) && thread.join().is_err() {
                self.panicked_threads += 1;
            }
        }
    }

    /// What went wrong between the script and the requests, if anything.
    fn mismatch(&self) -> Option<String> {
        let state = self.shared.state();
        let mut problems: Vec<String> = state
            .replies
            .iter()
            .map(|(number, reply)| {
                format!("reply #{number} was never played: {}", reply.describe())
            })
            .collect();
        problems.extend(state.problems.iter().cloned());
        if self.panicked_threads > 0 {
            problems.push(format!(
                "{} scripted model thread(s) panicked",
                self.panicked_threads
            ));
        }
        if problems.is_empty() {
            return None;
        }
        let received: Vec<String> = state
            .requests
            .iter()
            .enumerate()
            .map(|(index, request)| format!("#{} {} {}", index + 1, request.method, request.path))
            .collect();
        Some(format!(
            "scripted model: the script and the requests do not match:\n  {}\nrequests received: {}",
            problems.join("\n  "),
            if received.is_empty() {
                "none".to_owned()
            } else {
                received.join(", ")
            }
        ))
    }
}

impl Drop for ScriptedModel {
    fn drop(&mut self) {
        self.stop();
        if self.checked || thread::panicking() {
            return;
        }
        self.checked = true;
        if let Some(mismatch) = self.mismatch() {
            panic!("{mismatch}");
        }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// Names lowercased, values as sent.
    pub headers: Vec<(String, String)>,
    /// The body, when it parses as JSON.
    pub body: Option<Value>,
    /// Share the original multipart bytes across request snapshots. A single
    /// OCR upload can be 100 MiB.
    pub multipart: Option<Arc<Vec<u8>>>,
    pub received: Instant,
    /// Milliseconds since the Unix epoch; compares with JSONL `timestamp_ms`.
    pub received_unix_ms: u128,
}

impl Request {
    /// The first value of the header, whatever the case of `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The JSON body. Panics when the request had none.
    pub fn json(&self) -> &Value {
        self.body.as_ref().unwrap_or_else(|| {
            panic!(
                "scripted model: {} {} has no JSON body",
                self.method, self.path
            )
        })
    }

    /// Tool messages in the chat history, newest first.
    fn tool_messages(&self) -> impl Iterator<Item = &Value> {
        crate::inspect::messages(self)
            .iter()
            .rev()
            .filter(|message| message["role"] == "tool")
    }

    /// The last tool result, even when other messages follow it.
    pub fn last_tool_content(&self) -> Option<&str> {
        self.tool_messages().next()?["content"].as_str()
    }

    /// The last result as JSON, for example bash's `task_id` and `next_cursor`.
    pub fn last_tool_json(&self) -> Option<Value> {
        serde_json::from_str(self.last_tool_content()?).ok()
    }

    /// The newest tool message with the saved-result marker determines the
    /// path. A malformed notice there invalidates any earlier path.
    pub fn saved_result_path(&self) -> Option<&str> {
        // Delimiters from orca_core::tool_types::tool_output_spill_notice.
        const PREFIX: &str = " bytes omitted. The full result is saved at ";
        const SUFFIX: &str =
            "; read it with read_file using unit=bytes, offset and limit, or search it with grep.]";
        let content = self
            .tool_messages()
            .filter_map(|message| message["content"].as_str())
            .find(|content| content.contains("The full result is saved at"))?;
        let (before, notice) = content.rsplit_once(PREFIX)?;
        let (_, omitted) = before.rsplit_once('[')?;
        omitted.parse::<usize>().ok()?;
        let (path, _) = notice.split_once(SUFFIX)?;
        (!path.is_empty()).then_some(path)
    }
}

/// Count ordinary tokens in the text the tool returns, e.g. web_fetch's
/// rendered output before external-data markers. For text with nothing to
/// redact this gives the exact count for the spill threshold. Saving requires
/// more than 12,500 tokens both before and after redaction.
pub fn saved_result_tokens(text: &str) -> usize {
    tiktoken_rs::cl100k_base_singleton()
        .encode_ordinary(text)
        .len()
}

/// A computed answer can schedule another reply for the next request, e.g.
/// when the model needs another turn to see a command finish.
type ComputedReply = Box<dyn FnOnce(&Request) -> (Reply, Option<Reply>) + Send>;

/// The answer to one request.
pub enum Reply {
    /// Builds one reply from the request that consumed this script entry.
    FromRequest(ComputedReply),
    /// A `200` SSE stream.
    Stream(Stream),
    /// A status with headers and a body.
    Status(StatusReply),
    /// Reads the request, then closes the connection without writing.
    Drop,
    /// Reads the request, then sends nothing until the server stops.
    Hold,
    /// A redirect with an empty body.
    Redirect { status: u16, location: String },
}

impl From<Stream> for Reply {
    fn from(stream: Stream) -> Reply {
        Reply::Stream(stream)
    }
}

impl From<StatusReply> for Reply {
    fn from(reply: StatusReply) -> Reply {
        Reply::Status(reply)
    }
}

impl Reply {
    /// Runs on the connection thread once the model has recorded this request.
    /// If the callback panics, the server consumes this entry and sends HTTP
    /// 400 to prevent a retry. Stopping the model with `finish()` or drop
    /// reports the request number and panic message once.
    pub fn from_request(build: impl FnOnce(&Request) -> Reply + Send + 'static) -> Self {
        Self::FromRequest(Box::new(move |request| (build(request), None)))
    }

    /// Returning `Some` asks for another observation. `None` plays the final
    /// answer. The condition must hold within 30 seconds, counted from the first
    /// poll (after earlier script entries); otherwise the reply panics with the
    /// condition and the poll count.
    pub fn poll_until(
        condition: &'static str,
        mut poll: impl FnMut(&Request, usize) -> Option<Reply> + Send + 'static,
        done: Reply,
    ) -> Self {
        const LIMIT: Duration = Duration::from_secs(30);
        let mut started = None;
        let mut attempt = 0;
        Self::poll_next(
            move |request| {
                let start = *started.get_or_insert(request.received);
                attempt += 1;
                let reply = poll(request, attempt);
                assert!(
                    reply.is_none() || request.received.duration_since(start) < LIMIT,
                    "timed out after {LIMIT:?} waiting for {condition} ({attempt} polls)"
                );
                reply
            },
            done,
        )
    }

    fn poll_next(
        mut poll: impl FnMut(&Request) -> Option<Reply> + Send + 'static,
        done: Reply,
    ) -> Self {
        Self::FromRequest(Box::new(move |request| match poll(request) {
            Some(reply) => (reply, Some(Self::poll_next(poll, done))),
            None => (done, None),
        }))
    }

    /// A reply with this status and an empty body, sent as
    /// `Content-Type: application/json` unless a header says otherwise.
    pub fn status(code: u16) -> StatusReply {
        StatusReply {
            status: code,
            headers: Vec::new(),
            body: Vec::new(),
            stall_after: None,
        }
    }

    /// A short description, for failure messages.
    fn describe(&self) -> String {
        match self {
            Reply::FromRequest(_) => "reply computed from the request".to_owned(),
            Reply::Stream(stream) => format!("stream [{}]", stream.describe()),
            Reply::Status(reply) => format!("status {}", reply.status),
            Reply::Drop => "drop the connection".to_owned(),
            Reply::Hold => "hold the connection".to_owned(),
            Reply::Redirect { status, location } => format!("redirect {status} to {location}"),
        }
    }
}

/// A `200` SSE stream, frame by frame in the order the calls add them.
pub struct Stream {
    frames: Vec<Frame>,
    /// One entry per call that adds frames, for failure messages.
    steps: Vec<String>,
    /// `\n\n`, or `\r\n\r\n` after `crlf()`.
    frame_end: &'static str,
    empty_error_fields: bool,
    next_tool_index: usize,
}

enum Frame {
    Bytes(Vec<u8>),
    Pause(Duration),
    Cut,
}

impl Stream {
    pub fn new() -> Stream {
        Stream {
            frames: Vec::new(),
            steps: Vec::new(),
            frame_end: "\n\n",
            empty_error_fields: false,
            next_tool_index: 0,
        }
    }

    /// One chunk with `delta.reasoning_content`.
    pub fn reasoning(mut self, text: &str) -> Self {
        self.push_delta(json!({ "reasoning_content": text }));
        self.step(format!("reasoning {}", quote(text)))
    }

    /// One chunk with `delta.content`.
    pub fn text(mut self, text: &str) -> Self {
        self.push_delta(json!({ "content": text }));
        self.step(format!("text {}", quote(text)))
    }

    /// One chunk holding a whole tool call, at the next tool-call index.
    pub fn tool_call(mut self, id: &str, name: &str, arguments: &str) -> Self {
        let index = self.take_tool_index();
        self.push_delta(json!({ "tool_calls": [{
            "index": index,
            "id": id,
            "type": "function",
            "function": { "name": name, "arguments": arguments },
        }] }));
        self.step(format!("tool call {id} {name}"))
    }

    /// A tool call at the next index: one chunk with its id, name and empty
    /// arguments, then one chunk per piece of the arguments.
    pub fn tool_call_in_pieces(mut self, id: &str, name: &str, pieces: &[&str]) -> Self {
        let index = self.take_tool_index();
        self.push_delta(json!({ "tool_calls": [{
            "index": index,
            "id": id,
            "type": "function",
            "function": { "name": name, "arguments": "" },
        }] }));
        for piece in pieces {
            self.push_delta(json!({ "tool_calls": [{
                "index": index,
                "function": { "arguments": piece },
            }] }));
        }
        self.step(format!("tool call {id} {name} in {} pieces", pieces.len()))
    }

    /// One chunk with no choices and the usage: `prompt` input tokens of which
    /// `cache_hit` came from the cache, `completion` output tokens.
    pub fn usage(mut self, prompt: u64, completion: u64, cache_hit: u64) -> Self {
        self.push_chunk(json!({
            "id": CHUNK_ID,
            "object": "chat.completion.chunk",
            "choices": [],
            "usage": {
                "prompt_tokens": prompt,
                "completion_tokens": completion,
                "total_tokens": prompt + completion,
                "prompt_cache_hit_tokens": cache_hit,
                "prompt_cache_miss_tokens": prompt.saturating_sub(cache_hit),
            },
        }));
        self.step(format!("usage {prompt}/{completion}/{cache_hit}"))
    }

    /// One chunk with an empty delta and this `finish_reason`.
    pub fn finish(mut self, reason: &str) -> Self {
        self.push_choice(json!({}), Some(reason));
        self.step(format!("finish {}", quote(reason)))
    }

    /// `data: [DONE]`
    pub fn done(mut self) -> Self {
        self.push_line("data: [DONE]");
        self.step("[DONE]")
    }

    /// Waits this long before the next frame.
    pub fn pause(mut self, duration: Duration) -> Self {
        self.frames.push(Frame::Pause(duration));
        self.step(format!("pause {duration:?}"))
    }

    /// `line` as is, then the frame end.
    pub fn raw(mut self, line: &str) -> Self {
        self.push_line(line);
        self.step(format!("raw {}", quote(line)))
    }

    /// `: keep-alive`, the comment DeepSeek sends while a request queues.
    pub fn keep_alive(mut self) -> Self {
        self.push_line(": keep-alive");
        self.step("keep-alive")
    }

    /// Later frames end with `\r\n\r\n` instead of `\n\n`.
    pub fn crlf(mut self) -> Self {
        self.frame_end = "\r\n\r\n";
        self
    }

    /// DeepSeek's chunk for a stream that fails after it started:
    /// `{"error":{"type":kind,"message":message}}`.
    pub fn error_chunk(mut self, kind: &str, message: &str) -> Self {
        let chunk = json!({ "error": { "type": kind, "message": message } });
        self.push_line(&format!("data: {chunk}"));
        self.step(format!("error chunk {kind} {}", quote(message)))
    }

    /// Every later chunk carries `"error": ""`, which is no error.
    pub fn with_empty_error_fields(mut self) -> Self {
        self.empty_error_fields = true;
        self
    }

    /// Breaks the body here, as a connection dropped mid-stream does: the
    /// connection closes before the final empty chunk, and nothing after the
    /// cut is sent. A stream without a cut always ends with the final chunk,
    /// so one scripted without `finish()` or `done()` is a clean early end.
    pub fn cut(mut self) -> Self {
        self.frames.push(Frame::Cut);
        self.step("cut")
    }

    fn take_tool_index(&mut self) -> usize {
        let index = self.next_tool_index;
        self.next_tool_index += 1;
        index
    }

    fn push_delta(&mut self, delta: Value) {
        self.push_choice(delta, None);
    }

    fn push_choice(&mut self, delta: Value, finish_reason: Option<&str>) {
        self.push_chunk(json!({
            "id": CHUNK_ID,
            "object": "chat.completion.chunk",
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish_reason }],
        }));
    }

    fn push_chunk(&mut self, mut chunk: Value) {
        if self.empty_error_fields {
            chunk["error"] = json!("");
        }
        self.push_line(&format!("data: {chunk}"));
    }

    fn push_line(&mut self, line: &str) {
        self.frames.push(Frame::Bytes(
            format!("{line}{}", self.frame_end).into_bytes(),
        ));
    }

    fn step(mut self, step: impl Into<String>) -> Self {
        self.steps.push(step.into());
        self
    }

    fn describe(&self) -> String {
        const SHOWN: usize = 6;
        let mut description = self
            .steps
            .iter()
            .take(SHOWN)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if self.steps.len() > SHOWN {
            description.push_str(&format!(", … {} more", self.steps.len() - SHOWN));
        }
        description
    }
}

/// A reply with any status; see [`Reply::status`].
pub struct StatusReply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// How many body bytes are sent before the connection stalls.
    stall_after: Option<usize>,
}

impl StatusReply {
    /// Adds a response header, sent as given.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// Announces the whole body in `Content-Length`, sends only its first
    /// `bytes` bytes, then keeps its side of the connection open until the
    /// model stops; the client may close sooner.
    pub fn stall_after(mut self, bytes: usize) -> Self {
        self.stall_after = Some(bytes);
        self
    }
}

/// A plain answer: `text`, finish `stop`, usage (100 in, 10 out), `[DONE]`.
pub fn answer(text: &str) -> Reply {
    Stream::new()
        .text(text)
        .finish("stop")
        .usage(100, 10, 0)
        .done()
        .into()
}

/// A reply that calls tools, given as `(id, name, arguments)`: reasoning
/// "Calling tools.", one chunk per call, finish `tool_calls`, usage (100 in,
/// 10 out), `[DONE]`.
pub fn calls(calls: &[(&str, &str, &str)]) -> Reply {
    calls
        .iter()
        .fold(
            Stream::new().reasoning("Calling tools."),
            |stream, (id, name, arguments)| stream.tool_call(id, name, arguments),
        )
        .finish("tool_calls")
        .usage(100, 10, 0)
        .done()
        .into()
}

struct Shared {
    /// Only the unscripted listener accepts requests beyond the script.
    fallback_status: Option<u16>,
    state: Mutex<State>,
    /// Notified when the model starts stopping and when a connection's thread
    /// ends.
    changed: Condvar,
}

#[derive(Default)]
struct State {
    stopping: bool,
    /// Replies not played yet, with their place in the script (from 1).
    replies: VecDeque<(usize, Reply)>,
    requests: Vec<Request>,
    /// Wire errors and computed reply panics in the order they were recorded.
    problems: Vec<String>,
    /// Connections accepted so far, which numbers them from 1.
    accepted: usize,
    /// A second handle on each connection whose thread still runs, so `stop`
    /// can release it and see when every thread has ended.
    open: HashMap<usize, TcpStream>,
    connections: Vec<(usize, JoinHandle<()>)>,
}

impl State {
    /// Report the same problem to the client now and to the test at shutdown.
    fn problem_reply(&mut self, status: u16, problem: String) -> Reply {
        let reply = Reply::status(status)
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(format!("scripted model: {problem}"));
        self.problems.push(problem);
        reply.into()
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records a fully read request and takes the next reply, under one lock,
    /// so requests pair with replies in arrival order. A request the script
    /// has no reply for gets a 500 that names it. The unscripted listener
    /// always returns its configured status.
    fn record(&self, incoming: Incoming) -> Reply {
        let mut state = self.state();
        let number = state.requests.len() + 1;
        let request = format!("request #{number} ({} {})", incoming.method, incoming.path);
        state.requests.push(Request {
            method: incoming.method,
            path: incoming.path,
            headers: incoming.headers,
            body: incoming.body,
            multipart: incoming.multipart,
            received: Instant::now(),
            received_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis()),
        });
        let Some((entry, mut reply)) = state.replies.pop_front() else {
            if let Some(status) = self.fallback_status {
                return Reply::status(status).into();
            }
            return state.problem_reply(500, format!("no reply for {request}"));
        };
        if !matches!(reply, Reply::FromRequest(_)) {
            return reply;
        }
        // Only computed replies need a snapshot. Run the script outside
        // the lock so other connections and stop() can make progress.
        let request = state.requests[number - 1].clone();
        drop(state);
        while let Reply::FromRequest(build) = reply {
            reply = match panic::catch_unwind(AssertUnwindSafe(|| build(&request))) {
                Ok((reply, next)) => {
                    if let Some(next) = next {
                        self.state().replies.push_front((entry, next));
                    }
                    reply
                }
                Err(payload) => {
                    let message = panic_message(payload);
                    let problem =
                        format!("the reply computed for request #{number} panicked: {message}");
                    return self.state().problem_reply(400, problem);
                }
            };
        }
        reply
    }

    /// Records a connection that ended without a whole request; its client
    /// gets a 400 that names it, if it still listens.
    fn refuse(&self, number: usize, problem: &str) -> Reply {
        let mut state = self.state();
        let problem = if state.stopping {
            format!("connection #{number} had no whole request when the model stopped: {problem}")
        } else {
            format!("connection #{number} {problem}")
        };
        state.problem_reply(400, problem)
    }

    /// Waits `duration`, or less if the model stops; true when it stopped.
    fn pause(&self, duration: Duration) -> bool {
        let (state, _) = self
            .changed
            .wait_timeout_while(self.state(), duration, |state| !state.stopping)
            .unwrap_or_else(PoisonError::into_inner);
        state.stopping
    }

    fn wait_for_stop(&self) {
        drop(
            self.changed
                .wait_while(self.state(), |state| !state.stopping)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// The text of a panic from a script or a harness self-test.
pub(crate) fn panic_message(payload: Box<dyn Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(message) => *message,
        Err(payload) => payload
            .downcast_ref::<&str>()
            .copied()
            .unwrap_or("non-string panic payload")
            .to_owned(),
    }
}

fn accept_connections(listener: &TcpListener, shared: &Arc<Shared>) {
    for connection in listener.incoming() {
        let mut state = shared.state();
        if state.stopping {
            return;
        }
        // A failed accept leaves the listener usable.
        let Ok(connection) = connection else {
            continue;
        };
        state.accepted += 1;
        let number = state.accepted;
        // `stop` releases a connection through a second handle, so one
        // without it is refused.
        let handle = match connection.try_clone() {
            Ok(handle) => handle,
            Err(error) => {
                state.problems.push(format!(
                    "connection #{number} was refused: its socket could not be cloned: {error}"
                ));
                continue;
            }
        };
        let spawned = thread::Builder::new()
            .name(format!("scripted-model-connection-{number}"))
            .spawn({
                let shared = Arc::clone(shared);
                move || {
                    // Release the second socket handle even if the server thread panics.
                    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                        serve(number, connection, &shared);
                    }));
                    shared.state().open.remove(&number);
                    shared.changed.notify_all();
                    if let Err(payload) = outcome {
                        panic::resume_unwind(payload);
                    }
                }
            });
        match spawned {
            // The thread needs this lock to remove its handle, so the handle
            // is in place before it can.
            Ok(thread) => {
                state.open.insert(number, handle);
                state.connections.push((number, thread));
            }
            Err(error) => state.problems.push(format!(
                "connection #{number} was refused: no thread could serve it: {error}"
            )),
        }
    }
}

/// Reads one request, records it and plays the next reply.
fn serve(number: usize, mut connection: TcpStream, shared: &Shared) {
    // Each frame leaves at once, as a streaming server sends it.
    let _ = connection.set_nodelay(true);
    // Accepted sockets can inherit O_NONBLOCK from the listener on macOS.
    let reply = match connection
        .set_nonblocking(false)
        .map_err(|error| format!("could not be made blocking: {error}"))
        .and_then(|()| read_request(&connection))
    {
        Ok(incoming) => shared.record(incoming),
        Err(problem) => shared.refuse(number, &problem),
    };
    // A write fails only when the client has gone; the reply still counts as
    // played.
    let _ = play(reply, &mut connection, shared);
}

/// A request as read off the wire.
struct Incoming {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Option<Value>,
    multipart: Option<Arc<Vec<u8>>>,
}

/// Reads the request line, the headers and a `Content-Length` body. `Err`
/// says why no whole request arrived.
fn read_request(connection: &TcpStream) -> Result<Incoming, String> {
    let mut reader = BufReader::new(connection);
    let request_line = read_line(&mut reader)?.ok_or("closed before sending a request")?;
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(path), Some(_version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(format!("sent a malformed request line {request_line:?}"));
    };
    let (method, path) = (method.to_owned(), path.to_owned());
    let mut headers = Vec::new();
    loop {
        let line = read_line(&mut reader)?
            .ok_or_else(|| format!("closed in the headers of {method} {path}"))?;
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(format!("sent a malformed header {line:?}"));
        };
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    let length: usize = match headers.iter().find(|(name, _)| name == "content-length") {
        Some((_, value)) => value
            .parse()
            .map_err(|_| format!("sent a bad Content-Length {value:?}"))?,
        None => 0,
    };
    let mut body = Vec::new();
    reader
        .take(length as u64)
        .read_to_end(&mut body)
        .map_err(|error| format!("failed reading the body of {method} {path}: {error}"))?;
    if body.len() < length {
        return Err(format!(
            "closed after {} of {length} body bytes of {method} {path}",
            body.len()
        ));
    }
    let multipart = headers
        .iter()
        .any(|(name, value)| name == "content-type" && value.starts_with("multipart/form-data;"));
    Ok(Incoming {
        method,
        path,
        headers,
        body: serde_json::from_slice(&body).ok(),
        multipart: multipart.then(|| Arc::new(body)),
    })
}

/// One line without its line end; `None` when the client closed first.
fn read_line(reader: &mut impl BufRead) -> Result<Option<String>, String> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => Ok(None),
        Ok(_) if !line.ends_with('\n') => Err(format!("closed in the middle of the line {line:?}")),
        Ok(_) => Ok(Some(line.trim_end_matches(['\r', '\n']).to_owned())),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            Err("sent a line that is not UTF-8".to_owned())
        }
        Err(error) => Err(format!("failed reading the request: {error}")),
    }
}

fn play(reply: Reply, connection: &mut TcpStream, shared: &Shared) -> io::Result<()> {
    match reply {
        Reply::FromRequest(_) => unreachable!("record resolves computed replies"),
        Reply::Stream(stream) => play_stream(stream, connection, shared),
        Reply::Status(reply) => play_status(reply, connection, shared),
        Reply::Drop => Ok(()),
        Reply::Hold => {
            shared.wait_for_stop();
            Ok(())
        }
        Reply::Redirect { status, location } => connection.write_all(
            format!(
                "HTTP/1.1 {status} {}\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                reason_phrase(status)
            )
            .as_bytes(),
        ),
    }
}

fn play_stream(stream: Stream, connection: &mut TcpStream, shared: &Shared) -> io::Result<()> {
    connection.write_all(STREAM_HEAD.as_bytes())?;
    for frame in stream.frames {
        match frame {
            Frame::Bytes(bytes) => {
                let mut chunk = format!("{:x}\r\n", bytes.len()).into_bytes();
                chunk.extend_from_slice(&bytes);
                chunk.extend_from_slice(b"\r\n");
                connection.write_all(&chunk)?;
            }
            Frame::Pause(duration) => {
                if shared.pause(duration) {
                    return Ok(());
                }
            }
            // Closing now leaves the body without its final chunk.
            Frame::Cut => return Ok(()),
        }
    }
    connection.write_all(FINAL_CHUNK)
}

fn play_status(reply: StatusReply, connection: &mut TcpStream, shared: &Shared) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        reply.status,
        reason_phrase(reply.status)
    );
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !reply
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
    {
        head.push_str("Content-Type: application/json\r\n");
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        reply.body.len()
    ));
    connection.write_all(head.as_bytes())?;
    let Some(sent) = reply.stall_after else {
        return connection.write_all(&reply.body);
    };
    connection.write_all(&reply.body[..sent.min(reply.body.len())])?;
    // The connection stays open until the model stops. Waiting on the stop
    // signal rather than on the socket ends on every platform; a shut-down
    // socket does not wake a blocked read on Windows.
    shared.wait_for_stop();
    Ok(())
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Scripted",
    }
}

/// `text` quoted for a failure message, cut to 40 characters.
fn quote(text: &str) -> String {
    match text.char_indices().nth(40) {
        Some((cut, _)) => format!("{:?}…", &text[..cut]),
        None => format!("{text:?}"),
    }
}
