use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use agent_client_protocol::schema::v1::RequestPermissionOutcome;
use agent_client_protocol::schema::v1::{
    CancelNotification, ClientCapabilities, ContentBlock, FileSystemCapabilities,
    Implementation, InitializeRequest, NewSessionRequest, PromptRequest,
    RequestPermissionRequest, RequestPermissionResponse, ToolCallId, ToolCallUpdate,
    ToolCallUpdateFields,
};
use orca_core::approval_types::{ActionKind, ApprovalDecision, ApprovalRequest};
use orca_core::cancel::CancelToken;
use orca_core::config::{
    HistoryMode, ModelRuntimeConfig, OutputFormat, ProviderKind, RunConfig, ThemeName,
    ToolConfig, WorkflowConfig,
};
use orca_core::conversation::RawToolCall;
use orca_core::event_schema::{EventFactory, RunStatus};
use orca_core::model::ModelSelection;
use orca_core::provider_types::{ProviderResponse, ProviderStep};
use orca_core::subagent_config::SubagentConfig;
use orca_core::tool_types::{ToolName, ToolRequest, ToolResult};
use orca_mcp::{McpElicitationMode, McpElicitationRequest, McpElicitationResponse};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use super::*;
use crate::lifecycle::RuntimeUserInputRequest;
use crate::model_response::RuntimeModelResponse;
use crate::protocol::{
    PermissionResponseDecision, RequestFileSystemPermissions, RequestPermissionProfile,
};
use crate::runtime_host::{
    GenerationContext, HostedTurnRequest, RuntimeHost, ThreadOperationExecutor,
    ThreadOperationOutcome,
};
use crate::runtime_permission::RuntimePermissionRequest;
use crate::thread::RuntimeThread;
use agent_client_protocol::schema::ProtocolVersion;

// Host paths and sandbox warnings differ on Windows; the wire shapes do not.
#[cfg(unix)]
mod wire_baseline;

// Liveness backstop for in-process ACP frame reads, connection joins,
// and cancel arrival — NOT a latency assertion. Under full-suite
// parallelism the in-process server can legitimately take more than a
// few seconds to deliver a frame on a loaded machine; a short deadline
// here flakes (`ACP frame timeout: Elapsed(())`) while genuine failures
// still surface immediately via EOF/read errors. Hung tests are bounded
// by nextest's slow-timeout instead. Windows keeps its reviewed 10s
// boundary (validated by scripts/test-validate-windows-platform-
// boundaries.mjs for the slow ARM64 runner); non-Windows needs a
// larger backstop because plain `cargo test` runs many more tests in
// parallel on local developer machines.
#[cfg(windows)]
const TEST_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(not(windows))]
const TEST_TIMEOUT: Duration = Duration::from_secs(60);

fn test_absolute_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

#[test]
fn acp_queue_mutation_requires_expected_revision_bits_spec_ut() {
    let params = decode::<AcpPromptQueueParams>(json!({
        "sessionId": "session-1",
        "queueId": uuid::Uuid::now_v7().to_string(),
    }))
    .expect("decode queue params");

    let error = required_queue_revision(params.expected_revision)
        .expect_err("missing expectedRevision must be rejected");
    assert!(format!("{error:?}").contains("expectedRevision"));
}

fn pending_permission_route(
    session_id: &str,
    request_id: i64,
) -> (
    Arc<AcpClientBridge>,
    InteractionRoutes,
    std::thread::JoinHandle<Result<RequestPermissionResponse, AcpInteractionWaitError>>,
    oneshot::Receiver<()>,
) {
    let (bridge, mut requests) = AcpClientBridge::new();
    let waiter_bridge = Arc::clone(&bridge);
    let request = RequestPermissionRequest::new(
        SessionId::new(session_id),
        ToolCallUpdate::new(
            ToolCallId::new("route-cleanup"),
            ToolCallUpdateFields::new(),
        ),
        Vec::new(),
    );
    let waiter = std::thread::spawn(move || waiter_bridge.request_permission(request));
    let request = requests
        .blocking_recv()
        .expect("permission request registered");
    let response_kind = request.request.response_kind();
    let (completed, completion) = oneshot::channel();
    let routes = InteractionRoutes::default();
    routes
        .pending
        .lock()
        .expect("ACP interaction route mutex is not poisoned")
        .insert(
            request_id,
            PendingInteractionRoute {
                session_id: SessionId::new(session_id),
                key: request.key,
                response_kind,
                completed,
            },
        );
    (bridge, routes, waiter, completion)
}

#[test]
fn interaction_routes_are_retired_on_error_timeout_and_cancel() {
    let (bridge, routes, waiter, completion) = pending_permission_route("remote-error", 41);
    handle_interaction_response(
        &bridge,
        &routes,
        &json!({
            "jsonrpc": "2.0",
            "id": 41,
            "error": { "code": -32000, "message": "remote denied" },
        }),
    );
    assert!(routes.pending.lock().unwrap().is_empty());
    completion
        .blocking_recv()
        .expect("remote error retires completion route");
    assert_eq!(
        waiter.join().unwrap(),
        Err(AcpInteractionWaitError::Client("remote denied".to_string()))
    );

    let (bridge, routes, waiter, completion) = pending_permission_route("timeout", 42);
    fail_interaction_route(
        &bridge,
        &routes,
        42,
        AcpInteractionWaitError::Client("ACP interaction response timed out".to_string()),
    );
    assert!(routes.pending.lock().unwrap().is_empty());
    completion
        .blocking_recv()
        .expect("timeout retires completion route");
    assert_eq!(
        waiter.join().unwrap(),
        Err(AcpInteractionWaitError::Client(
            "ACP interaction response timed out".to_string()
        ))
    );

    let (bridge, routes, waiter, completion) = pending_permission_route("cancelled", 43);
    retire_session_interaction_routes(&bridge, &routes, &SessionId::new("cancelled"));
    assert!(routes.pending.lock().unwrap().is_empty());
    completion
        .blocking_recv()
        .expect("cancellation retires completion route");
    assert_eq!(
        waiter.join().unwrap(),
        Err(AcpInteractionWaitError::Cancelled)
    );
}

struct WaitForCancelExecutor;

struct CompleteWithMessageExecutor;

struct ReadTextFileExecutor {
    content_tx: std::sync::mpsc::SyncSender<String>,
}

struct WriteTextFileExecutor {
    outcome_tx: std::sync::mpsc::SyncSender<Result<(), io::ErrorKind>>,
}

struct TerminalCreateExecutor {
    outcome_tx: std::sync::mpsc::SyncSender<Result<String, io::ErrorKind>>,
    created_tx: Option<std::sync::mpsc::SyncSender<()>>,
    continue_rx: Option<Mutex<std::sync::mpsc::Receiver<()>>>,
}

struct TerminalObserveExecutor {
    outcome_tx:
        std::sync::mpsc::SyncSender<Result<(String, bool, Option<u32>, u32), io::ErrorKind>>,
}

struct TerminalWaitBoundaryExecutor {
    outcome_tx: std::sync::mpsc::SyncSender<Result<usize, io::ErrorKind>>,
}

struct StandardInteractionExecutor {
    behaviors: Mutex<Vec<StandardInteractionBehavior>>,
    outcome_tx: std::sync::mpsc::SyncSender<StandardInteractionOutcome>,
}

#[derive(Clone, Copy)]
enum StandardInteractionBehavior {
    ToolApproval,
    PermissionRequest,
    UserInput,
    McpElicitation,
}

#[derive(Debug, PartialEq)]
enum StandardInteractionOutcome {
    ToolApproval(ApprovalDecision),
    PermissionRequest(PermissionResponseDecision),
    UserInput(Option<String>),
    /// No attached client could answer, so the request was refused.
    UserInputRefused,
    McpElicitation(McpElicitationResponse),
}

fn user_input_text(response: crate::lifecycle::RuntimeUserInputResponse) -> Option<String> {
    match response {
        crate::lifecycle::RuntimeUserInputResponse::Chat { message } => Some(message),
        crate::lifecycle::RuntimeUserInputResponse::Submitted { answers } => {
            answers.into_iter().flat_map(|answer| answer.answers).next()
        }
    }
}

struct TerminalOutputCancelExecutor;

struct MultiTerminalCreateExecutor {
    outcome_tx: std::sync::mpsc::SyncSender<Result<Vec<String>, io::ErrorKind>>,
    created_tx: Option<std::sync::mpsc::SyncSender<()>>,
    continue_rx: Option<Mutex<std::sync::mpsc::Receiver<()>>>,
}

#[derive(Default)]
struct FlushFailureSignal {
    fail: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl FlushFailureSignal {
    fn fail(&self) {
        self.fail.store(true, Ordering::Release);
        if let Some(waker) = self.waker.lock().unwrap().take() {
            waker.wake();
        }
    }
}

struct FailWriteTextFileFlush<W> {
    inner: W,
    signal: Arc<FlushFailureSignal>,
    method: &'static [u8],
    fail_current_flush: bool,
}

impl<W> FailWriteTextFileFlush<W> {
    fn new(inner: W, signal: Arc<FlushFailureSignal>) -> Self {
        Self {
            inner,
            signal,
            method: b"fs/write_text_file",
            fail_current_flush: false,
        }
    }

    fn for_terminal_cleanup(inner: W, signal: Arc<FlushFailureSignal>) -> Self {
        Self {
            inner,
            signal,
            method: b"terminal/kill",
            fail_current_flush: false,
        }
    }
}

impl<W: AsyncWrite + Unpin> AsyncWrite for FailWriteTextFileFlush<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        if bytes
            .windows(self.method.len())
            .any(|window| window == self.method)
        {
            self.fail_current_flush = true;
        }
        Pin::new(&mut self.inner).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.fail_current_flush {
            if self.signal.fail.load(Ordering::Acquire) {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "injected write-text-file flush failure",
                )));
            }
            *self.signal.waker.lock().unwrap() = Some(cx.waker().clone());
            return Poll::Pending;
        }
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl ThreadOperationExecutor for CompleteWithMessageExecutor {
    fn run_turn(
        &self,
        _thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        _cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let turn_request = request.thread_turn_request(generation);
        let ingress = turn_request
            .provider_response_ingress()
            .expect("typed ACP operation provides response ingress");
        ingress.commit_response(&mut RuntimeModelResponse::new(
            ProviderResponse {
                steps: Vec::new(),
                assistant_content: Some("typed update".to_string()),
                assistant_reasoning: None,
                tool_calls: Vec::new(),
                usage: None,
            },
            request.turn_id().clone(),
        ))?;
        Ok(RunStatus::Success.into())
    }
}

impl ThreadOperationExecutor for ReadTextFileExecutor {
    fn run_turn(
        &self,
        thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let path = test_absolute_path("orca-acp-notes.txt");
        let tool = ToolRequest {
            id: "read-capability-1".to_string(),
            name: ToolName::ReadFile,
            action: orca_core::approval_types::ActionKind::Read,
            target: Some(path.display().to_string()),
            raw_arguments: Some(json!({ "path": path, "line": 2, "limit": 3 }).to_string()),
        };
        let turn_request = request.thread_turn_request(generation);
        let ingress = turn_request
            .provider_response_ingress()
            .expect("typed ACP operation provides response ingress");
        ingress.commit_response(&mut RuntimeModelResponse::new(
            ProviderResponse {
                steps: vec![ProviderStep::ToolCall(tool.clone())],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: vec![RawToolCall {
                    id: tool.id.clone(),
                    function_name: tool.name.as_str().to_string(),
                    arguments: tool.raw_arguments.clone().unwrap(),
                }],
                usage: None,
            },
            request.turn_id().clone(),
        ))?;
        let content =
            match generation.read_text_file_from_acp_client(&tool, path, Some(2), Some(3)) {
                Ok(content) => content,
                Err(_) if cancel.is_cancelled() => return Ok(RunStatus::Cancelled.into()),
                Err(error) => return Err(error),
            };
        self.content_tx.send(content).unwrap();
        ingress.commit_tool_result(&ToolResult::completed(
            &tool,
            "read through ACP client".to_string(),
            false,
        ))?;
        thread.lifecycle_mut().finish_task(RunStatus::Success);
        Ok(RunStatus::Success.into())
    }
}

impl ThreadOperationExecutor for WriteTextFileExecutor {
    fn run_turn(
        &self,
        thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        _cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let path = test_absolute_path("orca-acp-output.txt");
        let tool = ToolRequest {
            id: "write-capability-1".to_string(),
            name: ToolName::WriteFile,
            action: orca_core::approval_types::ActionKind::Write,
            target: Some(path.display().to_string()),
            raw_arguments: Some(
                json!({ "path": path, "content": "written by Orca\n" }).to_string(),
            ),
        };
        let turn_request = request.thread_turn_request(generation);
        let ingress = turn_request
            .provider_response_ingress()
            .expect("typed ACP operation provides response ingress");
        ingress.commit_response(&mut RuntimeModelResponse::new(
            ProviderResponse {
                steps: vec![ProviderStep::ToolCall(tool.clone())],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: vec![RawToolCall {
                    id: tool.id.clone(),
                    function_name: tool.name.as_str().to_string(),
                    arguments: tool.raw_arguments.clone().unwrap(),
                }],
                usage: None,
            },
            request.turn_id().clone(),
        ))?;
        let outcome = generation.write_text_file_to_acp_client(
            &tool,
            path,
            "written by Orca\n".to_string(),
        );
        self.outcome_tx
            .send(outcome.as_ref().map(|_| ()).map_err(io::Error::kind))
            .unwrap();
        outcome?;
        ingress.commit_tool_result(&ToolResult::completed(
            &tool,
            "wrote through ACP client".to_string(),
            false,
        ))?;
        thread.lifecycle_mut().finish_task(RunStatus::Success);
        Ok(RunStatus::Success.into())
    }
}

