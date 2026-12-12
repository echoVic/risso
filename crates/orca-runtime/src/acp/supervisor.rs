use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use agent_client_protocol::schema::v1::{
    AuthenticateRequest, CancelNotification, CreateTerminalRequest, CreateTerminalResponse,
    EnvVariable, InitializeRequest, KillTerminalRequest, KillTerminalResponse, LoadSessionRequest,
    NewSessionRequest, PromptRequest, ReadTextFileRequest, ReadTextFileResponse,
    ReleaseTerminalRequest, ReleaseTerminalResponse, SessionId, TerminalOutputRequest,
    TerminalOutputResponse, WaitForTerminalExitRequest, WaitForTerminalExitResponse,
    WriteTextFileRequest, WriteTextFileResponse,
};
use orca_core::config::RunConfig;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, oneshot};

#[derive(serde::Deserialize)]
struct AcpPromptQueueParams {
    #[serde(rename = "sessionId")]
    session_id: SessionId,
    #[serde(rename = "expectedRevision", default)]
    expected_revision: Option<u64>,
    #[serde(rename = "queueId", default)]
    queue_id: Option<String>,
    #[serde(rename = "orderedIds", default)]
    ordered_ids: Vec<String>,
    #[serde(default)]
    input: String,
}

use super::agent::{
    ACP_NOTIFICATION_CAPACITY, AcpClientBridge, AcpInteractionRequest, AcpInteractionResponseKind,
    AcpInteractionWaitError, AcpInteractionWireResponse, AcpNotificationDelivery, OrcaAcpAgent,
};
use super::rpc_facade::{
    FrameDirection, InboundFrame, LocalHandlerCompletion, LocalHandlerFuture,
    ResponseSessionResolver, RpcFacadeConfig, RpcFacadeError, RpcFacadeHandle, TransportFrame,
    spawn_local_rpc_facade_with_response_session_resolver,
};
use crate::runtime_surface::{
    AcpReadTextFileSettlement, AcpTerminalCleanupSettlement, AcpTerminalCreateSettlement,
    AcpTerminalObservationSettlement, AcpWriteTextFileSettlement, CapabilityRevision, NonEmptyText,
    SurfaceCapabilityCallId, SurfaceCapabilityCallKind, SurfaceTerminalExitStatus,
};
use crate::surface::{RuntimeSurfaceClientHandle, RuntimeSurfaceHostHandle};

const ACP_REVERSE_REQUEST_DEADLINE: Duration = Duration::from_secs(120);

struct PendingInteractionRoute {
    session_id: SessionId,
    key: String,
    response_kind: AcpInteractionResponseKind,
    completed: oneshot::Sender<()>,
}

#[derive(Default)]
struct InteractionRoutes {
    next_request_id: Cell<i64>,
    pending: Arc<Mutex<HashMap<i64, PendingInteractionRoute>>>,
}

struct PendingReadTextFileRoute {
    session_id: SessionId,
    call_id: SurfaceCapabilityCallId,
    capability_revision: CapabilityRevision,
    client: RuntimeSurfaceClientHandle,
    physically_written: bool,
    completed: oneshot::Sender<AcpReadTextFileSettlement>,
}

#[derive(Default)]
struct ReadTextFileRoutes {
    pending: Arc<Mutex<HashMap<i64, PendingReadTextFileRoute>>>,
}

struct WriteTextFileRoutes {
    pending: Arc<Mutex<HashMap<i64, PendingWriteTextFileRoute>>>,
    response_observer: Option<Arc<Notify>>,
    written_observer: Option<Arc<Notify>>,
}

impl Default for WriteTextFileRoutes {
    fn default() -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            response_observer: None,
            written_observer: None,
        }
    }
}

struct PendingWriteTextFileRoute {
    session_id: SessionId,
    call_id: SurfaceCapabilityCallId,
    capability_revision: CapabilityRevision,
    client: RuntimeSurfaceClientHandle,
    delivery_possible: bool,
    completed: oneshot::Sender<AcpWriteTextFileSettlement>,
}

#[derive(Default)]
struct TerminalCreateRoutes {
    pending: Arc<Mutex<HashMap<i64, PendingTerminalCreateRoute>>>,
}

struct PendingTerminalCreateRoute {
    session_id: SessionId,
    call_id: SurfaceCapabilityCallId,
    capability_revision: CapabilityRevision,
    client: RuntimeSurfaceClientHandle,
    delivery_possible: bool,
    completed: oneshot::Sender<AcpTerminalCreateSettlement>,
}

#[derive(Default)]
struct TerminalObservationRoutes {
    pending: Arc<Mutex<HashMap<i64, PendingTerminalObservationRoute>>>,
}

struct PendingTerminalObservationRoute {
    session_id: SessionId,
    call_id: SurfaceCapabilityCallId,
    capability_revision: CapabilityRevision,
    client: RuntimeSurfaceClientHandle,
    kind: SurfaceCapabilityCallKind,
    physically_written: bool,
    completed: oneshot::Sender<AcpTerminalObservationSettlement>,
}

struct TerminalCleanupRoutes {
    pending: Arc<Mutex<HashMap<i64, PendingTerminalCleanupRoute>>>,
    response_observer: Option<Arc<Notify>>,
}

impl Default for TerminalCleanupRoutes {
    fn default() -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            response_observer: None,
        }
    }
}

struct PendingTerminalCleanupRoute {
    session_id: SessionId,
    call_id: SurfaceCapabilityCallId,
    capability_revision: CapabilityRevision,
    kind: SurfaceCapabilityCallKind,
    client: RuntimeSurfaceClientHandle,
    completed: oneshot::Sender<AcpTerminalCleanupSettlement>,
}

struct CapabilityRequestIds {
    next_request_id: Cell<i64>,
}

impl Default for CapabilityRequestIds {
    fn default() -> Self {
        Self {
            next_request_id: Cell::new(-1),
        }
    }
}

impl CapabilityRequestIds {
    fn reserve(&self) -> Option<i64> {
        let request_id = self.next_request_id.get();
        self.next_request_id.set(request_id.checked_sub(1)?);
        Some(request_id)
    }
}

pub(crate) async fn run_connection<R, W>(
    surface_host: RuntimeSurfaceHostHandle,
    config: RunConfig,
    reader: R,
    writer: W,
) -> Result<(), RpcFacadeError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    run_connection_inner(surface_host, config, reader, writer, None, None).await
}

#[cfg(any(unix, test))]
pub(super) async fn run_shared_connection<R, W>(
    surface_host: RuntimeSurfaceHostHandle,
    config: RunConfig,
    reader: R,
    writer: W,
    shared: super::shared::SharedSessions,
) -> Result<(), RpcFacadeError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    run_connection_impl(
        surface_host,
        config,
        reader,
        writer,
        None,
        None,
        Some(shared),
    )
    .await
}

