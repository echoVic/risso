#![allow(dead_code)]
//! A scripted DeepSeek server on `127.0.0.1` for the `e2e` and `interface`
//! tests.
//!
//! A test gives it the replies to play, in order: SSE streams in DeepSeek's
//! wire format, statuses, redirects and dropped connections. It answers each
//! connection on a thread of its own, so a paused stream or a stalled body
//! never holds up the next request, and it records every request. `finish()`,
//! or dropping the model, fails the test when a reply was never played or a
//! request found no reply.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The head of a stream reply. It has no `Content-Length`: the body ends when
/// the server closes the connection.
const STREAM_HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
/// The `id` of every chunk, as DeepSeek gives each response one.
const CHUNK_ID: &str = "scripted-model";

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
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("scripted model: bind 127.0.0.1");
        let address = listener
            .local_addr()
            .expect("scripted model: read the bound address");
        let shared = Arc::new(Shared {
            stopping: AtomicBool::new(false),
            state: Mutex::new(State {
                replies: (1..).zip(replies).collect(),
                ..State::default()
            }),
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

    /// Stops the server and returns every request it received. Panics when a
    /// reply was never played or a request found no reply.
    pub fn finish(mut self) -> Vec<Request> {
        self.stop();
        self.checked = true;
        if let Some(mismatch) = self.mismatch() {
            panic!("{mismatch}");
        }
        self.requests()
    }

    /// Stops accepting, closes the connections still open and waits for their
    /// threads. Does nothing the second time.
    fn stop(&mut self) {
        let Some(accept_thread) = self.accept_thread.take() else {
            return;
        };
        self.shared.stopping.store(true, Ordering::SeqCst);
        // `accept` blocks until a connection arrives; this one wakes it to
        // see the flag.
        let _ = TcpStream::connect(self.address);
        if accept_thread.join().is_err() {
            self.panicked_threads += 1;
        }
        let (open, connections) = {
            let mut state = self.shared.state();
            (
                std::mem::take(&mut state.open),
                std::mem::take(&mut state.connections),
            )
        };
        // Ends the reads of threads still waiting for a request or holding a
        // stalled reply open.
        for connection in open.values() {
            let _ = connection.shutdown(Shutdown::Both);
        }
        for connection in connections {
            if connection.join().is_err() {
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
        problems.extend(
            state
                .unanswered
                .iter()
                .map(|request| format!("no reply for {request}")),
        );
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
}

/// The answer to one request.
pub enum Reply {
    /// A `200` SSE stream.
    Stream(Stream),
    /// A status with headers and a body.
    Status(StatusReply),
    /// Reads the request, then closes the connection without writing.
    Drop,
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
            Reply::Stream(stream) => format!("stream [{}]", stream.describe()),
            Reply::Status(reply) => format!("status {}", reply.status),
            Reply::Drop => "drop the connection".to_owned(),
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

    /// Closes the connection here; nothing after it is sent.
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
    /// `bytes` bytes, then holds the connection open until the client closes
    /// it or the model stops.
    pub fn stall_after(mut self, bytes: usize) -> Self {
        self.stall_after = Some(bytes);
        self
    }
}

/// A plain answer: `text`, usage (100 in, 10 out), finish `stop`, `[DONE]`.
pub fn answer(text: &str) -> Reply {
    Stream::new()
        .text(text)
        .usage(100, 10, 0)
        .finish("stop")
        .done()
        .into()
}

/// A reply that calls tools, given as `(id, name, arguments)`: reasoning
/// "Calling tools.", one chunk per call, usage (100 in, 10 out), finish
/// `tool_calls`, `[DONE]`.
pub fn calls(calls: &[(&str, &str, &str)]) -> Reply {
    calls
        .iter()
        .fold(
            Stream::new().reasoning("Calling tools."),
            |stream, (id, name, arguments)| stream.tool_call(id, name, arguments),
        )
        .usage(100, 10, 0)
        .finish("tool_calls")
        .done()
        .into()
}

struct Shared {
    stopping: AtomicBool,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Replies not played yet, with their place in the script (from 1).
    replies: VecDeque<(usize, Reply)>,
    requests: Vec<Request>,
    /// Requests that found no reply, as `request #3 (POST /chat/completions)`.
    unanswered: Vec<String>,
    /// A handle on each connection whose thread still runs, by connection
    /// number, so `stop` can close it.
    open: HashMap<usize, TcpStream>,
    connections: Vec<JoinHandle<()>>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records a fully read request and takes the next reply, under one lock,
    /// so requests pair with replies in arrival order. `Err` holds the
    /// message for a request the script has no reply for.
    fn record(&self, incoming: Incoming) -> Result<Reply, String> {
        let mut state = self.state();
        let number = state.requests.len() + 1;
        let request = format!("request #{number} ({} {})", incoming.method, incoming.path);
        state.requests.push(Request {
            method: incoming.method,
            path: incoming.path,
            headers: incoming.headers,
            body: incoming.body,
            received: Instant::now(),
            received_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis()),
        });
        match state.replies.pop_front() {
            Some((_, reply)) => Ok(reply),
            None => {
                let message = format!("scripted model: no reply for {request}");
                state.unanswered.push(request);
                Err(message)
            }
        }
    }
}

fn accept_connections(listener: &TcpListener, shared: &Arc<Shared>) {
    for connection in listener.incoming() {
        if shared.stopping.load(Ordering::SeqCst) {
            return;
        }
        // A failed accept leaves the listener usable.
        let Ok(connection) = connection else {
            continue;
        };
        let mut state = shared.state();
        let number = state.connections.len();
        if let Ok(handle) = connection.try_clone() {
            state.open.insert(number, handle);
        }
        let thread = thread::Builder::new()
            .name(format!("scripted-model-connection-{number}"))
            .spawn({
                let shared = Arc::clone(shared);
                move || {
                    serve(connection, &shared);
                    shared.state().open.remove(&number);
                }
            })
            .expect("scripted model: start a connection thread");
        state.connections.push(thread);
    }
}

/// Reads one request, records it and plays the next reply.
fn serve(mut connection: TcpStream, shared: &Shared) {
    // Accepted sockets can inherit O_NONBLOCK from the listener on macOS.
    if connection.set_nonblocking(false).is_err() {
        return;
    }
    // Each frame leaves at once, as a streaming server sends it.
    let _ = connection.set_nodelay(true);
    let Some(incoming) = read_request(&connection) else {
        return;
    };
    // A write fails only when the client has gone; the reply still counts as
    // played.
    let _ = match shared.record(incoming) {
        Ok(reply) => play(reply, &mut connection),
        Err(message) => connection.write_all(
            format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}",
                message.len()
            )
            .as_bytes(),
        ),
    };
}

/// A request as read off the wire.
struct Incoming {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Option<Value>,
}

/// Reads the request line, the headers and a `Content-Length` body. `None`
/// when the client closes before a whole request arrives.
fn read_request(connection: &TcpStream) -> Option<Incoming> {
    let mut reader = BufReader::new(connection);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut request_line = line.split_whitespace();
    let method = request_line.next()?.to_owned();
    let path = request_line.next()?.to_owned();
    let mut headers = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':')?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    let length = match headers.iter().find(|(name, _)| name == "content-length") {
        Some((_, value)) => value.parse().ok()?,
        None => 0,
    };
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Incoming {
        method,
        path,
        headers,
        body: serde_json::from_slice(&body).ok(),
    })
}

fn play(reply: Reply, connection: &mut TcpStream) -> io::Result<()> {
    match reply {
        Reply::Stream(stream) => play_stream(stream, connection),
        Reply::Status(reply) => play_status(reply, connection),
        Reply::Drop => Ok(()),
        Reply::Redirect { status, location } => connection.write_all(
            format!(
                "HTTP/1.1 {status} {}\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                reason_phrase(status)
            )
            .as_bytes(),
        ),
    }
}

fn play_stream(stream: Stream, connection: &mut TcpStream) -> io::Result<()> {
    connection.write_all(STREAM_HEAD.as_bytes())?;
    for frame in stream.frames {
        match frame {
            Frame::Bytes(bytes) => connection.write_all(&bytes)?,
            Frame::Pause(duration) => thread::sleep(duration),
            Frame::Cut => break,
        }
    }
    Ok(())
}

fn play_status(reply: StatusReply, connection: &mut TcpStream) -> io::Result<()> {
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
    // Held until the client closes or `stop` shuts the socket down; both end
    // this read.
    let mut buffer = [0; 256];
    while matches!(connection.read(&mut buffer), Ok(read) if read > 0) {}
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