impl ThreadOperationExecutor for TerminalCreateExecutor {
    fn run_turn(
        &self,
        thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        _cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let tool = ToolRequest {
            id: "terminal-create-1".to_string(),
            name: ToolName::Bash,
            action: orca_core::approval_types::ActionKind::Shell,
            target: Some("printf".to_string()),
            raw_arguments: Some(r#"{"command":"printf","args":["hello"]}"#.to_string()),
        };
        let turn_request = request.thread_turn_request(generation);
        let ingress = turn_request
            .provider_response_ingress()
            .expect("typed ACP operation provides response ingress");
        ingress.commit_response(&mut RuntimeModelResponse::new(
            ProviderResponse {
                steps: vec![ProviderStep::ToolCall(tool.clone())],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: vec![RawToolCall {
                    id: tool.id.clone(),
                    function_name: tool.name.as_str().to_string(),
                    arguments: tool.raw_arguments.clone().unwrap(),
                }],
                usage: None,
            },
            request.turn_id().clone(),
        ))?;
        let outcome = generation.create_terminal_on_acp_client(
            &tool,
            "printf".to_string(),
            vec!["hello".to_string()],
            vec![("LANG".to_string(), "C".to_string())],
            Some(test_absolute_path("orca-acp-workspace")),
            Some(4096),
        );
        let terminal = match outcome {
            Ok(terminal) => terminal,
            Err(error) => {
                self.outcome_tx.send(Err(error.kind())).unwrap();
                return Err(error);
            }
        };
        let terminal_id = terminal.terminal_id().to_string();
        if let Some(created_tx) = &self.created_tx {
            created_tx.send(()).unwrap();
        }
        if let Some(continue_rx) = &self.continue_rx {
            continue_rx.lock().unwrap().recv().unwrap();
        }
        let cleanup = terminal.close();
        self.outcome_tx
            .send(
                cleanup
                    .as_ref()
                    .map(|_| terminal_id.clone())
                    .map_err(io::Error::kind),
            )
            .unwrap();
        cleanup?;
        ingress.commit_tool_result(&ToolResult::completed(
            &tool,
            format!("created terminal {terminal_id}"),
            false,
        ))?;
        thread.lifecycle_mut().finish_task(RunStatus::Success);
        Ok(RunStatus::Success.into())
    }
}

impl ThreadOperationExecutor for TerminalObserveExecutor {
    fn run_turn(
        &self,
        thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        _cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let tool = ToolRequest {
            id: "terminal-observe-1".to_string(),
            name: ToolName::Bash,
            action: orca_core::approval_types::ActionKind::Shell,
            target: Some("printf".to_string()),
            raw_arguments: Some(r#"{"command":"printf","args":["hello"]}"#.to_string()),
        };
        let turn_request = request.thread_turn_request(generation);
        let ingress = turn_request
            .provider_response_ingress()
            .expect("typed ACP operation provides response ingress");
        ingress.commit_response(&mut RuntimeModelResponse::new(
            ProviderResponse {
                steps: vec![ProviderStep::ToolCall(tool.clone())],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: vec![RawToolCall {
                    id: tool.id.clone(),
                    function_name: tool.name.as_str().to_string(),
                    arguments: tool.raw_arguments.clone().unwrap(),
                }],
                usage: None,
            },
            request.turn_id().clone(),
        ))?;
        let terminal = generation.create_terminal_on_acp_client(
            &tool,
            "printf".to_string(),
            vec!["hello".to_string()],
            Vec::new(),
            Some(test_absolute_path("orca-acp-workspace")),
            Some(4096),
        )?;
        let output = terminal.output()?;
        let exit = terminal.wait_for_exit()?;
        let observed = (
            output.output().to_string(),
            output.truncated(),
            output.exit_status().and_then(|status| status.exit_code()),
            exit.exit_code().expect("test terminal exits with a code"),
        );
        terminal.close()?;
        self.outcome_tx.send(Ok(observed)).unwrap();
        ingress.commit_tool_result(&ToolResult::completed(
            &tool,
            "observed terminal through ACP client".to_string(),
            false,
        ))?;
        thread.lifecycle_mut().finish_task(RunStatus::Success);
        Ok(RunStatus::Success.into())
    }
}

impl ThreadOperationExecutor for TerminalWaitBoundaryExecutor {
    fn run_turn(
        &self,
        thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        _cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let tool = ToolRequest {
            id: "terminal-wait-boundary".to_string(),
            name: ToolName::Bash,
            action: orca_core::approval_types::ActionKind::Shell,
            target: Some("wait".to_string()),
            raw_arguments: Some(r#"{"command":"wait"}"#.to_string()),
        };
        let turn_request = request.thread_turn_request(generation);
        let ingress = turn_request
            .provider_response_ingress()
            .expect("typed ACP operation provides response ingress");
        ingress.commit_response(&mut RuntimeModelResponse::new(
            ProviderResponse {
                steps: vec![ProviderStep::ToolCall(tool.clone())],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: vec![RawToolCall {
                    id: tool.id.clone(),
                    function_name: tool.name.as_str().to_string(),
                    arguments: tool.raw_arguments.clone().unwrap(),
                }],
                usage: None,
            },
            request.turn_id().clone(),
        ))?;
        let terminal = generation.create_terminal_on_acp_client(
            &tool,
            "wait".to_string(),
            Vec::new(),
            Vec::new(),
            Some(test_absolute_path("orca-acp-workspace")),
            None,
        )?;
        let wait = terminal
            .wait_for_exit()
            .map(|status| status.signal().map(str::len).unwrap_or_default());
        let cleanup = terminal.close();
        self.outcome_tx
            .send(wait.as_ref().copied().map_err(io::Error::kind))
            .unwrap();
        let signal_len = wait?;
        cleanup?;
        ingress.commit_tool_result(&ToolResult::completed(
            &tool,
            format!("observed terminal signal with {signal_len} bytes"),
            false,
        ))?;
        thread.lifecycle_mut().finish_task(RunStatus::Success);
        Ok(RunStatus::Success.into())
    }
}

impl ThreadOperationExecutor for StandardInteractionExecutor {
    fn run_turn(
        &self,
        thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        _cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let behavior = self.behaviors.lock().unwrap().remove(0);
        let tool = ToolRequest {
            id: "standard-interaction-tool".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some("printf".to_string()),
            raw_arguments: Some(r#"{"command":"printf","args":["hello"]}"#.to_string()),
        };
        let turn_request = request.thread_turn_request(generation);
        let outcome = match behavior {
            StandardInteractionBehavior::ToolApproval
            | StandardInteractionBehavior::PermissionRequest => {
                turn_request
                    .provider_response_ingress()
                    .expect("typed ACP operation provides response ingress")
                    .commit_response(&mut RuntimeModelResponse::new(
                        ProviderResponse {
                            steps: vec![ProviderStep::ToolCall(tool.clone())],
                            assistant_content: None,
                            assistant_reasoning: None,
                            tool_calls: vec![RawToolCall {
                                id: tool.id.clone(),
                                function_name: tool.name.as_str().to_string(),
                                arguments: tool.raw_arguments.clone().unwrap(),
                            }],
                            usage: None,
                        },
                        request.turn_id().clone(),
                    ))?;
                match behavior {
                    StandardInteractionBehavior::ToolApproval => {
                        let approval = turn_request
                            .approval_handler()
                            .expect("typed ACP operation provides approval broker")
                            .resolve_interactive(
                                &ApprovalRequest {
                                    id: "standard-tool-approval".to_string(),
                                    action: ActionKind::Shell,
                                    description: "run exact standard tool".to_string(),
                                    tool: Some(tool.name.as_str().to_string()),
                                    target: tool.target.clone(),
                                    preview: None,
                                },
                                &tool,
                            )?;
                        StandardInteractionOutcome::ToolApproval(approval.decision)
                    }
                    StandardInteractionBehavior::PermissionRequest => {
                        let permission = turn_request
                            .permission_handler()
                            .expect("typed ACP operation provides permission broker")
                            .request_permissions(&RuntimePermissionRequest {
                                id: tool.id.clone(),
                                reason: Some("write generated output".to_string()),
                                permissions: RequestPermissionProfile {
                                    file_system: Some(RequestFileSystemPermissions {
                                        read: None,
                                        write: Some(vec![test_absolute_path(
                                            "orca-acp-output",
                                        )]),
                                        entries: None,
                                    }),
                                    network: None,
                                },
                                context: crate::runtime_permission::RuntimePermissionContext::foreground(
                                    crate::surface::SurfacePermissionOrigin::Unknown,
                                ),
                            })?;
                        StandardInteractionOutcome::PermissionRequest(permission.decision)
                    }
                    _ => unreachable!(),
                }
            }
            StandardInteractionBehavior::UserInput => match generation
                .user_input_handler()
                .expect("typed ACP operation provides user-input broker")
                .request_user_input(&RuntimeUserInputRequest::single(
                    "standard-user-input",
                    "Continue?",
                    vec!["yes".to_string(), "no".to_string()],
                )) {
                Ok(answer) => {
                    StandardInteractionOutcome::UserInput(answer.and_then(user_input_text))
                }
                Err(error) if error.kind() == io::ErrorKind::NotConnected => {
                    StandardInteractionOutcome::UserInputRefused
                }
                Err(error) => return Err(error),
            },
            StandardInteractionBehavior::McpElicitation => {
                StandardInteractionOutcome::McpElicitation(
                    generation
                        .mcp_elicitation_handler()
                        .expect("typed ACP operation provides MCP elicitation broker")
                        .handle_elicitation(McpElicitationRequest {
                            server_name: "docs".to_string(),
                            id: "standard-mcp-elicitation".to_string(),
                            mode: McpElicitationMode::Url,
                            message: "Open sign-in?".to_string(),
                            url: Some("https://example.com/sign-in".to_string()),
                            requested_schema: None,
                        })
                        .map_err(io::Error::other)?,
                )
            }
        };
        self.outcome_tx.send(outcome).unwrap();
        thread.lifecycle_mut().finish_task(RunStatus::Success);
        Ok(RunStatus::Success.into())
    }
}

impl ThreadOperationExecutor for TerminalOutputCancelExecutor {
    fn run_turn(
        &self,
        _thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let tool = ToolRequest {
            id: "terminal-output-cancel".to_string(),
            name: ToolName::Bash,
            action: orca_core::approval_types::ActionKind::Shell,
            target: Some("sleep".to_string()),
            raw_arguments: Some(r#"{"command":"sleep","args":["30"]}"#.to_string()),
        };
        let turn_request = request.thread_turn_request(generation);
        let ingress = turn_request
            .provider_response_ingress()
            .expect("typed ACP operation provides response ingress");
        ingress.commit_response(&mut RuntimeModelResponse::new(
            ProviderResponse {
                steps: vec![ProviderStep::ToolCall(tool.clone())],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: vec![RawToolCall {
                    id: tool.id.clone(),
                    function_name: tool.name.as_str().to_string(),
                    arguments: tool.raw_arguments.clone().unwrap(),
                }],
                usage: None,
            },
            request.turn_id().clone(),
        ))?;
        let terminal = generation.create_terminal_on_acp_client(
            &tool,
            "sleep".to_string(),
            vec!["30".to_string()],
            Vec::new(),
            Some(test_absolute_path("orca-acp-workspace")),
            Some(4096),
        )?;
        match terminal.output() {
            Err(_) if cancel.is_cancelled() => Ok(RunStatus::Cancelled.into()),
            Err(error) => Err(error),
            Ok(_) => Err(io::Error::other(
                "terminal output unexpectedly completed before cancellation",
            )),
        }
    }
}

impl ThreadOperationExecutor for MultiTerminalCreateExecutor {
    fn run_turn(
        &self,
        thread: &mut RuntimeThread,
        request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        _cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let tool = ToolRequest {
            id: "terminal-create-shared-tool".to_string(),
            name: ToolName::Bash,
            action: orca_core::approval_types::ActionKind::Shell,
            target: Some("printf".to_string()),
            raw_arguments: Some(r#"{"command":"printf","args":["hello"]}"#.to_string()),
        };
        let turn_request = request.thread_turn_request(generation);
        let ingress = turn_request
            .provider_response_ingress()
            .expect("typed ACP operation provides response ingress");
        ingress.commit_response(&mut RuntimeModelResponse::new(
            ProviderResponse {
                steps: vec![ProviderStep::ToolCall(tool.clone())],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: vec![RawToolCall {
                    id: tool.id.clone(),
                    function_name: tool.name.as_str().to_string(),
                    arguments: tool.raw_arguments.clone().unwrap(),
                }],
                usage: None,
            },
            request.turn_id().clone(),
        ))?;
        let first = generation.create_terminal_on_acp_client(
            &tool,
            "printf".to_string(),
            vec!["first".to_string()],
            Vec::new(),
            Some(test_absolute_path("orca-acp-workspace")),
            Some(4096),
        )?;
        let second = generation.create_terminal_on_acp_client(
            &tool,
            "printf".to_string(),
            vec!["second".to_string()],
            Vec::new(),
            Some(test_absolute_path("orca-acp-workspace")),
            Some(4096),
        )?;
        let terminal_ids = vec![
            first.terminal_id().to_string(),
            second.terminal_id().to_string(),
        ];
        if let Some(created_tx) = &self.created_tx {
            created_tx.send(()).unwrap();
        }
        if let Some(continue_rx) = &self.continue_rx {
            continue_rx.lock().unwrap().recv().unwrap();
        }
        let (first_result, second_result) = std::thread::scope(|scope| {
            let first_cleanup = scope.spawn(move || first.close());
            let second_cleanup = scope.spawn(move || second.close());
            (
                first_cleanup.join().expect("first cleanup thread"),
                second_cleanup.join().expect("second cleanup thread"),
            )
        });
        let cleanup = first_result.and(second_result);
        crate::acp_stall_trace::record("outcome_send", "executor");
        self.outcome_tx
            .send(
                cleanup
                    .as_ref()
                    .map(|_| terminal_ids.clone())
                    .map_err(io::Error::kind),
            )
            .unwrap();
        cleanup?;
        ingress.commit_tool_result(&ToolResult::completed(
            &tool,
            "created and released two terminals".to_string(),
            false,
        ))?;
        thread.lifecycle_mut().finish_task(RunStatus::Success);
        Ok(RunStatus::Success.into())
    }
}

impl ThreadOperationExecutor for WaitForCancelExecutor {
    fn run_turn(
        &self,
        _thread: &mut RuntimeThread,
        _request: &HostedTurnRequest,
        _generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let deadline = Instant::now() + TEST_TIMEOUT;
        while !cancel.is_cancelled() {
            assert!(
                Instant::now() < deadline,
                "ACP cancel did not reach runtime"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(RunStatus::Cancelled.into())
    }
}

#[test]
fn bounded_production_connection_binds_prompt_before_later_wire_cancel() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let host = RuntimeHost::start_with_executor(Arc::new(WaitForCancelExecutor)).unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0")),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("wait".to_string())],
            ),
        )
        .await;
        write_notification(
            &mut client_write,
            "session/cancel",
            CancelNotification::new(SessionId::new(session_id)),
        )
        .await;

        let prompt = read_response(&mut client_read, 3).await;
        assert_eq!(prompt["result"]["stopReason"], "cancelled");
        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

#[test]
fn production_connection_flushes_typed_updates_before_prompt_response() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let host =
            RuntimeHost::start_with_executor(Arc::new(CompleteWithMessageExecutor)).unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0")),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("complete".to_string())],
            ),
        )
        .await;