async fn run_connection_inner<R, W>(
    surface_host: RuntimeSurfaceHostHandle,
    config: RunConfig,
    reader: R,
    writer: W,
    write_response_observer: Option<Arc<Notify>>,
    write_written_observer: Option<Arc<Notify>>,
) -> Result<(), RpcFacadeError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    run_connection_impl(
        surface_host,
        config,
        reader,
        writer,
        write_response_observer,
        write_written_observer,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_connection_impl<R, W>(
    surface_host: RuntimeSurfaceHostHandle,
    config: RunConfig,
    reader: R,
    writer: W,
    write_response_observer: Option<Arc<Notify>>,
    write_written_observer: Option<Arc<Notify>>,
    shared: Option<super::shared::SharedSessions>,
) -> Result<(), RpcFacadeError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (notification_tx, notification_rx) = tokio::sync::mpsc::channel(ACP_NOTIFICATION_CAPACITY);
    let (
        client_bridge,
        interaction_rx,
        read_text_file_rx,
        write_text_file_rx,
        terminal_create_rx,
        terminal_observation_rx,
        terminal_cleanup_rx,
    ) = AcpClientBridge::new_with_capability_lanes();
    let mut agent = OrcaAcpAgent::new_supervised(surface_host, config, notification_tx)
        .with_client_bridge(Arc::clone(&client_bridge));
    if let Some(shared) = shared {
        agent = agent.with_shared_sessions(shared);
    }
    let agent = Rc::new(agent);
    let facade_slot = Rc::new(RefCell::new(None::<RpcFacadeHandle>));
    let interaction_routes = Rc::new(InteractionRoutes::default());
    let read_text_file_routes = Rc::new(ReadTextFileRoutes::default());
    let write_text_file_routes = Rc::new(WriteTextFileRoutes {
        response_observer: write_response_observer.clone(),
        written_observer: write_written_observer,
        ..WriteTextFileRoutes::default()
    });
    let terminal_create_routes = Rc::new(TerminalCreateRoutes::default());
    let terminal_observation_routes = Rc::new(TerminalObservationRoutes::default());
    let terminal_cleanup_routes = Rc::new(TerminalCleanupRoutes {
        response_observer: write_response_observer,
        ..TerminalCleanupRoutes::default()
    });
    let capability_request_ids = Rc::new(CapabilityRequestIds::default());
    let handler = {
        let agent = Rc::clone(&agent);
        let facade_slot = Rc::clone(&facade_slot);
        let client_bridge = Arc::clone(&client_bridge);
        let interaction_routes = Rc::clone(&interaction_routes);
        let read_text_file_routes = Rc::clone(&read_text_file_routes);
        let write_text_file_routes = Rc::clone(&write_text_file_routes);
        let terminal_create_routes = Rc::clone(&terminal_create_routes);
        let terminal_observation_routes = Rc::clone(&terminal_observation_routes);
        let terminal_cleanup_routes = Rc::clone(&terminal_cleanup_routes);
        Rc::new(move |frame: InboundFrame| {
            handle_inbound(
                Rc::clone(&agent),
                Rc::clone(&facade_slot),
                Arc::clone(&client_bridge),
                Rc::clone(&interaction_routes),
                Rc::clone(&read_text_file_routes),
                Rc::clone(&write_text_file_routes),
                Rc::clone(&terminal_create_routes),
                Rc::clone(&terminal_observation_routes),
                Rc::clone(&terminal_cleanup_routes),
                frame,
            )
        })
    };
    let response_routes = Arc::clone(&interaction_routes.pending);
    let read_response_routes = Arc::clone(&read_text_file_routes.pending);
    let write_response_routes = Arc::clone(&write_text_file_routes.pending);
    let terminal_create_response_routes = Arc::clone(&terminal_create_routes.pending);
    let terminal_observation_response_routes = Arc::clone(&terminal_observation_routes.pending);
    let terminal_cleanup_response_routes = Arc::clone(&terminal_cleanup_routes.pending);
    let response_session_resolver: ResponseSessionResolver = Arc::new(move |request_id| {
        response_routes
            .lock()
            .expect("ACP interaction route mutex is not poisoned")
            .get(&request_id)
            .map(|route| route.session_id.to_string())
            .or_else(|| {
                read_response_routes
                    .lock()
                    .expect("ACP read route mutex is not poisoned")
                    .get(&request_id)
                    .map(|route| route.session_id.to_string())
            })
            .or_else(|| {
                write_response_routes
                    .lock()
                    .expect("ACP write route mutex is not poisoned")
                    .get(&request_id)
                    .map(|route| route.session_id.to_string())
            })
            .or_else(|| {
                terminal_create_response_routes
                    .lock()
                    .expect("ACP terminal create route mutex is not poisoned")
                    .get(&request_id)
                    .map(|route| route.session_id.to_string())
            })
            .or_else(|| {
                terminal_observation_response_routes
                    .lock()
                    .expect("ACP terminal observation route mutex is not poisoned")
                    .get(&request_id)
                    .map(|route| route.session_id.to_string())
            })
            .or_else(|| {
                terminal_cleanup_response_routes
                    .lock()
                    .expect("ACP terminal cleanup route mutex is not poisoned")
                    .get(&request_id)
                    .map(|route| route.session_id.to_string())
            })
    });
    let (facade, supervisor) = spawn_local_rpc_facade_with_response_session_resolver(
        reader,
        writer,
        handler,
        response_session_resolver,
        RpcFacadeConfig::default(),
    );
    *facade_slot.borrow_mut() = Some(facade.clone());

    let notification_task =
        tokio::task::spawn_local(dispatch_notifications(facade.clone(), notification_rx));
    let interaction_task = tokio::task::spawn_local(dispatch_interactions(
        facade.clone(),
        Arc::clone(&client_bridge),
        Rc::clone(&interaction_routes),
        interaction_rx,
    ));
    let mut read_text_file_task = tokio::task::spawn_local(dispatch_read_text_files(
        facade.clone(),
        Arc::clone(&client_bridge),
        Rc::clone(&read_text_file_routes),
        Rc::clone(&capability_request_ids),
        read_text_file_rx,
    ));
    let mut write_text_file_task = tokio::task::spawn_local(dispatch_write_text_files(
        facade.clone(),
        Arc::clone(&client_bridge),
        Rc::clone(&write_text_file_routes),
        Rc::clone(&capability_request_ids),
        write_text_file_rx,
    ));
    let mut terminal_create_task = tokio::task::spawn_local(dispatch_terminal_creates(
        facade.clone(),
        Arc::clone(&client_bridge),
        Rc::clone(&terminal_create_routes),
        Rc::clone(&capability_request_ids),
        terminal_create_rx,
    ));
    let mut terminal_observation_task = tokio::task::spawn_local(dispatch_terminal_observations(
        facade.clone(),
        Arc::clone(&client_bridge),
        Rc::clone(&terminal_observation_routes),
        Rc::clone(&capability_request_ids),
        terminal_observation_rx,
    ));
    let mut terminal_cleanup_task = tokio::task::spawn_local(dispatch_terminal_cleanups(
        facade,
        Arc::clone(&client_bridge),
        Rc::clone(&terminal_cleanup_routes),
        capability_request_ids,
        terminal_cleanup_rx,
    ));

    let result = supervisor.wait().await.map(|_| ());
    client_bridge.cancel_all();
    retire_all_interaction_routes(&interaction_routes);
    retire_all_read_text_file_routes(&read_text_file_routes);
    retire_all_write_text_file_routes(&write_text_file_routes);
    retire_all_terminal_create_routes(&terminal_create_routes);
    retire_all_terminal_observation_routes(&terminal_observation_routes);
    retire_all_terminal_cleanup_routes(&terminal_cleanup_routes);
    notification_task.abort();
    interaction_task.abort();
    let _ = notification_task.await;
    let _ = interaction_task.await;
    if tokio::time::timeout(Duration::from_secs(5), &mut read_text_file_task)
        .await
        .is_err()
    {
        read_text_file_task.abort();
        let _ = read_text_file_task.await;
    }
    if tokio::time::timeout(Duration::from_secs(5), &mut write_text_file_task)
        .await
        .is_err()
    {
        write_text_file_task.abort();
        let _ = write_text_file_task.await;
    }
    if tokio::time::timeout(Duration::from_secs(5), &mut terminal_create_task)
        .await
        .is_err()
    {
        terminal_create_task.abort();
        let _ = terminal_create_task.await;
    }
    if tokio::time::timeout(Duration::from_secs(5), &mut terminal_observation_task)
        .await
        .is_err()
    {
        terminal_observation_task.abort();
        let _ = terminal_observation_task.await;
    }
    if tokio::time::timeout(Duration::from_secs(5), &mut terminal_cleanup_task)
        .await
        .is_err()
    {
        terminal_cleanup_task.abort();
        let _ = terminal_cleanup_task.await;
    }
    result
}

