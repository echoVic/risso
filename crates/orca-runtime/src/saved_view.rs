//! What a saved conversation holds for the rows of its view. The rows come
//! from the surface's items, each of which carries the turn that showed it;
//! a saved message carries the turn it was saved in. A view joins the two by
//! turn, so no row is matched to a saved message by counting: /compact,
//! summaries and rewinds change what the model reads, not the turn a
//! message was saved in.

use std::io;
use std::path::Path;

use orca_core::conversation::{Message, UserOrigin, is_internal_image_analysis};
use orca_core::thread_identity::TurnId;

use crate::thread_store::{
    HydrateImages, SessionRecord, SessionRecordSnapshot, SessionTranscript, read_rewound_turns,
    read_transcript_before_compacted, truncate_transcript_at_boundary,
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

/// Whether a view draws a row for `message`, saved where no item of the
/// surface stands for it: only for what the live conversation showed a row
/// for. A message a person sent, the prompt of a turn Risso started that the
/// live run shows (a wake, a goal's next step), an answer and a tool's
/// result are drawn. Context Risso pinned or wrote outside a turn's prompt
/// (a remembered note, a delegated agent's or a recurring task's context, a
/// skill's instructions, an interaction's continuation, an image's
/// description) and system messages are not. A message saved before Risso
/// recorded who wrote it is told by its text.
pub fn is_drawn(message: &Message) -> bool {
    let Message::User {
        content,
        images,
        origin,
        ..
    } = message
    else {
        return !matches!(message, Message::System { .. });
    };
    if crate::runtime_host::runtime_wake_for_prompt(content).is_some()
        || crate::runtime_host::is_goal_continuation(content)
    {
        return true;
    }
    match origin {
        UserOrigin::Prompt | UserOrigin::Steer => true,
        UserOrigin::Risso => false,
        UserOrigin::Unrecorded => {
            (!images.is_empty() || !is_internal_image_analysis(content))
                && !crate::runtime_host::written_by_risso(content)
        }
    }
}

/// The prompt named by a background reply's saved context, when present.
/// An inner `None` names a turn started by the runtime.
pub fn background_reply_prompt(message: &Message) -> Option<Option<&str>> {
    use crate::runtime_host::{
        BACKGROUND_REPLY_CONTEXT_PREFIX, BACKGROUND_REPLY_CONTEXT_SUFFIX,
        BACKGROUND_REPLY_WITHOUT_PROMPT,
    };
    let Message::System { content, .. } = message else {
        return None;
    };
    if content == BACKGROUND_REPLY_WITHOUT_PROMPT {
        return Some(None);
    }
    content
        .strip_prefix(BACKGROUND_REPLY_CONTEXT_PREFIX)?
        .strip_suffix(BACKGROUND_REPLY_CONTEXT_SUFFIX)
        .map(Some)
}

/// The part of the saved conversation `transcript` that comes before the
/// first message saved in a turn `shown` holds: what no item of the surface
/// stands for, such as the turns a fork took over, or those of a
/// conversation saved before turns were committed to the surface. `None`
/// when no saved message is in such a turn, or when nothing the view draws
/// (see [`is_drawn`]) comes before that message.
///
/// The part is the conversation as it was saved up to that message, with
/// the rewinds saved before it. A summary or /compact saved later changes
/// what the model reads, not what the view shows: the surface keeps the
/// rows of the turns they summarized, and the view keeps those of this part.
/// A rewind saved later that took back this part took that message too, and
/// with it its turn's items.
///
/// A turn before those `shown` holds may have shown items once: after a
/// compaction, `Esc` takes back the last message and its turn, and the model
/// goes on with a summary of all before it. Then the part is the
/// conversation from before the compaction, up to that turn.
///
/// The part is found by turn and by message id, not by counting rows.
pub fn read_conversation_before_turns(
    transcript: &SessionTranscript,
    shown: impl Fn(&TurnId) -> bool,
) -> io::Result<Option<SessionTranscript>> {
    let snapshot = SessionRecordSnapshot::open(&transcript.path)?;
    let mut drawn_before = false;
    let mut first_shown = None;
    // The first message of each turn not shown.
    let mut others: Vec<(TurnId, String)> = Vec::new();
    let mut compacted = false;
    let mut rewound_after_compaction = false;
    for record in snapshot.records(HydrateImages::None)? {
        let (id, turn_id, message) = match record? {
            SessionRecord::Message {
                id,
                turn_id,
                message,
            } => (id, turn_id, message),
            SessionRecord::ManualCompactionSnapshot(_) => {
                compacted = true;
                continue;
            }
            SessionRecord::SessionRewind(_) => {
                rewound_after_compaction |= compacted;
                continue;
            }
            _ => continue,
        };
        if turn_id.as_ref().is_some_and(&shown) {
            first_shown = id;
            break;
        }
        if let (Some(turn), Some(id)) = (turn_id, id)
            && others.last().is_none_or(|(last, _)| *last != turn)
        {
            others.push((turn, id.as_str().to_owned()));
        }
        drawn_before |= is_drawn(&Message::from(message));
    }
    if rewound_after_compaction {
        let removed = read_rewound_turns(&transcript.path)?.removed;
        let taken_back = others
            .into_iter()
            .filter(|(turn, _)| removed.contains(turn))
            .map(|(_, id)| id)
            .collect::<Vec<_>>();
        if let Some(earlier) = read_transcript_before_compacted(&transcript.path, &taken_back)? {
            return Ok(Some(earlier));
        }
    }
    let Some(id) = first_shown.filter(|_| drawn_before) else {
        return Ok(None);
    };
    // The conversation up to that message, which comes last: the surface
    // shows it.
    let mut earlier = truncate_transcript_at_boundary(transcript, id.as_str())?;
    earlier.messages.pop();
    let kept = earlier.messages.len();
    earlier.deliveries.retain(|entry| entry.message < kept);
    Ok(Some(earlier))
}

#[cfg(test)]
mod tests {
    use orca_core::conversation::{Message, SKILL_INVOCATION_PREFIX, UserOrigin};
    use orca_core::thread_identity::TurnId;

    use super::read_conversation_before_turns;
    use crate::runtime_host::{ALARM_WAKE_PROMPT, REMEMBERED_NOTE_HEADER};
    use crate::thread_store::SessionWriter;

    /// Whether a view draws an earlier part for a conversation saved with
    /// `earlier` in a turn no surface item stands for, then a turn shown.
    fn draws_an_earlier_part(earlier: Message) -> bool {
        let cwd = tempfile::tempdir().expect("temporary cwd");
        let meta = crate::history::create_meta(cwd.path(), "mock", None, "earlier");
        let session_id = meta.session_id.clone();
        let mut writer = SessionWriter::start_from_meta(meta).expect("start the file");
        writer.enter_turn(TurnId::new());
        writer
            .append_message(&earlier)
            .expect("save the earlier message");
        let shown = TurnId::new();
        writer.enter_turn(shown.clone());
        writer
            .append_message(&Message::user("first message".into()))
            .expect("save the prompt");
        drop(writer);
        let transcript = crate::thread_store::load_session(&session_id).expect("load the file");
        read_conversation_before_turns(&transcript, |turn| turn == &shown)
            .expect("read the file")
            .is_some()
    }

    #[test]
    fn context_risso_pinned_before_the_first_turn_shown_is_not_drawn() {
        let _env = crate::history::lock_test_env();
        let home = tempfile::tempdir().expect("temporary home");
        let _home = crate::history::redirect_test_orca_home(home.path());
        let skill = format!(
            "{SKILL_INVOCATION_PREFIX}{} null]\nexpanded",
            "a".repeat(64)
        );
        let child = format!(
            "{}more context",
            crate::agent_controller::DELEGATED_CHILD_CONTEXT
        );
        for (earlier, drawn) in [
            // Saved before Risso recorded who wrote a message: told by its
            // text.
            (
                Message::pinned_user(format!("{REMEMBERED_NOTE_HEADER}use tabs")),
                false,
            ),
            (Message::pinned_user(child), false),
            (Message::pinned_user(skill), false),
            (
                Message::pinned_user("[Interaction continuation]\nthe answer".into()),
                false,
            ),
            (Message::user("old question".into()), true),
            (Message::pinned_user("old pinned prompt".into()), true),
            // Saved with who wrote it.
            (
                Message::pinned_user("any context".into()).with_user_origin(UserOrigin::Risso),
                false,
            ),
            (
                Message::pinned_user("typed".into()).with_user_origin(UserOrigin::Prompt),
                true,
            ),
            // Turns Risso started that the live run shows.
            (
                Message::pinned_user(ALARM_WAKE_PROMPT.into()).with_user_origin(UserOrigin::Risso),
                true,
            ),
            (
                Message::pinned_user("[Goal continuation #1]\nnext step".into())
                    .with_user_origin(UserOrigin::Risso),
                true,
            ),
            (Message::system("a notice".into()), false),
        ] {
            let shown = format!("{earlier:?}");
            assert_eq!(draws_an_earlier_part(earlier), drawn, "{shown}");
        }
    }
}