        let first = read_value(&mut client_read).await;
        assert_eq!(first["method"], "session/update");
        assert_eq!(first["params"]["update"]["content"]["text"], "typed update");
        let prompt = read_response(&mut client_read, 3).await;
        assert_eq!(prompt["result"]["stopReason"], "end_turn");

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

#[test]
fn a_wrong_typed_optional_field_reads_as_absent() {
    // ACP schema 1.x reads an optional field of the wrong type as absent:
    // `clientCapabilities: 42` is a client with no capabilities, where
    // schema 0.11 refused the request.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let host =
            RuntimeHost::start_with_executor(Arc::new(CompleteWithMessageExecutor)).unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);
        write_request(
            &mut client_write,
            1,
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": 42}),
        )
        .await;
        let initialized = read_response(&mut client_read, 1).await;
        assert_eq!(initialized["result"]["protocolVersion"], 1, "{initialized}");
        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

/// Collects the attach client's agent message text.
#[derive(Default)]
struct AttachTexts(RefCell<Vec<String>>, std::cell::Cell<bool>);

#[async_trait::async_trait(?Send)]
impl crate::acp::client::ClientHandler for AttachTexts {
    async fn request_permission(
        &self,
        _request: RequestPermissionRequest,
    ) -> agent_client_protocol::Result<RequestPermissionResponse> {
        Ok(RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ))
    }

    async fn session_notification(
        &self,
        notification: agent_client_protocol::schema::v1::SessionNotification,
    ) -> agent_client_protocol::Result<()> {
        if notification.meta.as_ref().is_some_and(|meta| {
            meta[super::super::observer::PROJECTION_META]["phase"] == "terminal"
        }) {
            self.1.set(true);
        }
        if let agent_client_protocol::schema::v1::SessionUpdate::AgentMessageChunk(chunk) =
            notification.update
            && let ContentBlock::Text(text) = chunk.content
        {
            self.0.borrow_mut().push(text.text);
        }
        Ok(())
    }
}

#[test]
fn the_attach_client_round_trips_a_prompt_with_the_daemon_connection() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let host =
            RuntimeHost::start_with_executor(Arc::new(CompleteWithMessageExecutor)).unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let daemon = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let texts = Rc::new(AttachTexts::default());
        let connection = crate::acp::client::Connection::connect_streams(
            client_read,
            client_write,
            texts.clone(),
            ClientCapabilities::new(),
        )
        .await
        .expect("attach client connects");
        let session = connection
            .attach(cwd.path(), "new")
            .await
            .expect("session/new");
        let response = connection
            .agent
            .prompt(PromptRequest::new(
                session,
                vec![ContentBlock::from("complete".to_string())],
            ))
            .await
            .expect("prompt");
        assert_eq!(
            response.stop_reason,
            agent_client_protocol::schema::v1::StopReason::EndTurn
        );
        tokio::time::timeout(TEST_TIMEOUT, async {
            while texts.0.borrow().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the update reaches the client");
        assert_eq!(*texts.0.borrow(), ["typed update"]);
        drop(connection);
        tokio::time::timeout(TEST_TIMEOUT, daemon)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

#[test]
fn acp_follows_and_replays_a_completed_background_reply_once() {
    background_reply_over_acp(false);
}

#[test]
fn the_attach_client_follows_and_replays_a_completed_background_reply_once() {
    background_reply_over_acp(true);
}

fn background_reply_over_acp(use_attach_client: bool) {
    use crate::surface::{
        AdmissionOutput, AttachResult, BackgroundTarget, FreshAttachRequest, MutationReply,
        OperationIngressCorrelation, OperationKind, OperationRequestIntent,
        OperationSettingsPreparation, ReplayabilityRequest, SurfaceAttachmentRole,
        SurfaceCapability, SurfaceInputRequest, SurfaceRequestId, SurfaceSubscriptionItem,
        TransferBackgroundOutput,
    };

    const PREFIX: &str = "Mock release-marker stream started.";
    const REPLY: &str = "Mock release-marker stream started.Mock release-marker stream completed.";
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let host = RuntimeHost::start().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let mut config = test_config(cwd.path().canonicalize().unwrap());
        config.history_mode = HistoryMode::Record;
        let shared = super::super::shared::SharedSessions::default();
        let (session, thread, _) = shared
            .open(host.surface_handle().bind_new_connection(), config.clone(), None)
            .await
            .unwrap();
        let connect = || {
            let (client, server) = tokio::io::duplex(64 * 1024);
            let (server_read, server_write) = tokio::io::split(server);
            let daemon = tokio::task::spawn_local(run_shared_connection(
                host.surface_handle(), config.clone(), server_read, server_write, shared.clone(),
            ));
            (client, daemon)
        };
        let projection = super::super::observer::PROJECTION_META;
        let observer_capabilities = || {
            ClientCapabilities::new().meta(super::super::observer::metadata(json!({"version": 1})))
        };
        let load = || async {
            let (client, daemon) = connect();
            let (read, mut write) = tokio::io::split(client);
            let mut read = BufReader::new(read);
            write_request(&mut write, 1, "initialize",
                InitializeRequest::new(ProtocolVersion::V1).client_capabilities(
                    observer_capabilities(),
                )).await;
            assert_eq!(read_response(&mut read, 1).await["result"]["protocolVersion"], 1);
            write_request(&mut write, 2, "session/load",
                LoadSessionRequest::new(SessionId::new(session.clone()), config.cwd.clone().unwrap())).await;
            (read, write, daemon)
        };
        let wait_for_phase = |mut read: BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>, phase, mut text: String| async move {
            loop {
                let frame = read_value(&mut read).await;
                let update = &frame["params"]["update"];
                if update["sessionUpdate"] == "agent_message_chunk" {
                    text.push_str(update["content"]["text"].as_str().unwrap());
                }
                if frame["params"]["_meta"][projection]["phase"] == phase {
                    return (read, text);
                }
            }
        };
        let attach = || async {
            let (client, daemon) = connect();
            let (read, write) = tokio::io::split(client);
            let texts = Rc::new(AttachTexts::default());
            let connection = crate::acp::client::Connection::connect_streams(
                read, write, texts.clone(), observer_capabilities(),
            ).await.unwrap();
            connection.attach(config.cwd.as_deref().unwrap(), &session).await.unwrap();
            (connection, texts, daemon)
        };

        let mut acp = None;
        let mut attached = None;
        if use_attach_client {
            attached = Some(attach().await);
        } else {
            let (read, write, daemon) = load().await;
            let (read, text) = wait_for_phase(read, "ready", String::new()).await;
            assert!(text.is_empty());
            acp = Some((read, write, daemon));
        }

        let marker = cwd.path().join("release");
        let runtime_thread = host.handle().resolve_live_thread(thread.thread.thread_id()).unwrap();
        let surface = runtime_thread.surface();
        let marker_for_turn = marker.clone();
        tokio::task::spawn_blocking(move || {
            let AttachResult::FreshAttached { attachment } = surface.attach_fresh(FreshAttachRequest {
                request_id: SurfaceRequestId::new(),
                role: SurfaceAttachmentRole::Tui,
                requested_capabilities: [SurfaceCapability::ReadSnapshot, SurfaceCapability::SubmitOperation,
                    SurfaceCapability::ControlBoundOperation].into(),
                interaction_capabilities: Default::default(),
            }) else { panic!("operator attachment") };
            let settings = &attachment.baseline.snapshot.settings;
            let prompt = format!("mock_stream_release_marker {}", marker_for_turn.display());
            let MutationReply::Committed { value: reserved, .. } = attachment.client.reserve_operation(
                SurfaceRequestId::new(), OperationRequestIntent {
                    correlation: OperationIngressCorrelation::TuiUser,
                    kind: OperationKind::UserTurn,
                    input: Some(SurfaceInputRequest::prompt(&prompt, None, [])),
                    replayability: ReplayabilityRequest::CaptureReplayableCapsule,
                    settings_preparation: OperationSettingsPreparation::UseCurrent {
                        expected_settings_revision: settings.thread_revision,
                        expected_policy_epoch: settings.effective.policy_epoch,
                    },
                }).unwrap() else { panic!("reserve the turn") };
            let operation = reserved.operation_id;
            let MutationReply::Committed { value: AdmissionOutput::Admitted { first_generation, .. }, .. } =
                attachment.client.admit_reserved(SurfaceRequestId::new(), operation.clone(), reserved.lease.lease_id).unwrap()
                else { panic!("admit the turn") };
            let mut subscription = surface.claim_subscription(&attachment.subscription).unwrap();
            let deadline = std::time::Instant::now() + TEST_TIMEOUT;
            loop {
                let Some(SurfaceSubscriptionItem::Batch { batch }) = subscription.recv_timeout(
                    deadline.saturating_duration_since(std::time::Instant::now()),
                ) else { panic!("foreground prefix") };
                if batch.events.as_slice().iter().any(|entry| matches!(&entry.event,
                    crate::surface::SurfaceEvent::Assistant(crate::surface::AssistantPatch::Delta { text, .. })
                        if text.as_str() == PREFIX)) {
                    break;
                }
            }
            assert!(matches!(attachment.client.transfer_background(SurfaceRequestId::new(),
                BackgroundTarget::ActiveGeneration { fence: first_generation }).unwrap(),
                MutationReply::Committed { value: TransferBackgroundOutput::HandedOff { .. }, .. }));
        }).await.unwrap();
        std::fs::write(marker, "").unwrap();

        if let Some((read, live_write, live_daemon)) = acp {
            let (_, live) = wait_for_phase(read, "terminal", String::new()).await;
            let (read, replay_write, replay_daemon) = load().await;
            let (_, replay) = wait_for_phase(read, "ready", String::new()).await;
            assert_eq!(live, REPLY);
            assert_eq!(replay, REPLY);
            drop((live_write, replay_write));
            for daemon in [live_daemon, replay_daemon] {
                tokio::time::timeout(TEST_TIMEOUT, daemon).await.unwrap().unwrap().unwrap();
            }
        }
        if let Some((live_connection, live, live_daemon)) = attached {
            tokio::time::timeout(TEST_TIMEOUT, async {
                while !live.1.get() {
                    tokio::task::yield_now().await;
                }
            }).await.expect("attach observed the background turn end");
            let (replay_connection, replay, replay_daemon) = attach().await;
            assert_eq!(live.0.borrow().concat(), REPLY);
            assert_eq!(*replay.0.borrow(), [REPLY]);
            drop((live_connection, replay_connection));
            for daemon in [live_daemon, replay_daemon] {
                tokio::time::timeout(TEST_TIMEOUT, daemon).await.unwrap().unwrap().unwrap();
            }
        }
        host.shutdown().unwrap();
    });
}

#[test]
fn production_connection_routes_standard_interactions_and_fails_unnegotiated_extensions_closed()
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(StandardInteractionExecutor {
            behaviors: Mutex::new(vec![
                StandardInteractionBehavior::ToolApproval,
                StandardInteractionBehavior::PermissionRequest,
                StandardInteractionBehavior::UserInput,
                StandardInteractionBehavior::McpElicitation,
            ]),
            outcome_tx,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0")),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("standard tool approval".to_string())],
            ),
        )
        .await;
        let mut permission_requests = 0;
        let approval_prompt = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "session/request_permission" {
                permission_requests += 1;
                assert_eq!(
                    value["params"]["options"]
                        .as_array()
                        .expect("permission options")
                        .len(),
                    2
                );
                write_raw_response(
                    &mut client_write,
                    value["id"].as_i64().expect("permission request id"),
                    serde_json::to_value(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Cancelled,
                    ))
                    .unwrap(),
                )
                .await;
            } else if value.get("id").and_then(Value::as_i64) == Some(3) {
                break value;
            }
        };
        assert_eq!(approval_prompt["result"]["stopReason"], "end_turn");
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            StandardInteractionOutcome::ToolApproval(ApprovalDecision::Deny)
        );

        write_request(
            &mut client_write,
            20,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let permission_session =
            read_response(&mut client_read, 20).await["result"]["sessionId"]
                .as_str()
                .expect("permission session id")
                .to_string();
        write_request(
            &mut client_write,
            4,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(permission_session),
                vec![ContentBlock::from(
                    "standard permission request".to_string(),
                )],
            ),
        )
        .await;
        let permission_prompt = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "session/request_permission" {
                permission_requests += 1;
                assert_eq!(
                    value["params"]["options"]
                        .as_array()
                        .expect("permission options")
                        .len(),
                    5
                );
                assert!(value["params"]["toolCall"]["rawInput"].is_object());
                write_raw_response(
                    &mut client_write,
                    value["id"].as_i64().expect("permission request id"),
                    serde_json::to_value(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Selected(
                            agent_client_protocol::schema::v1::SelectedPermissionOutcome::new(
                                "reject_once",
                            ),
                        ),
                    ))
                    .unwrap(),
                )
                .await;
            } else if value.get("id").and_then(Value::as_i64) == Some(4) {
                break value;
            }
        };
        assert_eq!(permission_prompt["result"]["stopReason"], "end_turn");
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            StandardInteractionOutcome::PermissionRequest(PermissionResponseDecision::Deny)
        );

        // A question nobody can answer is refused and the turn goes on; an
        // MCP elicitation nobody can answer still fails the turn closed.
        for (index, (request_id, prompt, expected, turn_fails)) in [
            (
                5,
                "extensionless user input",
                StandardInteractionOutcome::UserInputRefused,
                false,
            ),
            (
                6,
                "extensionless MCP elicitation",
                StandardInteractionOutcome::McpElicitation(McpElicitationResponse::Decline),
                true,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let session_request_id = 21 + index as i64;
            write_request(
                &mut client_write,
                session_request_id,
                "session/new",
                NewSessionRequest::new(cwd.path().to_path_buf()),
            )
            .await;
            let new_session = read_response(&mut client_read, session_request_id).await;
            let interaction_session_id = new_session["result"]["sessionId"]
                .as_str()
                .expect("interaction session id")
                .to_string();
            write_request(
                &mut client_write,
                request_id,
                "session/prompt",
                PromptRequest::new(
                    SessionId::new(interaction_session_id),
                    vec![ContentBlock::from(prompt.to_string())],
                ),
            )
            .await;
            let response = loop {
                let value = read_value(&mut client_read).await;
                assert_ne!(
                    value["method"], "session/request_permission",
                    "extension-only interaction reached standard ACP wire: {prompt}"
                );
                assert_ne!(
                    value["method"],
                    format!("_{}", crate::acp::agent::ORCA_ACP_USER_INPUT_METHOD),
                    "unnegotiated user input extension reached ACP wire"
                );
                assert_ne!(
                    value["method"],
                    format!("_{}", crate::acp::agent::ORCA_ACP_MCP_ELICITATION_METHOD),
                    "unnegotiated MCP extension reached ACP wire"
                );
                if value.get("id").and_then(Value::as_i64) == Some(request_id) {
                    break value;
                }
            };
            if turn_fails {
                assert!(
                    response.get("error").is_some(),
                    "unexpected prompt: {response}"
                );
            } else {
                assert_eq!(
                    response["result"]["stopReason"], "end_turn",
                    "unexpected prompt: {response}"
                );
            }
            assert_eq!(
                outcome_rx
                    .recv_timeout(TEST_TIMEOUT)
                    .unwrap_or_else(|error| panic!("missing {prompt} outcome: {error:?}")),
                expected
            );
        }
        assert_eq!(permission_requests, 2);

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

#[test]
fn production_connection_routes_negotiated_user_input_and_mcp_extensions() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(StandardInteractionExecutor {
            behaviors: Mutex::new(vec![
                StandardInteractionBehavior::UserInput,
                StandardInteractionBehavior::McpElicitation,
            ]),
            outcome_tx,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);
        let mut meta = serde_json::Map::new();
        meta.insert(
            crate::acp::agent::ORCA_ACP_INTERACTION_CAPABILITIES_META_KEY.to_string(),
            json!({
                "version": 1,
                "userInput": true,
                "mcpElicitation": true,
            }),
        );
        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("extension-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().meta(meta)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        for (index, (prompt, expected_method)) in [
            (
                "negotiated user input",
                format!("_{}", crate::acp::agent::ORCA_ACP_USER_INPUT_METHOD),
            ),
            (
                "negotiated MCP elicitation",
                format!("_{}", crate::acp::agent::ORCA_ACP_MCP_ELICITATION_METHOD),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let new_session_id = 10 + index as i64;
            let prompt_id = 20 + index as i64;
            write_request(
                &mut client_write,
                new_session_id,
                "session/new",
                NewSessionRequest::new(cwd.path().to_path_buf()),
            )
            .await;
            let session_id =
                read_response(&mut client_read, new_session_id).await["result"]["sessionId"]
                    .as_str()
                    .expect("extension session id")
                    .to_string();
            write_request(
                &mut client_write,
                prompt_id,
                "session/prompt",
                PromptRequest::new(
                    SessionId::new(session_id.clone()),
                    vec![ContentBlock::from(prompt.to_string())],
                ),
            )
            .await;
            let extension_request = loop {
                let value = read_value(&mut client_read).await;
                if value["method"] == expected_method {
                    break value;
                }
            };
            assert_eq!(extension_request["params"]["version"], 1);
            assert_eq!(extension_request["params"]["sessionId"], session_id);
            let interaction_id = extension_request["params"]["interactionId"]
                .as_str()
                .expect("extension interaction id")
                .to_string();
            let response = if index == 0 {
                assert_eq!(
                    extension_request["params"]["request"]["question"],
                    "Continue?"
                );
                assert_eq!(
                    extension_request["params"]["request"]["suggestions"],
                    json!(["yes", "no"])
                );
                json!({
                    "version": 1,
                    "sessionId": session_id,
                    "interactionId": interaction_id,
                    "response": { "outcome": "answer", "value": "yes" },
                })
            } else {
                assert_eq!(extension_request["params"]["serverName"], "docs");
                assert_eq!(extension_request["params"]["request"]["mode"], "url");
                json!({
                    "version": 1,
                    "sessionId": session_id,
                    "interactionId": interaction_id,
                    "response": { "outcome": "decline" },
                })
            };
            write_raw_response(
                &mut client_write,
                extension_request["id"]
                    .as_i64()
                    .expect("extension request id"),
                response,
            )
            .await;
            let prompt_response = read_response(&mut client_read, prompt_id).await;
            assert_eq!(prompt_response["result"]["stopReason"], "end_turn");
            let outcome = outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap();
            if index == 0 {
                assert_eq!(
                    outcome,
                    StandardInteractionOutcome::UserInput(Some("yes".to_string()))
                );
            } else {
                assert_eq!(
                    outcome,
                    StandardInteractionOutcome::McpElicitation(McpElicitationResponse::Decline)
                );
            }
        }

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

#[test]
fn production_connection_routes_read_text_file_through_runtime_owned_capability_call() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (content_tx, content_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(ReadTextFileExecutor { content_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(
                    ClientCapabilities::new()
                        .fs(FileSystemCapabilities::new().read_text_file(true)),
                ),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("read notes".to_string())],
            ),
        )
        .await;

        let read_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "fs/read_text_file" {
                break value;
            }
        };
        assert_eq!(read_request["params"]["sessionId"], session_id);
        assert_eq!(
            read_request["params"]["path"],
            test_absolute_path("orca-acp-notes.txt")
                .display()
                .to_string()
        );
        assert_eq!(read_request["params"]["line"], 2);
        assert_eq!(read_request["params"]["limit"], 3);
        let written_before_response = persisted_capability_is_written(
            &transcript_path,
            crate::surface::SurfaceCapabilityCallKind::ReadTextFile,
        );
        let read_id = read_request["id"].as_i64().expect("reverse request id");
        write_raw_response(
            &mut client_write,
            read_id,
            json!({ "content": "line two\nline three\nline four\n" }),
        )
        .await;

        let prompt = read_response(&mut client_read, 3).await;
        assert_eq!(prompt["result"]["stopReason"], "end_turn");
        assert_eq!(
            content_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            "line two\nline three\nline four\n"
        );

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
        assert!(
            written_before_response,
            "read request reached the client before WrittenAwaitingResponse was durable"
        );
    });
}