fn handle_inbound(
    agent: Rc<OrcaAcpAgent>,
    facade_slot: Rc<RefCell<Option<RpcFacadeHandle>>>,
    client_bridge: Arc<AcpClientBridge>,
    interaction_routes: Rc<InteractionRoutes>,
    read_text_file_routes: Rc<ReadTextFileRoutes>,
    write_text_file_routes: Rc<WriteTextFileRoutes>,
    terminal_create_routes: Rc<TerminalCreateRoutes>,
    terminal_observation_routes: Rc<TerminalObservationRoutes>,
    terminal_cleanup_routes: Rc<TerminalCleanupRoutes>,
    frame: InboundFrame,
) -> LocalHandlerFuture {
    Box::pin(async move {
        let value = frame.json_value()?;
        if frame.method().is_none() {
            if !handle_read_text_file_response(&read_text_file_routes, &value)
                && !handle_write_text_file_response(&write_text_file_routes, &value)
                && !handle_terminal_create_response(&terminal_create_routes, &value)
                && !handle_terminal_observation_response(&terminal_observation_routes, &value)
                && !handle_terminal_cleanup_response(&terminal_cleanup_routes, &value)
            {
                handle_interaction_response(&client_bridge, &interaction_routes, &value);
            }
            return Ok(empty_completion());
        }
        let method = frame.method().expect("checked method").to_string();
        let request_id = value.get("id").cloned();
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        let facade = facade_slot
            .borrow()
            .as_ref()
            .cloned()
            .ok_or(RpcFacadeError::Sealed)?;

        match method.as_str() {
            "initialize" => {
                let result = decode_request::<InitializeRequest>(params);
                let result = match result {
                    Ok(args) => agent.initialize(args).await,
                    Err(error) => Err(error),
                };
                Ok(response_completion(facade, request_id, result))
            }
            "authenticate" => {
                let result = decode_request::<AuthenticateRequest>(params);
                let result = match result {
                    Ok(args) => agent.authenticate(args).await,
                    Err(error) => Err(error),
                };
                Ok(response_completion(facade, request_id, result))
            }
            "session/new" => {
                let result = decode_request::<NewSessionRequest>(params);
                let result = match result {
                    Ok(args) => agent.new_session_with_models(args).await,
                    Err(error) => Err(error),
                };
                Ok(response_completion(facade, request_id, result))
            }
            "session/load" => {
                let result = decode_request::<LoadSessionRequest>(params);
                let result = match result {
                    Ok(args) => agent.load_session_with_models(args).await,
                    Err(error) => Err(error),
                };
                Ok(response_completion(facade, request_id, result))
            }
            "session/list" => {
                let result = match decode_list_sessions(params) {
                    Ok((args, additional_directories)) => {
                        agent.list_sessions(args, additional_directories).await
                    }
                    Err(error) => {
                        Err(agent_client_protocol::Error::invalid_params().data(error.to_string()))
                    }
                };
                Ok(response_completion(facade, request_id, result))
            }
            "session/set_model" => {
                let result = match decode::<super::legacy_model::SetSessionModelRequest>(params) {
                    Ok(args) => agent.set_session_model(args).await,
                    Err(error) => {
                        Err(agent_client_protocol::Error::invalid_params().data(error.to_string()))
                    }
                };
                Ok(response_completion(facade, request_id, result))
            }
            "session/set_mode" => {
                let result = match decode::<agent_client_protocol::schema::v1::SetSessionModeRequest>(
                    params,
                ) {
                    Ok(args) => agent.set_session_mode(args).await,
                    Err(error) => {
                        Err(agent_client_protocol::Error::invalid_params().data(error.to_string()))
                    }
                };
                Ok(response_completion(facade, request_id, result))
            }
            "session/set_config_option" => {
                let result = match decode::<
                    agent_client_protocol::schema::v1::SetSessionConfigOptionRequest,
                >(params)
                {
                    Ok(args) => agent.set_session_config_option(args).await,
                    Err(error) => {
                        Err(agent_client_protocol::Error::invalid_params().data(error.to_string()))
                    }
                };
                Ok(response_completion(facade, request_id, result))
            }
            "session/prompt" => {
                let result = match decode::<PromptRequest>(params) {
                    Ok(args) => {
                        let inbound_sequence = frame.session_sequence().ok_or_else(|| {
                            agent_client_protocol::Error::invalid_params()
                                .data("ACP prompt is missing a session sequence")
                        });
                        match inbound_sequence {
                            Ok(inbound_sequence) => {
                                agent.admit_prompt(args, Some(inbound_sequence)).await
                            }
                            Err(error) => Err(error),
                        }
                    }
                    Err(error) => Err(agent_client_protocol::Error::invalid_params()
                        .data(format!("invalid ACP prompt: {error}"))),
                };
                match result {
                    Ok(admitted) if agent.is_shared() => {
                        // The daemon, not the transport's handler future, owns
                        // completion. Dropping this wait must not drop the turn.
                        let turn = tokio::task::spawn_local(async move {
                            agent.complete_prompt(admitted).await
                        });
                        Ok(Box::pin(async move {
                            let result = turn.await.unwrap_or_else(|error| {
                                Err(agent_client_protocol::Error::into_internal_error(error))
                            });
                            let _ = send_response(&facade, request_id, result).await;
                        }) as LocalHandlerCompletion)
                    }
                    Ok(admitted) => Ok(Box::pin(async move {
                        let result = agent.complete_prompt(admitted).await;
                        let _ = send_response(&facade, request_id, result).await;
                    }) as LocalHandlerCompletion),
                    Err(error) => Ok(response_completion::<Value>(facade, request_id, Err(error))),
                }
            }
            "session/cancel" => {
                let args: CancelNotification =
                    decode(params).map_err(|error| RpcFacadeError::Protocol {
                        message: format!("invalid ACP cancel: {error}"),
                    })?;
                let session_id = args.session_id.clone();
                agent
                    .cancel(args)
                    .await
                    .map_err(|error| RpcFacadeError::Protocol {
                        message: format!("ACP cancel failed: {error:?}"),
                    })?;
                retire_session_interaction_routes(&client_bridge, &interaction_routes, &session_id);
                retire_session_read_text_file_routes(&read_text_file_routes, &session_id);
                retire_session_write_text_file_routes(&write_text_file_routes, &session_id);
                retire_session_terminal_create_routes(&terminal_create_routes, &session_id);
                retire_session_terminal_observation_routes(
                    &terminal_observation_routes,
                    &session_id,
                );
                retire_session_terminal_cleanup_routes(&terminal_cleanup_routes, &session_id);
                Ok(empty_completion())
            }
            method @ ("orca.dev/session/queue/list"
            | "orca.dev/session/queue/add"
            | "orca.dev/session/queue/update"
            | "orca.dev/session/queue/delete"
            | "orca.dev/session/queue/reorder"
            | "orca.dev/session/queue/pause"
            | "orca.dev/session/queue/start") => {
                let result = decode_request::<AcpPromptQueueParams>(params).and_then(|params| {
                    let parse_id = |value: Option<String>| {
                        crate::prompt_queue::QueuedSubmissionId::parse(value.unwrap_or_default())
                            .map_err(|message| {
                                agent_client_protocol::Error::invalid_params().data(message)
                            })
                    };
                    let action = match method {
                        "orca.dev/session/queue/list" => {
                            crate::prompt_queue::PromptQueueAction::List
                        }
                        "orca.dev/session/queue/add" => {
                            crate::prompt_queue::PromptQueueAction::Add {
                                input: params.input.into(),
                            }
                        }
                        "orca.dev/session/queue/update" => {
                            crate::prompt_queue::PromptQueueAction::Update {
                                expected_revision: required_queue_revision(
                                    params.expected_revision,
                                )?,
                                id: parse_id(params.queue_id)?,
                                input: params.input.into(),
                            }
                        }
                        "orca.dev/session/queue/delete" => {
                            crate::prompt_queue::PromptQueueAction::Delete {
                                expected_revision: required_queue_revision(
                                    params.expected_revision,
                                )?,
                                id: parse_id(params.queue_id)?,
                            }
                        }
                        "orca.dev/session/queue/reorder" => {
                            crate::prompt_queue::PromptQueueAction::Reorder {
                                expected_revision: required_queue_revision(
                                    params.expected_revision,
                                )?,
                                ordered_ids: params
                                    .ordered_ids
                                    .into_iter()
                                    .map(crate::prompt_queue::QueuedSubmissionId::parse)
                                    .collect::<Result<Vec<_>, _>>()
                                    .map_err(|message| {
                                        agent_client_protocol::Error::invalid_params().data(message)
                                    })?,
                            }
                        }
                        "orca.dev/session/queue/pause" => {
                            crate::prompt_queue::PromptQueueAction::Pause {
                                expected_revision: required_queue_revision(
                                    params.expected_revision,
                                )?,
                            }
                        }
                        "orca.dev/session/queue/start" => {
                            crate::prompt_queue::PromptQueueAction::Start {
                                expected_revision: required_queue_revision(
                                    params.expected_revision,
                                )?,
                            }
                        }
                        _ => unreachable!(),
                    };
                    agent
                        .prompt_queue(&params.session_id, action)
                        .and_then(|snapshot| {
                            serde_json::to_value(snapshot)
                                .map_err(agent_client_protocol::Error::into_internal_error)
                        })
                });
                Ok(response_completion(facade, request_id, result))
            }
            _ => {
                let error = agent_client_protocol::Error::method_not_found()
                    .data(format!("unsupported ACP method '{method}'"));
                Ok(response_completion::<Value>(facade, request_id, Err(error)))
            }
        }
    })
}

/// Decode a request's `params`, reporting a client mistake as `-32602 Invalid params`
/// (with the field-level cause) instead of `-32603 Internal error`. Four methods used the
/// internal-error mapping, so a malformed request looked like an agent fault.
fn decode_request<T: DeserializeOwned>(params: Value) -> Result<T, agent_client_protocol::Error> {
    decode::<T>(params)
        .map_err(|error| agent_client_protocol::Error::invalid_params().data(error.to_string()))
}

#[cfg(test)]
mod decode_request_tests {
    use super::*;
    use agent_client_protocol::schema::v1::InitializeRequest;

    #[test]
    fn malformed_params_report_invalid_params_not_internal_error() {
        for params in [serde_json::json!("not-an-object"), serde_json::json!([])] {
            let error = decode_request::<InitializeRequest>(params)
                .expect_err("malformed params must be refused");
            assert_eq!(error.code, agent_client_protocol::ErrorCode::InvalidParams);
            assert!(error.data.is_some(), "field-level cause should be attached");
        }
    }
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(value)
}

/// Schema 1.x dropped the unstable `additionalDirectories` filter from
/// `session/list`. Orca still refuses a non-empty one rather than list every
/// directory's sessions.
fn decode_list_sessions(
    params: Value,
) -> Result<
    (
        agent_client_protocol::schema::v1::ListSessionsRequest,
        Vec<std::path::PathBuf>,
    ),
    serde_json::Error,
> {
    #[derive(serde::Deserialize)]
    struct Filter {
        #[serde(default, rename = "additionalDirectories")]
        additional_directories: Vec<std::path::PathBuf>,
    }
    let request = decode(params.clone())?;
    let filter = decode::<Filter>(params)?;
    Ok((request, filter.additional_directories))
}

fn required_queue_revision(
    value: Option<u64>,
) -> Result<crate::prompt_queue::QueueRevision, agent_client_protocol::Error> {
    value
        .map(crate::prompt_queue::QueueRevision::from_u64)
        .ok_or_else(|| {
            agent_client_protocol::Error::invalid_params()
                .data("queue mutation params.expectedRevision is required")
        })
}

fn empty_completion() -> LocalHandlerCompletion {
    Box::pin(async {})
}

fn response_completion<T>(
    facade: RpcFacadeHandle,
    request_id: Option<Value>,
    result: Result<T, agent_client_protocol::Error>,
) -> LocalHandlerCompletion
where
    T: Serialize + 'static,
{
    Box::pin(async move {
        let _ = send_response(&facade, request_id, result).await;
    })
}

async fn send_response<T>(
    facade: &RpcFacadeHandle,
    request_id: Option<Value>,
    result: Result<T, agent_client_protocol::Error>,
) -> Result<(), RpcFacadeError>
where
    T: Serialize,
{
    let Some(request_id) = request_id else {
        return Ok(());
    };
    let value = match result {
        Ok(result) => json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": result,
        }),
        Err(error) => json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "error": error,
        }),
    };
    enqueue_json(facade, value).await
}

async fn dispatch_notifications(
    facade: RpcFacadeHandle,
    mut notifications: tokio::sync::mpsc::Receiver<AcpNotificationDelivery>,
) {
    while let Some(delivery) = notifications.recv().await {
        let value = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": delivery.notification,
        });
        let result = enqueue_json(&facade, value)
            .await
            .map_err(|error| error.to_string());
        let failed = result.is_err();
        let _ = delivery.acknowledgement.send(result);
        if failed {
            break;
        }
    }
}

