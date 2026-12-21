#![deny(deprecated)]

mod auth;
pub mod client;
mod connection_stop;
pub mod http;
mod legacy_sse;
pub mod oauth;
mod registry;
mod sse;
pub mod transport;

pub use auth::{MCP_AUTH_REQUIRED, McpAuthKind, is_auth_required, model_auth_error};
pub use client::McpRequestError;
pub use registry::{
    McpChangeSubscription, McpDefinitionConfirmation, McpLoadedTools, McpPromptExpansion,
    McpRegistry, McpRegistrySnapshot, McpServerState, McpServerStatus, canonical_server_name,
    initialize_registry,
};
pub use transport::{
    McpElicitationHandler, McpElicitationMode, McpElicitationRequest, McpElicitationResponse,
};

#[cfg(any(test, feature = "test-utils"))]
pub use registry::initialize_registry_for_test;