#[test]
fn shared_connections_scope_read_text_file_responses_and_fail_closed() {
    use crate::surface::{SurfaceCapabilityCallState, SurfaceEvent, ToolPatch};

    #[derive(Clone, Copy, Debug)]
    enum Completion {
        OwnerResponse,
        Cancel,
        Disconnect,
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        for completion in [
            Completion::OwnerResponse,
            Completion::Cancel,
            Completion::Disconnect,
        ] {
            let (content_tx, content_rx) = std::sync::mpsc::sync_channel(1);
            let host =
                RuntimeHost::start_with_executor(Arc::new(ReadTextFileExecutor { content_tx }))
                    .unwrap();
            let cwd = tempfile::tempdir().unwrap();
            let config = test_config(cwd.path().canonicalize().unwrap());
            let shared = super::super::shared::SharedSessions::default();
            let (owner, server) = tokio::io::duplex(64 * 1024);
            let (owner_read, mut owner_write) = tokio::io::split(owner);
            let (server_read, server_write) = tokio::io::split(server);
            let mut owner_connection = tokio::task::spawn_local(run_shared_connection(
                host.surface_handle(),
                config.clone(),
                server_read,
                server_write,
                shared.clone(),
            ));
            let mut owner_read = BufReader::new(owner_read);
            let (observer, server) = tokio::io::duplex(64 * 1024);
            let (observer_read, mut observer_write) = tokio::io::split(observer);
            let (server_read, server_write) = tokio::io::split(server);
            let mut observer_connection = tokio::task::spawn_local(run_shared_connection(
                host.surface_handle(),
                config.clone(),
                server_read,
                server_write,
                shared,
            ));
            let mut observer_read = BufReader::new(observer_read);
            for writer in [&mut owner_write, &mut observer_write] {
                write_request(
                    writer,
                    1,
                    "initialize",
                    InitializeRequest::new(ProtocolVersion::V1).client_capabilities(
                        ClientCapabilities::new()
                            .fs(FileSystemCapabilities::new().read_text_file(true))
                            .meta(super::super::observer::metadata(json!({"version": 1}))),
                    ),
                )
                .await;
            }
            for reader in [&mut owner_read, &mut observer_read] {
                let initialized = read_response(reader, 1).await;
                assert_eq!(initialized["result"]["protocolVersion"], 1);
            }

            // Session creation does not confer ownership of a later client's turn.
            write_request(
                &mut observer_write,
                2,
                "session/new",
                NewSessionRequest::new(config.cwd.clone().unwrap()),
            )
            .await;
            let created = read_response(&mut observer_read, 2).await;
            let session_id = created["result"]["sessionId"]
                .as_str()
                .expect("shared session id")
                .to_string();
            write_request(
                &mut owner_write,
                2,
                "session/load",
                LoadSessionRequest::new(
                    SessionId::new(session_id.clone()),
                    config.cwd.clone().unwrap(),
                ),
            )
            .await;
            let loaded = read_response(&mut owner_read, 2).await;
            assert!(loaded.get("result").is_some(), "{loaded}");
            let transcript_path = crate::thread_store::find_session_path(&session_id, true)
                .unwrap()
                .expect("recording shared ACP session path");
            let read_call_states = || {
                persisted_surface_events(&transcript_path)
                    .into_iter()
                    .filter_map(|event| match event {
                        SurfaceEvent::Tool(ToolPatch::CapabilityCallChanged { call })
                            if call.kind == SurfaceCapabilityCallKind::ReadTextFile =>
                        {
                            Some(call.state)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let assert_observer_frame = |frame: &Value| {
                assert_ne!(
                    frame["method"], "fs/read_text_file",
                    "{completion:?}: reverse request leaked to observer: {frame}"
                );
                assert_ne!(
                    frame["id"], 3,
                    "{completion:?}: prompt response leaked to observer: {frame}"
                );
            };
            write_request(
                &mut owner_write,
                3,
                "session/prompt",
                PromptRequest::new(
                    SessionId::new(session_id.clone()),
                    vec![ContentBlock::from("read notes".to_string())],
                ),
            )
            .await;
            let read_request = loop {
                let frame = read_value(&mut owner_read).await;
                assert_ne!(
                    frame["id"], 3,
                    "prompt ended before reverse request: {frame}"
                );
                if frame["method"] == "fs/read_text_file" {
                    break frame;
                }
            };
            assert_eq!(read_request["params"]["sessionId"], session_id);
            assert_eq!(
                read_request["params"]["path"],
                test_absolute_path("orca-acp-notes.txt")
                    .display()
                    .to_string()
            );
            assert_eq!(read_request["params"]["line"], 2);
            assert_eq!(read_request["params"]["limit"], 3);
            let read_id = read_request["id"]
                .as_i64()
                .expect("numeric reverse request id");
            write_raw_response(
                &mut observer_write,
                read_id,
                json!({"content": "spoofed observer content"}),
            )
            .await;

            // Round-trip both connections before inspecting the outstanding runtime call.
            write_request(
                &mut observer_write,
                4,
                "session/list",
                json!({"cwd": config.cwd}),
            )
            .await;
            loop {
                let frame = read_value(&mut observer_read).await;
                assert_observer_frame(&frame);
                if frame["id"] == 4 {
                    assert!(frame.get("result").is_some(), "{frame}");
                    break;
                }
            }
            write_request(
                &mut owner_write,
                4,
                "session/list",
                json!({"cwd": config.cwd}),
            )
            .await;
            loop {
                let frame = read_value(&mut owner_read).await;
                assert_ne!(
                    frame["id"], 3,
                    "observer completed the owner's prompt: {frame}"
                );
                if frame["id"] == 4 {
                    assert!(frame.get("result").is_some(), "{frame}");
                    break;
                }
            }
            assert_eq!(
                content_rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty),
                "{completion:?}: observer supplied content to the runtime"
            );
            assert_eq!(
                read_call_states().last(),
                Some(&SurfaceCapabilityCallState::WrittenAwaitingResponse),
                "{completion:?}: observer settled the outstanding capability"
            );

            match completion {
                Completion::OwnerResponse => {
                    write_raw_response(
                        &mut owner_write,
                        read_id,
                        json!({"content": "owner-supplied content"}),
                    )
                    .await;
                    let prompt = read_response(&mut owner_read, 3).await;
                    assert_eq!(prompt["result"]["stopReason"], "end_turn", "{prompt}");
                    assert_eq!(
                        content_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
                        "owner-supplied content"
                    );
                }
                Completion::Cancel => {
                    write_notification(
                        &mut owner_write,
                        "session/cancel",
                        CancelNotification::new(SessionId::new(session_id.clone())),
                    )
                    .await;
                    let prompt = read_response(&mut owner_read, 3).await;
                    assert_eq!(prompt["result"]["stopReason"], "cancelled", "{prompt}");
                    write_raw_response(
                        &mut owner_write,
                        read_id,
                        json!({"content": "late owner content"}),
                    )
                    .await;
                    write_request(
                        &mut owner_write,
                        5,
                        "session/list",
                        json!({"cwd": config.cwd}),
                    )
                    .await;
                    let barrier = read_response(&mut owner_read, 5).await;
                    assert!(barrier.get("result").is_some(), "{barrier}");
                }
                Completion::Disconnect => {}
            }
            owner_write.shutdown().await.unwrap();
            drop(owner_write);
            drop(owner_read);

            let terminal = loop {
                let frame = read_value(&mut observer_read).await;
                assert_observer_frame(&frame);
                if frame["params"]["_meta"]["orca.dev/projection"]["phase"] == "terminal" {
                    break frame;
                }
            };
            assert_eq!(terminal["params"]["sessionId"], session_id);
            let outcome = &terminal["params"]["_meta"]["orca.dev/projection"];
            match completion {
                Completion::OwnerResponse => assert_eq!(outcome["stopReason"], "end_turn"),
                Completion::Cancel => assert_eq!(outcome["stopReason"], "cancelled"),
                // The same standard error the owner's prompt gets.
                Completion::Disconnect => {
                    assert_eq!(outcome["error"]["code"], -32603, "{terminal}");
                    assert!(
                        outcome["error"]["data"]
                            .as_str()
                            .is_some_and(|error| !error.is_empty()),
                        "owner disconnect must fail the pending read: {terminal}"
                    );
                }
            }
            write_raw_response(
                &mut observer_write,
                read_id,
                json!({"content": "late observer content"}),
            )
            .await;
            write_request(
                &mut observer_write,
                5,
                "session/list",
                json!({"cwd": config.cwd}),
            )
            .await;
            loop {
                let frame = read_value(&mut observer_read).await;
                assert_observer_frame(&frame);
                if frame["id"] == 5 {
                    assert!(frame.get("result").is_some(), "{frame}");
                    break;
                }
            }
            let states = read_call_states();
            if matches!(completion, Completion::OwnerResponse) {
                assert!(matches!(
                    states.last(),
                    Some(SurfaceCapabilityCallState::Completed { .. })
                ));
            } else {
                assert!(
                    matches!(
                        states.last(),
                        Some(SurfaceCapabilityCallState::ObservationUnavailable { .. })
                    ),
                    "{completion:?}: {states:?}"
                );
                assert!(
                    !states.iter().any(|state| matches!(
                        state,
                        SurfaceCapabilityCallState::Completed { .. }
                    )),
                    "{completion:?}: interrupted read accepted content"
                );
            }
            assert_eq!(
                content_rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty),
                "{completion:?}: late response supplied content"
            );
            observer_write.shutdown().await.unwrap();
            for (is_owner, connection) in [
                (true, &mut owner_connection),
                (false, &mut observer_connection),
            ] {
                let result = tokio::time::timeout(TEST_TIMEOUT, &mut *connection).await;
                if result.is_err() {
                    connection.abort();
                    let _ = connection.await;
                    panic!("{completion:?}: shared connection shutdown timed out");
                }
                let result = result
                    .expect("bounded connection shutdown")
                    .expect("shared connection task");
                if is_owner && matches!(completion, Completion::Disconnect) {
                    assert!(
                        matches!(
                            result,
                            Ok(())
                                | Err(RpcFacadeError::Write {
                                    kind: io::ErrorKind::BrokenPipe,
                                    ..
                                })
                                | Err(RpcFacadeError::Flush {
                                    kind: io::ErrorKind::BrokenPipe,
                                    ..
                                })
                        ),
                        "unexpected owner disconnect error: {result:?}"
                    );
                } else {
                    result.expect("clean shared connection");
                }
            }
            host.shutdown().unwrap();
        }
    });
}

/// Reports whether each turn's tool list offers `ask_user_question`.
struct QuestionOfferExecutor {
    offered_tx: std::sync::mpsc::SyncSender<bool>,
}

impl ThreadOperationExecutor for QuestionOfferExecutor {
    fn run_turn(
        &self,
        _thread: &mut RuntimeThread,
        _request: &HostedTurnRequest,
        generation: &GenerationContext,
        _events: &mut EventFactory,
        _writer: &mut (dyn io::Write + Send),
        _cancel: &CancelToken,
    ) -> io::Result<ThreadOperationOutcome> {
        let config = generation.config();
        let provider = crate::tool_invocation::provider_config_for_agent_loop(
            config,
            config.cwd.as_deref().expect("session cwd"),
            0,
            &orca_core::subagent_types::SubagentType::General,
            crate::tool_invocation::AgentToolPolicyContext::unrestricted(),
            &orca_mcp::McpRegistry::default(),
            &crate::extension::ExtensionData::new("acp-daemon-question-tool"),
        );
        let offered = provider
            .tools_override
            .expect("tool list")
            .iter()
            .any(|tool| tool.name == "ask_user_question");
        self.offered_tx.send(offered).unwrap();
        Ok(RunStatus::Success.into())
    }
}

#[test]
fn a_daemon_turn_offers_ask_user_question_only_when_its_client_can_answer() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (offered_tx, offered_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(QuestionOfferExecutor { offered_tx }))
            .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let config = test_config(cwd.path().canonicalize().unwrap());
        let shared = super::super::shared::SharedSessions::default();
        // `asker` declares userInput and can answer a question; `silent` cannot.
        let mut clients = Vec::new();
        for user_input in [true, false] {
            let (client, server) = tokio::io::duplex(64 * 1024);
            let (client_read, mut client_write) = tokio::io::split(client);
            let (server_read, server_write) = tokio::io::split(server);
            let connection = tokio::task::spawn_local(run_shared_connection(
                host.surface_handle(),
                config.clone(),
                server_read,
                server_write,
                shared.clone(),
            ));
            let mut client_read = BufReader::new(client_read);
            let mut meta = serde_json::Map::new();
            meta.insert(
                crate::acp::agent::ORCA_ACP_INTERACTION_CAPABILITIES_META_KEY.to_string(),
                json!({"version": 1, "userInput": user_input}),
            );
            write_request(
                &mut client_write,
                1,
                "initialize",
                InitializeRequest::new(ProtocolVersion::V1)
                    .client_capabilities(ClientCapabilities::new().meta(meta)),
            )
            .await;
            let initialized = read_response(&mut client_read, 1).await;
            assert_eq!(initialized["result"]["protocolVersion"], 1);
            clients.push((client_read, client_write, connection));
        }
        let mut next_id = 2;
        // Each case: who opens the thread, who joins it, who prompts, and
        // whether that turn may offer the question tool.
        for (opener, prompter, offered) in [(0, 1, false), (0, 0, true), (1, 0, true)] {
            let joiner = 1 - opener;
            let (open_read, open_write, _) = &mut clients[opener];
            write_request(
                open_write,
                next_id,
                "session/new",
                NewSessionRequest::new(config.cwd.clone().unwrap()),
            )
            .await;
            let created = read_response(open_read, next_id).await;
            let session_id = created["result"]["sessionId"]
                .as_str()
                .unwrap_or_else(|| panic!("shared session id: {created}"))
                .to_string();
            next_id += 1;
            let (join_read, join_write, _) = &mut clients[joiner];
            write_request(
                join_write,
                next_id,
                "session/load",
                LoadSessionRequest::new(
                    SessionId::new(session_id.clone()),
                    config.cwd.clone().unwrap(),
                ),
            )
            .await;
            let loaded = read_response(join_read, next_id).await;
            assert!(loaded.get("result").is_some(), "{loaded}");
            next_id += 1;
            let (prompt_read, prompt_write, _) = &mut clients[prompter];
            write_request(
                prompt_write,
                next_id,
                "session/prompt",
                PromptRequest::new(
                    SessionId::new(session_id),
                    vec![ContentBlock::from("Clean up this folder".to_string())],
                ),
            )
            .await;
            let prompted = read_response(prompt_read, next_id).await;
            assert_eq!(prompted["result"]["stopReason"], "end_turn", "{prompted}");
            next_id += 1;
            assert_eq!(
                offered_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
                offered,
                "opened by client {opener}, prompted by client {prompter}"
            );
        }
        for (_, mut client_write, connection) in clients {
            client_write.shutdown().await.unwrap();
            tokio::time::timeout(TEST_TIMEOUT, connection)
                .await
                .expect("shared connection shutdown")
                .expect("shared connection task")
                .expect("clean shared connection");
        }
        host.shutdown().unwrap();
    });
}