/// Frozen intent: expose broker-selected ACP interactions as one reverse
/// JSON-RPC request whose method and params exactly match the standard ACP or
/// extension wire contract, and retire every response route on completion,
/// transport failure, timeout, or cancellation.
async fn dispatch_interactions(
    facade: RpcFacadeHandle,
    client_bridge: Arc<AcpClientBridge>,
    routes: Rc<InteractionRoutes>,
    mut requests: tokio::sync::mpsc::Receiver<AcpInteractionRequest>,
) {
    while let Some(request) = requests.recv().await {
        if !client_bridge.is_pending(&request.key) {
            continue;
        }
        let session_id = request.request.session_id().clone();
        let wire_method = request.request.wire_method();
        let response_kind = request.request.response_kind();
        let params = match request.request.params_value() {
            Ok(params) => params,
            Err(error) => {
                client_bridge.complete_interaction(
                    &request.key,
                    Err(AcpInteractionWaitError::Client(format!(
                        "ACP interaction request could not be encoded: {error}"
                    ))),
                );
                continue;
            }
        };
        let request_id = routes.next_request_id.get();
        let Some(next_request_id) = request_id.checked_add(1) else {
            client_bridge.complete_interaction(
                &request.key,
                Err(AcpInteractionWaitError::Client(
                    "ACP reverse request id exhausted".to_string(),
                )),
            );
            break;
        };
        routes.next_request_id.set(next_request_id);
        let (completed, completion) = oneshot::channel();
        routes
            .pending
            .lock()
            .expect("ACP interaction route mutex is not poisoned")
            .insert(
                request_id,
                PendingInteractionRoute {
                    session_id,
                    key: request.key.clone(),
                    response_kind,
                    completed,
                },
            );
        let value = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": wire_method,
            "params": params,
        });
        if let Err(error) = enqueue_json(&facade, value).await {
            fail_interaction_route(
                &client_bridge,
                &routes,
                request_id,
                AcpInteractionWaitError::Client(error.to_string()),
            );
            break;
        }
        if tokio::time::timeout(ACP_REVERSE_REQUEST_DEADLINE, completion)
            .await
            .is_err()
        {
            fail_interaction_route(
                &client_bridge,
                &routes,
                request_id,
                AcpInteractionWaitError::Client("ACP interaction response timed out".to_string()),
            );
        }
    }
}

fn fail_interaction_route(
    bridge: &AcpClientBridge,
    routes: &InteractionRoutes,
    request_id: i64,
    error: AcpInteractionWaitError,
) {
    let route = routes
        .pending
        .lock()
        .expect("ACP interaction route mutex is not poisoned")
        .remove(&request_id);
    if let Some(route) = route {
        bridge.complete_interaction(&route.key, Err(error));
        let _ = route.completed.send(());
    }
}

async fn dispatch_read_text_files(
    facade: RpcFacadeHandle,
    client_bridge: Arc<AcpClientBridge>,
    routes: Rc<ReadTextFileRoutes>,
    request_ids: Rc<CapabilityRequestIds>,
    mut requests: tokio::sync::mpsc::Receiver<super::agent::AcpReadTextFileRequest>,
) {
    while let Some(request) = requests.recv().await {
        let Some(request_id) = request_ids.reserve() else {
            let _ = request.client.settle_acp_read_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpReadTextFileSettlement::FailedBeforeWrite {
                    message: "ACP read reverse request id exhausted".to_string(),
                },
            );
            break;
        };
        let session_id = SessionId::new(request.dispatch.acp_session_id.as_str().to_string());
        let params = ReadTextFileRequest::new(
            session_id.clone(),
            request.dispatch.path.as_path().to_path_buf(),
        )
        .line(request.dispatch.line)
        .limit(request.dispatch.limit);
        let (completed, mut completion) = oneshot::channel();
        routes
            .pending
            .lock()
            .expect("ACP read route mutex is not poisoned")
            .insert(
                request_id,
                PendingReadTextFileRoute {
                    session_id: session_id.clone(),
                    call_id: request.dispatch.call_id.clone(),
                    capability_revision: request.dispatch.capability_revision,
                    client: request.client.clone(),
                    physically_written: false,
                    completed,
                },
            );
        let value = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "fs/read_text_file",
            "params": params,
        });
        let mut encoded = match serde_json::to_vec(&value) {
            Ok(encoded) => encoded,
            Err(error) => {
                routes
                    .pending
                    .lock()
                    .expect("ACP read route mutex is not poisoned")
                    .remove(&request_id);
                let _ = request.client.settle_acp_read_text_file(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpReadTextFileSettlement::FailedBeforeWrite {
                        message: format!("ACP read request could not be encoded: {error}"),
                    },
                );
                break;
            }
        };
        encoded.push(b'\n');
        if !client_bridge.begin_capability_write(&session_id) {
            routes
                .pending
                .lock()
                .expect("ACP read route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_read_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpReadTextFileSettlement::FailedBeforeWrite {
                    message: "ACP read request was cancelled before write".to_string(),
                },
            );
            continue;
        }
        if request
            .client
            .claim_acp_read_text_file_write(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            client_bridge.finish_capability_write(&session_id);
            routes
                .pending
                .lock()
                .expect("ACP read route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_read_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpReadTextFileSettlement::ObservationUnavailable {
                    message: "ACP read durable write claim could not be confirmed".to_string(),
                },
            );
            continue;
        }
        if let Some(route) = routes
            .pending
            .lock()
            .expect("ACP read route mutex is not poisoned")
            .get_mut(&request_id)
        {
            // The durable claim is the conservative delivery-possible barrier.
            route.physically_written = true;
        }
        let write_receipt =
            match facade.enqueue(TransportFrame::new(FrameDirection::AgentToClient, encoded)) {
                Ok(receipt) => receipt,
                Err(error) => {
                    client_bridge.finish_capability_write(&session_id);
                    routes
                        .pending
                        .lock()
                        .expect("ACP read route mutex is not poisoned")
                        .remove(&request_id);
                    let _ = request.client.settle_acp_read_text_file(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpReadTextFileSettlement::ObservationUnavailable {
                        message: format!(
                            "ACP read request was rejected after delivery became possible: {error}"
                        ),
                    },
                );
                    break;
                }
            };
        if let Err(error) = write_receipt.ack().await {
            routes
                .pending
                .lock()
                .expect("ACP read route mutex is not poisoned")
                .remove(&request_id);
            let settlement = completion.try_recv().unwrap_or_else(|_| {
                AcpReadTextFileSettlement::ObservationUnavailable {
                    message: format!(
                        "ACP read request may have been written but acknowledgement failed: {error}"
                    ),
                }
            });
            let _ = request.client.settle_acp_read_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                settlement,
            );
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        if request
            .client
            .mark_acp_read_text_file_written(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            routes
                .pending
                .lock()
                .expect("ACP read route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_read_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpReadTextFileSettlement::ObservationUnavailable {
                    message:
                        "ACP read request was written but its durable write acknowledgement failed"
                            .to_string(),
                },
            );
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        client_bridge.finish_capability_write(&session_id);
        let settlement = match tokio::time::timeout(ACP_REVERSE_REQUEST_DEADLINE, completion).await
        {
            Ok(Ok(settlement)) => settlement,
            Ok(Err(_)) => AcpReadTextFileSettlement::ObservationUnavailable {
                message: "ACP read response route was dropped".to_string(),
            },
            Err(_) => {
                routes
                    .pending
                    .lock()
                    .expect("ACP read route mutex is not poisoned")
                    .remove(&request_id);
                AcpReadTextFileSettlement::ObservationUnavailable {
                    message: "ACP read response timed out".to_string(),
                }
            }
        };
        let _ = request.client.settle_acp_read_text_file(
            request.dispatch.call_id,
            request.dispatch.capability_revision,
            settlement,
        );
    }
}

async fn dispatch_write_text_files(
    facade: RpcFacadeHandle,
    client_bridge: Arc<AcpClientBridge>,
    routes: Rc<WriteTextFileRoutes>,
    request_ids: Rc<CapabilityRequestIds>,
    mut requests: tokio::sync::mpsc::Receiver<super::agent::AcpWriteTextFileRequest>,
) {
    while let Some(request) = requests.recv().await {
        let Some(request_id) = request_ids.reserve() else {
            let _ = request.client.settle_acp_write_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpWriteTextFileSettlement::FailedBeforeWrite {
                    message: "ACP write reverse request id exhausted".to_string(),
                },
            );
            break;
        };
        let session_id = SessionId::new(request.dispatch.acp_session_id.as_str().to_string());
        let params = WriteTextFileRequest::new(
            session_id.clone(),
            request.dispatch.path.as_path().to_path_buf(),
            request.dispatch.content,
        );
        let value = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "fs/write_text_file",
            "params": params,
        });
        let mut encoded = match serde_json::to_vec(&value) {
            Ok(encoded) => encoded,
            Err(error) => {
                let _ = request.client.settle_acp_write_text_file(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpWriteTextFileSettlement::FailedBeforeWrite {
                        message: format!("ACP write request could not be encoded: {error}"),
                    },
                );
                continue;
            }
        };
        encoded.push(b'\n');
        let (completed, mut completion) = oneshot::channel();
        routes
            .pending
            .lock()
            .expect("ACP write route mutex is not poisoned")
            .insert(
                request_id,
                PendingWriteTextFileRoute {
                    session_id: session_id.clone(),
                    call_id: request.dispatch.call_id.clone(),
                    capability_revision: request.dispatch.capability_revision,
                    client: request.client.clone(),
                    delivery_possible: false,
                    completed,
                },
            );
        if !client_bridge.begin_capability_write(&session_id) {
            routes
                .pending
                .lock()
                .expect("ACP write route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_write_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpWriteTextFileSettlement::FailedBeforeWrite {
                    message: "ACP write request was cancelled before delivery".to_string(),
                },
            );
            continue;
        }
        if request
            .client
            .permit_acp_write_text_file_delivery(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            client_bridge.finish_capability_write(&session_id);
            routes
                .pending
                .lock()
                .expect("ACP write route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_write_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                    message:
                        "ACP write delivery barrier could not be observed after runtime admission"
                            .to_string(),
                },
            );
            continue;
        }
        if let Some(route) = routes
            .pending
            .lock()
            .expect("ACP write route mutex is not poisoned")
            .get_mut(&request_id)
        {
            route.delivery_possible = true;
        }
        let write_receipt =
            match facade.enqueue(TransportFrame::new(FrameDirection::AgentToClient, encoded)) {
                Ok(receipt) => receipt,
                Err(error) => {
                    client_bridge.finish_capability_write(&session_id);
                    routes
                        .pending
                        .lock()
                        .expect("ACP write route mutex is not poisoned")
                        .remove(&request_id);
                    let _ = request.client.settle_acp_write_text_file(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                        message: format!(
                            "ACP write request was rejected after delivery became possible: {error}"
                        ),
                    },
                );
                    break;
                }
            };
        if let Err(error) = write_receipt.ack().await {
            routes
                .pending
                .lock()
                .expect("ACP write route mutex is not poisoned")
                .remove(&request_id);
            if let Ok(settlement) = completion.try_recv() {
                // A decoded response proves that the request reached the peer
                // even when the local write/flush acknowledgement failed.
                // Establish (or retain) Written before forwarding that exact
                // response so the runtime owner cannot reject and lose it.
                let _ = request.client.mark_acp_write_text_file_written(
                    request.dispatch.call_id.clone(),
                    request.dispatch.capability_revision,
                );
                let _ = request.client.settle_acp_write_text_file(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    settlement,
                );
            } else {
                let _ = request.client.settle_acp_write_text_file(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                        message: format!(
                            "ACP file write may have occurred but acknowledgement failed: {error}"
                        ),
                    },
                );
            }
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        if request
            .client
            .mark_acp_write_text_file_written(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            routes
                .pending
                .lock()
                .expect("ACP write route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_write_text_file(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                    message:
                        "ACP file write completed but its durable acknowledgement was unavailable"
                            .to_string(),
                },
            );
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        if let Some(observer) = &routes.written_observer {
            observer.notify_one();
        }
        client_bridge.finish_capability_write(&session_id);
        let settlement = match tokio::time::timeout(ACP_REVERSE_REQUEST_DEADLINE, completion).await
        {
            Ok(Ok(settlement)) => settlement,
            Ok(Err(_)) => AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                message: "ACP write response route was dropped".to_string(),
            },
            Err(_) => {
                routes
                    .pending
                    .lock()
                    .expect("ACP write route mutex is not poisoned")
                    .remove(&request_id);
                AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                    message: "ACP write response timed out".to_string(),
                }
            }
        };
        let _ = request.client.settle_acp_write_text_file(
            request.dispatch.call_id,
            request.dispatch.capability_revision,
            settlement,
        );
    }
}

