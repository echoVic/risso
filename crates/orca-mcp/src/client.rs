use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::connection_stop::McpConnectionStop;
use crate::legacy_sse::MCP_SSE_EVENT_STREAM_CLOSED;
use crate::registry::{
    McpToolListing, list_restarted_tools, list_single_page_tools, list_transport_tools,
};
use crate::transport::{self, McpElicitationHandler, McpTransport};
use orca_core::mcp_types::{McpServerConfig, McpToolLoading, McpToolRef, McpTransportKind};

// `McpCallOutput` lives with the registry that returns it. This keeps its old
// path, `orca_mcp::client::McpCallOutput`, which `orca-tools` names.
pub use crate::registry::McpCallOutput;

pub(crate) struct McpClient {
    pub(crate) config: McpServerConfig,
    pub(crate) server_name: String,
    /// Where a reconnect looks for a stored OAuth login.
    pub(crate) credentials_path: Option<PathBuf>,
    pub(crate) launch_command: &'static str,
    pub(crate) capabilities: McpServerCapabilities,
    pub(crate) instructions: Mutex<Option<String>>,
    pub(crate) reconnected_tools: Mutex<Option<McpToolListing>>,
    /// What the client knows of the tools of the server it is connected to
    /// now, which a call is checked against before it is sent.
    pub(crate) connection_tools: Mutex<ConnectionTools>,
    /// Stops its server, through whichever transport it has.
    pub(crate) stop: Arc<McpConnectionStop>,
    /// Why a reconnect of a stdio server failed, unless one has connected
    /// it since, until the registry takes it to mark the server failed: the
    /// stopped server's transport is still in place then, and no request
    /// goes through it.
    pub(crate) reconnect_failure: Mutex<Option<String>>,
    /// Held for the whole of each request, so that a reconnect puts a new
    /// transport in place between requests.
    pub(crate) transport: Mutex<Arc<dyn McpTransport>>,
}

/// The tools of the server a client is connected to now.
#[derive(Debug, Default)]
pub(crate) enum ConnectionTools {
    /// The ones the registry listed when it connected the server, which the
    /// gate reads.
    #[default]
    Registry,
    /// The ones the server listed when it was connected again: the name and
    /// definition digest of each, and the session they were listed on.
    Listed {
        definitions: Vec<(String, String)>,
        session_generation: Option<u64>,
    },
    /// Not read in full since the server was connected again: the first
    /// page of the list, when it was read.
    Unread(Option<Value>),
}

