//! Runs `risso exec` against scripted DeepSeek replies, for
//! `exec_irreversible_command_contract`.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Answers request `n` with `replies[n]`, and later requests with the last one.
struct ScriptedEndpoint {
    url: String,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<io::Result<Vec<Value>>>>,
}

impl ScriptedEndpoint {
    fn start(replies: Vec<(Value, &'static str)>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            let mut requests = Vec::new();
            while !worker_stop.load(Ordering::Acquire) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                // Accepted BSD sockets can inherit O_NONBLOCK from the listener.
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                stream.set_write_timeout(Some(Duration::from_secs(5)))?;
                requests.push(read_request(&stream)?);
                let (delta, finish) = &replies[(requests.len() - 1).min(replies.len() - 1)];
                let chunk = json!({
                    "id": "text-tool-call-contract", "object": "chat.completion.chunk",
                    "model": "deepseek-flash",
                    "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]
                });
                let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )?;
                stream.flush()?;
            }
            Ok(requests)
        });
        Self {
            url,
            stop,
            worker: Some(worker),
        }
    }

    fn finish(&mut self) -> Vec<Value> {
        self.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap().unwrap()
    }
}

impl Drop for ScriptedEndpoint {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn read_request(stream: &TcpStream) -> io::Result<Value> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    assert!(line.starts_with("POST ") && line.contains("/chat/completions"));
    let mut length = None;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::Error::other("incomplete HTTP headers"));
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().map_err(io::Error::other)?);
        }
    }
    let length = length.ok_or_else(|| io::Error::other("missing content-length"))?;
    assert!(length < 4 * 1024 * 1024);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(io::Error::other)
}

pub(crate) struct ExecRun {
    pub(crate) status: ExitStatus,
    pub(crate) events: Vec<Value>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) requests: Vec<Value>,
}

/// Runs `risso exec --mode full-auto` in `cwd` against scripted replies.
pub(crate) fn exec_in(cwd: &Path, replies: Vec<(Value, &'static str)>) -> ExecRun {
    let home = tempfile::tempdir().unwrap();
    let mut endpoint = ScriptedEndpoint::start(replies);
    let mut child = Command::new(env!("CARGO_BIN_EXE_risso"))
        .current_dir(cwd)
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .env("ORCA_API_KEY", "local-contract-fixture")
        .env("DEEPSEEK_API_KEY", "local-contract-fixture")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .args([
            "exec",
            "--provider",
            "deepseek",
            "--mode",
            "full-auto",
            "--model",
            "deepseek-flash",
            "--base-url",
            &endpoint.url,
            "--output-format",
            "jsonl",
            "--max-turns",
            "4",
            "--max-tool-calls",
            "4",
            "--max-wall-time-secs",
            "20",
            "Run the contract command.",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let read = |mut pipe: Box<dyn Read + Send>| {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).unwrap();
        bytes
    };
    let out = thread::spawn(move || read(Box::new(stdout)));
    let err = thread::spawn(move || read(Box::new(stderr)));
    let deadline = Instant::now() + Duration::from_secs(45);
    let timed_out = loop {
        if child.try_wait().unwrap().is_some() {
            break false;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            break true;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let status = child.wait().unwrap();
    let stdout = String::from_utf8(out.join().unwrap()).unwrap();
    let stderr = String::from_utf8(err.join().unwrap()).unwrap();
    let requests = endpoint.finish();
    assert!(!timed_out, "CLI timed out: {stderr}\n{stdout}");
    let events = stdout
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect();
    ExecRun {
        status,
        events,
        stdout,
        stderr,
        requests,
    }
}

pub(crate) fn text_reply(content: &str) -> (Value, &'static str) {
    (json!({"content": content}), "stop")
}