async fn dispatch_terminal_creates(
    facade: RpcFacadeHandle,
    client_bridge: Arc<AcpClientBridge>,
    routes: Rc<TerminalCreateRoutes>,
    request_ids: Rc<CapabilityRequestIds>,
    mut requests: tokio::sync::mpsc::Receiver<super::agent::AcpTerminalCreateRequest>,
) {
    while let Some(request) = requests.recv().await {
        let Some(request_id) = request_ids.reserve() else {
            let _ = request.client.settle_acp_terminal_create(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalCreateSettlement::FailedBeforeWrite {
                    message: "ACP terminal create reverse request id exhausted".to_string(),
                },
            );
            break;
        };
        let session_id = SessionId::new(request.dispatch.acp_session_id.as_str().to_string());
        let mut params =
            CreateTerminalRequest::new(session_id.clone(), request.dispatch.command.clone())
                .args(request.dispatch.args.clone())
                .env(
                    request
                        .dispatch
                        .env
                        .iter()
                        .map(|(name, value)| EnvVariable::new(name.clone(), value.clone()))
                        .collect(),
                )
                .output_byte_limit(request.dispatch.output_byte_limit);
        if let Some(cwd) = request.dispatch.cwd.as_ref() {
            params = params.cwd(cwd.as_path().to_path_buf());
        }
        let value = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "terminal/create",
            "params": params,
        });
        let mut encoded = match serde_json::to_vec(&value) {
            Ok(encoded) => encoded,
            Err(error) => {
                let _ = request.client.settle_acp_terminal_create(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalCreateSettlement::FailedBeforeWrite {
                        message: format!(
                            "ACP terminal create request could not be encoded: {error}"
                        ),
                    },
                );
                continue;
            }
        };
        encoded.push(b'\n');
        let (completed, mut completion) = oneshot::channel();
        routes
            .pending
            .lock()
            .expect("ACP terminal create route mutex is not poisoned")
            .insert(
                request_id,
                PendingTerminalCreateRoute {
                    session_id: session_id.clone(),
                    call_id: request.dispatch.call_id.clone(),
                    capability_revision: request.dispatch.capability_revision,
                    client: request.client.clone(),
                    delivery_possible: false,
                    completed,
                },
            );
        if !client_bridge.begin_capability_write(&session_id) {
            routes
                .pending
                .lock()
                .expect("ACP terminal create route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_terminal_create(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalCreateSettlement::FailedBeforeWrite {
                    message: "ACP terminal create was cancelled before delivery".to_string(),
                },
            );
            continue;
        }
        if request
            .client
            .permit_acp_terminal_create_delivery(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            client_bridge.finish_capability_write(&session_id);
            routes
                .pending
                .lock()
                .expect("ACP terminal create route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_terminal_create(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                    message: "ACP terminal create delivery barrier was unavailable after admission"
                        .to_string(),
                },
            );
            continue;
        }
        if let Some(route) = routes
            .pending
            .lock()
            .expect("ACP terminal create route mutex is not poisoned")
            .get_mut(&request_id)
        {
            route.delivery_possible = true;
        }
        let write_receipt =
            match facade.enqueue(TransportFrame::new(FrameDirection::AgentToClient, encoded)) {
                Ok(receipt) => receipt,
                Err(error) => {
                    client_bridge.finish_capability_write(&session_id);
                    routes
                        .pending
                        .lock()
                        .expect("ACP terminal create route mutex is not poisoned")
                        .remove(&request_id);
                    let _ = request.client.settle_acp_terminal_create(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                        message: format!(
                            "ACP terminal create may have occurred after enqueue failed: {error}"
                        ),
                    },
                );
                    break;
                }
            };
        if let Err(error) = write_receipt.ack().await {
            routes
                .pending
                .lock()
                .expect("ACP terminal create route mutex is not poisoned")
                .remove(&request_id);
            if let Ok(settlement) = completion.try_recv() {
                let _ = request.client.mark_acp_terminal_create_written(
                    request.dispatch.call_id.clone(),
                    request.dispatch.capability_revision,
                );
                let _ = request.client.settle_acp_terminal_create(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    settlement,
                );
            } else {
                let _ = request.client.settle_acp_terminal_create(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                        message: format!(
                            "ACP terminal may exist but create acknowledgement failed: {error}"
                        ),
                    },
                );
            }
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        if request
            .client
            .mark_acp_terminal_create_written(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            routes
                .pending
                .lock()
                .expect("ACP terminal create route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_terminal_create(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                    message:
                        "ACP terminal create completed but durable write acknowledgement was unavailable"
                            .to_string(),
                },
            );
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        client_bridge.finish_capability_write(&session_id);
        let settlement = match tokio::time::timeout(ACP_REVERSE_REQUEST_DEADLINE, completion).await
        {
            Ok(Ok(settlement)) => settlement,
            Ok(Err(_)) => AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                message: "ACP terminal create response route was dropped".to_string(),
            },
            Err(_) => {
                routes
                    .pending
                    .lock()
                    .expect("ACP terminal create route mutex is not poisoned")
                    .remove(&request_id);
                AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                    message: "ACP terminal create response timed out".to_string(),
                }
            }
        };
        let _ = request.client.settle_acp_terminal_create(
            request.dispatch.call_id,
            request.dispatch.capability_revision,
            settlement,
        );
    }
}

