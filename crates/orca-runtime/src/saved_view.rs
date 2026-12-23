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

use crate::thread_store::{
    HydrateImages, SessionRecord, SessionRecordSnapshot, SessionTranscript,
    read_transcript_before_message,
};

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

/// The part of the saved conversation `transcript` that comes before the
/// first message saved in a turn `shown` holds, a note saved before its
/// prompt (as of a switch of plan mode) left out: what no item of the
/// surface stands for, such as the turns a fork took over, or those of a
/// conversation saved before turns were committed to the surface. After
/// /compact, that message is found in the conversation from before the
/// compaction. `None` when no saved message is in such a turn, when
/// nothing the view draws comes before that message, or when that message
/// is not in the conversation, as after a rewind took it out.
///
/// The part is found by turn and by message id, not by counting rows.
pub fn read_conversation_before_turns(
    transcript: &SessionTranscript,
    shown: impl Fn(&TurnId) -> bool,
) -> io::Result<Option<SessionTranscript>> {
    let snapshot = SessionRecordSnapshot::open(&transcript.path)?;
    let mut drawn_before = false;
    for record in snapshot.records(HydrateImages::None)? {
        let SessionRecord::Message {
            id,
            turn_id,
            message,
        } = record?
        else {
            continue;
        };
        let system = matches!(Message::from(message), Message::System { .. });
        if !turn_id.as_ref().is_some_and(&shown) {
            drawn_before |= !system;
            continue;
        }
        // A system message saved in the turn is a note before its prompt.
        // A compaction keeps it, found by its text in the conversation as
        // it stands, so a cut before it would leave out what came before
        // the compaction: the cut goes before the prompt.
        if system {
            continue;
        }
        let Some(id) = id.filter(|_| drawn_before) else {
            return Ok(None);
        };
        return match read_transcript_before_message(&transcript.path, id.as_str()) {
            Ok(cut) => Ok(Some(cut.transcript)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        };
    }
    Ok(None)
}
