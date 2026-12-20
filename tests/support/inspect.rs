#![allow(dead_code)]
//! Reading what a run sent to the scripted model, for the `e2e` and
//! `interface` tests.

use serde_json::Value;

use crate::scripted_model::Request;

/// The `messages` of a chat-completions request. Panics when the body has
/// none.
pub fn messages(request: &Request) -> &[Value] {
    request.json()["messages"]
        .as_array()
        .unwrap_or_else(|| panic!("the request body has no messages array: {request:#?}"))
}