#[test]
fn production_connection_routes_write_text_file_after_runtime_delivery_barrier() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(WriteTextFileExecutor { outcome_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(
                    ClientCapabilities::new()
                        .fs(FileSystemCapabilities::new().write_text_file(true)),
                ),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("write output".to_string())],
            ),
        )
        .await;

        let write_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "fs/write_text_file" {
                break value;
            }
        };
        assert_eq!(write_request["params"]["sessionId"], session_id);
        assert_eq!(
            write_request["params"]["path"],
            test_absolute_path("orca-acp-output.txt")
                .display()
                .to_string()
        );
        assert_eq!(write_request["params"]["content"], "written by Orca\n");
        assert!(
            outcome_rx.try_recv().is_err(),
            "tool waiter completed before the physical response"
        );
        let write_id = write_request["id"].as_i64().expect("reverse request id");
        write_raw_response(&mut client_write, write_id, json!({})).await;

        let prompt = read_response(&mut client_read, 3).await;
        assert_eq!(prompt["result"]["stopReason"], "end_turn");
        assert_eq!(outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(), Ok(()));

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

#[test]
fn production_connection_releases_runtime_owned_terminal_before_tool_resumes() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(TerminalCreateExecutor {
            outcome_tx,
            created_tx: None,
            continue_rx: None,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("create terminal".to_string())],
            ),
        )
        .await;

        let create_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break value;
            }
        };
        assert_eq!(create_request["params"]["sessionId"], session_id);
        assert_eq!(create_request["params"]["command"], "printf");
        assert_eq!(create_request["params"]["args"], json!(["hello"]));
        assert_eq!(
            create_request["params"]["cwd"],
            test_absolute_path("orca-acp-workspace")
                .display()
                .to_string()
        );
        assert!(
            outcome_rx.try_recv().is_err(),
            "tool waiter completed before the terminal identity was durable"
        );
        let request_id = create_request["id"]
            .as_i64()
            .expect("terminal reverse request id");
        write_raw_response(
            &mut client_write,
            request_id,
            json!({"terminalId":"terminal-1"}),
        )
        .await;

        let kill_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/kill" {
                break value;
            }
        };
        assert_eq!(kill_request["params"]["terminalId"], "terminal-1");
        assert!(
            outcome_rx.try_recv().is_err(),
            "tool resumed before terminal kill settled"
        );
        let kill_id = kill_request["id"].as_i64().expect("terminal kill id");
        write_raw_response(&mut client_write, kill_id, json!({})).await;

        let release_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/release" {
                break value;
            }
        };
        assert_eq!(release_request["params"]["terminalId"], "terminal-1");
        assert!(
            outcome_rx.try_recv().is_err(),
            "tool resumed before terminal release settled"
        );
        let release_id = release_request["id"].as_i64().expect("terminal release id");
        write_raw_response(&mut client_write, release_id, json!({})).await;

        let prompt = read_response(&mut client_read, 3).await;
        assert_eq!(prompt["result"]["stopReason"], "end_turn");
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            Ok("terminal-1".to_string())
        );

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
        assert_persisted_terminal_released(&transcript_path, "terminal-1");
    });
}

#[test]
fn production_connection_observes_terminal_output_and_exit_before_release() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(TerminalObserveExecutor { outcome_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("observe terminal".to_string())],
            ),
        )
        .await;

        let create_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break value;
            }
        };
        write_raw_response(
            &mut client_write,
            create_request["id"].as_i64().expect("terminal create id"),
            json!({"terminalId":"terminal-observe"}),
        )
        .await;

        let output_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/output" {
                break value;
            }
        };
        assert_eq!(output_request["params"]["terminalId"], "terminal-observe");
        assert_persisted_capability_written(
            &transcript_path,
            crate::surface::SurfaceCapabilityCallKind::TerminalOutput,
        );
        assert!(
            outcome_rx.try_recv().is_err(),
            "tool resumed before terminal output settled"
        );
        write_raw_response(
            &mut client_write,
            output_request["id"].as_i64().expect("terminal output id"),
            json!({
                "output":"hello",
                "truncated":false,
                "exitStatus":{"exitCode":0,"signal":null}
            }),
        )
        .await;

        let wait_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/wait_for_exit" {
                break value;
            }
        };
        assert_eq!(wait_request["params"]["terminalId"], "terminal-observe");
        assert_persisted_capability_written(
            &transcript_path,
            crate::surface::SurfaceCapabilityCallKind::TerminalWaitForExit,
        );
        assert_persisted_terminal_observation(
            &transcript_path,
            crate::surface::SurfaceCapabilityCallKind::TerminalOutput,
        );
        assert!(
            outcome_rx.try_recv().is_err(),
            "tool resumed before terminal exit settled"
        );
        write_raw_response(
            &mut client_write,
            wait_request["id"].as_i64().expect("terminal wait id"),
            json!({"exitCode":0,"signal":null}),
        )
        .await;

        let kill_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/kill" {
                break value;
            }
        };
        assert_persisted_terminal_observation(
            &transcript_path,
            crate::surface::SurfaceCapabilityCallKind::TerminalWaitForExit,
        );
        write_raw_response(
            &mut client_write,
            kill_request["id"].as_i64().expect("terminal kill id"),
            json!({}),
        )
        .await;
        let release_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/release" {
                break value;
            }
        };
        write_raw_response(
            &mut client_write,
            release_request["id"].as_i64().expect("terminal release id"),
            json!({}),
        )
        .await;

        let prompt = read_response(&mut client_read, 3).await;
        assert_eq!(prompt["result"]["stopReason"], "end_turn");
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            Ok(("hello".to_string(), false, Some(0), 0))
        );
        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
        assert_persisted_terminal_released(&transcript_path, "terminal-observe");
    });
}

#[test]
fn production_connection_enforces_terminal_wait_canonical_result_limit() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let at_limit = terminal_wait_signal_for_canonical_len(
            crate::surface::ACP_CAPABILITY_RESULT_CANONICAL_BYTE_LIMIT as usize,
        );
        let over_limit = format!("{at_limit}x");
        run_terminal_wait_boundary_case(at_limit, true).await;
        run_terminal_wait_boundary_case(over_limit, false).await;
    });
}

async fn run_terminal_wait_boundary_case(signal: String, expect_completed: bool) {
    let expected_signal_len = signal.len();
    let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
    let host =
        RuntimeHost::start_with_executor(Arc::new(TerminalWaitBoundaryExecutor { outcome_tx }))
            .unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (client_read, mut client_write) = tokio::io::split(client);
    let (server_read, server_write) = tokio::io::split(server);
    let connection = tokio::task::spawn_local(run_connection(
        host.surface_handle(),
        test_config(cwd.path().to_path_buf()),
        server_read,
        server_write,
    ));
    let mut client_read = BufReader::new(client_read);

    write_request(
        &mut client_write,
        1,
        "initialize",
        InitializeRequest::new(ProtocolVersion::V1)
            .client_info(Implementation::new("bounded-test", "0.0.0"))
            .client_capabilities(ClientCapabilities::new().terminal(true)),
    )
    .await;
    let _ = read_response(&mut client_read, 1).await;
    write_request(
        &mut client_write,
        2,
        "session/new",
        NewSessionRequest::new(cwd.path().to_path_buf()),
    )
    .await;
    let new_session = read_response(&mut client_read, 2).await;
    let session_id = new_session["result"]["sessionId"]
        .as_str()
        .expect("session id")
        .to_string();
    let transcript_path = crate::thread_store::find_session_path(&session_id, true)
        .unwrap()
        .expect("recording ACP session path");
    write_request(
        &mut client_write,
        3,
        "session/prompt",
        PromptRequest::new(
            SessionId::new(session_id),
            vec![ContentBlock::from("wait for terminal boundary".to_string())],
        ),
    )
    .await;

    let create_request = loop {
        let value = read_value(&mut client_read).await;
        if value["method"] == "terminal/create" {
            break value;
        }
    };
    write_raw_response(
        &mut client_write,
        create_request["id"].as_i64().expect("terminal create id"),
        json!({"terminalId":"terminal-wait-boundary"}),
    )
    .await;
    let wait_request = loop {
        let value = read_value(&mut client_read).await;
        if value["method"] == "terminal/wait_for_exit" {
            break value;
        }
    };
    write_raw_response(
        &mut client_write,
        wait_request["id"].as_i64().expect("terminal wait id"),
        json!({"exitCode":0,"signal":signal}),
    )
    .await;
    let kill_request = loop {
        let value = read_value(&mut client_read).await;
        if value["method"] == "terminal/kill" {
            break value;
        }
    };
    write_raw_response(
        &mut client_write,
        kill_request["id"].as_i64().expect("terminal kill id"),
        json!({}),
    )
    .await;
    let release_request = loop {
        let value = read_value(&mut client_read).await;
        if value["method"] == "terminal/release" {
            break value;
        }
    };
    write_raw_response(
        &mut client_write,
        release_request["id"].as_i64().expect("terminal release id"),
        json!({}),
    )
    .await;

    let prompt = read_response(&mut client_read, 3).await;
    let outcome = outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap();
    if expect_completed {
        assert_eq!(prompt["result"]["stopReason"], "end_turn");
        assert_eq!(outcome, Ok(expected_signal_len));
    } else {
        assert!(prompt.get("error").is_some(), "unexpected prompt: {prompt}");
        assert_eq!(outcome, Err(io::ErrorKind::InvalidData));
    }

    client_write.shutdown().await.unwrap();
    tokio::time::timeout(TEST_TIMEOUT, connection)
        .await
        .expect("connection shutdown")
        .expect("connection task")
        .expect("clean connection");
    host.shutdown().unwrap();
    assert_persisted_terminal_wait_limit_state(&transcript_path, expect_completed);
}