async fn dispatch_terminal_observations(
    facade: RpcFacadeHandle,
    client_bridge: Arc<AcpClientBridge>,
    routes: Rc<TerminalObservationRoutes>,
    request_ids: Rc<CapabilityRequestIds>,
    mut requests: tokio::sync::mpsc::Receiver<super::agent::AcpTerminalObservationRequest>,
) {
    while let Some(request) = requests.recv().await {
        let Some(request_id) = request_ids.reserve() else {
            let _ = request.client.settle_acp_terminal_observation(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalObservationSettlement::FailedBeforeWrite {
                    message: "ACP terminal observation reverse request id exhausted".to_string(),
                },
            );
            break;
        };
        let session_id = SessionId::new(request.dispatch.acp_session_id.as_str().to_string());
        let terminal_id = request.dispatch.terminal_id.as_str().to_string();
        let (method, params) = match request.dispatch.kind {
            SurfaceCapabilityCallKind::TerminalOutput => (
                "terminal/output",
                serde_json::to_value(TerminalOutputRequest::new(session_id.clone(), terminal_id)),
            ),
            SurfaceCapabilityCallKind::TerminalWaitForExit => (
                "terminal/wait_for_exit",
                serde_json::to_value(WaitForTerminalExitRequest::new(
                    session_id.clone(),
                    terminal_id,
                )),
            ),
            _ => {
                let _ = request.client.settle_acp_terminal_observation(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalObservationSettlement::FailedBeforeWrite {
                        message: "runtime dispatched an invalid terminal observation method"
                            .to_string(),
                    },
                );
                continue;
            }
        };
        let params = match params {
            Ok(params) => params,
            Err(error) => {
                let _ = request.client.settle_acp_terminal_observation(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalObservationSettlement::FailedBeforeWrite {
                        message: format!(
                            "ACP terminal observation request could not be encoded: {error}"
                        ),
                    },
                );
                continue;
            }
        };
        let value = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": method,
            "params": params,
        });
        let mut encoded = match serde_json::to_vec(&value) {
            Ok(encoded) => encoded,
            Err(error) => {
                let _ = request.client.settle_acp_terminal_observation(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalObservationSettlement::FailedBeforeWrite {
                        message: format!(
                            "ACP terminal observation request could not be encoded: {error}"
                        ),
                    },
                );
                continue;
            }
        };
        encoded.push(b'\n');
        let (completed, mut completion) = oneshot::channel();
        routes
            .pending
            .lock()
            .expect("ACP terminal observation route mutex is not poisoned")
            .insert(
                request_id,
                PendingTerminalObservationRoute {
                    session_id: session_id.clone(),
                    call_id: request.dispatch.call_id.clone(),
                    capability_revision: request.dispatch.capability_revision,
                    client: request.client.clone(),
                    kind: request.dispatch.kind,
                    physically_written: false,
                    completed,
                },
            );
        if !client_bridge.begin_capability_write(&session_id) {
            routes
                .pending
                .lock()
                .expect("ACP terminal observation route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_terminal_observation(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalObservationSettlement::FailedBeforeWrite {
                    message: "ACP terminal observation was cancelled before write".to_string(),
                },
            );
            continue;
        }
        if request
            .client
            .claim_acp_terminal_observation_write(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            client_bridge.finish_capability_write(&session_id);
            routes
                .pending
                .lock()
                .expect("ACP terminal observation route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_terminal_observation(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalObservationSettlement::ObservationUnavailable {
                    message: "ACP terminal observation durable write claim could not be confirmed"
                        .to_string(),
                },
            );
            continue;
        }
        if let Some(route) = routes
            .pending
            .lock()
            .expect("ACP terminal observation route mutex is not poisoned")
            .get_mut(&request_id)
        {
            // The durable claim is the conservative delivery-possible barrier.
            route.physically_written = true;
        }
        let write_receipt = match facade
            .enqueue(TransportFrame::new(FrameDirection::AgentToClient, encoded))
        {
            Ok(receipt) => receipt,
            Err(error) => {
                client_bridge.finish_capability_write(&session_id);
                routes
                    .pending
                    .lock()
                    .expect("ACP terminal observation route mutex is not poisoned")
                    .remove(&request_id);
                let _ = request.client.settle_acp_terminal_observation(
                        request.dispatch.call_id,
                        request.dispatch.capability_revision,
                        AcpTerminalObservationSettlement::ObservationUnavailable {
                            message: format!(
                                "ACP terminal observation was rejected after delivery became possible: {error}"
                            ),
                        },
                    );
                break;
            }
        };
        if let Err(error) = write_receipt.ack().await {
            routes
                .pending
                .lock()
                .expect("ACP terminal observation route mutex is not poisoned")
                .remove(&request_id);
            let settlement = completion.try_recv().unwrap_or_else(|_| {
                AcpTerminalObservationSettlement::ObservationUnavailable {
                    message: format!(
                        "ACP terminal observation may have been written but acknowledgement failed: {error}"
                    ),
                }
            });
            let _ = request.client.settle_acp_terminal_observation(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                settlement,
            );
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        if request
            .client
            .mark_acp_terminal_observation_written(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            routes
                .pending
                .lock()
                .expect("ACP terminal observation route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_terminal_observation(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalObservationSettlement::ObservationUnavailable {
                    message: "ACP terminal observation was written but its durable acknowledgement failed"
                        .to_string(),
                },
            );
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        client_bridge.finish_capability_write(&session_id);
        let settlement = match tokio::time::timeout(ACP_REVERSE_REQUEST_DEADLINE, completion).await
        {
            Ok(Ok(settlement)) => settlement,
            Ok(Err(_)) => AcpTerminalObservationSettlement::ObservationUnavailable {
                message: "ACP terminal observation response route was dropped".to_string(),
            },
            Err(_) => {
                routes
                    .pending
                    .lock()
                    .expect("ACP terminal observation route mutex is not poisoned")
                    .remove(&request_id);
                AcpTerminalObservationSettlement::ObservationUnavailable {
                    message: "ACP terminal observation response timed out".to_string(),
                }
            }
        };
        let _ = request.client.settle_acp_terminal_observation(
            request.dispatch.call_id,
            request.dispatch.capability_revision,
            settlement,
        );
    }
}

async fn dispatch_terminal_cleanups(
    facade: RpcFacadeHandle,
    client_bridge: Arc<AcpClientBridge>,
    routes: Rc<TerminalCleanupRoutes>,
    request_ids: Rc<CapabilityRequestIds>,
    mut requests: tokio::sync::mpsc::Receiver<super::agent::AcpTerminalCleanupRequest>,
) {
    while let Some(request) = requests.recv().await {
        let Some(request_id) = request_ids.reserve() else {
            let _ = request.client.settle_acp_terminal_cleanup(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                    message: "ACP terminal cleanup reverse request id exhausted".to_string(),
                },
            );
            break;
        };
        let session_id = SessionId::new(request.dispatch.acp_session_id.as_str().to_string());
        let terminal_id = request.dispatch.terminal_id.as_str().to_string();
        let (method, params) = match request.dispatch.kind {
            SurfaceCapabilityCallKind::TerminalKill => (
                "terminal/kill",
                serde_json::to_value(KillTerminalRequest::new(
                    session_id.clone(),
                    terminal_id.clone(),
                )),
            ),
            SurfaceCapabilityCallKind::TerminalRelease => (
                "terminal/release",
                serde_json::to_value(ReleaseTerminalRequest::new(
                    session_id.clone(),
                    terminal_id.clone(),
                )),
            ),
            _ => {
                let _ = request.client.settle_acp_terminal_cleanup(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                        message: "runtime dispatched an invalid terminal cleanup method"
                            .to_string(),
                    },
                );
                continue;
            }
        };
        let params = match params {
            Ok(params) => params,
            Err(error) => {
                let _ = request.client.settle_acp_terminal_cleanup(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                        message: format!(
                            "ACP terminal cleanup request could not be encoded: {error}"
                        ),
                    },
                );
                continue;
            }
        };
        let value = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": method,
            "params": params,
        });
        let mut encoded = match serde_json::to_vec(&value) {
            Ok(encoded) => encoded,
            Err(error) => {
                let _ = request.client.settle_acp_terminal_cleanup(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                        message: format!(
                            "ACP terminal cleanup frame could not be encoded: {error}"
                        ),
                    },
                );
                continue;
            }
        };
        encoded.push(b'\n');
        let (completed, mut completion) = oneshot::channel();
        routes
            .pending
            .lock()
            .expect("ACP terminal cleanup route mutex is not poisoned")
            .insert(
                request_id,
                PendingTerminalCleanupRoute {
                    session_id: session_id.clone(),
                    call_id: request.dispatch.call_id.clone(),
                    capability_revision: request.dispatch.capability_revision,
                    kind: request.dispatch.kind,
                    client: request.client.clone(),
                    completed,
                },
            );
        if !client_bridge.begin_capability_write(&session_id) {
            routes
                .pending
                .lock()
                .expect("ACP terminal cleanup route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_terminal_cleanup(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                    message: "ACP terminal cleanup transport closed after durable admission"
                        .to_string(),
                },
            );
            continue;
        }
        #[cfg(test)]
        crate::acp_stall_trace::record(
            "client_frame_enqueued",
            &format!("{:?}", request.dispatch.call_id),
        );
        let write_receipt =
            match facade.enqueue(TransportFrame::new(FrameDirection::AgentToClient, encoded)) {
                Ok(receipt) => receipt,
                Err(error) => {
                    client_bridge.finish_capability_write(&session_id);
                    routes
                        .pending
                        .lock()
                        .expect("ACP terminal cleanup route mutex is not poisoned")
                        .remove(&request_id);
                    let _ = request.client.settle_acp_terminal_cleanup(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                        message: format!(
                            "ACP terminal cleanup may have occurred after enqueue failed: {error}"
                        ),
                    },
                );
                    break;
                }
            };
        let ack_result = write_receipt.ack().await;
        #[cfg(test)]
        crate::acp_stall_trace::record(
            "client_frame_acked",
            if ack_result.is_ok() { "ok" } else { "err" },
        );
        if let Err(error) = ack_result {
            routes
                .pending
                .lock()
                .expect("ACP terminal cleanup route mutex is not poisoned")
                .remove(&request_id);
            if let Ok(settlement) = completion.try_recv() {
                let _ = request.client.mark_acp_terminal_cleanup_written(
                    request.dispatch.call_id.clone(),
                    request.dispatch.capability_revision,
                );
                let _ = request.client.settle_acp_terminal_cleanup(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    settlement,
                );
            } else {
                let _ = request.client.settle_acp_terminal_cleanup(
                    request.dispatch.call_id,
                    request.dispatch.capability_revision,
                    AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                        message: format!(
                            "ACP terminal cleanup may have occurred but write acknowledgement failed: {error}"
                        ),
                    },
                );
            }
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        if request
            .client
            .mark_acp_terminal_cleanup_written(
                request.dispatch.call_id.clone(),
                request.dispatch.capability_revision,
            )
            .is_err()
        {
            routes
                .pending
                .lock()
                .expect("ACP terminal cleanup route mutex is not poisoned")
                .remove(&request_id);
            let _ = request.client.settle_acp_terminal_cleanup(
                request.dispatch.call_id,
                request.dispatch.capability_revision,
                AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                    message: "ACP terminal cleanup write acknowledgement could not be persisted"
                        .to_string(),
                },
            );
            client_bridge.finish_capability_write(&session_id);
            break;
        }
        client_bridge.finish_capability_write(&session_id);
        let settlement = match tokio::time::timeout(ACP_REVERSE_REQUEST_DEADLINE, completion).await
        {
            Ok(Ok(settlement)) => settlement,
            Ok(Err(_)) => AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                message: "ACP terminal cleanup response route was dropped".to_string(),
            },
            Err(_) => {
                routes
                    .pending
                    .lock()
                    .expect("ACP terminal cleanup route mutex is not poisoned")
                    .remove(&request_id);
                AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                    message: "ACP terminal cleanup response timed out".to_string(),
                }
            }
        };
        let _ = request.client.settle_acp_terminal_cleanup(
            request.dispatch.call_id,
            request.dispatch.capability_revision,
            settlement,
        );
    }
    requests.close();
    while let Some(request) = requests.recv().await {
        let _ = request.client.settle_acp_terminal_cleanup(
            request.dispatch.call_id,
            request.dispatch.capability_revision,
            AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                message: "ACP terminal cleanup transport closed before queued cleanup completed"
                    .to_string(),
            },
        );
    }
}

