//! What a saved conversation holds for the rows of its view. The rows come
//! from the surface's items, each of which carries the turn that showed it;
//! a saved message carries the turn it was saved in. A view joins the two by
//! turn, so no row is matched to a saved message by counting: /compact,
//! summaries and rewinds change what the model reads, not the turn a
//! message was saved in.

use std::io;
use std::path::Path;

use orca_core::conversation::Message;
use orca_core::thread_identity::TurnId;

use crate::thread_store::{HydrateImages, SessionRecord, SessionRecordSnapshot};

/// A message as the file saved it.
#[derive(Clone, Debug)]
pub struct SavedMessage {
    /// The message's id, when it was saved with one.
    pub id: Option<String>,
    /// The turn the message was saved in, when it was saved with one.
    pub turn_id: Option<TurnId>,
    pub message: Message,
}

/// Every message the file at `path` saved, in the order it saved them,
/// whether a rewind or /compact took it away since or not, with the images
/// sent with the person's messages.
pub fn read_saved_messages(path: &Path) -> io::Result<Vec<SavedMessage>> {
    let snapshot = SessionRecordSnapshot::open(path)?;
    let mut messages = Vec::new();
    for record in snapshot.records(HydrateImages::NotToolMessages)? {
        if let SessionRecord::Message {
            id,
            turn_id,
            message,
        } = record?
        {
            messages.push(SavedMessage {
                id: id.map(|id| id.as_str().to_owned()),
                turn_id,
                message: Message::from(message),
            });
        }
    }
    Ok(messages)
}