fn terminal_wait_signal_for_canonical_len(target: usize) -> String {
    let sample = crate::surface::CapabilityCallResult::TerminalExitObserved {
        exit_status: crate::surface::SurfaceTerminalExitStatus {
            exit_code: Some(0),
            signal: Some(crate::surface::NonEmptyText::try_new("x").unwrap()),
        },
    };
    let sample_len = serde_json::to_vec(&sample).unwrap().len();
    let signal_len = target
        .checked_sub(sample_len - 1)
        .expect("canonical capability target exceeds fixed encoding overhead");
    let signal = "x".repeat(signal_len);
    let result = crate::surface::CapabilityCallResult::TerminalExitObserved {
        exit_status: crate::surface::SurfaceTerminalExitStatus {
            exit_code: Some(0),
            signal: Some(crate::surface::NonEmptyText::try_new(signal.clone()).unwrap()),
        },
    };
    assert_eq!(serde_json::to_vec(&result).unwrap().len(), target);
    signal
}

#[test]
fn concurrent_terminals_from_one_tool_keep_cleanup_identity_exact() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(MultiTerminalCreateExecutor {
            outcome_tx,
            created_tx: None,
            continue_rx: None,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("create two terminals".to_string())],
            ),
        )
        .await;

        for terminal_id in ["terminal-a", "terminal-b"] {
            let create_request = loop {
                let value = read_value(&mut client_read).await;
                if value["method"] == "terminal/create" {
                    break value;
                }
            };
            write_raw_response(
                &mut client_write,
                create_request["id"].as_i64().expect("terminal create id"),
                json!({"terminalId": terminal_id}),
            )
            .await;
        }

        let mut cleanups = Vec::new();
        for _ in 0..3 {
            let cleanup_request = loop {
                let value = read_value(&mut client_read).await;
                if matches!(
                    value["method"].as_str(),
                    Some("terminal/kill" | "terminal/release")
                ) {
                    break value;
                }
            };
            let method = cleanup_request["method"]
                .as_str()
                .expect("cleanup method")
                .to_string();
            let terminal_id = cleanup_request["params"]["terminalId"]
                .as_str()
                .expect("cleanup terminal id")
                .to_string();
            cleanups.push((method, terminal_id));
            write_raw_response(
                &mut client_write,
                cleanup_request["id"].as_i64().expect("terminal cleanup id"),
                json!({}),
            )
            .await;
        }
        let killed_terminals = cleanups
            .iter()
            .filter(|(method, _)| method == "terminal/kill")
            .map(|(_, terminal_id)| terminal_id.as_str())
            .collect::<BTreeSet<_>>();
        let released_terminals = cleanups
            .iter()
            .filter(|(method, _)| method == "terminal/release")
            .map(|(_, terminal_id)| terminal_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            killed_terminals,
            BTreeSet::from(["terminal-a", "terminal-b"]),
            "both exact terminal identities must be killed: {cleanups:?}"
        );
        assert_eq!(
            released_terminals.len(),
            1,
            "exactly one terminal release must complete: {cleanups:?}"
        );
        let released_terminal = released_terminals[0];
        assert!(
            killed_terminals.contains(released_terminal),
            "release must preserve one of the exact killed terminal identities: {cleanups:?}"
        );
        let unresolved_terminal = killed_terminals
            .iter()
            .find_map(|terminal_id| {
                (*terminal_id != released_terminal).then_some((*terminal_id).to_string())
            })
            .expect("one killed terminal remains unreleased");
        let outcome_deadline = Instant::now() + TEST_TIMEOUT;
        let mut client_write_closed = false;
        let outcome_result = loop {
            match outcome_rx.try_recv() {
                Ok(result) => break result,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    panic!("multi-terminal outcome channel disconnected")
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            if Instant::now() >= outcome_deadline {
                crate::acp_stall_trace::flush_and_print();
                panic!("multi-terminal outcome timed out");
            }
            if client_write_closed {
                tokio::time::sleep(Duration::from_millis(5)).await;
                continue;
            }
            if let Ok(cleanup_request) =
                tokio::time::timeout(Duration::from_millis(10), read_value(&mut client_read))
                    .await
            {
                assert_eq!(cleanup_request["method"], "terminal/release");
                assert_eq!(cleanup_request["params"]["terminalId"], unresolved_terminal);
                let _ = client_write.shutdown().await;
                client_write_closed = true;
            }
        };
        assert_eq!(outcome_result, Err(io::ErrorKind::Other));
        assert_persisted_terminal_cleanup_ambiguous(
            &transcript_path,
            crate::surface::ExternalEffectKind::TerminalRelease,
            &unresolved_terminal,
        );
        if !client_write_closed {
            let _ = client_write.shutdown().await;
        }
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
        host.shutdown().unwrap();
    });
}

#[test]
fn host_shutdown_settles_two_resident_cleanup_calls_before_one_tool_completion() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(MultiTerminalCreateExecutor {
            outcome_tx,
            created_tx: None,
            continue_rx: None,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("create two terminals".to_string())],
            ),
        )
        .await;
        for terminal_id in ["terminal-resident-a", "terminal-resident-b"] {
            let create_request = loop {
                let value = read_value(&mut client_read).await;
                if value["method"] == "terminal/create" {
                    break value;
                }
            };
            write_raw_response(
                &mut client_write,
                create_request["id"].as_i64().expect("terminal create id"),
                json!({"terminalId": terminal_id}),
            )
            .await;
        }
        let first_cleanup = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/kill" {
                break value;
            }
        };
        assert!(matches!(
            first_cleanup["params"]["terminalId"].as_str(),
            Some("terminal-resident-a" | "terminal-resident-b")
        ));

        tokio::time::timeout(TEST_TIMEOUT, async {
            loop {
                let resident_cleanup_calls = persisted_surface_events(&transcript_path)
                    .into_iter()
                    .filter_map(|event| match event {
                        crate::surface::SurfaceEvent::Tool(
                            crate::surface::ToolPatch::CapabilityCallChanged {
                                call:
                                    crate::surface::SurfaceCapabilityCall {
                                        call_id,
                                        kind:
                                            crate::surface::SurfaceCapabilityCallKind::TerminalKill,
                                        state:
                                            crate::surface::SurfaceCapabilityCallState::Prepared
                                            | crate::surface::SurfaceCapabilityCallState::DeliveryPossible
                                            | crate::surface::SurfaceCapabilityCallState::WrittenAwaitingResponse,
                                        ..
                                    },
                            },
                        ) => Some(call_id),
                        _ => None,
                    })
                    .collect::<BTreeSet<_>>();
                if resident_cleanup_calls.len() == 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both cleanup calls became runtime-resident");

        let mut shutdown = tokio::task::spawn_blocking(move || host.shutdown());
        let shutdown_result = tokio::time::timeout(TEST_TIMEOUT, &mut shutdown).await;
        if shutdown_result.is_err() {
            let _ = client_write.shutdown().await;
            drop(client_read);
            let _ = tokio::time::timeout(TEST_TIMEOUT, &mut shutdown).await;
            let diagnostics = persisted_surface_events(&transcript_path)
                .into_iter()
                .filter_map(|event| match event {
                    crate::surface::SurfaceEvent::Tool(
                        crate::surface::ToolPatch::CapabilityCallChanged { call },
                    ) if matches!(
                        call.kind,
                        crate::surface::SurfaceCapabilityCallKind::TerminalKill
                            | crate::surface::SurfaceCapabilityCallKind::TerminalRelease
                    ) =>
                    {
                        Some(format!("call:{:?}:{:?}", call.call_id, call.state))
                    }
                    crate::surface::SurfaceEvent::Tool(
                        crate::surface::ToolPatch::RemoteTerminalLeaseChanged { lease },
                    ) => Some(format!("lease:{:?}:{:?}", lease.lease_id, lease.state)),
                    crate::surface::SurfaceEvent::Operation(
                        crate::surface::OperationPatch::ControlIntentCommitted { .. },
                    ) => Some("control-intent".to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            panic!(
                "host shutdown did not settle both resident cleanup calls: {diagnostics:#?}"
            );
        }
        shutdown_result
            .expect("host shutdown timeout")
            .expect("host shutdown task")
            .expect("host shutdown");
        assert!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap().is_err(),
            "shutdown must not resume the shared tool as successful"
        );

        let events = persisted_surface_events(&transcript_path);
        let ambiguous_terminal_ids = events
            .iter()
            .filter_map(|event| match event {
                crate::surface::SurfaceEvent::Tool(
                    crate::surface::ToolPatch::RemoteTerminalLeaseChanged {
                        lease:
                            crate::surface::SurfaceRemoteTerminalLease {
                                state:
                                    crate::surface::SurfaceRemoteTerminalLeaseState::CleanupAmbiguous {
                                        terminal_id: Some(terminal_id),
                                        ..
                                    },
                                ..
                            },
                    },
                ) => Some(terminal_id.as_str().to_string()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        assert!(ambiguous_terminal_ids.contains("terminal-resident-a"));
        assert!(ambiguous_terminal_ids.contains("terminal-resident-b"));
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(
                    event,
                    crate::surface::SurfaceEvent::Tool(
                        crate::surface::ToolPatch::Completed {
                            result:
                                crate::surface::SurfaceToolResult {
                                    tool_call_id,
                                    ..
                                },
                        },
                    ) if tool_call_id.as_str() == "terminal-create-shared-tool"
                ))
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(
                    event,
                    crate::surface::SurfaceEvent::Item(
                        crate::surface::ItemPatch::Added {
                            item:
                                crate::surface::SurfaceItem::ToolResultMessage {
                                    tool_call_id,
                                    ..
                                },
                        },
                    ) if tool_call_id.as_str() == "terminal-create-shared-tool"
                ))
                .count(),
            1
        );

        let _ = client_write.shutdown().await;
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
    });
}

#[test]
fn terminal_kill_connection_loss_persists_cleanup_ambiguity() {
    terminal_cleanup_connection_loss_is_durable(false);
}

#[test]
fn terminal_release_connection_loss_persists_cleanup_ambiguity() {
    terminal_cleanup_connection_loss_is_durable(true);
}

#[test]
fn host_shutdown_terminalizes_live_terminal_cleanup_as_ambiguous() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(TerminalCreateExecutor {
            outcome_tx,
            created_tx: None,
            continue_rx: None,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);
        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("create terminal".to_string())],
            ),
        )
        .await;
        let create_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break value;
            }
        };
        let create_id = create_request["id"].as_i64().expect("terminal create id");
        write_raw_response(
            &mut client_write,
            create_id,
            json!({"terminalId":"terminal-shutdown"}),
        )
        .await;
        loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/kill" {
                break;
            }
        }

        tokio::task::spawn_blocking(move || host.shutdown())
            .await
            .expect("host shutdown task")
            .expect("host shutdown");
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            Err(io::ErrorKind::Interrupted)
        );
        assert_persisted_terminal_cleanup_ambiguous(
            &transcript_path,
            crate::surface::ExternalEffectKind::TerminalKill,
            "terminal-shutdown",
        );
        let _ = client_write.shutdown().await;
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
    });
}

#[test]
fn host_shutdown_terminalizes_live_lease_before_cleanup_admission() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let (created_tx, created_rx) = std::sync::mpsc::sync_channel(1);
        let (continue_tx, continue_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(TerminalCreateExecutor {
            outcome_tx,
            created_tx: Some(created_tx),
            continue_rx: Some(Mutex::new(continue_rx)),
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);
        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("create terminal".to_string())],
            ),
        )
        .await;
        let create_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break value;
            }
        };
        write_raw_response(
            &mut client_write,
            create_request["id"].as_i64().expect("terminal create id"),
            json!({"terminalId":"terminal-live-shutdown"}),
        )
        .await;
        tokio::task::spawn_blocking(move || created_rx.recv_timeout(TEST_TIMEOUT))
            .await
            .expect("created barrier task")
            .expect("executor observed durable live lease");

        let shutdown = tokio::task::spawn_blocking(move || host.shutdown());
        tokio::time::timeout(TEST_TIMEOUT, async {
            loop {
                if persisted_surface_events(&transcript_path)
                    .iter()
                    .any(|event| matches!(
                        event,
                        crate::surface::SurfaceEvent::Tool(
                            crate::surface::ToolPatch::RemoteTerminalLeaseChanged {
                                lease:
                                    crate::surface::SurfaceRemoteTerminalLease {
                                        state:
                                            crate::surface::SurfaceRemoteTerminalLeaseState::CleanupAmbiguous {
                                                terminal_id: Some(terminal_id),
                                                ..
                                            },
                                        ..
                                    },
                            },
                        ) if terminal_id.as_str() == "terminal-live-shutdown"
                    ))
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("shutdown persisted live lease terminalization");
        continue_tx.send(()).unwrap();
        shutdown
            .await
            .expect("host shutdown task")
            .expect("host shutdown");
        assert!(matches!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            Err(io::ErrorKind::NotConnected | io::ErrorKind::BrokenPipe)
        ));
        assert_persisted_terminal_cleanup_ambiguous(
            &transcript_path,
            crate::surface::ExternalEffectKind::TerminalKill,
            "terminal-live-shutdown",
        );
        let _ = client_write.shutdown().await;
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
    });
}