fn handle_read_text_file_response(routes: &ReadTextFileRoutes, value: &Value) -> bool {
    let Some(request_id) = value.get("id").and_then(Value::as_i64) else {
        return false;
    };
    let Some(route) = routes
        .pending
        .lock()
        .expect("ACP read route mutex is not poisoned")
        .remove(&request_id)
    else {
        return false;
    };
    let settlement = if let Some(result) = value.get("result") {
        match serde_json::from_value::<ReadTextFileResponse>(result.clone()) {
            Ok(response) => AcpReadTextFileSettlement::Completed {
                content: response.content,
            },
            Err(error) => AcpReadTextFileSettlement::ObservationUnavailable {
                message: format!("invalid ACP read response: {error}"),
            },
        }
    } else {
        let code = value
            .get("error")
            .and_then(|error| error.get("code"))
            .map(Value::to_string)
            .unwrap_or_else(|| "unknown".to_string());
        let message = value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("ACP read request failed")
            .to_string();
        AcpReadTextFileSettlement::RemoteError { code, message }
    };
    let _ = route.completed.send(settlement);
    true
}

fn handle_write_text_file_response(routes: &WriteTextFileRoutes, value: &Value) -> bool {
    let Some(request_id) = value.get("id").and_then(Value::as_i64) else {
        return false;
    };
    let Some(route) = routes
        .pending
        .lock()
        .expect("ACP write route mutex is not poisoned")
        .remove(&request_id)
    else {
        return false;
    };
    let settlement = if let Some(result) = value.get("result") {
        match serde_json::from_value::<WriteTextFileResponse>(result.clone()) {
            Ok(_) => AcpWriteTextFileSettlement::Completed,
            Err(error) => AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                message: format!("invalid ACP write response: {error}"),
            },
        }
    } else {
        let code = value
            .get("error")
            .and_then(|error| error.get("code"))
            .map(Value::to_string)
            .unwrap_or_else(|| "unknown".to_string());
        let message = value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("ACP write request failed")
            .to_string();
        AcpWriteTextFileSettlement::RemoteError { code, message }
    };
    let _ = route.completed.send(settlement);
    if let Some(observer) = &routes.response_observer {
        observer.notify_one();
    }
    true
}

fn handle_terminal_create_response(routes: &TerminalCreateRoutes, value: &Value) -> bool {
    let Some(request_id) = value.get("id").and_then(Value::as_i64) else {
        return false;
    };
    let Some(route) = routes
        .pending
        .lock()
        .expect("ACP terminal create route mutex is not poisoned")
        .remove(&request_id)
    else {
        return false;
    };
    let settlement = if let Some(result) = value.get("result") {
        match serde_json::from_value::<CreateTerminalResponse>(result.clone()) {
            Ok(response) => AcpTerminalCreateSettlement::Completed {
                terminal_id: response.terminal_id.to_string(),
            },
            Err(error) => AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                message: format!("invalid ACP terminal create response: {error}"),
            },
        }
    } else {
        let code = value
            .get("error")
            .and_then(|error| error.get("code"))
            .map(Value::to_string)
            .unwrap_or_else(|| "unknown".to_string());
        let message = value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("ACP terminal create request failed")
            .to_string();
        AcpTerminalCreateSettlement::RemoteError { code, message }
    };
    let _ = route.completed.send(settlement);
    true
}

fn handle_terminal_observation_response(routes: &TerminalObservationRoutes, value: &Value) -> bool {
    let Some(request_id) = value.get("id").and_then(Value::as_i64) else {
        return false;
    };
    let Some(route) = routes
        .pending
        .lock()
        .expect("ACP terminal observation route mutex is not poisoned")
        .remove(&request_id)
    else {
        return false;
    };
    let settlement = if let Some(result) = value.get("result") {
        match route.kind {
            SurfaceCapabilityCallKind::TerminalOutput => {
                match serde_json::from_value::<TerminalOutputResponse>(result.clone())
                    .map_err(|error| error.to_string())
                    .and_then(|response| {
                        let exit_status = response
                            .exit_status
                            .map(surface_terminal_exit_status)
                            .transpose()?;
                        Ok((response.output, response.truncated, exit_status))
                    }) {
                    Ok((output, truncated, exit_status)) => {
                        AcpTerminalObservationSettlement::Output {
                            output,
                            truncated,
                            exit_status,
                        }
                    }
                    Err(error) => AcpTerminalObservationSettlement::ObservationUnavailable {
                        message: format!("invalid ACP terminal output response: {error}"),
                    },
                }
            }
            SurfaceCapabilityCallKind::TerminalWaitForExit => {
                match serde_json::from_value::<WaitForTerminalExitResponse>(result.clone())
                    .map_err(|error| error.to_string())
                    .and_then(|response| surface_terminal_exit_status(response.exit_status))
                {
                    Ok(exit_status) => AcpTerminalObservationSettlement::Exit { exit_status },
                    Err(error) => AcpTerminalObservationSettlement::ObservationUnavailable {
                        message: format!("invalid ACP terminal wait response: {error}"),
                    },
                }
            }
            _ => AcpTerminalObservationSettlement::ObservationUnavailable {
                message: "runtime routed an invalid terminal observation response".to_string(),
            },
        }
    } else {
        let code = value
            .get("error")
            .and_then(|error| error.get("code"))
            .map(Value::to_string)
            .unwrap_or_else(|| "unknown".to_string());
        let message = value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("ACP terminal observation request failed")
            .to_string();
        AcpTerminalObservationSettlement::RemoteError { code, message }
    };
    let _ = route.completed.send(settlement);
    true
}

fn surface_terminal_exit_status(
    status: agent_client_protocol::schema::v1::TerminalExitStatus,
) -> Result<SurfaceTerminalExitStatus, String> {
    let signal = status
        .signal
        .map(NonEmptyText::try_new)
        .transpose()
        .map_err(|error| format!("invalid terminal exit signal: {error}"))?;
    Ok(SurfaceTerminalExitStatus {
        exit_code: status.exit_code,
        signal,
    })
}

fn handle_terminal_cleanup_response(routes: &TerminalCleanupRoutes, value: &Value) -> bool {
    let Some(request_id) = value.get("id").and_then(Value::as_i64) else {
        return false;
    };
    let Some(route) = routes
        .pending
        .lock()
        .expect("ACP terminal cleanup route mutex is not poisoned")
        .remove(&request_id)
    else {
        return false;
    };
    #[cfg(test)]
    crate::acp_stall_trace::record("client_response", &request_id.to_string());
    let settlement = if let Some(result) = value.get("result") {
        let valid = match route.kind {
            SurfaceCapabilityCallKind::TerminalKill => {
                serde_json::from_value::<KillTerminalResponse>(result.clone()).is_ok()
            }
            SurfaceCapabilityCallKind::TerminalRelease => {
                serde_json::from_value::<ReleaseTerminalResponse>(result.clone()).is_ok()
            }
            _ => false,
        };
        if valid {
            AcpTerminalCleanupSettlement::Completed
        } else {
            AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                message: "invalid ACP terminal cleanup response".to_string(),
            }
        }
    } else {
        let code = value
            .get("error")
            .and_then(|error| error.get("code"))
            .map(Value::to_string)
            .unwrap_or_else(|| "unknown".to_string());
        let message = value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("ACP terminal cleanup request failed")
            .to_string();
        AcpTerminalCleanupSettlement::RemoteError { code, message }
    };
    if let Some(observer) = &routes.response_observer {
        observer.notify_waiters();
    }
    let _ = route.completed.send(settlement);
    true
}

/// Frozen intent: consume at most one registered reverse-response route,
/// decode its result according to the request's frozen response kind, and wake
/// the broker waiter exactly once; malformed or remote-error responses remain
/// fail-closed client errors.
fn handle_interaction_response(
    bridge: &AcpClientBridge,
    routes: &InteractionRoutes,
    value: &Value,
) {
    let Some(request_id) = value.get("id").and_then(Value::as_i64) else {
        return;
    };
    let Some(route) = routes
        .pending
        .lock()
        .expect("ACP interaction route mutex is not poisoned")
        .remove(&request_id)
    else {
        return;
    };
    let result = if let Some(result) = value.get("result") {
        AcpInteractionWireResponse::decode(route.response_kind, result.clone()).map_err(|error| {
            AcpInteractionWaitError::Client(format!("invalid ACP interaction response: {error}"))
        })
    } else {
        let message = value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("ACP interaction request failed")
            .to_string();
        Err(AcpInteractionWaitError::Client(message))
    };
    bridge.complete_interaction(&route.key, result);
    let _ = route.completed.send(());
}

/// Frozen intent: session cancellation removes every matching reverse route
/// before waking broker waiters with cancellation, preventing late responses
/// from being applied to a cancelled session.
fn retire_session_interaction_routes(
    bridge: &AcpClientBridge,
    routes: &InteractionRoutes,
    session_id: &SessionId,
) {
    let request_ids = routes
        .pending
        .lock()
        .expect("ACP interaction route mutex is not poisoned")
        .iter()
        .filter_map(|(request_id, route)| (route.session_id == *session_id).then_some(*request_id))
        .collect::<Vec<_>>();
    for request_id in request_ids {
        if let Some(route) = routes
            .pending
            .lock()
            .expect("ACP interaction route mutex is not poisoned")
            .remove(&request_id)
        {
            bridge.complete_interaction(&route.key, Err(AcpInteractionWaitError::Cancelled));
            let _ = route.completed.send(());
        }
    }
}