impl ConnectionTools {
    fn listed(tools: &McpToolListing) -> Self {
        Self::Listed {
            definitions: tools.definitions(),
            session_generation: tools.session_generation(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct McpServerCapabilities {
    pub(crate) resources: bool,
    pub(crate) prompts: bool,
}

pub(crate) fn instructions_from_initialize_result(value: &Value) -> Option<String> {
    value
        .get("instructions")?
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

impl McpServerCapabilities {
    pub(crate) fn from_initialize_result(value: &Value) -> Self {
        let declares = |capability: &str| {
            value
                .get("capabilities")
                .and_then(|capabilities| capabilities.get(capability))
                .is_some()
        };
        Self {
            resources: declares("resources"),
            prompts: declares("prompts"),
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub(crate) fn resource_capable_for_test() -> Self {
        Self {
            resources: true,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpRequestError {
    Cancelled,
    Failed(String),
}

impl McpRequestError {
    pub(crate) fn from_message(message: String) -> Self {
        if message == MCP_TOOL_CALL_CANCELLED {
            Self::Cancelled
        } else {
            Self::Failed(message)
        }
    }
}

impl fmt::Display for McpRequestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str(MCP_TOOL_CALL_CANCELLED),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for McpRequestError {}

impl From<String> for McpRequestError {
    fn from(message: String) -> Self {
        Self::from_message(message)
    }
}

/// What a reconnect did when it did not fail.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reconnected {
    /// A new transport is in place of the one the request failed on.
    Replaced,
    /// Another request had put one in place first, and it was left there.
    AlreadyReplaced,
}

/// Why a reconnect left no new transport in place.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReconnectFailure {
    /// `should_cancel` stopped it.
    Cancelled,
    /// The start took the whole of its capped startup timeout: the server
    /// may still start with its own.
    CapReached(String),
    /// The server could not be connected again.
    Failed(String),
}

struct ReconnectedServer {
    transport: Arc<dyn McpTransport>,
    instructions: Option<String>,
    tools: Option<McpToolListing>,
    /// The first page of the tools listed, when they are not in `tools`:
    /// when the list goes on past it.
    tools_page: Option<Value>,
}

impl McpClient {
    pub(crate) fn instructions(&self) -> Option<String> {
        self.instructions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn withdraw_instructions(&self) {
        self.instructions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// Why a call to a tool of the server was not sent: the tool is not the
    /// one the call was allowed for.
    pub(crate) fn changed_tools_error(&self) -> String {
        format!(
            "MCP server '{}' changed its tools. Review its current tools and submit the tool call again.",
            self.server_name
        )
    }

    /// Calls the tool `name`. A failed call is never sent again, but a
    /// failure that stopped the server connects it again first, as
    /// [`Self::request`] does, so that the next call can go through.
    ///
    /// `gated` is the digest of the tool's definition the call was allowed
    /// for. Whichever request connected the server again, the call is sent
    /// only when the server connected now lists the tool with that
    /// definition, on the session the call goes to: see
    /// [`Self::connection_lists_definition`].
    pub(crate) fn call_tool(
        &self,
        tool: &McpToolRef,
        gated: Option<&str>,
        arguments: Value,
        elicitation_handler: Option<&dyn McpElicitationHandler>,
        should_cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<Value, String> {
        let cancel = should_cancel.unwrap_or(&|| false);
        self.request_or_cancel(cancel, |transport| {
            // Tools not yet listed on this connection are listed first,
            // whichever tool the call is for.
            let Some(listed_on) =
                self.connection_lists_definition(transport, tool, gated, cancel)?
            else {
                return Err(self.changed_tools_error());
            };
            let generation = transport.session_generation();
            if generation != 0 && listed_on != Some(generation) {
                return Err(self.changed_tools_error());
            }
            transport.call_tool_with_elicitation_handler_or_cancel(
                &tool.tool,
                arguments,
                elicitation_handler,
                should_cancel.unwrap_or(&|| false),
            )
        })
        .map_err(|error| error.to_string())
    }

    /// Whether the server connected now lists `tool` with the definition
    /// whose digest is `gated`, and if so, the generation of the session it
    /// was listed on. The registry's own tools are the ones the gate read. A
    /// server connected again since lists its tools then; the rest of a list
    /// that took more than one page is read now.
    /// When a page fails to load, the next call lists the tools again from
    /// the first page, as a server may refuse the cursor it gave before.
    /// The tools are left for the registry to take in place of its own, so
    /// that a changed one is asked about before it is called.
    fn connection_lists_definition(
        &self,
        transport: &dyn McpTransport,
        tool: &McpToolRef,
        gated: Option<&str>,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<Option<Option<u64>>, String> {
        let mut connection = self
            .connection_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let ConnectionTools::Unread(first_page) = &*connection {
            let listed = match first_page {
                Some(page) => list_restarted_tools(
                    &self.config,
                    &self.server_name,
                    transport,
                    page.clone(),
                    should_cancel,
                ),
                None => list_transport_tools(
                    &self.config,
                    &self.server_name,
                    transport,
                    should_cancel,
                ),
            }
            .map_err(|error| {
                // A cursor can expire, so the next call lists the tools
                // again from the first page.
                *connection = ConnectionTools::Unread(None);
                if error == MCP_TOOL_CALL_CANCELLED {
                    error
                } else {
                    format!(
                        "MCP server '{}' could not list its tools, so the call was not sent: {error}",
                        self.server_name
                    )
                }
            })?;
            *connection = ConnectionTools::listed(&listed);
            *self
                .reconnected_tools
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(listed);
        }
        Ok(match &*connection {
            ConnectionTools::Registry => Some(tool.session_generation),
            ConnectionTools::Listed {
                definitions,
                session_generation,
            } => gated
                .is_some_and(|gated| {
                    definitions
                        .iter()
                        .any(|(listed, digest)| *listed == tool.tool && digest == gated)
                })
                .then_some(*session_generation),
            ConnectionTools::Unread(_) => None,
        })
    }

    pub(crate) fn list_resources_or_cancel(
        &self,
        cursor: Option<&str>,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<Value, McpRequestError> {
        self.request_or_cancel(should_cancel, |transport| {
            transport.list_resources_or_cancel(cursor, should_cancel)
        })
    }

    pub(crate) fn list_resource_templates_or_cancel(
        &self,
        cursor: Option<&str>,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<Value, McpRequestError> {
        self.request_or_cancel(should_cancel, |transport| {
            transport.list_resource_templates_or_cancel(cursor, should_cancel)
        })
    }

    pub(crate) fn read_resource_or_cancel(
        &self,
        uri: &str,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<Value, McpRequestError> {
        self.request_or_cancel(should_cancel, |transport| {
            transport.read_resource_or_cancel(uri, should_cancel)
        })
    }

    pub(crate) fn list_prompts(&self, cursor: Option<&str>) -> Result<Value, String> {
        self.request(|transport| transport.list_prompts(cursor))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn get_prompt(&self, name: &str, arguments: Value) -> Result<Value, String> {
        self.request(|transport| transport.get_prompt(name, arguments))
            .map_err(|error| error.to_string())
    }

    /// Sends `request` over the transport. An error that leaves the
    /// transport unusable, or after which it closed itself, reconnects it
    /// before the error is returned. A stdio server that cannot be started
    /// again leaves why in [`Self::take_reconnect_failure`].
    ///
    /// After a cancelled call, the server is only given a short time to
    /// start again, so the call returns promptly. A start that fails within
    /// that time, as that of a server that exits at once does, leaves why
    /// there too. One that takes longer is not failed for it: its transport
    /// stays closed, and the next request starts it again with its full
    /// startup timeout first.
    fn request(
        &self,
        request: impl FnOnce(&dyn McpTransport) -> Result<Value, String>,
    ) -> Result<Value, McpRequestError> {
        self.request_or_cancel(&|| false, request)
    }

    /// [`Self::request`], for a request that `should_cancel` can stop. One
    /// cancelled before it is sent is never sent: while it waits for the
    /// transport, which another request, or a restart that cannot be
    /// cancelled, may hold for long, or while its stdio server is started
    /// again. A cancel stops a stdio server being started again after a
    /// failure too, which leaves it to the next request.
    fn request_or_cancel(
        &self,
        should_cancel: &dyn Fn() -> bool,
        request: impl FnOnce(&dyn McpTransport) -> Result<Value, String>,
    ) -> Result<Value, McpRequestError> {
        self.restart_closed_stdio_server(should_cancel)?;
        let (result, failed) = {
            let transport = self.lock_transport_or_cancel(should_cancel)?;
            // Checked with the transport held, for a request that waited for
            // another one to finish.
            if should_cancel() {
                return Err(McpRequestError::Cancelled);
            }
            let generation = transport.session_generation();
            let result = request(transport.as_ref());
            if transport.session_generation() != generation {
                let listed = list_transport_tools(
                    &self.config,
                    &self.server_name,
                    transport.as_ref(),
                    &|| false,
                );
                let mut connection = self
                    .connection_tools
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                // Tools that could not be listed are not taken from the
                // registry: it keeps the ones it has, and the next call
                // lists them first, and is not sent while they cannot be
                // listed.
                *connection = match &listed {
                    Ok(tools) => ConnectionTools::listed(tools),
                    Err(_) => ConnectionTools::Unread(None),
                };
                *self
                    .reconnected_tools
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = listed.ok();
            }
            // The transport the request failed on, and whether it closed
            // itself.
            let failed = result.is_err().then(|| {
                let closed = transport.is_closed();
                if closed {
                    self.withdraw_instructions();
                }
                (Arc::clone(&*transport), closed)
            });
            (result, failed)
        };
        match (result, failed) {
            (Err(error), Some((failed, closed)))
                if closed || should_reconnect_after_mcp_error(&self.config.transport, &error) =>
            {
                let stdio = self.config.transport == McpTransportKind::Stdio;
                let startup_timeout_cap_ms = (stdio && error == MCP_TOOL_CALL_CANCELLED)
                    .then_some(CANCELLED_STDIO_RECONNECT_TIMEOUT_MS);
                // A stdio server started with its full startup timeout stops
                // at a cancel, and is left to the next request.
                let full_restart = stdio && startup_timeout_cap_ms.is_none();
                let reconnected = self.reconnect(
                    &failed,
                    startup_timeout_cap_ms,
                    if full_restart {
                        should_cancel
                    } else {
                        &|| false
                    },
                );
                // A stdio server that its reconnect could not start again
                // is stopped, and the registry fails it; a remote one keeps
                // serving through its old transport.
                if stdio {
                    self.note_reconnect(&reconnected);
                }
                Err(McpRequestError::from_message(error))
            }
            (Ok(result), _) => Ok(result),
            (Err(error), _) => Err(McpRequestError::from_message(error)),
        }
    }

    /// Starts a stdio server again, with its full startup timeout, when its
    /// transport is closed: a reconnect cut short after a cancelled call
    /// left it so. A cancel stops the start, or the wait for the transport
    /// before it, and leaves the server to the next request. One that
    /// cannot start leaves why in [`Self::take_reconnect_failure`], and the
    /// request fails with it.
    fn restart_closed_stdio_server(
        &self,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<(), McpRequestError> {
        if self.config.transport != McpTransportKind::Stdio {
            return Ok(());
        }
        let closed = {
            let transport = self.lock_transport_or_cancel(should_cancel)?;
            if !transport.is_closed() {
                return Ok(());
            }
            Arc::clone(&*transport)
        };
        if should_cancel() {
            return Err(McpRequestError::Cancelled);
        }
        let restarted = self.reconnect(&closed, None, should_cancel);
        self.note_reconnect(&restarted);
        match restarted {
            Ok(_) => Ok(()),
            Err(ReconnectFailure::Cancelled) => Err(McpRequestError::Cancelled),
            Err(ReconnectFailure::CapReached(error) | ReconnectFailure::Failed(error)) => {
                Err(McpRequestError::from_message(error))
            }
        }
    }

    /// Connects the server again, with its startup timeout capped at
    /// `startup_timeout_cap_ms` when given, and puts the new transport in
    /// place of `failed`, the one a request failed on. A stdio server is
    /// stopped first, and requests wait for the new one, so that a server
    /// that listens on a fixed port can start again. A remote server keeps
    /// serving through the old transport until the new one is ready.
    ///
    /// Once `failed` is no longer the current transport, another request
    /// that failed on it has reconnected the server already, and nothing is
    /// done: stopping the server it started would fail its requests.
    ///
    /// A reconnect that fails while `should_cancel` holds was cancelled. One
    /// with a cap whose connect fails once the cap has passed since the
    /// connect began was cut short by it, and the server may still start
    /// with its full startup timeout; one that fails sooner, or before its
    /// connect, found a server that cannot start. The cap bounds the connect
    /// alone: a wait for the transport, which another request may hold past
    /// the cap, says nothing of the server.
    pub(crate) fn reconnect(
        &self,
        failed: &Arc<dyn McpTransport>,
        startup_timeout_cap_ms: Option<u64>,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<Reconnected, ReconnectFailure> {
        // What `error` ended: the connect that began at `connect_began`, or,
        // with none, a step before or after it.
        let failure = |connect_began: Option<Instant>, error: String| {
            if should_cancel() {
                ReconnectFailure::Cancelled
            } else if let (Some(cap_ms), Some(began)) = (startup_timeout_cap_ms, connect_began)
                && began.elapsed() >= Duration::from_millis(cap_ms)
            {
                ReconnectFailure::CapReached(error)
            } else {
                ReconnectFailure::Failed(error)
            }
        };
        let mut config = self.config.clone();
        if let Some(cap_ms) = startup_timeout_cap_ms {
            config.startup_timeout_ms =
                Some(config.startup_timeout_ms.unwrap_or(cap_ms).min(cap_ms));
        }
        if config.transport == McpTransportKind::Stdio {
            let mut current = self
                .lock_transport_or_cancel(should_cancel)
                .map_err(|error| failure(None, error.to_string()))?;
            if !Arc::ptr_eq(&current, failed) {
                return Ok(Reconnected::AlreadyReplaced);
            }
            self.withdraw_instructions();
            current.terminate();
            let began = Instant::now();
            let connected = self
                .connect(&config, should_cancel)
                .map_err(|error| failure(Some(began), error))?;
            self.replace_connection(&mut current, connected);
        } else {
            if !Arc::ptr_eq(
                &*self
                    .lock_transport()
                    .map_err(|error| failure(None, error))?,
                failed,
            ) {
                return Ok(Reconnected::AlreadyReplaced);
            }
            let began = Instant::now();
            let connected = self
                .connect(&config, should_cancel)
                .map_err(|error| failure(Some(began), error))?;
            let mut current = self
                .lock_transport()
                .map_err(|error| failure(None, error))?;
            if !Arc::ptr_eq(&current, failed) {
                return Ok(Reconnected::AlreadyReplaced);
            }
            self.replace_connection(&mut current, connected);
        }
        Ok(Reconnected::Replaced)
    }

    fn replace_connection(
        &self,
        current: &mut Arc<dyn McpTransport>,
        connected: ReconnectedServer,
    ) {
        *current = connected.transport;
        *self
            .instructions
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = connected.instructions;
        let mut connection = self
            .connection_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *connection = match &connected.tools {
            Some(tools) => ConnectionTools::listed(tools),
            None => ConnectionTools::Unread(connected.tools_page),
        };
        *self
            .reconnected_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = connected.tools;
    }

    pub(crate) fn take_reconnected_tools(&self) -> Option<McpToolListing> {
        self.reconnected_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Keeps the stdio reconnect failure record in step with `outcome`:
    /// Replaced clears it, Failed(e) sets it to e, anything else leaves it.
    /// A reconnect that found the transport replaced did nothing, so a
    /// failure recorded since by another one still stands; one cancelled,
    /// or cut short by its cap, leaves the server to the next request.
    pub(crate) fn note_reconnect(&self, outcome: &Result<Reconnected, ReconnectFailure>) {
        match outcome {
            Ok(Reconnected::Replaced) => *self.lock_reconnect_failure() = None,
            Err(ReconnectFailure::Failed(error)) => {
                *self.lock_reconnect_failure() = Some(error.clone());
            }
            Ok(Reconnected::AlreadyReplaced)
            | Err(ReconnectFailure::Cancelled | ReconnectFailure::CapReached(_)) => {}
        }
    }

    /// Why the last reconnect of the stdio server failed, once: its server
    /// is stopped, and the client is of no more use.
    pub(crate) fn take_reconnect_failure(&self) -> Option<String> {
        self.lock_reconnect_failure().take()
    }

    pub(crate) fn lock_reconnect_failure(&self) -> MutexGuard<'_, Option<String>> {
        self.reconnect_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A new transport to the server `config` describes, started under the
    /// client's stop, once it has answered `initialize` and `tools/list`,
    /// unless `should_cancel` stops it first. Of a list that goes on past
    /// its first page, only that page is read: a cancelled call waits for
    /// no more requests than that before it returns.
    fn connect(
        &self,
        config: &McpServerConfig,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ReconnectedServer, String> {
        let transport = self.stop.start(&self.server_name, || {
            transport::connect_with_command(
                config,
                self.credentials_path.clone(),
                self.launch_command,
            )
        })?;
        let initialize_result = transport.initialize_or_cancel(should_cancel)?;
        let (tools, tools_page) = if config.tool_loading == McpToolLoading::OnDemand
            || transport.session_generation() != 0
        {
            let tools =
                list_transport_tools(config, &self.server_name, transport.as_ref(), should_cancel)?;
            (Some(tools), None)
        } else {
            let page = transport.list_tools_or_cancel(None, should_cancel)?;
            match list_single_page_tools(config, &self.server_name, &page) {
                Some(tools) => (Some(tools), None),
                None => (None, Some(page)),
            }
        };
        Ok(ReconnectedServer {
            transport,
            instructions: instructions_from_initialize_result(&initialize_result),
            tools,
            tools_page,
        })
    }

    pub(crate) fn lock_transport(&self) -> Result<MutexGuard<'_, Arc<dyn McpTransport>>, String> {
        self.transport
            .lock()
            .map_err(|_| self.transport_lock_poisoned())
    }

    /// The transport, waiting for it in 25 ms steps while `should_cancel`
    /// allows.
    fn lock_transport_or_cancel(
        &self,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<MutexGuard<'_, Arc<dyn McpTransport>>, McpRequestError> {
        loop {
            match self.transport.try_lock() {
                Ok(transport) => return Ok(transport),
                Err(TryLockError::WouldBlock) if should_cancel() => {
                    return Err(McpRequestError::Cancelled);
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(TRANSPORT_WAIT_STEP),
                Err(TryLockError::Poisoned(_)) => {
                    return Err(McpRequestError::Failed(self.transport_lock_poisoned()));
                }
            }
        }
    }

    fn transport_lock_poisoned(&self) -> String {
        format!("MCP server '{}' transport lock poisoned", self.server_name)
    }
}

const MCP_TOOL_CALL_CANCELLED: &str = "MCP tool call cancelled";
/// The startup timeout cap of the restart that follows a cancelled stdio call.
pub(crate) const CANCELLED_STDIO_RECONNECT_TIMEOUT_MS: u64 = 500;
/// How often a wait for the transport tries it again, and looks for a
/// cancel.
const TRANSPORT_WAIT_STEP: Duration = Duration::from_millis(25);

pub(crate) fn should_reconnect_after_mcp_error(transport: &McpTransportKind, error: &str) -> bool {
    error.contains("timed out")
        || (transport == &McpTransportKind::Stdio && error.contains("MCP tool call cancelled"))
        || error.contains("reader stopped")
        || error.contains("server closed stdout")
        || error.contains("failed to write MCP request")
        // An oversized stdio response stops the reader and kills the server.
        || error.contains("MCP response exceeded maximum line size")
        // The legacy SSE event stream ended; a new connection opens another.
        || error.contains(MCP_SSE_EVENT_STREAM_CLOSED)
}