#[test]
fn host_shutdown_terminalizes_two_live_leases_with_one_tool_completion() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let (created_tx, created_rx) = std::sync::mpsc::sync_channel(1);
        let (continue_tx, continue_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(MultiTerminalCreateExecutor {
            outcome_tx,
            created_tx: Some(created_tx),
            continue_rx: Some(Mutex::new(continue_rx)),
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);
        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("create two terminals".to_string())],
            ),
        )
        .await;

        for terminal_id in ["terminal-live-a", "terminal-live-b"] {
            let create_request = loop {
                let value = read_value(&mut client_read).await;
                if value["method"] == "terminal/create" {
                    break value;
                }
            };
            write_raw_response(
                &mut client_write,
                create_request["id"].as_i64().expect("terminal create id"),
                json!({"terminalId": terminal_id}),
            )
            .await;
        }
        tokio::task::spawn_blocking(move || created_rx.recv_timeout(TEST_TIMEOUT))
            .await
            .expect("created barrier task")
            .expect("executor observed both durable live leases");

        let shutdown = tokio::task::spawn_blocking(move || host.shutdown());
        let terminalized = tokio::time::timeout(TEST_TIMEOUT, async {
            loop {
                let terminal_ids = persisted_surface_events(&transcript_path)
                    .into_iter()
                    .filter_map(|event| match event {
                        crate::surface::SurfaceEvent::Tool(
                            crate::surface::ToolPatch::RemoteTerminalLeaseChanged {
                                lease:
                                    crate::surface::SurfaceRemoteTerminalLease {
                                        state:
                                            crate::surface::SurfaceRemoteTerminalLeaseState::CleanupAmbiguous {
                                                terminal_id: Some(terminal_id),
                                                ..
                                            },
                                        ..
                                    },
                            },
                        ) => Some(terminal_id.as_str().to_string()),
                        _ => None,
                    })
                    .collect::<BTreeSet<_>>();
                if terminal_ids.contains("terminal-live-a")
                    && terminal_ids.contains("terminal-live-b")
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_ok();
        continue_tx.send(()).unwrap();
        tokio::time::timeout(TEST_TIMEOUT, shutdown)
            .await
            .expect("host shutdown timeout")
            .expect("host shutdown task")
            .expect("host shutdown");

        assert!(
            terminalized,
            "host shutdown did not durably terminalize both live leases"
        );
        let events = persisted_surface_events(&transcript_path);
        let completed_count = events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    crate::surface::SurfaceEvent::Tool(
                        crate::surface::ToolPatch::Completed {
                            result:
                                crate::surface::SurfaceToolResult {
                                    tool_call_id,
                                    ..
                                },
                        },
                    ) if tool_call_id.as_str() == "terminal-create-shared-tool"
                )
            })
            .count();
        let result_message_count = events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    crate::surface::SurfaceEvent::Item(
                        crate::surface::ItemPatch::Added {
                            item:
                                crate::surface::SurfaceItem::ToolResultMessage {
                                    tool_call_id,
                                    ..
                                },
                        },
                    ) if tool_call_id.as_str() == "terminal-create-shared-tool"
                )
            })
            .count();
        assert_eq!(completed_count, 1);
        assert_eq!(result_message_count, 1);
        assert!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap().is_err(),
            "host shutdown must not resume the tool as successful"
        );

        let _ = client_write.shutdown().await;
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
    });
}

fn terminal_cleanup_connection_loss_is_durable(kill_succeeds: bool) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(TerminalCreateExecutor {
            outcome_tx,
            created_tx: None,
            continue_rx: None,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("create terminal".to_string())],
            ),
        )
        .await;

        let create_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break value;
            }
        };
        let create_id = create_request["id"].as_i64().expect("terminal create id");
        write_raw_response(
            &mut client_write,
            create_id,
            json!({"terminalId":"terminal-loss"}),
        )
        .await;
        let kill_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/kill" {
                break value;
            }
        };
        let expected_effect = if kill_succeeds {
            let kill_id = kill_request["id"].as_i64().expect("terminal kill id");
            write_raw_response(&mut client_write, kill_id, json!({})).await;
            let release_request = loop {
                let value = read_value(&mut client_read).await;
                if value["method"] == "terminal/release" {
                    break value;
                }
            };
            assert_eq!(release_request["params"]["terminalId"], "terminal-loss");
            crate::surface::ExternalEffectKind::TerminalRelease
        } else {
            crate::surface::ExternalEffectKind::TerminalKill
        };
        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        assert!(outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap().is_err());
        let _ = host.shutdown();
        assert_persisted_terminal_cleanup_ambiguous(
            &transcript_path,
            expected_effect,
            "terminal-loss",
        );
    });
}

#[test]
fn decoded_write_response_survives_local_flush_ack_failure() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(WriteTextFileExecutor { outcome_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let failure = Arc::new(FlushFailureSignal::default());
        let response_observed = Arc::new(Notify::new());
        let connection = tokio::task::spawn_local(run_connection_inner(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            FailWriteTextFileFlush::new(server_write, Arc::clone(&failure)),
            Some(Arc::clone(&response_observed)),
            None,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(
                    ClientCapabilities::new()
                        .fs(FileSystemCapabilities::new().write_text_file(true)),
                ),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("write output".to_string())],
            ),
        )
        .await;
        let write_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "fs/write_text_file" {
                break value;
            }
        };
        let write_id = write_request["id"].as_i64().expect("reverse request id");
        write_raw_response(&mut client_write, write_id, json!({})).await;
        tokio::time::timeout(TEST_TIMEOUT, response_observed.notified())
            .await
            .expect("write response decoded before injected flush failure");
        failure.fail();

        assert_eq!(
            tokio::task::spawn_blocking(move || outcome_rx.recv_timeout(TEST_TIMEOUT))
                .await
                .expect("outcome waiter")
                .expect("write outcome"),
            Ok(()),
            "a decoded response must remain settleable when local flush acknowledgement fails"
        );
        let _ = client_write.shutdown().await;
        drop(client_read);
        let connection_error = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect_err("injected flush failure must fail the connection");
        assert!(
            matches!(connection_error, RpcFacadeError::Flush { .. }),
            "unexpected connection error: {connection_error:?}"
        );
        host.shutdown().unwrap();
    });
}

#[test]
fn decoded_terminal_kill_response_survives_local_flush_ack_failure() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(TerminalCreateExecutor {
                outcome_tx,
                created_tx: None,
                continue_rx: None,
            }))
            .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let failure = Arc::new(FlushFailureSignal::default());
        let response_observed = Arc::new(Notify::new());
        let connection = tokio::task::spawn_local(run_connection_inner(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            FailWriteTextFileFlush::for_terminal_cleanup(
                server_write,
                Arc::clone(&failure),
            ),
            Some(Arc::clone(&response_observed)),
            None,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("create terminal".to_string())],
            ),
        )
        .await;
        let create_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break value;
            }
        };
        write_raw_response(
            &mut client_write,
            create_request["id"].as_i64().expect("terminal create id"),
            json!({"terminalId":"terminal-flush-race"}),
        )
        .await;
        let kill_request = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/kill" {
                break value;
            }
        };
        write_raw_response(
            &mut client_write,
            kill_request["id"].as_i64().expect("terminal kill id"),
            json!({}),
        )
        .await;
        tokio::time::timeout(TEST_TIMEOUT, response_observed.notified())
            .await
            .expect("terminal kill response decoded before injected flush failure");
        failure.fail();

        let _ = client_write.shutdown().await;
        drop(client_read);
        let connection_error = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect_err("injected flush failure must fail the connection");
        assert!(matches!(connection_error, RpcFacadeError::Flush { .. }));
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).expect("terminal outcome"),
            Err(io::ErrorKind::Other),
            "kill completion must win the flush race; only release may become ambiguous"
        );
        host.shutdown().unwrap();

        let events = persisted_surface_events(&transcript_path);
        assert!(events.iter().any(|event| matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::CapabilityCallChanged {
                    call: crate::surface::SurfaceCapabilityCall {
                        kind:
                            crate::surface::SurfaceCapabilityCallKind::TerminalKill,
                        state:
                            crate::surface::SurfaceCapabilityCallState::Completed {
                                result:
                                    crate::surface::CapabilityCallResult::TerminalKillAcknowledged,
                                ..
                            },
                        ..
                    },
                },
            )
        )));
        assert!(!events.iter().any(|event| matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::CapabilityCallChanged {
                    call: crate::surface::SurfaceCapabilityCall {
                        state:
                            crate::surface::SurfaceCapabilityCallState::ExternalEffectAmbiguous {
                                effect_kind:
                                    crate::surface::ExternalEffectKind::TerminalKill,
                                ..
                            },
                        ..
                    },
                },
            )
        )));
        assert_persisted_terminal_cleanup_ambiguous(
            &transcript_path,
            crate::surface::ExternalEffectKind::TerminalRelease,
            "terminal-flush-race",
        );
    });
}

#[test]
fn connection_loss_after_write_delivery_reports_ambiguous_effect_without_success() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(WriteTextFileExecutor { outcome_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(
                    ClientCapabilities::new()
                        .fs(FileSystemCapabilities::new().write_text_file(true)),
                ),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("write output".to_string())],
            ),
        )
        .await;
        loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "fs/write_text_file" {
                break;
            }
        }

        client_write.shutdown().await.unwrap();
        drop(client_write);
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            Err(io::ErrorKind::Other),
            "an acknowledged physical write without a response must not report success"
        );
        host.shutdown().unwrap();
        assert_persisted_external_effect_ambiguity(&transcript_path);
    });
}

#[test]
fn terminal_create_connection_loss_persists_unknown_identity_and_never_retries() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(TerminalCreateExecutor {
            outcome_tx,
            created_tx: None,
            continue_rx: None,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("create terminal".to_string())],
            ),
        )
        .await;
        loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break;
            }
        }

        client_write.shutdown().await.unwrap();
        drop(client_write);
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            Err(io::ErrorKind::Other),
            "a possibly-created terminal without an id must not report success"
        );
        host.shutdown().unwrap();
        assert_persisted_terminal_create_identity_unknown(&transcript_path);
    });
}

#[test]
fn cancelling_delivered_write_preserves_external_effect_ambiguity() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(WriteTextFileExecutor { outcome_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(
                    ClientCapabilities::new()
                        .fs(FileSystemCapabilities::new().write_text_file(true)),
                ),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("write output".to_string())],
            ),
        )
        .await;
        loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "fs/write_text_file" {
                break;
            }
        }

        write_notification(
            &mut client_write,
            "session/cancel",
            CancelNotification::new(SessionId::new(session_id)),
        )
        .await;
        let prompt = read_response(&mut client_read, 3).await;
        assert!(
            prompt["error"]["data"]
                .as_str()
                .is_some_and(|message| message.contains("ambiguous")),
            "delivered write cancellation must surface ambiguity: {prompt}"
        );
        assert!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap().is_err(),
            "cancelled delivered write must never report success"
        );

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
        assert_persisted_external_effect_ambiguity(&transcript_path);
    });
}

#[test]
fn cancelling_delivered_terminal_create_preserves_unknown_identity() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host = RuntimeHost::start_with_executor(Arc::new(TerminalCreateExecutor {
            outcome_tx,
            created_tx: None,
            continue_rx: None,
        }))
        .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("create terminal".to_string())],
            ),
        )
        .await;
        loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break;
            }
        }
        write_notification(
            &mut client_write,
            "session/cancel",
            CancelNotification::new(SessionId::new(session_id)),
        )
        .await;
        let prompt = read_response(&mut client_read, 3).await;
        assert!(
            prompt["error"]["data"]
                .as_str()
                .is_some_and(|message| message.contains("ambiguous")),
            "delivered terminal create cancellation must surface ambiguity: {prompt}"
        );
        assert!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap().is_err(),
            "cancelled terminal create must never report success"
        );
        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
        assert_persisted_terminal_create_identity_unknown(&transcript_path);
    });
}

#[test]
fn host_shutdown_preserves_delivered_write_external_effect_ambiguity() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(WriteTextFileExecutor { outcome_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let written = Arc::new(Notify::new());
        let connection = tokio::task::spawn_local(run_connection_inner(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
            None,
            Some(Arc::clone(&written)),
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(
                    ClientCapabilities::new()
                        .fs(FileSystemCapabilities::new().write_text_file(true)),
                ),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("write output".to_string())],
            ),
        )
        .await;
        loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "fs/write_text_file" {
                break;
            }
        }
        tokio::time::timeout(TEST_TIMEOUT, written.notified())
            .await
            .expect("write delivery acknowledgement");

        tokio::task::spawn_blocking(move || host.shutdown())
            .await
            .expect("host shutdown task")
            .expect("host shutdown");
        assert_eq!(
            outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            Err(io::ErrorKind::Interrupted)
        );
        assert_persisted_external_effect_ambiguity(&transcript_path);

        let _ = client_write.shutdown().await;
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
    });
}

#[test]
fn failed_delivery_checkpoint_prevents_write_request_from_reaching_wire() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (outcome_tx, outcome_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(WriteTextFileExecutor { outcome_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(
                    ClientCapabilities::new()
                        .fs(FileSystemCapabilities::new().write_text_file(true)),
                ),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        crate::runtime_surface::JsonlSurfaceCommitLedger::
            inject_capability_delivery_checkpoint_failures(transcript_path, 3);

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id),
                vec![ContentBlock::from("write output".to_string())],
            ),
        )
        .await;
        let mut outcome_task =
            tokio::task::spawn_blocking(move || outcome_rx.recv_timeout(TEST_TIMEOUT).unwrap());
        let outcome = loop {
            tokio::select! {
                outcome = &mut outcome_task => break outcome.expect("outcome task"),
                value = read_value(&mut client_read) => {
                    assert_ne!(
                        value["method"], "fs/write_text_file",
                        "wire write occurred before the durable delivery barrier"
                    );
                }
            }
        };
        assert_eq!(outcome, Err(io::ErrorKind::Other));

        client_write.shutdown().await.unwrap();
        drop(client_read);
        let _ = tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task");
        host.shutdown().unwrap();
    });
}

#[test]
fn cancelling_prompt_terminalizes_outstanding_read_text_file_call() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let (content_tx, _content_rx) = std::sync::mpsc::sync_channel(1);
        let host =
            RuntimeHost::start_with_executor(Arc::new(ReadTextFileExecutor { content_tx }))
                .unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(
                    ClientCapabilities::new()
                        .fs(FileSystemCapabilities::new().read_text_file(true)),
                ),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;

        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();

        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("read notes".to_string())],
            ),
        )
        .await;
        loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "fs/read_text_file" {
                break;
            }
        }

        write_notification(
            &mut client_write,
            "session/cancel",
            CancelNotification::new(SessionId::new(session_id)),
        )
        .await;
        let prompt = read_response(&mut client_read, 3).await;
        assert_eq!(
            prompt["result"]["stopReason"], "cancelled",
            "unexpected prompt response: {prompt}"
        );

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