fn retire_session_read_text_file_routes(routes: &ReadTextFileRoutes, session_id: &SessionId) {
    let request_ids = routes
        .pending
        .lock()
        .expect("ACP read route mutex is not poisoned")
        .iter()
        .filter_map(|(request_id, route)| (route.session_id == *session_id).then_some(*request_id))
        .collect::<Vec<_>>();
    for request_id in request_ids {
        if let Some(route) = routes
            .pending
            .lock()
            .expect("ACP read route mutex is not poisoned")
            .remove(&request_id)
        {
            let _ = route
                .completed
                .send(AcpReadTextFileSettlement::ObservationUnavailable {
                    message: "ACP read response route was cancelled".to_string(),
                });
        }
    }
}

fn retire_session_write_text_file_routes(routes: &WriteTextFileRoutes, session_id: &SessionId) {
    let request_ids = routes
        .pending
        .lock()
        .expect("ACP write route mutex is not poisoned")
        .iter()
        .filter_map(|(request_id, route)| (route.session_id == *session_id).then_some(*request_id))
        .collect::<Vec<_>>();
    for request_id in request_ids {
        if let Some(route) = routes
            .pending
            .lock()
            .expect("ACP write route mutex is not poisoned")
            .remove(&request_id)
        {
            let settlement = if route.delivery_possible {
                AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                    message:
                        "ACP write response route was cancelled after delivery became possible"
                            .to_string(),
                }
            } else {
                AcpWriteTextFileSettlement::FailedBeforeWrite {
                    message: "ACP write response route was cancelled before delivery".to_string(),
                }
            };
            let _ = route.completed.send(settlement);
        }
    }
}

fn retire_session_terminal_create_routes(routes: &TerminalCreateRoutes, session_id: &SessionId) {
    let retired = {
        let mut pending = routes
            .pending
            .lock()
            .expect("ACP terminal create route mutex is not poisoned");
        let ids = pending
            .iter()
            .filter(|(_, route)| &route.session_id == session_id)
            .map(|(request_id, _)| *request_id)
            .collect::<Vec<_>>();
        ids.into_iter()
            .filter_map(|request_id| pending.remove(&request_id))
            .collect::<Vec<_>>()
    };
    for route in retired {
        let settlement = if route.delivery_possible {
            AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                message: "ACP terminal create was cancelled after delivery became possible"
                    .to_string(),
            }
        } else {
            AcpTerminalCreateSettlement::FailedBeforeWrite {
                message: "ACP terminal create was cancelled before delivery".to_string(),
            }
        };
        let _ = route.client.settle_acp_terminal_create(
            route.call_id,
            route.capability_revision,
            settlement,
        );
    }
}

fn retire_session_terminal_observation_routes(
    routes: &TerminalObservationRoutes,
    session_id: &SessionId,
) {
    let retired = {
        let mut pending = routes
            .pending
            .lock()
            .expect("ACP terminal observation route mutex is not poisoned");
        let ids = pending
            .iter()
            .filter(|(_, route)| &route.session_id == session_id)
            .map(|(request_id, _)| *request_id)
            .collect::<Vec<_>>();
        ids.into_iter()
            .filter_map(|request_id| pending.remove(&request_id))
            .collect::<Vec<_>>()
    };
    for route in retired {
        let settlement = if route.physically_written {
            AcpTerminalObservationSettlement::ObservationUnavailable {
                message: "ACP terminal observation was cancelled after write".to_string(),
            }
        } else {
            AcpTerminalObservationSettlement::FailedBeforeWrite {
                message: "ACP terminal observation was cancelled before write".to_string(),
            }
        };
        let _ = route.client.settle_acp_terminal_observation(
            route.call_id,
            route.capability_revision,
            settlement,
        );
    }
}

fn retire_session_terminal_cleanup_routes(routes: &TerminalCleanupRoutes, session_id: &SessionId) {
    let retired = {
        let mut pending = routes
            .pending
            .lock()
            .expect("ACP terminal cleanup route mutex is not poisoned");
        let ids = pending
            .iter()
            .filter(|(_, route)| &route.session_id == session_id)
            .map(|(request_id, _)| *request_id)
            .collect::<Vec<_>>();
        ids.into_iter()
            .filter_map(|request_id| pending.remove(&request_id))
            .collect::<Vec<_>>()
    };
    for route in retired {
        let settlement = AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
            message: "ACP terminal cleanup was cancelled before response".to_string(),
        };
        let _ = route.client.settle_acp_terminal_cleanup(
            route.call_id,
            route.capability_revision,
            settlement,
        );
    }
}

fn retire_all_interaction_routes(routes: &InteractionRoutes) {
    let pending = routes
        .pending
        .lock()
        .expect("ACP interaction route mutex is not poisoned")
        .drain()
        .map(|(_, route)| route)
        .collect::<Vec<_>>();
    for route in pending {
        let _ = route.completed.send(());
    }
}

fn retire_all_read_text_file_routes(routes: &ReadTextFileRoutes) {
    let pending = routes
        .pending
        .lock()
        .expect("ACP read route mutex is not poisoned")
        .drain()
        .map(|(_, route)| route)
        .collect::<Vec<_>>();
    for route in pending {
        let durable_settlement = if route.physically_written {
            AcpReadTextFileSettlement::ObservationUnavailable {
                message: "ACP read response route was retired after write".to_string(),
            }
        } else {
            AcpReadTextFileSettlement::FailedBeforeWrite {
                message: "ACP read response route was retired before write".to_string(),
            }
        };
        // The dispatcher task is aborted immediately after connection teardown.
        // Settle through the runtime owner first so the durable call cannot be
        // stranded merely because this adapter task loses its final timeslice.
        let _ = route.client.settle_acp_read_text_file(
            route.call_id,
            route.capability_revision,
            durable_settlement,
        );
        let _ = route.completed.send(if route.physically_written {
            AcpReadTextFileSettlement::ObservationUnavailable {
                message: "ACP read response route was retired after write".to_string(),
            }
        } else {
            AcpReadTextFileSettlement::FailedBeforeWrite {
                message: "ACP read response route was retired before write".to_string(),
            }
        });
    }
}

fn retire_all_write_text_file_routes(routes: &WriteTextFileRoutes) {
    let pending = routes
        .pending
        .lock()
        .expect("ACP write route mutex is not poisoned")
        .drain()
        .map(|(_, route)| route)
        .collect::<Vec<_>>();
    for route in pending {
        let durable_settlement = if route.delivery_possible {
            AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                message: "ACP write response route was retired after delivery became possible"
                    .to_string(),
            }
        } else {
            AcpWriteTextFileSettlement::FailedBeforeWrite {
                message: "ACP write response route was retired before delivery".to_string(),
            }
        };
        let _ = route.client.settle_acp_write_text_file(
            route.call_id,
            route.capability_revision,
            durable_settlement,
        );
        let _ = route.completed.send(if route.delivery_possible {
            AcpWriteTextFileSettlement::ExternalEffectAmbiguous {
                message: "ACP write response route was retired after delivery became possible"
                    .to_string(),
            }
        } else {
            AcpWriteTextFileSettlement::FailedBeforeWrite {
                message: "ACP write response route was retired before delivery".to_string(),
            }
        });
    }
}

fn retire_all_terminal_create_routes(routes: &TerminalCreateRoutes) {
    let retired = routes
        .pending
        .lock()
        .expect("ACP terminal create route mutex is not poisoned")
        .drain()
        .map(|(_, route)| route)
        .collect::<Vec<_>>();
    for route in retired {
        let settlement = if route.delivery_possible {
            AcpTerminalCreateSettlement::ExternalEffectAmbiguous {
                message: "ACP terminal create connection closed after delivery became possible"
                    .to_string(),
            }
        } else {
            AcpTerminalCreateSettlement::FailedBeforeWrite {
                message: "ACP terminal create connection closed before delivery".to_string(),
            }
        };
        let _ = route.client.settle_acp_terminal_create(
            route.call_id,
            route.capability_revision,
            settlement,
        );
    }
}

fn retire_all_terminal_observation_routes(routes: &TerminalObservationRoutes) {
    let retired = routes
        .pending
        .lock()
        .expect("ACP terminal observation route mutex is not poisoned")
        .drain()
        .map(|(_, route)| route)
        .collect::<Vec<_>>();
    for route in retired {
        let settlement = if route.physically_written {
            AcpTerminalObservationSettlement::ObservationUnavailable {
                message: "ACP terminal observation connection closed after write".to_string(),
            }
        } else {
            AcpTerminalObservationSettlement::FailedBeforeWrite {
                message: "ACP terminal observation connection closed before write".to_string(),
            }
        };
        let _ = route.client.settle_acp_terminal_observation(
            route.call_id,
            route.capability_revision,
            settlement,
        );
    }
}

fn retire_all_terminal_cleanup_routes(routes: &TerminalCleanupRoutes) {
    let retired = routes
        .pending
        .lock()
        .expect("ACP terminal cleanup route mutex is not poisoned")
        .drain()
        .map(|(_, route)| route)
        .collect::<Vec<_>>();
    for route in retired {
        let _ = route.client.settle_acp_terminal_cleanup(
            route.call_id,
            route.capability_revision,
            AcpTerminalCleanupSettlement::ExternalEffectAmbiguous {
                message: "ACP terminal cleanup connection closed before response".to_string(),
            },
        );
    }
}

async fn enqueue_json(facade: &RpcFacadeHandle, value: Value) -> Result<(), RpcFacadeError> {
    let mut encoded = serde_json::to_vec(&value).map_err(|error| RpcFacadeError::Protocol {
        message: error.to_string(),
    })?;
    encoded.push(b'\n');
    facade
        .enqueue(TransportFrame::new(FrameDirection::AgentToClient, encoded))?
        .ack()
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests;