#[test]
fn cancelling_prompt_terminalizes_outstanding_terminal_output_call() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let host =
            RuntimeHost::start_with_executor(Arc::new(TerminalOutputCancelExecutor)).unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client_read, mut client_write) = tokio::io::split(client);
        let (server_read, server_write) = tokio::io::split(server);
        let connection = tokio::task::spawn_local(run_connection(
            host.surface_handle(),
            test_config(cwd.path().to_path_buf()),
            server_read,
            server_write,
        ));
        let mut client_read = BufReader::new(client_read);

        write_request(
            &mut client_write,
            1,
            "initialize",
            InitializeRequest::new(ProtocolVersion::V1)
                .client_info(Implementation::new("bounded-test", "0.0.0"))
                .client_capabilities(ClientCapabilities::new().terminal(true)),
        )
        .await;
        let _ = read_response(&mut client_read, 1).await;
        write_request(
            &mut client_write,
            2,
            "session/new",
            NewSessionRequest::new(cwd.path().to_path_buf()),
        )
        .await;
        let new_session = read_response(&mut client_read, 2).await;
        let session_id = new_session["result"]["sessionId"]
            .as_str()
            .expect("session id")
            .to_string();
        let transcript_path = crate::thread_store::find_session_path(&session_id, true)
            .unwrap()
            .expect("recording ACP session path");
        write_request(
            &mut client_write,
            3,
            "session/prompt",
            PromptRequest::new(
                SessionId::new(session_id.clone()),
                vec![ContentBlock::from("observe until cancelled".to_string())],
            ),
        )
        .await;
        let create = loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/create" {
                break value;
            }
        };
        write_raw_response(
            &mut client_write,
            create["id"].as_i64().expect("terminal create id"),
            json!({"terminalId":"terminal-cancel-output"}),
        )
        .await;
        loop {
            let value = read_value(&mut client_read).await;
            if value["method"] == "terminal/output" {
                break;
            }
        }
        write_notification(
            &mut client_write,
            "session/cancel",
            CancelNotification::new(SessionId::new(session_id)),
        )
        .await;
        let prompt = read_response(&mut client_read, 3).await;
        assert!(
            prompt["error"]["data"]
                .as_str()
                .is_some_and(|message| message.contains("ambiguous")),
            "terminal cleanup ambiguity must remain visible after cancel: {prompt}"
        );
        assert_persisted_terminal_observation(
            &transcript_path,
            crate::surface::SurfaceCapabilityCallKind::TerminalOutput,
        );

        client_write.shutdown().await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, connection)
            .await
            .expect("connection shutdown")
            .expect("connection task")
            .expect("clean connection");
        host.shutdown().unwrap();
    });
}

async fn write_request(
    writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
    id: i64,
    method: &str,
    params: impl Serialize,
) {
    let mut encoded = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
    .unwrap();
    encoded.push(b'\n');
    writer.write_all(&encoded).await.unwrap();
}

async fn write_notification(
    writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
    method: &str,
    params: impl Serialize,
) {
    let mut encoded = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    }))
    .unwrap();
    encoded.push(b'\n');
    writer.write_all(&encoded).await.unwrap();
}

async fn write_raw_response(
    writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
    id: i64,
    result: Value,
) {
    let mut encoded = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    }))
    .unwrap();
    encoded.push(b'\n');
    writer.write_all(&encoded).await.unwrap();
}

async fn read_response<R>(reader: &mut BufReader<R>, id: i64) -> Value
where
    R: AsyncRead + Unpin,
{
    loop {
        let value = read_value(reader).await;
        if value.get("id").and_then(Value::as_i64) == Some(id) {
            return value;
        }
    }
}

async fn read_value<R>(reader: &mut BufReader<R>) -> Value
where
    R: AsyncRead + Unpin,
{
    let mut line = String::new();
    tokio::time::timeout(TEST_TIMEOUT, reader.read_line(&mut line))
        .await
        .unwrap_or_else(|_| {
            crate::acp_stall_trace::flush_and_print();
            #[cfg(target_os = "macos")]
            {
                let pid = std::process::id();
                let path = format!(
                    "/tmp/acp-stall-{}-{}.txt",
                    pid,
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                );
                let _ = std::process::Command::new("sample")
                    .arg(pid.to_string())
                    .arg("1")
                    .arg("-file")
                    .arg(&path)
                    .output();
            }
            panic!("ACP frame timeout")
        })
        .expect("ACP frame read");
    assert!(!line.is_empty(), "ACP connection closed before next frame");
    serde_json::from_str(&line).unwrap()
}

fn persisted_surface_events(path: &std::path::Path) -> Vec<crate::surface::SurfaceEvent> {
    let records = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect::<Vec<_>>();
    let committed_ids = records
        .iter()
        .filter(|record| record["type"] == "runtime.surface_commit.committed")
        .filter_map(|record| record.get("commit_id").and_then(Value::as_str))
        .map(ToOwned::to_owned)
        .collect::<BTreeSet<_>>();

    records
        .into_iter()
        .filter(|record| record["type"] == "runtime.surface_commit.prepared")
        .filter(|record| {
            record
                .get("commit_id")
                .and_then(Value::as_str)
                .is_some_and(|commit_id| committed_ids.contains(commit_id))
        })
        .filter_map(|record| record.get("batch").cloned())
        .filter_map(|batch| {
            serde_json::from_value::<crate::runtime_surface::StoredSurfaceCommitBatchV1>(batch)
                .ok()
        })
        .filter_map(|batch| batch.into_live().ok())
        .flat_map(|batch| {
            batch
                .events
                .as_slice()
                .iter()
                .map(|event| event.event.clone())
                .collect::<Vec<_>>()
        })
        .collect()
}

fn assert_persisted_external_effect_ambiguity(path: &std::path::Path) {
    let events = persisted_surface_events(path);
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(crate::surface::ToolPatch::Completed {
                result: crate::surface::SurfaceToolResult {
                    terminal: crate::surface::SurfaceToolTerminal {
                        kind: crate::surface::SurfaceToolResultKind::ExternalEffectAmbiguous,
                        ..
                    },
                    ..
                },
            })
        )
    }));
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Operation(
                crate::surface::OperationPatch::GenerationStopped {
                    reason:
                        crate::surface::GenerationStopReason::ExecutionFailed {
                            class: crate::surface::GenerationExecutionFailureClass::ExternalEffectAmbiguous,
                            ..
                        },
                    ..
                }
            )
        )
    }));
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Operation(crate::surface::OperationPatch::Terminal {
                record: crate::surface::OperationTerminalRecord {
                    terminal: crate::surface::OperationTerminal::Failed {
                        class: crate::surface::FailureClass::ExternalEffectAmbiguous,
                        ..
                    },
                    ..
                },
            })
        )
    }));
}

fn assert_persisted_terminal_create_identity_unknown(path: &std::path::Path) {
    let events = persisted_surface_events(path);
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::CapabilityCallChanged {
                    call: crate::surface::SurfaceCapabilityCall {
                        kind:
                            crate::surface::SurfaceCapabilityCallKind::TerminalCreate,
                        state:
                            crate::surface::SurfaceCapabilityCallState::ExternalEffectAmbiguous {
                                effect_kind:
                                    crate::surface::ExternalEffectKind::TerminalCreate,
                                ..
                            },
                        ..
                    },
                },
            )
        )
    }));
    assert!(
        events.iter().any(|event| {
            matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::RemoteTerminalLeaseChanged {
                    lease: crate::surface::SurfaceRemoteTerminalLease {
                        state:
                            crate::surface::SurfaceRemoteTerminalLeaseState::IdentityUnknown {
                                ..
                            },
                        ..
                    },
                },
            )
        )
        })
    );
    assert_persisted_external_effect_ambiguity(path);
}

fn assert_persisted_terminal_observation(
    path: &std::path::Path,
    expected_kind: crate::surface::SurfaceCapabilityCallKind,
) {
    let events = persisted_surface_events(path);
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::CapabilityCallChanged {
                    call: crate::surface::SurfaceCapabilityCall {
                        kind,
                        state:
                            crate::surface::SurfaceCapabilityCallState::Completed {
                                ..
                            }
                            | crate::surface::SurfaceCapabilityCallState::ObservationUnavailable {
                                ..
                            },
                        ..
                    },
                },
            ) if kind == &expected_kind
        )
    }));
}

fn assert_persisted_terminal_wait_limit_state(path: &std::path::Path, expect_completed: bool) {
    let events = persisted_surface_events(path);
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::CapabilityCallChanged {
                    call: crate::surface::SurfaceCapabilityCall {
                        kind: crate::surface::SurfaceCapabilityCallKind::TerminalWaitForExit,
                        state: crate::surface::SurfaceCapabilityCallState::Completed { .. },
                        ..
                    },
                },
            )
        ) == expect_completed
            && matches!(
                event,
                crate::surface::SurfaceEvent::Tool(
                    crate::surface::ToolPatch::CapabilityCallChanged {
                        call: crate::surface::SurfaceCapabilityCall {
                            kind: crate::surface::SurfaceCapabilityCallKind::TerminalWaitForExit,
                            state:
                                crate::surface::SurfaceCapabilityCallState::Completed { .. }
                                | crate::surface::SurfaceCapabilityCallState::ObservationUnavailable { .. },
                            ..
                        },
                    },
                )
            )
    }));
}

fn assert_persisted_capability_written(
    path: &std::path::Path,
    expected_kind: crate::surface::SurfaceCapabilityCallKind,
) {
    assert!(persisted_capability_is_written(path, expected_kind));
}

fn persisted_capability_is_written(
    path: &std::path::Path,
    expected_kind: crate::surface::SurfaceCapabilityCallKind,
) -> bool {
    let events = persisted_surface_events(path);
    events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::CapabilityCallChanged {
                    call: crate::surface::SurfaceCapabilityCall {
                        kind,
                        state:
                            crate::surface::SurfaceCapabilityCallState::WrittenAwaitingResponse,
                        ..
                    },
                },
            ) if kind == &expected_kind
        )
    })
}

fn assert_persisted_terminal_released(path: &std::path::Path, expected_terminal_id: &str) {
    let events = persisted_surface_events(path);
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::CapabilityCallChanged {
                    call: crate::surface::SurfaceCapabilityCall {
                        kind:
                            crate::surface::SurfaceCapabilityCallKind::TerminalCreate,
                        state:
                            crate::surface::SurfaceCapabilityCallState::Completed {
                                result:
                                    crate::surface::CapabilityCallResult::TerminalCreated {
                                        terminal_id,
                                    },
                                ..
                            },
                        ..
                    },
                },
            ) if terminal_id.as_str() == expected_terminal_id
        )
    }));
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::RemoteTerminalLeaseChanged {
                    lease: crate::surface::SurfaceRemoteTerminalLease {
                        state:
                            crate::surface::SurfaceRemoteTerminalLeaseState::Live {
                                terminal_id,
                                ..
                            },
                        ..
                    },
                },
            ) if terminal_id.as_str() == expected_terminal_id
        )
    }));
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::RemoteTerminalLeaseChanged {
                    lease: crate::surface::SurfaceRemoteTerminalLease {
                        state: crate::surface::SurfaceRemoteTerminalLeaseState::Released,
                        ..
                    },
                },
            )
        )
    }));
}

fn assert_persisted_terminal_cleanup_ambiguous(
    path: &std::path::Path,
    expected_effect: crate::surface::ExternalEffectKind,
    expected_terminal_id: &str,
) {
    let events = persisted_surface_events(path);
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::CapabilityCallChanged {
                    call: crate::surface::SurfaceCapabilityCall {
                        state:
                            crate::surface::SurfaceCapabilityCallState::ExternalEffectAmbiguous {
                                effect_kind,
                                ..
                            },
                        ..
                    },
                },
            ) if *effect_kind == expected_effect
        )
    }));
    assert!(events.iter().any(|event| {
        matches!(
            event,
            crate::surface::SurfaceEvent::Tool(
                crate::surface::ToolPatch::RemoteTerminalLeaseChanged {
                    lease: crate::surface::SurfaceRemoteTerminalLease {
                        state:
                            crate::surface::SurfaceRemoteTerminalLeaseState::CleanupAmbiguous {
                                terminal_id: Some(terminal_id),
                                ..
                            },
                        ..
                    },
                },
            ) if terminal_id.as_str() == expected_terminal_id
        )
    }));
}

fn test_config(cwd: PathBuf) -> RunConfig {
    // Every test resolves ORCA_HOME to the process-wide isolated home so
    // parallel tests never contend with live `orca` processes or each
    // other's deleted temp dirs; an explicitly provided home (recovery
    // child fixture) is preserved.
    let _ = crate::history::claim_isolated_test_orca_home_if_unset();
    RunConfig {
        app_version: "test".to_string(),
        prompt: String::new(),
        cwd: Some(cwd),
        output_format: OutputFormat::Jsonl,
        approval_mode: orca_core::approval_types::ApprovalMode::FullAuto,
        startup_approval_mode: None,
        execution_profile: orca_core::capability::ExecutionProfile::Workspace,
        provider: ProviderKind::Mock,
        verifier: None,
        model: ModelSelection::parse(None).unwrap(),
        model_runtime: ModelRuntimeConfig::default(),
        reasoning_effort: orca_core::config::ReasoningEffort::Max,
        api_key: None,
        base_url: None,
        mcp_servers: Vec::new(),
        mcp_credentials_path: None,
        hooks: Vec::new(),
        external_tools: Vec::new(),
        history_mode: HistoryMode::Disabled,
        show_session_picker: false,
        active_permission_profile: None,
        permission_profiles: HashMap::new(),
        runtime_workspace_roots: None,
        permission_rules: Default::default(),
        additional_working_directories: Vec::new(),
        budget: Default::default(),
        subagents: SubagentConfig::default(),
        computer_use: orca_core::config::ComputerUseConfig::default(),
        alarms: Default::default(),
        tools: ToolConfig::default(),
        workflows: WorkflowConfig::default(),
        theme: ThemeName::default(),
        vim_mode: false,
        vim_insert_escape: None,
        update_check: false,
        pricing_refresh: false,
        desktop_notifications: false,
        terminal_notifications: false,
        auto_memory: false,
        agent_memory: false,
    }
}
